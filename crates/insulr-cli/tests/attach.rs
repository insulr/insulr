//! How `insulr terminal attach` leaves the terminal it runs in, whichever
//! way it ends.

use std::fs::File;
use std::io::{BufRead, BufReader, Read, Write};
use std::os::fd::OwnedFd;
use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::PathBuf;
use std::process::{Child, Command, ExitStatus, Stdio};
use std::sync::mpsc::{Receiver, channel};
use std::time::{Duration, Instant};

use insulr_core::api::Reply;
use insulr_core::child::Starts;
use insulr_core::signals::{self, Signal};
use insulr_core::terminals;
use rustix::pty::{OpenptFlags, grantpt, ioctl_tiocgptpeer, openpt, unlockpt};
use rustix::termios::{LocalModes, tcgetattr};

/// An `insulr terminal attach` in a terminal of its own, at an insulrd that
/// only attaches it to a program that writes all the time.
struct Attached {
    terminal: OwnedFd,
    insulr: Child,
    /// Its connection to insulrd, once it has made it.
    made: Receiver<UnixStream>,
    dir: PathBuf,
}

/// A home and runtime directory of a test's own.
fn scratch(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("insulr-attach-{name}-{}", std::process::id()));
    std::fs::DirBuilder::new().recursive(true).mode(0o700).create(dir.join("insulr")).unwrap();
    dir
}

impl Attached {
    fn new(name: &str, output: impl FnOnce(File) -> Stdio) -> Attached {
        let attached = Attached::started(name, output);
        assert!(attached.comes_to(false), "{name}: it never passed keys on");
        attached
    }

    fn started(name: &str, output: impl FnOnce(File) -> Stdio) -> Attached {
        let dir = scratch(name);
        let listener = UnixListener::bind(dir.join("insulr/daemon.sock")).unwrap();
        let (to, made) = channel();
        std::thread::spawn(move || {
            let (connection, _) = listener.accept().unwrap();
            // None answers from then on.
            drop(listener);
            to.send(connection.try_clone().unwrap()).unwrap();
            let _ = attach(connection);
        });
        Attached::run(dir, &[], output, made)
    }

    /// Runs it with `more` arguments, and the programs in `dir` before any
    /// other.
    fn run(dir: PathBuf, more: &[&str], output: impl FnOnce(File) -> Stdio, made: Receiver<UnixStream>) -> Attached {
        let flags = OpenptFlags::RDWR | OpenptFlags::NOCTTY | OpenptFlags::CLOEXEC;
        let terminal = openpt(flags).unwrap();
        grantpt(&terminal).unwrap();
        unlockpt(&terminal).unwrap();
        let inside = File::from(ioctl_tiocgptpeer(&terminal, flags).unwrap());
        let mut shown = File::from(terminal.try_clone().unwrap());
        std::thread::spawn(move || while shown.read(&mut [0; 4096]).is_ok_and(|n| n > 0) {});
        let mut command = Command::new(env!("CARGO_BIN_EXE_insulr"));
        command.args(["terminal", "attach", "t1"]).args(more);
        command.env_clear().env("HOME", &dir).env("XDG_RUNTIME_DIR", &dir);
        command.env("PATH", format!("{}:/usr/bin:/bin", dir.display()));
        command.stdin(inside.try_clone().unwrap()).stderr(inside.try_clone().unwrap()).stdout(output(inside));
        command.own_terminal();
        let insulr = command.spawn().unwrap();
        Attached { terminal, insulr, made, dir }
    }

    /// Whether the terminal comes to read lines and echo them, as a shell
    /// has it for the commands it runs, or with `cooked` false, to pass on
    /// every key.
    fn comes_to(&self, cooked: bool) -> bool {
        let until = Instant::now() + Duration::from_secs(10);
        while Instant::now() < until {
            let modes = tcgetattr(&self.terminal).unwrap().local_modes;
            if [LocalModes::ICANON, LocalModes::ECHO, LocalModes::ISIG].iter().all(|m| modes.contains(*m) == cooked) {
                return true;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        false
    }

    /// Checks that it ends, and leaves the terminal as it was.
    fn ends_well(mut self, how: &str) -> ExitStatus {
        let until = Instant::now() + Duration::from_secs(10);
        let status = loop {
            if let Some(status) = self.insulr.try_wait().unwrap() {
                break status;
            }
            assert!(Instant::now() < until, "{how}: it goes on");
            std::thread::sleep(Duration::from_millis(20));
        };
        let modes = tcgetattr(&self.terminal).unwrap().local_modes;
        assert!(modes.contains(LocalModes::ICANON | LocalModes::ECHO | LocalModes::ISIG), "{how}: {modes:?}");
        status
    }
}

impl Drop for Attached {
    fn drop(&mut self) {
        let _ = self.insulr.kill();
        let _ = self.insulr.wait();
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

/// Answers the request to attach on `connection`, and writes until it's
/// closed.
fn attach(mut connection: UnixStream) -> std::io::Result<()> {
    BufReader::new(connection.try_clone()?).read_line(&mut String::new())?;
    let attached = serde_json::to_string(&Reply::Attached { pid: 1, created: false }).unwrap();
    writeln!(connection, "{attached}")?;
    loop {
        connection.write_all(&terminals::frame(terminals::OUTPUT, b"line\r\n"))?;
        std::thread::sleep(Duration::from_millis(10));
    }
}

const TOLD_TO_GO: [Signal; 4] = [Signal::TERM, Signal::HUP, Signal::INT, Signal::QUIT];

#[test]
fn a_signal_leaves_the_terminal_as_it_was() {
    for signal in TOLD_TO_GO {
        let attached = Attached::new("signal", Stdio::from);
        signals::send(attached.insulr.id() as i32, signal);
        attached.ends_well(&format!("{signal:?}"));
    }
}

#[test]
fn a_signal_while_insulrd_is_away_leaves_the_terminal_as_it_was() {
    for signal in TOLD_TO_GO {
        let attached = Attached::new("away", Stdio::from);
        attached.made.recv().unwrap().shutdown(std::net::Shutdown::Both).unwrap();
        // By then it looks for the next one.
        std::thread::sleep(Duration::from_millis(400));
        signals::send(attached.insulr.id() as i32, signal);
        attached.ends_well(&format!("{signal:?}"));
    }
}

#[test]
fn a_program_that_ends_makes_no_choice() {
    let again = ["--in-pane", "--here", "--connection", "box", "--", "/bin/sh", "-c", "exit 1"];
    let mut attached = Attached::run(scratch("choice"), &again, Stdio::from, channel().1);
    assert!(attached.comes_to(false), "it never waited for a key");
    // As when the login that was trying the connection again is stopped.
    signals::send(attached.insulr.id() as i32, Signal::CHILD);
    std::thread::sleep(Duration::from_millis(300));
    assert!(attached.insulr.try_wait().unwrap().is_none(), "it went without a choice");
    File::from(attached.terminal.try_clone().unwrap()).write_all(b"\x1b").unwrap();
    attached.ends_well("Escape");
}

#[test]
fn an_output_nobody_reads_leaves_the_terminal_as_it_was() {
    let mut read = None;
    let attached = Attached::new("output", |_| {
        let (reader, writer) = std::io::pipe().unwrap();
        read = Some(reader);
        writer.into()
    });
    drop(read);
    assert!(attached.ends_well("as `| head -n 1` does").success());
}

#[test]
fn an_output_that_cant_be_written_is_an_error() {
    let full = |_| File::options().write(true).open("/dev/full").unwrap().into();
    assert_eq!(Attached::started("full", full).ends_well("on a full disk").code(), Some(1));
}

/// Stands in for ssh: writes down the process of each login, the first of
/// which fails, while the others get no answer.
const SSH: &str = r#"#!/bin/sh
case " $* " in *" ControlMaster=yes "*) ;; *) exit 1 ;; esac
cd "${0%/*}"
echo $$ >> logins
[ "$(wc -l < logins)" -gt 1 ] || exit 255
exec sleep 60
"#;

#[test]
fn a_link_that_hangs_is_given_up_when_told_to() {
    let dir = scratch("link");
    std::fs::write(dir.join("ssh"), SSH).unwrap();
    std::fs::set_permissions(dir.join("ssh"), std::fs::Permissions::from_mode(0o700)).unwrap();
    let logins = || -> Vec<String> {
        let written = std::fs::read_to_string(dir.join("logins")).unwrap_or_default();
        written.lines().map(String::from).collect()
    };
    let runs = |login: &String| signals::runs(login.parse().unwrap());
    let comes = |what: &str, is: &dyn Fn() -> bool| {
        let until = Instant::now() + Duration::from_secs(8);
        while !is() {
            assert!(Instant::now() < until, "{what}: {:?}", logins());
            std::thread::sleep(Duration::from_millis(20));
        }
    };
    let again = ["--host", "box", "--reconnect", "box", "--again"];
    let attached = Attached::run(dir.clone(), &again, Stdio::from, channel().1);
    let mut keys = File::from(attached.terminal.try_clone().unwrap());
    comes("it's tried again", &|| logins().len() == 2);
    // Enter: now.
    keys.write_all(b"\r").unwrap();
    comes("another takes its place", &|| logins().len() == 3 && !runs(&logins()[1]));
    // Escape, which is a key for what ran there at first.
    std::thread::sleep(Duration::from_secs(2));
    keys.write_all(b"\x1b").unwrap();
    comes("it's stopped", &|| !runs(&logins()[2]));
    assert_eq!(logins().len(), 3);
}
