use std::collections::HashSet;
use std::future::Future;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::{Arc, Weak};

use factory_agent::errors::Error;
use factory_agent::tools::{Call, Elsewhere, Placed, ToolKind};
use factory_agent::{ToolResult, types::ToolResultPart};
use serde_json::{Value, json};

use super::names::{Address, HOME};
use super::ops::{self, FileError, FileOp, FilesCall, FilesReply};
use crate::factory::Factory;

const WARN_FILES: usize = 50;
const WARN_BYTES: u64 = 50_000_000;

#[derive(Default)]
pub(crate) struct ReadTraffic {
    paths: HashSet<(Option<String>, PathBuf)>,
    bytes: u64,
    warned: bool,
}

impl ReadTraffic {
    fn add(&mut self, computer: Option<&str>, path: &Path, bytes: u64) -> bool {
        if self.warned {
            return false;
        }
        self.paths.insert((computer.map(str::to_owned), path.to_owned()));
        self.bytes = self.bytes.saturating_add(bytes);
        self.warned = self.paths.len() > WARN_FILES || self.bytes > WARN_BYTES;
        self.warned
    }
}

pub(crate) struct Files {
    pub factory: Weak<Factory>,
    pub agent: String,
    pub executing: Option<String>,
}

impl Elsewhere for Files {
    fn run<'a>(&'a self, call: Call<'a>) -> Pin<Box<dyn Future<Output = Result<ToolResult, Error>> + Send + 'a>> {
        Box::pin(self.call(call))
    }
}

impl Files {
    async fn call(&self, call: Call<'_>) -> Result<ToolResult, Error> {
        let factory = self.factory.upgrade().ok_or(Error::Aborted)?;
        let (agent, executing, run) = {
            let inner = factory.lock();
            let agent = inner.config.agent(&self.agent).cloned().ok_or(Error::Aborted)?;
            let executing = factory.computers.there(&factory, &self.agent).map(|there| there.computer);
            (agent, executing, inner.agents.get(&self.agent).and_then(|runtime| runtime.run))
        };
        if self.executing != executing || factory.pipes.contained(&self.agent) || call.cancel.is_cancelled() {
            return Err(Error::Aborted);
        }
        let input = call.args.get("path").and_then(Value::as_str).ok_or_else(|| Error::Other("Give a file path.".into()))?;
        let address = Address::for_agent(&factory, &agent, executing.as_deref(), &call.tool.cwd, input)
            .map_err(|error| Error::Other(error.to_string()))?;
        let mut args = call.args.clone();
        let same = executing == address.computer;
        if !same || input.contains(':') {
            args["path"] = json!(address.path);
        }
        let kind = call.tool.kind;
        if !same && kind != ToolKind::ReadFile {
            return Err(Error::Other(format!(
                "Files on {} are read-only from this agent's computer.",
                address.computer.as_deref().unwrap_or(HOME)
            )));
        }
        let answer = match (same, &address.computer) {
            (true, Some(id)) => {
                let remote = super::calls::Remote { factory: self.factory.clone(), agent: self.agent.clone(), computer: id.clone() };
                remote.run(Call { args: &args, ..call }).await
            }
            (true, None) => local(&factory, &self.agent, call, &args).await,
            (false, None) => {
                let places = {
                    let inner = factory.lock();
                    let places = crate::runner::places(&factory.home, &inner.config, &agent, &[]);
                    Placed {
                        kind,
                        cwd: places.folder,
                        extra_dirs: places.extra_dirs,
                        read_only: places.read_only,
                        denied: factory.file_denials(crate::extensions::enabled(&agent, crate::extensions::browser::ID)),
                    }
                };
                local(&factory, &self.agent, Call { tool: places, ..call }, &args).await
            }
            (false, Some(id)) => {
                let places = worker_reads(&factory, &agent, id, &address.path)?;
                let request = FilesCall { asker: self.agent.clone(), places, op: FileOp::ReadOpened { path: address.path.clone() } };
                let reply = tokio::select! {
                    _ = call.cancel.cancelled() => return Err(Error::Aborted),
                    reply = ops::ask(&factory, id, &request) => reply,
                };
                if call.cancel.is_cancelled()
                    || factory.pipes.contained(&self.agent)
                    || factory.computers.there(&factory, &self.agent).map(|there| there.computer) != executing
                {
                    return Err(Error::Aborted);
                }
                answer_from_worker(&factory, &self.agent, &args, &address.path, reply)
            }
        };
        let owner = address.computer.as_deref().unwrap_or(HOME);
        let mut result = answer.map_err(|error| match error {
            Error::Aborted => Error::Aborted,
            other => Error::Other(format!("On {owner}: {other}")),
        })?;
        let name = address.qualified();
        if result.details.is_object() {
            result.details["namedPath"] = json!(&name);
            result.details["computerId"] = json!(address.computer.as_deref().unwrap_or_default());
        }
        result.content.push(ToolResultPart::Text { text: format!("File: {name}") });
        if !same && let Some(run) = run {
            let bytes = result.details.get("sourceBytes").and_then(Value::as_u64).unwrap_or(0);
            let warn = factory
                .lock()
                .agents
                .get_mut(&self.agent)
                .filter(|runtime| runtime.run == Some(run))
                .is_some_and(|runtime| runtime.cross_reads.add(address.computer.as_deref(), &address.path, bytes));
            if warn {
                let folder = address.path.parent().unwrap_or(&address.path);
                result.content.push(ToolResultPart::Text { text: format!("Claktory: You've read over 50 files or 50 MB from other computers this run. Search on the computer holding the files instead, starting with {owner}:{}.", folder.display()) });
            }
        }
        Ok(result)
    }
}

/// A file tool's call on this computer, kept to what `agent`'s commands
/// may and contained as they are, as its own file tools are here.
async fn local(factory: &Arc<Factory>, agent: &str, call: Call<'_>, args: &Value) -> Result<ToolResult, Error> {
    let mut tool = factory_agent::tools::there(call.tool, None, Some(crate::sandbox::contain(factory, agent)))
        .ok_or_else(|| Error::Other("That isn't a file tool.".into()))?;
    factory_agent::tools::guarded(std::slice::from_mut(&mut tool), &crate::sandbox::file_guard(factory, agent));
    tool.execute_with(args, call.cancel, call.detach, call.update, call.secrets).await
}

fn worker_reads(factory: &Factory, agent: &crate::config::AgentConfig, id: &str, path: &Path) -> Result<ops::Places, Error> {
    let inner = factory.lock();
    let there = factory.computers.computer(factory, id).ok_or_else(|| Error::Other(format!("There is no computer {id:?}.")))?;
    let placements = factory.computers.placements(factory);
    let permitted = crate::runner::places(&factory.home, &inner.config, agent, &[]);
    let roots = std::iter::once(&permitted.folder).chain(&permitted.extra_dirs).chain(&permitted.read_only).collect::<Vec<_>>();
    let may_read = |path: &Path| roots.iter().any(|root| path.starts_with(root));
    let mut dirs = Vec::<PathBuf>::new();
    for peer in inner.config.agents.iter().filter(|peer| {
        peer.project == agent.project
            && !inner.config.archived(peer)
            && !factory.pipes.contained(&peer.id)
            && placements.get(&peer.id).is_some_and(|computer| computer == id)
    }) {
        let source = crate::runner::source_folder(&factory.home, &inner.config, peer);
        if may_read(&source) {
            dirs.push(super::calls::plain_folder(&there, &inner.config, peer));
        }
        if let Some(plan) = super::checkouts::plan_on(factory, &inner.config, peer, there.clone())
            && may_read(&plan.checkout.folder)
            && super::checkouts::made(factory, &plan)
        {
            dirs.push(plan.folder());
        }
    }
    let cwd = dirs.into_iter().filter(|dir| path.starts_with(dir)).max_by_key(|dir| dir.components().count());
    let cwd = cwd.ok_or_else(|| Error::Other(format!("That path isn't in a folder this agent may read on {id}.")))?;
    Ok(ops::Places { cwd, ..Default::default() })
}

fn answer_from_worker(factory: &Factory, agent: &str, args: &Value, path: &Path, reply: FilesReply) -> Result<ToolResult, Error> {
    match reply {
        FilesReply::Opened { file } => {
            let bytes = file.decode().ok_or_else(|| Error::Other("The worker didn't return a complete file within the read limit.".into()))?;
            let hide = factory.redaction_for(agent).current();
            let mut result = factory_agent::tools::fs::read_opened(args, path, &bytes, &hide)?;
            hide.redact_result(&mut result);
            Ok(result)
        }
        FilesReply::Failed { error } => {
            let why = match error {
                FileError::Offline(why)
                | FileError::Unsupported(why)
                | FileError::Denied(why)
                | FileError::Missing(why)
                | FileError::Failed(why) => why,
            };
            Err(Error::Other(super::calls::from_worker(factory, agent, &why, 500)))
        }
        _ => Err(Error::Other("The worker didn't return a file-tool result.".into())),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn repeated_ranges_count_bytes_and_the_warning_is_once_per_run() {
        let mut traffic = ReadTraffic::default();
        let path = Path::new("/project/notes.txt");
        assert!(!traffic.add(Some("prime"), path, 50_000_000));
        assert!(traffic.add(Some("prime"), path, 1));
        assert!(!traffic.add(Some("other"), path, 50_000_001));
    }

    #[test]
    fn a_file_at_the_same_path_on_another_computer_counts_separately() {
        let mut traffic = ReadTraffic::default();
        for number in 0..50 {
            assert!(!traffic.add(Some("prime"), &PathBuf::from(format!("/project/{number}.txt")), 100));
        }
        assert!(!traffic.add(Some("prime"), Path::new("/project/0.txt"), 100));
        assert!(traffic.add(Some("other"), Path::new("/project/0.txt"), 100));
    }
}
