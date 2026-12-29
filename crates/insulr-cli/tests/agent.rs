//! That `insulr agent state` never holds up the agent whose hook runs it.

use std::fs::File;
use std::process::Command;
use std::time::{Duration, Instant};

use rustix::pty::{OpenptFlags, grantpt, ioctl_tiocgptpeer, openpt, unlockpt};

#[test]
fn a_hook_given_a_terminal_and_no_input_says_its_state_and_ends() {
    let flags = OpenptFlags::RDWR | OpenptFlags::NOCTTY | OpenptFlags::CLOEXEC;
    let terminal = openpt(flags).unwrap();
    grantpt(&terminal).unwrap();
    unlockpt(&terminal).unwrap();
    let inside = File::from(ioctl_tiocgptpeer(&terminal, flags).unwrap());
    let nowhere = std::env::temp_dir().join(format!("insulr-agent-{}", std::process::id()));
    let mut command = Command::new(env!("CARGO_BIN_EXE_insulr"));
    command.args(["agent", "state", "working", "--message-field", "prompt"]);
    command
        .env_clear()
        .env("INSULR_TERMINAL", "t1")
        .env("HOME", &nowhere)
        .env("XDG_RUNTIME_DIR", &nowhere)
        .stdin(inside);
    let mut insulr = command.stderr(std::process::Stdio::piped()).spawn().unwrap();
    let until = Instant::now() + Duration::from_secs(5);
    while insulr.try_wait().unwrap().is_none() {
        if Instant::now() >= until {
            insulr.kill().unwrap();
            panic!("it waits for input");
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    let ended = insulr.wait_with_output().unwrap();
    assert!(ended.status.success());
    // It got as far as telling insulrd.
    let said = String::from_utf8(ended.stderr).unwrap();
    assert!(said.contains("isn't running"), "{said}");
}
