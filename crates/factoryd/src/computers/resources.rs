//! Resources for a computer agents are placed on: the worker samples that
//! computer's processors, memory, the volume its folder is on and its
//! busiest programs (`serve`), with the same reader as this computer's
//! Resources; home asks each connected computer about once a minute
//! (`sample_all`), keeps the last answer in memory, and shows it under the
//! computer (`Computer.machine`) and in the resources tool.
//!
//! What a worker says is data from a machine that may be hostile: every
//! number is held to what it can be, every name made safe to show, and
//! nothing is kept beyond the last sample.

use std::collections::HashMap;
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use factory_protocol::v1;
use iroh::endpoint::SendStream;
use serde::{Deserialize, Serialize};

use super::wire;
use crate::extensions::resources::sample;
use crate::factory::Factory;
use crate::transcript::now_ms;

/// The most a sample's answer may be, in bytes.
const MOST: usize = 64 * 1024;
/// How long home waits for one.
const WAIT: Duration = Duration::from_secs(15);
/// Programs a sample lists, busiest by memory first.
const PROGRAMS: usize = 10;
/// Volumes it lists.
const VOLUMES: usize = 4;

/// What a worker says of its computer.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub(crate) struct Sampled {
    pub(crate) cpu_percent: f64,
    pub(crate) cores: u32,
    pub(crate) memory_total: u64,
    pub(crate) memory_used: u64,
    pub(crate) swap_total: u64,
    pub(crate) swap_used: u64,
    pub(crate) volumes: Vec<Volume>,
    pub(crate) programs: Vec<Program>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub(crate) struct Volume {
    pub(crate) mount: String,
    pub(crate) total: u64,
    pub(crate) available: u64,
}

/// A program, its processes together.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub(crate) struct Program {
    pub(crate) label: String,
    pub(crate) memory: u64,
    /// Percent of one core.
    pub(crate) cpu_percent: f64,
    pub(crate) processes: u32,
}

impl Sampled {
    /// Held to what a computer's numbers can be, its names safe to show.
    fn sane(self) -> Sampled {
        let percent = |value: f64, most: f64| if value.is_finite() { value.clamp(0.0, most) } else { 0.0 };
        let cores = self.cores.min(4096);
        Sampled {
            cpu_percent: percent(self.cpu_percent, 100.0),
            cores,
            memory_total: self.memory_total,
            memory_used: self.memory_used.min(self.memory_total),
            swap_total: self.swap_total,
            swap_used: self.swap_used.min(self.swap_total),
            volumes: self
                .volumes
                .into_iter()
                .take(VOLUMES)
                .map(|volume| Volume {
                    mount: super::reported(&volume.mount),
                    total: volume.total,
                    available: volume.available.min(volume.total),
                })
                .collect(),
            programs: self
                .programs
                .into_iter()
                .take(PROGRAMS)
                .map(|program| Program {
                    label: super::reported(&program.label),
                    memory: program.memory,
                    cpu_percent: percent(program.cpu_percent, 100.0 * f64::from(cores.max(1))),
                    processes: program.processes,
                })
                .collect(),
        }
    }

    pub(crate) fn machine(&self) -> v1::Machine {
        v1::Machine {
            cpu_percent: self.cpu_percent,
            cores: self.cores,
            memory_total: self.memory_total,
            memory_used: self.memory_used,
            swap_total: self.swap_total,
            swap_used: self.swap_used,
            volumes: self
                .volumes
                .iter()
                .map(|volume| v1::Volume {
                    mount: volume.mount.clone(),
                    total: volume.total,
                    available: volume.available,
                    uses: vec!["Agents' folders".to_owned()],
                })
                .collect(),
        }
    }
}

/// Each computer's last sample and when it came, by computer id.
#[derive(Default)]
pub(crate) struct Samples(Mutex<HashMap<String, (Sampled, i64)>>);

/// `computer`'s last sample, as the Workspace shows it, and when it came;
/// (None, 0) before its first.
pub(crate) fn last(factory: &Factory, computer: &str) -> (Option<v1::Machine>, i64) {
    match crate::locking::lock(&factory.resources.computers.0).get(computer) {
        Some((sampled, at)) => (Some(sampled.machine()), *at),
        None => (None, 0),
    }
}

/// `computer`'s last sample, whole, and when it came.
pub(crate) fn sampled(factory: &Factory, computer: &str) -> Option<(Sampled, i64)> {
    crate::locking::lock(&factory.resources.computers.0).get(computer).cloned()
}

/// Home: asks every connected computer for its numbers, keeps each
/// answer, forgets the computers that are gone or offline, and shows the
/// change.
pub(crate) async fn sample_all(factory: Arc<Factory>) {
    let computers = factory.computers.view(&factory);
    let mut asked = Vec::new();
    for computer in &computers {
        let Ok(connection) = factory.computers.link(&factory, &computer.id) else { continue };
        let answer = tokio::time::timeout(WAIT, wire::ask::<Sampled>(&connection, &wire::Request::Sample, MOST)).await;
        match answer {
            Ok(Ok(sampled)) => asked.push((computer.id.clone(), sampled.sane())),
            Ok(Err(why)) => tracing::debug!(computer = %computer.id, why, "a computer's sample didn't come"),
            Err(_) => tracing::debug!(computer = %computer.id, "a computer's sample took too long"),
        }
    }
    let now = now_ms();
    let changed = {
        let mut samples = crate::locking::lock(&factory.resources.computers.0);
        let before = samples.len();
        samples.retain(|id, _| computers.iter().any(|computer| &computer.id == id && computer.state == v1::ComputerState::Connected as i32));
        let gone = samples.len() != before;
        let came = !asked.is_empty();
        for (id, sampled) in asked {
            samples.insert(id, (sampled, now));
        }
        gone || came
    };
    if changed {
        factory.broadcast_workspace(&factory.lock());
    }
}

/// The worker's one reader, kept between samples: processors' use is
/// measured from one reading to the next.
static SAMPLER: Mutex<Option<sample::Sampler>> = Mutex::new(None);

/// Worker: answers `wire::Request::Sample` with this computer's numbers.
pub(super) async fn serve(dir: &Path, send: &mut SendStream) {
    let dir = dir.to_path_buf();
    let sampled = tokio::task::spawn_blocking(move || sample_here(&dir)).await.unwrap_or_default();
    let _ = wire::write(send, &sampled).await;
    let _ = send.finish();
}

fn sample_here(dir: &Path) -> Sampled {
    let mut sampler = crate::locking::lock(&SAMPLER);
    if sampler.is_none() {
        *sampler = sample::Sampler::new().ok();
    }
    let Some(sampler) = sampler.as_mut() else { return Sampled::default() };
    let known = sample::Known { app: "", groups: Vec::new(), paths: vec![(dir.to_path_buf(), String::new())], full_core: sample::FULL_CORE };
    let sample = sampler.sample(&known);
    let mut programs: Vec<Program> = sample
        .factory
        .iter()
        .chain(&sample.others)
        .map(|process| Program {
            label: if process.kind == "backend" { "Claktory's worker".to_owned() } else { process.label.clone() },
            memory: process.memory,
            cpu_percent: process.cpu_percent,
            processes: process.processes,
        })
        .collect();
    programs.sort_by_key(|program| std::cmp::Reverse(program.memory));
    programs.truncate(PROGRAMS);
    let machine = sample.machine;
    Sampled {
        cpu_percent: machine.cpu_percent,
        cores: machine.cores,
        memory_total: machine.memory_total,
        memory_used: machine.memory_used,
        swap_total: machine.swap_total,
        swap_used: machine.swap_used,
        volumes: machine.volumes.into_iter().map(|volume| Volume { mount: volume.mount, total: volume.total, available: volume.available }).collect(),
        programs,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_a_computer_says_of_itself_is_held_to_what_it_can_be() {
        let said = Sampled {
            cpu_percent: f64::NAN,
            cores: 1_000_000,
            memory_total: 8,
            memory_used: 9,
            swap_total: 0,
            swap_used: 5,
            volumes: (0..10).map(|n| Volume { mount: format!("/v{n}\u{202e}\n"), total: 10, available: 20 }).collect(),
            programs: (0..30).map(|n| Program { label: format!("p{n}\u{200b}"), memory: 1, cpu_percent: -3.0, processes: 1 }).collect(),
        }
        .sane();
        assert_eq!((said.cpu_percent, said.cores, said.memory_used, said.swap_used), (0.0, 4096, 8, 0));
        assert_eq!(said.volumes.len(), VOLUMES);
        assert!(said.volumes.iter().all(|volume| volume.available == 10 && volume.mount.starts_with("/v") && volume.mount.chars().count() == 3));
        assert_eq!(said.programs.len(), PROGRAMS);
        assert!(said.programs.iter().all(|program| program.cpu_percent == 0.0 && !program.label.contains('\u{200b}')));
    }
}
