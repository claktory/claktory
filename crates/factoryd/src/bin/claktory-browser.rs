//! Claktory Browser.app's program: the browser's daemon and its
//! registration, and the runner the daemon starts from a copy of it.

use std::process::ExitCode;

#[cfg(target_os = "macos")]
fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.first().map(String::as_str) {
        Some("browser-runner") => factoryd::browser_runner::main(&args[1..]),
        _ => factoryd::browser_runner::daemon::main(&args),
    }
}

#[cfg(not(target_os = "macos"))]
fn main() -> ExitCode {
    eprintln!("Claktory's browser daemon is the Mac's");
    ExitCode::from(2)
}
