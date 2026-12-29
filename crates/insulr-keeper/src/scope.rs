//! Each program a compositor starts goes in a scope of its own in the
//! user's service manager, once the host has said what to call them and
//! how to ask for one ([`start_in_scopes`]), as a desktop's launcher does.
//! The kernel killing one for want of memory then ends that program, not
//! the host.
//!
//! The program says its pid between fork and exec, and waits there (see
//! `insulr_core::child::Starts::waits`) until a thread has had the service
//! manager make its scope and sees it in there, two seconds at most. Asking
//! the service manager is the host's part (see [`Placer`]): this crate has
//! no session bus of its own. A keeper is put in a scope by the app that
//! starts it, and what it starts stays there with it.

use std::ffi::OsString;
use std::process::Command;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use insulr_core::child::{Said, Starts};
use tracing::{debug, warn};

/// What a program's scope is called and says it is, from its command line
/// and pid; with `None` it stays in the host's.
pub type Namer = fn(&[OsString], u32) -> Option<(String, String)>;

/// Has the service manager make scope `name`, described by `description`,
/// of process `pid`, and says whether it did. `None` when there's no
/// service manager to ask, after which no more programs wait for a scope.
/// Called on a thread of its own.
pub type Placer = fn(&str, &str, u32) -> Option<bool>;

static NAMER: OnceLock<(Namer, Placer)> = OnceLock::new();
/// There's no service manager to ask.
static ABSENT: AtomicBool = AtomicBool::new(false);

/// The longest a starting program waits for its scope.
const CHILD_WAITS: Duration = Duration::from_secs(2);
/// How long it has to say its pid.
const SAID_WITHIN: Duration = Duration::from_secs(5);
/// How long the service manager has to answer, and then to have put the
/// program in its scope.
pub const PLACED_WITHIN: Duration = Duration::from_secs(1);

/// Starts every program from now on in a scope that `namer` names and
/// `placer` asks the service manager for.
pub fn start_in_scopes(namer: Namer, placer: Placer) {
    let _ = NAMER.set((namer, placer));
}

/// Asks for the scope of the program `argv` starts, for the process
/// `command` starts for it: the program, or the keeper that will. It waits
/// there for its scope, and goes on without one that doesn't come. Nothing
/// is asked when programs don't get scopes.
pub fn starting(argv: &[OsString], command: &mut Command) {
    let Some(&(namer, placer)) = NAMER.get() else { return };
    if ABSENT.load(Ordering::Relaxed) {
        return;
    }
    let Ok((_, held)) = command.waits(CHILD_WAITS, false) else { return };
    let argv = argv.to_vec();
    let _ = std::thread::Builder::new().name("scope".into()).spawn(move || {
        if let Said::Pid(pid) = held.pid(SAID_WITHIN)
            && let Some((name, description)) = namer(&argv, pid as u32)
        {
            place(placer, &name, &description, pid as u32);
        }
        held.answer(true);
    });
}

/// Has the service manager make scope `name` of process `pid`, and waits
/// until `pid` is in it.
fn place(placer: Placer, name: &str, description: &str, pid: u32) {
    match placer(name, description, pid) {
        Some(true) => {}
        Some(false) => return,
        None => {
            ABSENT.store(true, Ordering::Relaxed);
            return;
        }
    }
    let until = Instant::now() + PLACED_WITHIN;
    loop {
        let group = std::fs::read_to_string(format!("/proc/{pid}/cgroup")).unwrap_or_default();
        let Some(group) = group.lines().find_map(|line| line.strip_prefix("0::")) else { return };
        if group.rsplit('/').next() == Some(name) {
            debug!("pid {pid} in {name}");
            return;
        }
        if Instant::now() >= until {
            warn!("{name} was made, but pid {pid} wasn't moved there in time");
            return;
        }
        std::thread::sleep(Duration::from_millis(2));
    }
}
