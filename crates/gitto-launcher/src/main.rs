//! `gitto` command line entry point.
//!
//! Exits with `0` when the GUI accepted the request, `1` for runtime failures
//! (invalid target, app not found or not reachable, rejected request), and `2`
//! for argument errors. The launcher returns as soon as the request is
//! accepted; it never waits for the browsing session to end.

use std::ffi::OsString;
use std::process::ExitCode;

fn main() -> ExitCode {
    let args: Vec<OsString> = std::env::args_os().skip(1).collect();
    match gitto_launcher::open_directory(&args) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("gitto: {}", error.message());
            ExitCode::from(error.exit_code())
        }
    }
}
