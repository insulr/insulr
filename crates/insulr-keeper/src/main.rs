//! `insulr-keeper --viewer-fd FD`: keeps one compositor for the app that
//! starts it, which holds the other end of descriptor FD (see
//! `insulr_keeper::keeper`). INSULR_LOG says what it logs, as for the app.

use std::os::fd::{FromRawFd, OwnedFd};
use std::process::ExitCode;

fn main() -> ExitCode {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_env("INSULR_LOG")
                .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new(insulr_keeper::LOG_FILTER)),
        )
        .with_writer(std::io::stderr)
        .init();
    insulr_core::child::raise_file_limit(insulr_core::child::FILES);
    let args: Vec<String> = std::env::args().skip(1).collect();
    let fd = match args.as_slice() {
        [flag, fd] if flag == "--viewer-fd" => fd.parse::<i32>().ok().filter(|fd| *fd > 2),
        _ => None,
    };
    let Some(fd) = fd else {
        eprintln!("insulr-keeper: the app starts this, with --viewer-fd FD");
        return ExitCode::from(2);
    };
    // SAFETY: the app that started this opened it for it, and nothing else
    // here has it.
    let viewer = unsafe { OwnedFd::from_raw_fd(fd) };
    match insulr_keeper::keeper::run(viewer) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("insulr-keeper: {e}");
            ExitCode::FAILURE
        }
    }
}
