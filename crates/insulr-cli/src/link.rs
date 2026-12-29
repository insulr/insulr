//! `insulr script link`: this machine's end of a link from another (see
//! `insulr_core::hosts`), which `insulr host connect` runs here over ssh.
//! It makes sure insulrd runs, tells it of the link on a connection it
//! holds open, says where insulrd's socket is, and stays for as long as
//! the ssh session does, so that insulrd knows the link, its ssh agent and
//! its login's environment for exactly that long.

use std::io::{Read, Write};
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::process::ExitCode;
use std::time::Duration;

use anyhow::{Context, Result};
use insulr_core::api::{Client, Request};
use insulr_core::hosts::Ready;
use insulr_core::signals::{Signal, Signals};
use insulr_core::{paths, terminals};
use rustix::event::{PollFd, PollFlags, poll};

use crate::service;

/// How often it tries to tell an insulrd that went away of the link
/// again, and how long it waits before each try: a restart, or an upgrade.
const TOLD_AGAIN: [Duration; 5] = [
    Duration::from_millis(200),
    Duration::from_secs(1),
    Duration::from_secs(2),
    Duration::from_secs(5),
    Duration::from_secs(10),
];

pub fn run() -> Result<ExitCode> {
    let agent = std::env::var_os("SSH_AUTH_SOCK")
        .map(std::path::PathBuf::from)
        .filter(|path| path.is_absolute() && agent_answers(path));
    let env = terminals::sent_env().collect();
    let from = std::env::var("SSH_CONNECTION").ok().filter(|from| !from.is_empty());
    let request = Request::Link { agent: agent.clone(), env, from };
    let mut held = linked(&request)?;
    let socket = paths::own_daemon_socket();
    let (version, requests) = Client::connect_at(&socket)?.hello()?;
    let ready = Ready { version, requests, socket, host: paths::host_name(), agent: agent.is_some() };
    let mut out = std::io::stdout().lock();
    writeln!(out, "{}", serde_json::to_string(&ready)?).and_then(|()| out.flush()).context("saying it's ready")?;
    drop(out);

    let signals = Signals::new(&[Signal::HUP, Signal::TERM, Signal::INT]).context("watching for signals")?;
    let out = std::io::stdout();
    loop {
        // Nothing is asked of stdout: only its other end going shows there.
        let mut fds = [
            PollFd::new(&out, PollFlags::empty()),
            PollFd::new(&signals, PollFlags::IN),
            PollFd::new(&held, PollFlags::IN),
        ];
        if poll(&mut fds, None).is_err() {
            continue;
        }
        let [out, signals, held_says] = fds.map(|fd| fd.revents());
        // The ssh session ended: its channel closed, or it hung up.
        if out.intersects(PollFlags::ERR | PollFlags::HUP | PollFlags::NVAL) || !signals.is_empty() {
            return Ok(ExitCode::SUCCESS);
        }
        // insulrd says nothing on a link: it went. The next one is told.
        if !held_says.is_empty() {
            held = told_again(&request)?;
        }
    }
}

/// Whether an ssh agent answers at `socket`. sshd makes the socket for a
/// login that asked to forward an agent whether or not there was one to
/// forward, and one with none behind it closes when it's asked anything.
fn agent_answers(socket: &Path) -> bool {
    /// A message of one byte, which asks for the agent's keys.
    const LIST_KEYS: [u8; 5] = [0, 0, 0, 1, 11];
    let Ok(mut agent) = UnixStream::connect(socket) else { return false };
    let within = Some(Duration::from_secs(5));
    let _ = agent.set_read_timeout(within).and_then(|()| agent.set_write_timeout(within));
    let mut reply = [0u8; 5];
    agent.write_all(&LIST_KEYS).is_ok() && agent.read_exact(&mut reply).is_ok()
}

/// A connection to the insulrd of this machine, started when it isn't
/// running, that it knows as the link.
fn linked(request: &Request) -> Result<UnixStream> {
    service::start()?;
    Client::connect_at(&paths::own_daemon_socket())?.link(request)
}

fn told_again(request: &Request) -> Result<UnixStream> {
    let mut last = None;
    for wait in TOLD_AGAIN {
        std::thread::sleep(wait);
        match linked(request) {
            Ok(held) => return Ok(held),
            Err(e) => last = Some(e),
        }
    }
    Err(last.expect("it was tried")).context("insulrd went away and didn't come back")
}
