//! `claktory-qa`: throwaway Claktories to test features in, headless, and a
//! driver that speaks the protocol to them. See README.md; scripts/qa.sh
//! builds it, with the factoryd and claktory-account it runs, from a commit.

mod driver;
mod model;
mod oidc;
#[cfg(feature = "org-fixture")]
mod org_fixture;
mod person;
mod replay;
mod sandbox;

#[cfg(all(feature = "org-fixture", not(debug_assertions)))]
compile_error!("claktory-qa's org-fixture feature is for QA builds only");

use std::process::ExitCode;
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use driver::{Connection, Target};
use sandbox::Sandbox;

const USAGE: &str = "\
claktory-qa: throwaway Claktories for testing, and a driver for them
Every command prints one JSON line: {\"ok\":true,…} or {\"ok\":false,\"error\":…,\"message\":…}.
Exit 0 done, 1 failed, 2 usage, 3 refused (by the sandbox, or as unsafe), 4 the sandbox isn't running.

Sandboxes
  up [NAME] [--no-account] [--port PORT] [--model] [--script FILE] [--machine-name NAME] [--speech MODEL] [--claude]
     [--claude-accounts 2] [--claim-email EMAIL] [--claim-claktory-id ID] [--browser] [--web-approval]
                                           start one: a fresh Claktory on a free port (7500 up), with its
                                           own account service whose emails land in its mail folder; with
                                           --model (or --script), its agents run on qa-model, a scripted model;
                                           it shows the machine name qa-NAME (or --machine-name's), never this computer's;
                                           with --speech, it recognizes speech: the commit's claktory-speech on
                                           MODEL (a .gguf with its .receipt beside it), copied in; with --claude,
                                           Claude is signed in, fake, on qa-model, and its agents run on Claude
                                           (--claude-accounts 2: a second fake account after the first);
                                           with --browser, Claktory's browser is on for its agents (off unless
                                           asked; it runs where this computer's browser setup lets it);
                                           with --claim-email or --claim-claktory-id, its factoryd lies that it's
                                           that account's (its Workspace email) or that Claktory (its leaf offer);
                                           with --web-approval, its account service runs with --web-approval: the
                                           account page's Delete account and Remove wait for a device's approval
  down NAME… | --all | --all-agents [--keep]
                                           end them and delete their folders (--keep keeps the folders); --all
                                           ends only yours (the root is every agent's: each sandbox records who
                                           made it), --all-agents everyone's; the answer names what ended
  list                                     the sandboxes, and whether each is running
  restart NAME [--kill]                    end its factoryd and start it again, environment and all (--kill:
                                           kill -9 first, as in a crash); its data, account service and qa-model stay
  env NAME                                 export lines with factoryd's whole environment (eval \"$(claktory-qa env qa1)\")
  cli NAME ARGS…                           factoryd ARGS against the sandbox (status --json, account …, settings set …)

Driving one
  workspace NAME [PATH]                    the Workspace as JSON, or what PATH names in it
  send NAME REQUEST [JSON] [--then PATH]   send any request (its fields as JSON, proto names); prints the answer,
                                           and with --then, what PATH names in the Workspace after it
  wait NAME PATH [VALUE] [--secs N]        wait (30 s) until PATH names VALUE, or anything if VALUE is left out
  watch NAME [--secs N] [--path PATH]      print what the sandbox sends for N s (10): each message, and the
                                           Workspace's PATH when it changes
  ask NAME AGENT TEXT [--secs N]          message an agent as the person and wait (60 s) until it's done:
                                           the entries its run added, and its last reply
  transcript NAME AGENT [--last N] [--from SEQ]
                                           an agent's entries, oldest first: the latest (as the app opens it),
                                           the last N (1000 at most), or every one from SEQ on
  sign-in NAME [EMAIL]                     sign in to its account service (qa@example.test), code and all
  code NAME [EMAIL]                        the newest sign-in code it emailed
  requests [REQUEST]                       every request's name, or one's fields
  replay NAME SCRIPT [--toolbar PX] [--png FILE]
                                           the person's input on Claktory's browser, from SCRIPT (README), each event
                                           on time as its own AgentBrowserInput through the live view; --png saves the
                                           frame shown about a second after the last event

Acting as the person (README: The person on a test Claktory): INSTANCE is a sandbox's name, or dev for
Claktory Dev, where it's let in as its test person; each answer says which, in its \"as\"
  person INSTANCE send --to AGENT TEXT [--wait] [--secs N]
                                           message AGENT; with --wait, wait (60 s) until its run is done: its
                                           entries and last reply
  person INSTANCE cards                    what waits for the person, each card as AGENT:SEQ
  person INSTANCE answer CARD approve|dismiss|TEXT [--comment TEXT]
                                           answer an ask or a proposal: approve, dismiss, or with TEXT; a
                                           procedure's step takes approve (Done) or dismiss (Can't do this)
  person INSTANCE request REQUEST [JSON]   any request, as send does
  workspace, send, wait, watch, ask and transcript take dev in place of a sandbox's name too

qa-model (README: the script's rules)
  script NAME FILE                         check a script and make it the sandbox's (read for every request)
  limit NAME [--account 2] --for SECS [--reads-full] | --off
                                           put its fake Claude sign-in (up --claude) at its usage limit, resetting
                                           in SECS, or lift the limit now, as a plan upgrade would; --reads-full:
                                           its usage reads weekly 100% but it still answers
  model NAME [--agent A] [--last N] [--system]
                                           what qa-model was asked and answered: each request's last message,
                                           tools, the rule that fit and the answer (--system: the system prompt)

Organization sign-in fixture (README: Fake OIDC issuer)
  qa-oidc --redirect-uri URL [--port PORT] [--secs N]
                                           serve disposable test identities on loopback; prints the issuer when ready

PATH: account.state, agents[0].name, agents[name=Rivet].status, pipes[name=Launch].state
Root: CLAKTORY_QA_ROOT, or claktory-qa in the temporary folder. Never ~/.factory or ~/.factory-dev,
never port 7420, never claktory.com: claktory-qa refuses them. Port 7421 only as dev, as its test person.";

/// Why a command didn't do what it was asked, and how it exits.
#[derive(Debug)]
pub struct Failure {
    exit: u8,
    code: String,
    message: String,
}

impl Failure {
    pub fn failed(message: impl Into<String>) -> Failure {
        Failure { exit: 1, code: "failed".to_owned(), message: message.into() }
    }

    pub fn usage(message: impl Into<String>) -> Failure {
        Failure { exit: 2, code: "usage".to_owned(), message: message.into() }
    }

    pub fn refused(message: impl Into<String>) -> Failure {
        Failure { exit: 3, code: "refused".to_owned(), message: message.into() }
    }

    pub fn unreachable(message: impl Into<String>) -> Failure {
        Failure { exit: 4, code: "not_running".to_owned(), message: message.into() }
    }

    /// The sandbox's own error, with its code: `invalid_request`, `not_found`…
    pub fn backend(error: &factory_protocol::v1::Error) -> Failure {
        let code = error.code().as_str_name().trim_start_matches("ERROR_CODE_").to_lowercase();
        Failure { exit: 3, code, message: error.message.clone() }
    }
}

pub(crate) type Outcome = Result<Value, Failure>;

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let runtime = match tokio::runtime::Builder::new_current_thread().enable_all().build() {
        Ok(runtime) => runtime,
        Err(error) => return finish(Err(Failure::failed(error.to_string()))),
    };
    let outcome = runtime.block_on(run(&args));
    #[cfg(feature = "org-fixture")]
    if args.first().is_some_and(|arg| arg == org_fixture::WORKER) {
        return match outcome {
            Ok(_) => ExitCode::SUCCESS,
            Err(error) => {
                eprintln!("{}", error.message);
                ExitCode::from(error.exit)
            }
        };
    }
    finish(outcome)
}

fn finish(outcome: Outcome) -> ExitCode {
    match outcome {
        Ok(Value::Null) => ExitCode::SUCCESS,
        Ok(Value::Object(fields)) => {
            // `ok` first, for people reading it.
            let mut out = serde_json::Map::new();
            out.insert("ok".to_owned(), Value::Bool(true));
            out.extend(fields);
            println!("{}", Value::Object(out));
            ExitCode::SUCCESS
        }
        Ok(other) => {
            println!("{}", json!({ "ok": true, "value": other }));
            ExitCode::SUCCESS
        }
        Err(failure) => {
            println!("{}", json!({ "ok": false, "error": failure.code, "message": failure.message }));
            ExitCode::from(failure.exit)
        }
    }
}

/// `--name value` options taken out of `args`, the rest left in order.
pub(crate) struct Args {
    rest: Vec<String>,
    options: Vec<(String, Option<String>)>,
}

impl Args {
    fn parse(args: &[String], with_value: &[&str], flags: &[&str]) -> Result<Args, Failure> {
        let mut parsed = Args { rest: Vec::new(), options: Vec::new() };
        let mut iter = args.iter();
        while let Some(arg) = iter.next() {
            if with_value.contains(&arg.as_str()) {
                let value = iter.next().ok_or_else(|| Failure::usage(format!("{arg} needs a value")))?;
                parsed.options.push((arg.clone(), Some(value.clone())));
            } else if flags.contains(&arg.as_str()) {
                parsed.options.push((arg.clone(), None));
            } else if arg.starts_with("--") {
                return Err(Failure::usage(format!("Unknown option {arg}.\n\n{USAGE}")));
            } else {
                parsed.rest.push(arg.clone());
            }
        }
        Ok(parsed)
    }

    fn value(&self, name: &str) -> Option<&str> {
        self.options.iter().find(|(key, _)| key == name).and_then(|(_, value)| value.as_deref())
    }

    fn flag(&self, name: &str) -> bool {
        self.options.iter().any(|(key, _)| key == name)
    }

    fn secs(&self, default: u64) -> Result<Duration, Failure> {
        match self.value("--secs") {
            None => Ok(Duration::from_secs(default)),
            Some(secs) => secs.parse().map(Duration::from_secs).map_err(|_| Failure::usage("--secs takes a number of seconds")),
        }
    }

    fn name(&self) -> Result<Sandbox, Failure> {
        let name = self.rest.first().ok_or_else(|| Failure::usage(format!("Which sandbox?\n\n{USAGE}")))?;
        sandbox::find(name)
    }

    /// The sandbox named first, or `dev`.
    fn target(&self) -> Result<Target, Failure> {
        let name = self.rest.first().ok_or_else(|| Failure::usage(format!("Which sandbox, or dev?\n\n{USAGE}")))?;
        Target::find(name)
    }
}

async fn run(args: &[String]) -> Outcome {
    let Some((command, args)) = args.split_first() else { return Err(Failure::usage(USAGE)) };
    match command.as_str() {
        "up" => {
            let args = Args::parse(
                args,
                &["--port", "--script", "--machine-name", "--speech", "--claim-email", "--claim-claktory-id", "--claude-accounts"],
                &["--no-account", "--model", "--claude", "--browser", "--web-approval"],
            )?;
            if args.flag("--web-approval") && args.flag("--no-account") {
                return Err(Failure::usage("--web-approval is the account service's: leave out --no-account"));
            }
            let claude_second = match args.value("--claude-accounts") {
                None | Some("1") => false,
                Some("2") if args.flag("--claude") => true,
                Some("2") => return Err(Failure::usage("--claude-accounts goes with --claude")),
                Some(_) => return Err(Failure::usage("--claude-accounts takes 1 or 2")),
            };
            let port = match args.value("--port") {
                Some(port) => Some(port.parse().map_err(|_| Failure::usage("--port takes a port number"))?),
                None => None,
            };
            let model = match args.value("--script") {
                Some(script) => Some(Some(std::path::PathBuf::from(script))),
                None => args.flag("--model").then_some(None),
            };
            let up = sandbox::Up {
                name: args.rest.first().cloned(),
                port,
                account: !args.flag("--no-account"),
                web_approval: args.flag("--web-approval"),
                model,
                machine_name: args.value("--machine-name").map(str::to_owned),
                speech: args.value("--speech").map(std::path::PathBuf::from),
                browser: args.flag("--browser"),
                claude: args.flag("--claude"),
                claude_second,
                claim_email: args.value("--claim-email").map(str::to_owned),
                claim_claktory_id: args.value("--claim-claktory-id").map(str::to_owned),
            };
            let sandbox = sandbox::up(up)?;
            Ok(sandbox.to_json())
        }
        "down" => {
            let args = Args::parse(args, &[], &["--all", "--all-agents", "--keep"])?;
            // The QA root is every agent's: --all is only the caller's own.
            let me = sandbox::caller();
            let (sandboxes, left): (Vec<Sandbox>, Vec<Sandbox>) = if args.flag("--all-agents") {
                (sandbox::all()?, Vec::new())
            } else if args.flag("--all") {
                sandbox::all()?.into_iter().partition(|sandbox| sandbox.owner == me)
            } else if args.rest.is_empty() {
                return Err(Failure::usage("Which sandbox? Name it, or --all for your own (--all-agents for everyone's)."));
            } else {
                (args.rest.iter().map(|name| sandbox::find(name)).collect::<Result<Vec<_>, _>>()?, Vec::new())
            };
            // `ended` stays a list of names, as scripts read it; who made
            // each, ended or left, is in `owners`.
            let names = |sandboxes: &[Sandbox]| -> Vec<String> { sandboxes.iter().map(|sandbox| sandbox.name.clone()).collect() };
            let owners: serde_json::Map<String, Value> =
                sandboxes.iter().chain(&left).map(|sandbox| (sandbox.name.clone(), Value::from(sandbox.owner.clone()))).collect();
            for sandbox in &sandboxes {
                sandbox::down(sandbox, args.flag("--keep"))?;
            }
            let mut answer = json!({ "ended": names(&sandboxes), "owners": owners, "you": me });
            if !left.is_empty() {
                answer["left"] = Value::from(names(&left));
            }
            Ok(answer)
        }
        "list" => Ok(json!({ "sandboxes": sandbox::all()?.iter().map(Sandbox::to_json).collect::<Vec<_>>() })),
        "restart" => {
            let args = Args::parse(args, &[], &["--kill"])?;
            let mut sandbox = args.name()?;
            sandbox::restart(&mut sandbox, args.flag("--kill"))?;
            Ok(sandbox.to_json())
        }
        "env" => {
            let sandbox = Args::parse(args, &[], &[])?.name()?;
            print!("{}", sandbox::env_lines(&sandbox));
            Ok(Value::Null)
        }
        "cli" => {
            let Some((name, rest)) = args.split_first() else { return Err(Failure::usage("cli NAME ARGS…")) };
            let sandbox = sandbox::find(name)?;
            let code = sandbox::cli(&sandbox, rest)?;
            std::process::exit(code);
        }
        "workspace" => {
            let args = Args::parse(args, &[], &[])?;
            let target = args.target()?;
            let connection = Connection::open(&target).await?;
            let workspace = driver::workspace_json(&connection.workspace);
            pick(&workspace, args.rest.get(1).map(String::as_str))
        }
        "send" => {
            let args = Args::parse(args, &["--then"], &[])?;
            let target = args.target()?;
            let request = args
                .rest
                .get(1)
                .ok_or_else(|| Failure::usage("send NAME REQUEST [JSON]: which request? `claktory-qa requests` lists them."))?;
            let body: Value = match args.rest.get(2) {
                Some(text) => serde_json::from_str(text).map_err(|error| Failure::usage(format!("That isn't JSON: {error}")))?,
                None => json!({}),
            };
            let mut connection = Connection::open(&target).await?;
            let answer = connection.request(request, &body).await?;
            let mut out = json!({ "answer": answer });
            if let Some(path) = args.value("--then") {
                out["then"] = driver::select(&driver::workspace_json(&connection.workspace), path).cloned().unwrap_or(Value::Null);
            }
            Ok(out)
        }
        "wait" => {
            let args = Args::parse(args, &["--secs"], &[])?;
            let target = args.target()?;
            let path = args.rest.get(1).ok_or_else(|| Failure::usage("wait NAME PATH [VALUE]"))?;
            let wanted = args.rest.get(2);
            let mut connection = Connection::open(&target).await?;
            let deadline = Instant::now() + args.secs(30)?;
            loop {
                let workspace = driver::workspace_json(&connection.workspace);
                let found = driver::select(&workspace, path).filter(|value| !value.is_null());
                let done = match (found, wanted) {
                    (Some(value), Some(wanted)) => driver::plain(value) == *wanted,
                    (found, None) => found.is_some(),
                    (None, Some(_)) => false,
                };
                if done {
                    return Ok(json!({ "value": found.cloned().unwrap_or(Value::Null) }));
                }
                let left = deadline.saturating_duration_since(Instant::now());
                if left.is_zero() || connection.receive(left).await?.is_none() {
                    let now = found.map_or_else(|| "nothing".to_owned(), driver::plain);
                    return Err(Failure::failed(format!("{path} still names {now} after {} s.", args.secs(30)?.as_secs())));
                }
            }
        }
        "watch" => {
            let args = Args::parse(args, &["--secs", "--path"], &[])?;
            let target = args.target()?;
            let mut connection = Connection::open(&target).await?;
            let path = args.value("--path");
            let mut last = path.and_then(|path| driver::select(&driver::workspace_json(&connection.workspace), path).cloned());
            if let Some(path) = path {
                println!("{}", json!({ "path": path, "value": last }));
            }
            let deadline = Instant::now() + args.secs(10)?;
            loop {
                let left = deadline.saturating_duration_since(Instant::now());
                let Some(message) = (if left.is_zero() { None } else { connection.receive(left).await? }) else { return Ok(Value::Null) };
                if matches!(message.body, Some(factory_protocol::v1::server_message::Body::Workspace(_))) {
                    if let Some(path) = path {
                        let now = driver::select(&driver::workspace_json(&connection.workspace), path).cloned();
                        if now != last {
                            println!("{}", json!({ "path": path, "value": now }));
                            last = now;
                        }
                    }
                    continue;
                }
                use prost::Message as _;
                println!("{}", driver::body_of(driver::to_json("ServerMessage", &message.encode_to_vec())));
            }
        }
        "ask" => {
            let args = Args::parse(args, &["--secs"], &[])?;
            let target = args.target()?;
            let (Some(agent), Some(text)) = (args.rest.get(1), args.rest.get(2)) else { return Err(Failure::usage("ask NAME AGENT TEXT")) };
            ask(&target, agent, text, args.secs(60)?).await
        }
        "transcript" => {
            let args = Args::parse(args, &["--last", "--from"], &[])?;
            let target = args.target()?;
            let agent = args.rest.get(1).ok_or_else(|| Failure::usage("transcript NAME AGENT"))?;
            let number = |name: &str| -> Result<Option<u64>, Failure> {
                args.value(name).map(|value| value.parse().map_err(|_| Failure::usage(format!("{name} takes a number")))).transpose()
            };
            transcript(&target, agent, number("--last")?, number("--from")?).await
        }
        "code" => {
            let args = Args::parse(args, &[], &[])?;
            let sandbox = args.name()?;
            let (code, to, file) = sandbox::code(&sandbox, args.rest.get(1).map(String::as_str))
                .ok_or_else(|| Failure::failed(format!("No sign-in code in {} yet.", sandbox.mail().display())))?;
            Ok(json!({ "code": code, "to": to, "file": file }))
        }
        "sign-in" => {
            let args = Args::parse(args, &[], &[])?;
            let sandbox = args.name()?;
            if sandbox.account_port.is_none() {
                return Err(Failure::refused(format!("{} was started with --no-account: it has no account service.", sandbox.name)));
            }
            let email = args.rest.get(1).map_or("qa@example.test", String::as_str);
            let before = sandbox::mail_count(&sandbox);
            let mut connection = Connection::open(&Target::Sandbox(Box::new(sandbox.clone()))).await?;
            connection.request("AccountSignIn", &json!({ "email": email })).await?;
            let deadline = Instant::now() + Duration::from_secs(20);
            let code = loop {
                if sandbox::mail_count(&sandbox) > before
                    && let Some((code, ..)) = sandbox::code(&sandbox, Some(email))
                {
                    break code;
                }
                if Instant::now() > deadline {
                    return Err(Failure::failed("The account service sent no code in 20 s."));
                }
                tokio::time::sleep(Duration::from_millis(100)).await;
            };
            connection.request("AccountVerify", &json!({ "code": code })).await?;
            let deadline = tokio::time::Instant::now() + Duration::from_secs(20);
            while connection
                .workspace
                .account
                .as_ref()
                .is_none_or(|account| account.state() != factory_protocol::v1::ClaktoryAccountState::SignedIn)
            {
                let left = deadline.saturating_duration_since(tokio::time::Instant::now());
                if left.is_zero() || connection.receive(left).await?.is_none() {
                    return Err(Failure::failed("Verified, but the sandbox didn't say it's signed in within 20 s."));
                }
            }
            pick(&driver::workspace_json(&connection.workspace), Some("account"))
        }
        #[cfg(feature = "org-fixture")]
        "org-up" | org_fixture::WORKER => {
            let args = Args::parse(args, &["--redirect-uri", "--approval", "--secs"], &["--reach", "--member"])?;
            if !args.rest.is_empty() {
                return Err(Failure::usage("org-up accepts options only"));
            }
            let secs = args.value("--secs").unwrap_or("300").parse().map_err(|_| Failure::usage("org-up --secs takes seconds"))?;
            if !(1..=900).contains(&secs) {
                return Err(Failure::usage("org-up --secs must be between 1 and 900"));
            }
            let approval = args.value("--approval").unwrap_or("off");
            if !matches!(approval, "off" | "on" | "after_first") {
                return Err(Failure::usage("org-up --approval takes off, on or after_first"));
            }
            let reach = args.flag("--reach");
            if reach && approval != "off" {
                return Err(Failure::usage("org-up --reach is a separate run from device approval"));
            }
            let options = org_fixture::Options {
                redirect: args.value("--redirect-uri").unwrap_or(oidc::APPLE_CALLBACK), approval, secs, reach, member: args.flag("--member"),
            };
            if command == org_fixture::WORKER {
                org_fixture::worker(options).await?;
            } else {
                org_fixture::supervise(options).await?;
            }
            Ok(Value::Null)
        }
        "qa-oidc" => {
            let args = Args::parse(args, &["--port", "--redirect-uri", "--secs"], &[])?;
            if !args.rest.is_empty() {
                return Err(Failure::usage("qa-oidc accepts options only"));
            }
            let port = args.value("--port").map_or(Ok(0), str::parse).map_err(|_| Failure::usage("--port takes a port number"))?;
            let redirect = args.value("--redirect-uri").ok_or_else(|| Failure::usage("qa-oidc needs --redirect-uri URL"))?;
            oidc::serve(port, redirect, args.secs(300)?).await?;
            Ok(Value::Null)
        }
        "serve-model" => {
            let args = Args::parse(args, &["--port", "--script", "--log", "--claude"], &[])?;
            let port = args.value("--port").and_then(|port| port.parse().ok()).ok_or_else(|| Failure::usage("serve-model --port PORT"))?;
            sandbox::check_port(port)?;
            let script = args.value("--script").ok_or_else(|| Failure::usage("serve-model --script FILE"))?;
            let log = args.value("--log").ok_or_else(|| Failure::usage("serve-model --log FILE"))?;
            model::serve(port, script.into(), log.into(), args.value("--claude").map(std::path::PathBuf::from)).await?;
            Ok(Value::Null)
        }
        "script" => {
            let args = Args::parse(args, &[], &[])?;
            let sandbox = args.name()?;
            if sandbox.model_port.is_none() {
                return Err(Failure::refused(format!("{} has no qa-model: start a sandbox with --model.", sandbox.name)));
            }
            let file = args.rest.get(1).ok_or_else(|| Failure::usage("script NAME FILE"))?;
            let text = std::fs::read_to_string(file).map_err(|error| Failure::usage(format!("Can't read {file}: {error}")))?;
            model::check_script(&text).map_err(Failure::usage)?;
            std::fs::write(sandbox.model_script(), text).map_err(|error| Failure::failed(error.to_string()))?;
            Ok(json!({ "script": sandbox.model_script() }))
        }
        "limit" => {
            let args = Args::parse(args, &["--for", "--account"], &["--off", "--reads-full"])?;
            let sandbox = args.name()?;
            if !sandbox.claude {
                return Err(Failure::refused(format!("{} has no fake Claude sign-in: start a sandbox with --claude.", sandbox.name)));
            }
            let account: u8 = match args.value("--account") {
                None | Some("1") => 1,
                Some("2") if sandbox.claude_second => 2,
                Some("2") => {
                    return Err(Failure::refused(format!(
                        "{} has one fake Claude account: start a sandbox with --claude --claude-accounts 2.",
                        sandbox.name
                    )));
                }
                Some(_) => return Err(Failure::usage("--account takes 1 or 2")),
            };
            let until = match (args.value("--for"), args.flag("--off")) {
                (Some(secs), false) => {
                    let secs: u64 = secs.parse().map_err(|_| Failure::usage("--for takes a number of seconds"))?;
                    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |since| since.as_millis());
                    Some(u64::try_from(now).unwrap_or(0) + secs * 1000)
                }
                (None, true) => None,
                _ => return Err(Failure::usage("limit NAME --for SECS [--reads-full], or limit NAME --off")),
            };
            let reads_full = args.flag("--reads-full");
            let file = model::claude::limit_file(&sandbox.claude_limit(), account);
            model::claude::set_limit(&file, until, reads_full).map_err(|error| Failure::failed(error.to_string()))?;
            Ok(if reads_full {
                json!({ "account": account, "reads_full_until_ms": until })
            } else {
                json!({ "account": account, "limited_until_ms": until })
            })
        }
        "model" => {
            let args = Args::parse(args, &["--agent", "--last"], &["--system"])?;
            let sandbox = args.name()?;
            let text = std::fs::read_to_string(sandbox.model_log()).unwrap_or_default();
            let mut requests: Vec<Value> = text
                .lines()
                .filter_map(|line| serde_json::from_str::<Value>(line).ok())
                .filter(|request| args.value("--agent").is_none_or(|agent| request["agent"] == agent))
                .map(|mut request| {
                    if !args.flag("--system")
                        && let Some(fields) = request.as_object_mut()
                    {
                        fields.remove("system");
                    }
                    request
                })
                .collect();
            if let Some(last) = args.value("--last") {
                let last: usize = last.parse().map_err(|_| Failure::usage("--last takes a number"))?;
                requests = requests.split_off(requests.len().saturating_sub(last));
            }
            Ok(json!({ "requests": requests }))
        }
        "replay" => {
            let args = Args::parse(args, &["--toolbar", "--png"], &[])?;
            let sandbox = args.name()?;
            let script = args.rest.get(1).ok_or_else(|| Failure::usage("replay NAME SCRIPT [--toolbar PX] [--png FILE]"))?;
            let steps = replay::read(script)?;
            let toolbar = match args.value("--toolbar") {
                None => 0.0,
                Some(px) => px.parse::<f64>().ok().filter(|px| (0.0..=1000.0).contains(px)).ok_or_else(|| Failure::usage("--toolbar takes pixels, 0 to 1000"))?,
            };
            let png = replay::png_path(args.value("--png"))?;
            replay::run(&sandbox, &steps, toolbar, png.as_deref()).await
        }
        "person" => person::run(args).await,
        "requests" => match args.first() {
            Some(name) => driver::fields(name),
            None => Ok(json!({ "requests": driver::requests() })),
        },
        "help" | "--help" | "-h" => {
            println!("{USAGE}");
            Ok(Value::Null)
        }
        other => Err(Failure::usage(format!("Unknown command {other}.\n\n{USAGE}"))),
    }
}

/// Sends `text` to `agent` as the person, waits until its run is over, and
/// returns the entries it added (by seq, their last version) and its last
/// reply.
async fn ask(target: &Target, agent: &str, text: &str, wait: Duration) -> Outcome {
    let mut connection = Connection::open(target).await?;
    ask_on(&mut connection, target, agent, text, wait).await
}

/// `ask` on a connection already open.
pub(crate) async fn ask_on(connection: &mut Connection, target: &Target, agent: &str, text: &str, wait: Duration) -> Outcome {
    use factory_protocol::v1::{AgentStatus, server_message::Body};
    use prost::Message as _;
    let agent_id = agent_id(connection, target, agent)?;
    connection.request("SelectAgent", &json!({ "agent_id": agent_id })).await?;
    connection.request("SendMessage", &json!({ "agent_id": agent_id, "text": text })).await?;
    let busy = |connection: &Connection| {
        connection
            .workspace
            .agents
            .iter()
            .find(|candidate| candidate.id == agent_id)
            .is_some_and(|found| found.status() != AgentStatus::Idle || found.queued_messages > 0)
    };
    let mut entries = std::collections::BTreeMap::new();
    let mut started = busy(connection);
    let deadline = Instant::now() + wait;
    while !started || busy(connection) {
        let left = deadline.saturating_duration_since(Instant::now());
        let message = if left.is_zero() { None } else { connection.receive(left).await? };
        let Some(message) = message else {
            return Err(Failure::failed(format!("{agent} wasn't done after {} s.", wait.as_secs())));
        };
        if let Some(Body::Entry(update)) = &message.body
            && update.agent_id == agent_id
            && let Some(entry) = &update.entry
        {
            entries.insert(entry.seq, entry.clone());
            started = true;
        }
        // Streamed text: appended to its entry, as the app does.
        if let Some(Body::Delta(delta)) = &message.body
            && delta.agent_id == agent_id
            && let Some(entry) = entries.get_mut(&delta.seq)
        {
            match &mut entry.kind {
                Some(factory_protocol::v1::entry::Kind::Assistant(assistant)) => assistant.text.push_str(&delta.text),
                Some(factory_protocol::v1::entry::Kind::Thinking(thinking)) => thinking.text.push_str(&delta.text),
                _ => {}
            }
        }
        started |= busy(connection);
    }
    let reply = entries.values().rev().find_map(|entry| match &entry.kind {
        Some(factory_protocol::v1::entry::Kind::Assistant(assistant)) if !assistant.text.is_empty() => Some(assistant.text.clone()),
        _ => None,
    });
    let entries: Vec<Value> = entries.values().map(|entry| driver::to_json("Entry", &entry.encode_to_vec())).collect();
    Ok(json!({ "reply": reply, "entries": entries }))
}

/// The id of the agent `agent` names, by id or name.
pub(crate) fn agent_id(connection: &Connection, target: &Target, agent: &str) -> Result<String, Failure> {
    connection
        .workspace
        .agents
        .iter()
        .find(|candidate| candidate.id == agent || candidate.name.eq_ignore_ascii_case(agent))
        .map(|found| found.id.clone())
        .ok_or_else(|| Failure::refused(format!("There's no agent {agent} in {}.", target.name())))
}

/// An agent's entries, oldest first: the Transcript the app gets when it
/// opens the agent, or with `last` or `from`, a LoadEntries page ending
/// where that Transcript ends (LoadEntries's `before_seq` is an exclusive
/// end, so 0 is an empty page).
async fn transcript(target: &Target, agent: &str, last: Option<u64>, from: Option<u64>) -> Outcome {
    use factory_protocol::v1::server_message::Body;
    use prost::Message as _;
    let mut connection = Connection::open(target).await?;
    let agent_id = agent_id(&connection, target, agent)?;
    connection.request("SelectAgent", &json!({ "agent_id": agent_id })).await?;
    let deadline = Instant::now() + Duration::from_secs(30);
    let opened = loop {
        let left = deadline.saturating_duration_since(Instant::now());
        let message = if left.is_zero() { None } else { connection.receive(left).await? };
        let Some(message) = message else { return Err(Failure::failed(format!("{agent}'s transcript didn't come in 30 s."))) };
        if let Some(Body::Transcript(transcript)) = message.body
            && transcript.agent_id == agent_id
        {
            break transcript;
        }
    };
    if last.is_none() && from.is_none() {
        let entries: Vec<Value> = opened.entries.iter().map(|entry| driver::to_json("Entry", &entry.encode_to_vec())).collect();
        return Ok(json!({ "entries": entries, "has_earlier": opened.has_earlier }));
    }
    let end = opened.entries.last().map_or(0, |entry| entry.seq + 1);
    let mut request = json!({ "agent_id": agent_id, "before_seq": end, "limit": last.unwrap_or(0) });
    if let Some(from) = from {
        request["from_seq"] = json!(from);
    }
    let page = connection.request("LoadEntries", &request).await?;
    let page = page.get("entry_page").cloned().unwrap_or(Value::Null);
    Ok(
        json!({ "entries": page.get("entries").cloned().unwrap_or(json!([])), "has_earlier": page.get("has_earlier").cloned().unwrap_or(json!(false)) }),
    )
}

/// What `path` names in `value`, or all of it.
fn pick(value: &Value, path: Option<&str>) -> Outcome {
    match path {
        None => Ok(json!({ "workspace": value })),
        Some(path) => {
            driver::select(value, path).map(|found| json!({ "value": found })).ok_or_else(|| Failure::failed(format!("Nothing at {path}.")))
        }
    }
}
