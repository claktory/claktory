//! Keeping the computer awake while agents work (P1, O1), so they carry on
//! while the person is away: only while an agent works and it's plugged in,
//! so a laptop on battery sleeps as usual. A Mac holds it with
//! `caffeinate -s`; Linux with a logind inhibitor lock (`linux`). A desktop
//! does it unless the person says no; a laptop asks, the first time agents
//! work on it (KeepAwake.ask). Closing a laptop's lid still puts it to
//! sleep. The answer is kept in factory.db.

use std::sync::{Arc, Mutex, MutexGuard, Weak};

use factory_protocol::v1;
use rusqlite::{OptionalExtension, params};

use crate::factory::{Factory, Inner, RequestError};
use crate::store::Store;

pub(crate) const SCHEMA: &str = "
-- Keeping the Mac awake while agents work (KeepAwake): the person's answer
-- (NULL until they give one; 1 yes, 0 no), and whether agents have worked
-- on this laptop, so Needs you asks.
CREATE TABLE keep_awake (
    id INTEGER PRIMARY KEY CHECK (id = 1),
    answer INTEGER,
    asked INTEGER NOT NULL DEFAULT 0
);
";

/// What this machine is, as far as keeping it awake goes.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Machine {
    /// A Mac, or Linux whose logind lets Claktory hold it awake.
    pub available: bool,
    /// It has a battery.
    pub laptop: bool,
    /// Where whether it's plugged in is read: `pmset`, sysfs, or for QA a
    /// file.
    pub power: Power,
    /// A laptop on macOS 14 or later, or on Linux whose logind lets
    /// Claktory hold its lid switch: keeping agents working with its lid
    /// closed can be offered (`crate::lid_closed`), in the real Claktory.
    pub lid: bool,
}

/// How a machine says whether it's plugged in.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) enum Power {
    /// Always: a desktop, or nothing to keep awake.
    #[default]
    Mains,
    /// `pmset -g ps`: "AC Power" or "Battery Power".
    #[cfg_attr(windows, allow(dead_code, reason = "keeping awake is a Mac's (`Machine::this`)"))]
    Pmset,
    /// A laptop QA simulates: plugged in while the file says "ac".
    #[cfg_attr(windows, allow(dead_code, reason = "keeping awake is a Mac's (`Machine::this`)"))]
    File(std::path::PathBuf),
    /// Linux: the power supplies under this folder (`/sys/class/power_supply`).
    #[cfg_attr(not(target_os = "linux"), allow(dead_code, reason = "Linux's (`Machine::this`)"))]
    Sysfs(std::path::PathBuf),
}

/// macOS 14 or later: the floor the lid-closed setting kept from its helper.
#[cfg(target_os = "macos")]
fn macos_14() -> bool {
    let mut buffer = [0u8; 64];
    let mut size = buffer.len();
    // SAFETY: sysctlbyname writes at most `size` bytes into the buffer.
    let read = unsafe {
        libc::sysctlbyname(c"kern.osproductversion".as_ptr(), buffer.as_mut_ptr().cast(), &raw mut size, std::ptr::null_mut(), 0)
    } == 0;
    let version =
        if read { String::from_utf8_lossy(&buffer[..size.min(buffer.len())]).trim_end_matches('\0').to_owned() } else { String::new() };
    version.split('.').next().and_then(|major| major.parse::<u32>().ok()).is_some_and(|major| major >= 14)
}

impl Machine {
    /// This computer: a Mac, and whether `pmset` names an internal battery;
    /// or Linux whose logind lets Claktory hold it awake, and whether sysfs
    /// has a battery. `FACTORY_KEEP_AWAKE_POWER`, a file's path, makes it a
    /// laptop that's plugged in while the file says "ac", for QA.
    pub(crate) fn this() -> Machine {
        #[cfg(target_os = "macos")]
        {
            if let Some(file) = std::env::var_os("FACTORY_KEEP_AWAKE_POWER").filter(|file| !file.is_empty()) {
                return Machine { available: true, laptop: true, power: Power::File(file.into()), lid: macos_14() };
            }
            let batteries = std::process::Command::new("/usr/bin/pmset").args(["-g", "batt"]).output();
            let laptop = batteries.is_ok_and(|output| String::from_utf8_lossy(&output.stdout).contains("InternalBattery"));
            Machine { available: true, laptop, power: if laptop { Power::Pmset } else { Power::Mains }, lid: laptop && macos_14() }
        }
        #[cfg(target_os = "linux")]
        {
            let Some(inhibitor) = linux::inhibitor() else { return Machine::default() };
            if let Some(file) = std::env::var_os("FACTORY_KEEP_AWAKE_POWER").filter(|file| !file.is_empty()) {
                return Machine { available: true, laptop: true, power: Power::File(file.into()), lid: inhibitor.lid };
            }
            let supplies = std::path::PathBuf::from(linux::POWER_SUPPLIES);
            let laptop = linux::has_battery(&supplies);
            Machine { available: true, laptop, power: if laptop { Power::Sysfs(supplies) } else { Power::Mains }, lid: laptop && inhibitor.lid }
        }
        #[cfg(not(any(target_os = "macos", target_os = "linux")))]
        Machine::default()
    }

    /// Whether it's plugged in now. Unknown counts as not, so a laptop isn't
    /// held awake on battery by mistake.
    pub(crate) fn plugged_in(&self) -> bool {
        match &self.power {
            Power::Mains => true,
            Power::Pmset => std::process::Command::new("/usr/bin/pmset")
                .args(["-g", "ps"])
                .output()
                .is_ok_and(|output| String::from_utf8_lossy(&output.stdout).contains("'AC Power'")),
            Power::File(file) => std::fs::read_to_string(file).is_ok_and(|said| said.trim() == "ac"),
            Power::Sysfs(supplies) => linux::plugged_in(supplies),
        }
    }
}

#[derive(Default)]
struct State {
    answer: Option<bool>,
    asked: bool,
    /// The person sent an agent a message since Claktory started: a laptop
    /// asks only once there's work they asked for, never at setup.
    task_sent: bool,
    /// Plugged in, when last looked at.
    plugged_in: bool,
    /// `caffeinate -s`, or Linux's inhibitor, while it holds the computer
    /// awake.
    holding: Option<std::process::Child>,
}

pub(crate) struct KeepAwake {
    machine: Machine,
    state: Mutex<State>,
    /// A run started or ended: whether to hold the Mac awake is looked at again.
    changed: Arc<tokio::sync::Notify>,
    /// Keeping agents working with the lid closed.
    pub(crate) lid: Arc<crate::lid_closed::Lid>,
}

impl Drop for KeepAwake {
    fn drop(&mut self) {
        if let Some(mut child) = self.state().holding.take() {
            release(&mut child);
        }
    }
}

impl KeepAwake {
    /// `real`: this is the real Claktory, the only one that may keep a
    /// closed lid from sleeping the Mac (never Claktory Dev, whose clearing
    /// would undo the real one's hold).
    pub(crate) fn load(store: &Store, machine: Machine, real: bool) -> KeepAwake {
        let read = store
            .db()
            .query_row("SELECT answer, asked FROM keep_awake WHERE id = 1", [], |row| {
                Ok((row.get::<_, Option<bool>>(0)?, row.get::<_, bool>(1)?))
            })
            .optional();
        let (answer, asked) = match read {
            Ok(found) => found.unwrap_or_default(),
            Err(error) => {
                tracing::error!(%error, "could not read whether to keep the Mac awake");
                (None, false)
            }
        };
        let plugged_in = !machine.laptop;
        let lid = Arc::new(crate::lid_closed::Lid::load(store, machine.available && machine.lid && real, real));
        KeepAwake { machine, state: Mutex::new(State { answer, asked, task_sent: false, plugged_in, holding: None }), changed: Arc::default(), lid }
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// The person sent an agent a message.
    pub(crate) fn task_sent(&self) {
        let mut state = self.state();
        if !state.task_sent {
            state.task_sent = true;
            self.changed.notify_one();
        }
    }

    /// A run started or ended.
    pub(crate) fn runs_changed(&self) {
        self.changed.notify_one();
    }

    /// On: the person said yes, or this is a desktop they haven't answered for.
    fn on(&self, state: &State) -> bool {
        state.answer.unwrap_or(!self.machine.laptop)
    }

    /// `machine`: this Claktory's name, for the lid-closed fix.
    pub(crate) fn view(&self, machine: &str) -> v1::KeepAwake {
        let state = self.state();
        let mut keep = v1::KeepAwake {
            available: self.machine.available,
            laptop: self.machine.laptop,
            on: self.machine.available && self.on(&state),
            answered: state.answer.is_some(),
            ask: self.machine.available && self.machine.laptop && state.asked && state.answer.is_none(),
            holding: state.holding.is_some(),
            plugged_in: self.machine.available && state.plugged_in,
            ..Default::default()
        };
        self.lid.view(&mut keep, machine);
        keep
    }

    /// Whether the power source is worth watching now: a laptop it would
    /// hold awake once plugged in, or holds until it's unplugged.
    fn watching_power(&self, working: bool) -> bool {
        self.machine.laptop && working && self.on(&self.state())
    }

    /// Holds the Mac awake while `working`, it's on and `plugged_in`, else
    /// lets it sleep; on a laptop, the first work after the person sent a
    /// message asks. Whether anything shown changed.
    fn follow(&self, store: &Store, working: bool, plugged_in: bool) -> bool {
        if !self.machine.available {
            return false;
        }
        let mut state = self.state();
        let mut changed = false;
        if working && self.machine.laptop && !state.asked && state.task_sent {
            state.asked = true;
            changed = true;
            save(store, &state);
        }
        if state.plugged_in != plugged_in {
            state.plugged_in = plugged_in;
            changed = true;
        }
        // A hold that ended by itself (logind let go of it): taken again.
        if let Some(child) = &mut state.holding
            && child.try_wait().is_ok_and(|ended| ended.is_some())
        {
            tracing::warn!("the hold keeping the computer awake ended by itself");
            state.holding = None;
            changed = true;
        }
        let hold = working && plugged_in && self.on(&state);
        match (&mut state.holding, hold) {
            (None, true) => match hold_awake() {
                Ok(child) => {
                    tracing::info!("keeping the computer awake while agents work");
                    state.holding = Some(child);
                    changed = true;
                }
                Err(error) => tracing::warn!(%error, "could not keep the computer awake"),
            },
            (Some(child), false) => {
                release(child);
                state.holding = None;
                tracing::info!(plugged_in, "no agent works, or it's on battery: the computer may sleep");
                changed = true;
            }
            _ => {}
        }
        changed
    }

    fn answer(&self, store: &Store, on: bool) {
        let mut state = self.state();
        state.answer = Some(on);
        save(store, &state);
    }
}

fn save(store: &Store, state: &State) {
    let saved =
        store.db().execute("INSERT OR REPLACE INTO keep_awake (id, answer, asked) VALUES (1, ?1, ?2)", params![state.answer, state.asked]);
    if let Err(error) = saved {
        tracing::error!(%error, "could not keep whether to keep the Mac awake");
    }
}

/// `caffeinate -s` (system sleep held off, only while on power), or on
/// Linux logind's inhibitor lock; either ends by itself with this process,
/// should it end without letting go.
fn hold_awake() -> std::io::Result<std::process::Child> {
    #[cfg(target_os = "linux")]
    {
        let Some(inhibitor) = linux::inhibitor() else { return Err(std::io::Error::other("logind can't be asked to hold it awake")) };
        inhibitor.hold("sleep:idle", inhibitor.mode, "Agents are working")
    }
    #[cfg(not(target_os = "linux"))]
    std::process::Command::new("/usr/bin/caffeinate")
        .args(["-s", "-w", &std::process::id().to_string()])
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
}

/// Lets go of a hold (`hold_awake`): on Linux its whole process group, so
/// the script under `systemd-inhibit` goes with it.
pub(crate) fn release(child: &mut std::process::Child) {
    #[cfg(target_os = "linux")]
    if let Ok(group) = libc::pid_t::try_from(child.id()) {
        // SAFETY: kills the hold's own process group, made in `hold`.
        unsafe {
            libc::killpg(group, libc::SIGKILL);
        }
    }
    let _ = child.kill();
    let _ = child.wait();
}

/// Whether an agent or chat works now: it's in a run.
fn working(inner: &Inner) -> bool {
    inner.agents.values().any(|runtime| runtime.run.is_some())
}

/// How long a look at the lid may take (the kernel, `pmset`).
const LID_ANSWER: std::time::Duration = std::time::Duration::from_secs(10);

/// How often a laptop's power source is looked at while it matters.
const POWER_EVERY: std::time::Duration = std::time::Duration::from_secs(30);

/// Follows runs as they start and end, and a laptop's power source while
/// it matters, for as long as Claktory runs.
pub(crate) async fn monitor(factory: Weak<Factory>) {
    loop {
        let Some(strong) = factory.upgrade() else { return };
        // Read before the lock: it runs `pmset`.
        let plugged_in = strong.keep_awake.machine.plugged_in();
        let (watching, working) = {
            let inner = strong.lock();
            let working = working(&inner);
            if strong.keep_awake.follow(&strong.store, working, plugged_in) {
                strong.broadcast_workspace(&inner);
            }
            (strong.keep_awake.watching_power(working), working)
        };
        let changed = Arc::clone(&strong.keep_awake.changed);
        let watching = watching || strong.keep_awake.lid.watched();
        // The lid is looked at outside every lock: it asks the kernel and
        // runs `pmset`. Only on power, as keeping the Mac awake: never a
        // laptop on battery.
        let stepped = tokio::task::spawn_blocking({
            let factory = Arc::clone(&strong);
            move || factory.keep_awake.lid.step(&factory.store, working && plugged_in)
        });
        drop(strong);
        if tokio::time::timeout(LID_ANSWER, stepped).await.is_ok_and(|stepped| stepped.unwrap_or(false))
            && let Some(strong) = factory.upgrade()
        {
            strong.broadcast_workspace(&strong.lock());
        }
        if watching {
            let _ = tokio::time::timeout(POWER_EVERY, changed.notified()).await;
        } else {
            changed.notified().await;
        }
    }
}

/// SetKeepAwake: the person's answer, from the question or Settings. Off
/// where this computer can't be kept awake is already so: nothing to do.
pub(crate) fn set(factory: &Arc<Factory>, on: bool) -> Result<(), RequestError> {
    if !factory.keep_awake.machine.available && !on {
        return Ok(());
    }
    if !factory.keep_awake.machine.available {
        return Err(RequestError::Account(
            v1::ErrorCode::InvalidRequest,
            "Claktory can't keep this computer awake: it needs a Mac, or Linux with systemd that lets it.".into(),
        ));
    }
    factory.keep_awake.answer(&factory.store, on);
    let plugged_in = factory.keep_awake.machine.plugged_in();
    let inner = factory.lock();
    factory.keep_awake.follow(&factory.store, working(&inner), plugged_in);
    factory.broadcast_workspace(&inner);
    // A laptop's power source is watched from now on, or no more.
    factory.keep_awake.runs_changed();
    Ok(())
}

/// Linux: logind's inhibitor locks through `systemd-inhibit`, and what
/// sysfs says of the power supplies and the heat.
#[cfg_attr(not(target_os = "linux"), allow(dead_code, reason = "Linux's; its readers are tested everywhere"))]
pub(crate) mod linux {
    use std::path::{Path, PathBuf};

    pub(crate) const POWER_SUPPLIES: &str = "/sys/class/power_supply";
    pub(crate) const THERMAL: &str = "/sys/class/thermal";

    /// `systemd-inhibit` as this computer's logind takes it, tried once.
    #[derive(Clone, Debug)]
    pub(crate) struct Inhibitor {
        program: PathBuf,
        /// "block-weak" where logind has it, so the person's own suspend
        /// still works, as on a Mac; else "block".
        pub(crate) mode: &'static str,
        /// It takes --no-ask-password: polkit never asks anyone.
        quiet: bool,
        /// logind lets it hold the lid switch too.
        pub(crate) lid: bool,
    }

    impl Inhibitor {
        /// `systemd-inhibit`'s arguments: hold `what` until `pid` ends.
        pub(crate) fn args(&self, what: &str, mode: &str, why: &str, pid: u32) -> Vec<String> {
            let mut args = Vec::new();
            if self.quiet {
                args.push("--no-ask-password".to_owned());
            }
            args.extend([
                format!("--what={what}"),
                format!("--mode={mode}"),
                "--who=Claktory".to_owned(),
                format!("--why={why}"),
                "/bin/sh".to_owned(),
                "-c".to_owned(),
                "while kill -0 \"$0\" 2>/dev/null; do sleep 10; done".to_owned(),
                pid.to_string(),
            ]);
            args
        }

        /// Holds `what` until the child is let go (`super::release`) or
        /// this process ends: in a process group of its own, with the
        /// script it runs.
        #[cfg(unix)]
        pub(crate) fn hold(&self, what: &str, mode: &str, why: &str) -> std::io::Result<std::process::Child> {
            use std::os::unix::process::CommandExt;
            std::process::Command::new(&self.program)
                .args(self.args(what, mode, why, std::process::id()))
                .process_group(0)
                .stdin(std::process::Stdio::null())
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .spawn()
        }

        /// Whether logind lets it hold `what` in `mode`: taken and let go.
        fn takes(&self, what: &str, mode: &str) -> bool {
            let mut args: Vec<String> = self.args(what, mode, "Checking that Claktory can keep this computer awake", 0);
            args.truncate(args.len() - 4);
            args.push("true".to_owned());
            std::process::Command::new(&self.program).args(args).output().is_ok_and(|output| output.status.success())
        }
    }

    /// This computer's `systemd-inhibit`, once looked for: None without
    /// one, or when logind won't let Claktory hold sleep off.
    pub(crate) fn inhibitor() -> Option<Inhibitor> {
        static FOUND: std::sync::OnceLock<Option<Inhibitor>> = std::sync::OnceLock::new();
        FOUND.get_or_init(look_for_inhibitor).clone()
    }

    fn look_for_inhibitor() -> Option<Inhibitor> {
        let program = ["/usr/bin/systemd-inhibit", "/bin/systemd-inhibit"].into_iter().map(PathBuf::from).find(|path| path.is_file())?;
        let parses = |option: &str| {
            std::process::Command::new(&program).args([option, "--version"]).output().is_ok_and(|output| output.status.success())
        };
        let quiet = parses("--no-ask-password");
        let mode = if parses("--mode=block-weak") { "block-weak" } else { "block" };
        let mut inhibitor = Inhibitor { program, mode, quiet, lid: false };
        if !inhibitor.takes("sleep:idle", mode) {
            tracing::info!("logind won't let Claktory keep this computer awake");
            return None;
        }
        inhibitor.lid = inhibitor.takes("handle-lid-switch", "block");
        Some(inhibitor)
    }

    /// The power supplies under `root`, each its folder's `type`, `scope`
    /// and `online` and `status`, as read.
    fn supplies(root: &Path) -> Vec<[String; 4]> {
        let read = |dir: &Path, name: &str| std::fs::read_to_string(dir.join(name)).map(|text| text.trim().to_owned()).unwrap_or_default();
        let Ok(entries) = std::fs::read_dir(root) else { return Vec::new() };
        entries.flatten().map(|entry| entry.path()).map(|dir| ["type", "scope", "online", "status"].map(|name| read(&dir, name))).collect()
    }

    /// The computer's own battery: a wireless mouse's (scope Device) doesn't
    /// make it a laptop.
    pub(crate) fn has_battery(root: &Path) -> bool {
        supplies(root).iter().any(|[kind, scope, _, _]| kind == "Battery" && scope != "Device")
    }

    /// Plugged in: a mains or USB supply online, or the computer's battery
    /// charging, full or held at a charge limit. Unknown counts as not.
    pub(crate) fn plugged_in(root: &Path) -> bool {
        supplies(root).iter().any(|[kind, scope, online, status]| match kind.as_str() {
            "Battery" => scope != "Device" && matches!(status.as_str(), "Charging" | "Full" | "Not charging"),
            _ => online == "1",
        })
    }

    /// Whether a thermal zone under `root` (`/sys/class/thermal`) is at or
    /// past its first trip point where the kernel cools it (passive, hot or
    /// critical), as a Mac's heavy thermal pressure; None when no zone says
    /// both its temperature and such a trip point.
    pub(crate) fn too_hot(root: &Path) -> Option<bool> {
        let read = |path: PathBuf| std::fs::read_to_string(path).ok().map(|text| text.trim().to_owned());
        let zones = std::fs::read_dir(root).ok()?;
        let mut known = false;
        for zone in zones.flatten().map(|entry| entry.path()) {
            if !zone.file_name().is_some_and(|name| name.to_string_lossy().starts_with("thermal_zone")) {
                continue;
            }
            let Some(temp) = read(zone.join("temp")).and_then(|temp| temp.parse::<i64>().ok()) else { continue };
            let trip = (0..32)
                .map_while(|at| read(zone.join(format!("trip_point_{at}_type"))).map(|kind| (at, kind)))
                .filter(|(_, kind)| matches!(kind.as_str(), "passive" | "hot" | "critical"))
                .filter_map(|(at, _)| read(zone.join(format!("trip_point_{at}_temp")))?.parse::<i64>().ok())
                .filter(|trip| *trip > 0)
                .min();
            if let Some(trip) = trip {
                known = true;
                if temp >= trip {
                    return Some(true);
                }
            }
        }
        known.then_some(false)
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        fn folder(name: &str) -> PathBuf {
            let dir = std::env::temp_dir().join(format!("claktory-linux-{name}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).expect("folder");
            dir
        }

        fn write(dir: &Path, files: &[(&str, &str)]) {
            std::fs::create_dir_all(dir).expect("folder");
            for (name, text) in files {
                std::fs::write(dir.join(name), format!("{text}\n")).expect("write");
            }
        }

        #[test]
        fn a_laptop_is_one_with_its_own_battery_plugged_in_while_a_supply_is_online() {
            let root = folder("power");
            write(&root.join("hidpp_battery_0"), &[("type", "Battery"), ("scope", "Device"), ("status", "Charging")]);
            write(&root.join("AC"), &[("type", "Mains"), ("online", "0")]);
            assert!(!has_battery(&root) && !plugged_in(&root), "a mouse's battery charging makes no laptop, nor power");
            write(&root.join("BAT0"), &[("type", "Battery"), ("status", "Discharging")]);
            assert!(has_battery(&root) && !plugged_in(&root));
            write(&root.join("AC"), &[("type", "Mains"), ("online", "1")]);
            assert!(plugged_in(&root));
            write(&root.join("AC"), &[("type", "Mains"), ("online", "0")]);
            write(&root.join("ucsi-source-psy-USBC000:001"), &[("type", "USB"), ("online", "1")]);
            assert!(plugged_in(&root), "a USB-C charger");
            write(&root.join("ucsi-source-psy-USBC000:001"), &[("type", "USB"), ("online", "0")]);
            write(&root.join("BAT0"), &[("type", "Battery"), ("status", "Not charging")]);
            assert!(plugged_in(&root), "held at its charge limit, on power");
            assert!(!has_battery(&root.join("none")) && !plugged_in(&root.join("none")));
            let _ = std::fs::remove_dir_all(&root);
        }

        #[test]
        fn too_hot_is_a_zone_at_its_first_cooling_trip_point() {
            let root = folder("thermal");
            assert_eq!(too_hot(&root), None, "no zone");
            write(&root.join("cooling_device0"), &[("type", "Processor")]);
            write(&root.join("thermal_zone0"), &[("temp", "45000"), ("trip_point_0_type", "active"), ("trip_point_0_temp", "40000")]);
            assert_eq!(too_hot(&root), None, "a fan's trip point isn't heat");
            write(&root.join("thermal_zone1"), &[("temp", "84000"), ("trip_point_0_type", "critical"), ("trip_point_0_temp", "105000"), ("trip_point_1_type", "passive"), ("trip_point_1_temp", "85000")]);
            assert_eq!(too_hot(&root), Some(false));
            write(&root.join("thermal_zone1"), &[("temp", "85000")]);
            assert_eq!(too_hot(&root), Some(true));
            let _ = std::fs::remove_dir_all(&root);
        }

        #[test]
        fn the_hold_ends_with_claktory_and_asks_no_one_where_it_can() {
            let inhibitor = Inhibitor { program: PathBuf::from("/usr/bin/systemd-inhibit"), mode: "block-weak", quiet: true, lid: false };
            let args = inhibitor.args("sleep:idle", "block-weak", "Agents are working", 4242);
            assert_eq!(&args[..5], ["--no-ask-password", "--what=sleep:idle", "--mode=block-weak", "--who=Claktory", "--why=Agents are working"]);
            let script = std::process::Command::new(&args[5]).args(&args[6..8]).arg(std::process::id().to_string()).spawn();
            let mut script = script.expect("the script");
            std::thread::sleep(std::time::Duration::from_millis(200));
            assert!(script.try_wait().expect("wait").is_none(), "it waits while this process lives");
            let _ = script.kill();
            let _ = script.wait();
            let gone = std::process::Command::new(&args[5]).args(&args[6..8]).arg("999999").status().expect("the script");
            assert!(gone.success(), "it ends once that process is gone");
        }
    }
}

#[cfg(all(test, target_os = "macos"))]
mod tests {
    use super::*;

    fn store() -> (std::path::PathBuf, Store) {
        static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let next = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!("keep-awake-test-{}-{next}.db", std::process::id()));
        let _ = std::fs::remove_file(&path);
        let store = Store::open(&path).expect("store");
        (path, store)
    }

    const LAPTOP: Machine = Machine { available: true, laptop: true, power: Power::Mains, lid: false };
    const DESKTOP: Machine = Machine { available: true, laptop: false, power: Power::Mains, lid: false };

    #[test]
    fn a_laptop_asks_once_agents_work_on_a_task_and_a_yes_holds_it_awake_only_while_they_do_on_power() {
        let (_dir, store) = store();
        let keep = KeepAwake::load(&store, LAPTOP, false);
        assert!(!keep.view("Studio").ask && !keep.view("Studio").on, "nothing has worked yet, and a laptop is off until asked");
        assert!(keep.follow(&store, false, true), "plugged in, as looked at");
        assert!(keep.view("Studio").plugged_in && !keep.view("Studio").ask && !keep.view("Studio").holding);
        // Setup's own work (Rivet's greeting) protects nothing yet.
        assert!(!keep.follow(&store, true, true));
        assert!(!keep.view("Studio").ask, "no task sent yet");
        keep.task_sent();
        assert!(keep.follow(&store, true, true));
        let asking = keep.view("Studio");
        assert!(asking.ask && !asking.answered && !asking.holding, "{asking:?}");
        assert!(!keep.follow(&store, true, true), "asked once");
        // Asked across a restart too, until answered.
        assert!(KeepAwake::load(&store, LAPTOP, false).view("Studio").ask);

        keep.answer(&store, true);
        assert!(keep.follow(&store, true, true));
        let held = keep.view("Studio");
        assert!(held.on && held.answered && held.holding && held.plugged_in && !held.ask, "{held:?}");
        assert!(keep.watching_power(true), "unplugged, it lets go");
        // On battery it lets go, and holds again once plugged in.
        assert!(keep.follow(&store, true, false));
        let battery = keep.view("Studio");
        assert!(battery.on && !battery.holding && !battery.plugged_in, "{battery:?}");
        assert!(keep.follow(&store, true, true));
        assert!(keep.view("Studio").holding);
        assert!(keep.follow(&store, false, true));
        assert!(!keep.view("Studio").holding, "no agent works");
        assert!(!keep.watching_power(false));

        keep.answer(&store, false);
        assert!(!keep.follow(&store, true, true), "a no holds nothing");
        assert!(!keep.watching_power(true));
        let kept = KeepAwake::load(&store, LAPTOP, false).view("Studio");
        assert!(kept.answered && !kept.on && !kept.ask, "{kept:?}");
    }

    #[test]
    fn a_desktop_holds_by_default_never_asks_and_a_no_is_kept() {
        let (_dir, store) = store();
        let desktop = KeepAwake::load(&store, DESKTOP, false);
        let first = desktop.view("Studio");
        assert!(first.on && !first.answered && !first.ask && first.plugged_in, "{first:?}");
        assert!(desktop.follow(&store, true, true));
        assert!(desktop.view("Studio").holding && !desktop.view("Studio").ask);
        assert!(!desktop.watching_power(true), "a desktop's power isn't watched");
        desktop.answer(&store, false);
        assert!(desktop.follow(&store, true, true));
        assert!(!desktop.view("Studio").holding);
        drop(desktop);
        let kept = KeepAwake::load(&store, DESKTOP, false).view("Studio");
        assert!(!kept.on && kept.answered, "{kept:?}");
        let elsewhere = KeepAwake::load(&store, Machine::default(), false);
        assert!(!elsewhere.follow(&store, true, true));
        let nothing = elsewhere.view("Studio");
        assert!(!nothing.available && !nothing.on && !nothing.holding && !nothing.plugged_in, "{nothing:?}");
    }

    #[test]
    fn a_simulated_laptop_is_plugged_in_while_its_file_says_ac() {
        let file = std::env::temp_dir().join(format!("keep-awake-power-{}", std::process::id()));
        let laptop = Machine { available: true, laptop: true, power: Power::File(file.clone()), lid: false };
        assert!(!laptop.plugged_in(), "no file: on battery");
        std::fs::write(&file, "ac\n").expect("write");
        assert!(laptop.plugged_in());
        std::fs::write(&file, "battery").expect("write");
        assert!(!laptop.plugged_in());
        let _ = std::fs::remove_file(&file);
    }
}
