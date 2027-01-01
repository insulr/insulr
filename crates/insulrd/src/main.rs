//! insulrd: keeps the workspaces, profiles and secrets, and the terminals
//! that outlive their windows, and hands the apps and insulr what they
//! ask for over a control socket.
//!
//! Normally a systemd user service, started by `insulrd.socket` as
//! something connects. With `--sidecar` it's the GUI's child instead, for
//! installs without the service: it exits once its stdin has closed and it
//! keeps no terminal. With `--detached` it's nobody's child, as `insulr
//! daemon start` starts it where there's neither: it exits once it has
//! kept no terminal and had no connection for a minute.

#[cfg(test)]
mod alone;
mod api;
mod draft;
mod events;
mod in_workspace;
mod links;
mod scopes;
mod screen;
mod secrets;
mod session;
mod shown;
mod state;
mod tail;
mod terminals;
mod tracked;
mod windows;

use std::fs::TryLockError;
use std::io::IsTerminal;
use std::os::fd::{FromRawFd, OwnedFd};
use std::sync::Arc;
use std::time::Duration;

use anyhow::{Context, Result};
use insulr_core::{Config, Profile, Workspace};
use tokio::signal::unix::{SignalKind, signal};
use tracing_subscriber::EnvFilter;

const USAGE: &str = "\
insulrd keeps Insulr's workspaces, profiles, and secrets, and the terminals
that keep running after their windows close. insulrd.socket starts it, or
the app does while it's open.

Usage: insulrd [--sidecar | --detached]

  --sidecar   run as the app's child: exit once stdin has closed and no
              terminal is left running
  --detached  run on its own, as `insulr daemon start` starts it without
              the service: exit once no terminal has been left running
              and nothing has been connected for a minute

  -V, --version  print insulrd's version
  -h, --help     print this

INSULR_LOG sets the log filter (default: info).
";

/// How long an insulrd started with `--detached` stays with no terminal to
/// keep and nothing connected: long enough for what started it to connect,
/// and for a link that dropped to come back.
const DETACHED_STAYS: Duration = Duration::from_secs(60);

/// Told of a panic on any of its threads.
static PANICKED: tokio::sync::Notify = tokio::sync::Notify::const_new();
/// The first panic on any of its threads, which `insulr --version`, `insulr
/// debug info` and its refusals tell of from then on.
pub static PANIC: std::sync::OnceLock<insulr_core::crash::Panicked> = std::sync::OnceLock::new();

fn main() -> Result<()> {
    // The token of a terminal it was started in isn't for what it runs
    // itself, such as the commands that secrets come from.
    // SAFETY: no other thread has started yet.
    unsafe { std::env::remove_var(insulr_core::terminals::TOKEN_VAR) };
    run()
}

#[tokio::main]
async fn run() -> Result<()> {
    // Anything else would start a second daemon on the same socket.
    let (mut sidecar, mut detached) = (false, false);
    for arg in std::env::args().skip(1) {
        match arg.as_str() {
            "--sidecar" => sidecar = true,
            "--detached" => detached = true,
            "-h" | "--help" => {
                insulr_core::printed::out(USAGE);
                return Ok(());
            }
            "-V" | "--version" => {
                insulr_core::printed::out(&format!("insulrd {}\n", insulr_core::version()));
                return Ok(());
            }
            other => anyhow::bail!("unknown argument {other}; see insulrd --help"),
        }
    }
    // Its terminals outlive the app that started it, and the terminal that
    // app was started from: what's typed there, or its closing, isn't for
    // this process.
    if sidecar || detached {
        let _ = rustix::process::setsid();
    }
    // The control socket, and the terminals' masters the service manager
    // kept for this insulrd.
    let (socket, masters): (Vec<_>, Vec<_>) = passed().into_iter().partition(|(_, name)| name == api::SOCKET_NAME);
    // Binding the socket takes it from an insulrd that's there already,
    // and two started at once would each have terminals the other's
    // clients can't reach. The service needs no lock: the socket it's
    // handed is its own.
    let _alone = match socket.is_empty().then(alone) {
        Some(Ok(Some(lock))) => Some(lock),
        Some(Ok(None)) => {
            eprintln!("insulrd runs already");
            return Ok(());
        }
        Some(Err(e)) => return Err(e),
        None => None,
    };
    // Every terminal and connection holds some.
    insulr_core::child::raise_file_limit(u64::MAX);
    let journald = std::env::var_os("JOURNAL_STREAM").is_some();
    let logs = tracing_subscriber::fmt()
        .with_env_filter(EnvFilter::try_from_env("INSULR_LOG").unwrap_or_else(|_| EnvFilter::new("info")))
        .with_ansi(std::io::stderr().is_terminal());
    if journald {
        logs.without_time().init();
    } else {
        logs.init();
    }
    insulr_core::crash::install("insulrd", |panicked| {
        let _ = PANIC.set(panicked.clone());
        PANICKED.notify_one();
    });
    if let Err(e) = insulr_core::paths::close_own_dirs() {
        tracing::warn!("{e:#}");
    }

    // A file it can't read leaves it none of the configuration, so that
    // nothing is half read or written over. The terminals still come back,
    // and everything else waits for the file to be fixed and insulrd
    // restarted.
    let daemon = match configuration() {
        Ok((config, profiles, workspaces)) => {
            let daemon = state::Daemon::new(config, profiles, workspaces);
            tokio::spawn(secrets::settle(daemon.clone()));
            daemon.changed();
            daemon
        }
        Err(e) => {
            tracing::error!("can't read the configuration; keeping the terminals running and nothing else: {e:#}");
            let daemon = state::Daemon::new(Config::default(), Vec::new(), Vec::new());
            let _ = daemon.unread.set(format!("{e:#}"));
            daemon
        }
    };
    // Listening first, so that what connects while the terminals are
    // taken over waits until they are.
    let listener = api::listen(socket.into_iter().next().map(|(socket, _)| socket))?;
    if let Some(scopes) = scopes::Scopes::start(daemon.terminals.outlive_insulrd()) {
        daemon.terminals.use_scopes(scopes);
    }
    daemon.terminals.adopt(masters);
    let _ = sd_notify::notify(&[sd_notify::NotifyState::Ready]);

    let mut term = signal(SignalKind::terminate())?;
    let served = tokio::select! {
        r = api::serve(daemon.clone(), listener) => r,
        _ = term.recv() => Ok(()),
        _ = tokio::signal::ctrl_c() => Ok(()),
        _ = unused(daemon.clone()), if sidecar => Ok(()),
        _ = idle(daemon.clone(), DETACHED_STAYS), if detached => Ok(()),
        // What a panic leaves can't be trusted. Under the service this
        // insulrd stops as it does when told to, and the service manager
        // starts the next, which takes the terminals over. Without it the
        // terminals would end with this one, so it carries on.
        _ = PANICKED.notified(), if daemon.terminals.outlive_insulrd() => Err(anyhow::anyhow!("stopped after a panic")),
    };
    // What's left of terminals just closed ends before insulrd does.
    daemon.terminals.leftovers_ended(Duration::from_secs(3)).await;
    daemon.terminals.save().await;
    // Not by returning: the runtime would wait for the thread reading
    // stdin, which a sidecar's parent may still hold open.
    if let Err(e) = &served {
        eprintln!("Error: {e:#}");
    }
    std::process::exit(served.is_err().into())
}

/// The lock an insulrd that's handed no socket holds for as long as it
/// runs, once it's sure it's the only one: `None` when another holds it, or
/// when the socket answers, as the service's does.
fn alone() -> Result<Option<OwnedFd>> {
    use std::os::unix::fs::OpenOptionsExt;
    let path = insulr_core::paths::private_runtime_dir()?.join("insulrd.lock");
    let file = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .mode(0o600)
        .custom_flags(libc::O_CLOEXEC)
        .open(&path)
        .with_context(|| format!("opening {}", path.display()))?;
    match file.try_lock() {
        Ok(()) => {}
        Err(TryLockError::WouldBlock) => return Ok(None),
        Err(TryLockError::Error(e)) => {
            return Err(anyhow::Error::new(e).context(format!("locking {}", path.display())));
        }
    }
    if std::os::unix::net::UnixStream::connect(insulr_core::paths::own_daemon_socket()).is_ok() {
        return Ok(None);
    }
    Ok(Some(file.into()))
}

/// `config.toml`, the profiles and the workspaces.
fn configuration() -> Result<(Config, Vec<Profile>, Vec<Workspace>)> {
    let config = Config::load()?;
    Profile::ensure_default()?;
    Ok((config, Profile::load_all()?, Workspace::load_all()?))
}

/// The descriptors the service manager passed, by name.
fn passed() -> Vec<(OwnedFd, String)> {
    let passed = sd_notify::listen_fds_with_names().map(Iterator::collect::<Vec<_>>).unwrap_or_default();
    // SAFETY: the service manager opened them for this process, whatever
    // they are, and nothing else here has them.
    passed.into_iter().map(|(fd, name)| (unsafe { OwnedFd::from_raw_fd(fd) }, name)).collect()
}

/// Resolves once the app that started this insulrd has gone, and nothing
/// is left for it to do: it keeps no terminal, and no other app or
/// insulr is talking to it. The app holds our stdin open; EOF means it
/// has exited, crashed or not.
async fn unused(daemon: Arc<state::Daemon>) {
    use tokio::io::AsyncReadExt;
    let mut stdin = tokio::io::stdin();
    let mut buf = [0u8; 64];
    while matches!(stdin.read(&mut buf).await, Ok(n) if n > 0) {}
    while daemon.in_use() {
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
}

/// Resolves once nothing has needed this insulrd for `stays`: it has kept
/// no terminal and had no connection for that long. What starts it has
/// that long to connect, so it never goes between being started and being
/// asked.
async fn idle(daemon: Arc<state::Daemon>, stays: Duration) {
    let mut since = tokio::time::Instant::now();
    loop {
        if daemon.in_use() {
            since = tokio::time::Instant::now();
        } else if since.elapsed() >= stays {
            return;
        }
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::Ordering;

    use super::*;

    /// Whether `idle` has resolved, `after` this long on the clock.
    async fn gone(idle: &mut tokio::task::JoinHandle<()>, after: Duration) -> bool {
        tokio::time::sleep(after).await;
        tokio::task::yield_now().await;
        idle.is_finished()
    }

    #[tokio::test(start_paused = true)]
    async fn detached_it_stays_a_minute_past_its_last_use() {
        let daemon = state::Daemon::new(Config::default(), Vec::new(), Vec::new());
        let stays = Duration::from_secs(60);
        let mut idle = tokio::spawn(super::idle(daemon.clone(), stays));
        // Started and not yet asked: it waits for what started it.
        assert!(!gone(&mut idle, Duration::from_secs(50)).await);
        // A connection keeps it, however long it stays open.
        daemon.connections.fetch_add(1, Ordering::Relaxed);
        assert!(!gone(&mut idle, Duration::from_secs(600)).await);
        daemon.connections.fetch_sub(1, Ordering::Relaxed);
        // The minute counts from when that closed.
        assert!(!gone(&mut idle, Duration::from_secs(58)).await);
        daemon.connections.fetch_add(1, Ordering::Relaxed);
        assert!(!gone(&mut idle, Duration::from_secs(5)).await);
        daemon.connections.fetch_sub(1, Ordering::Relaxed);
        assert!(!gone(&mut idle, Duration::from_secs(58)).await);
        assert!(gone(&mut idle, Duration::from_secs(3)).await);

        // With nothing ever connected it goes after the minute.
        let mut idle = tokio::spawn(super::idle(daemon.clone(), stays));
        assert!(!gone(&mut idle, Duration::from_secs(59)).await);
        assert!(gone(&mut idle, Duration::from_secs(2)).await);
    }

    #[tokio::test(start_paused = true)]
    async fn detached_it_stays_while_it_keeps_a_terminal() {
        let daemon = state::Daemon::new(Config::default(), Vec::new(), Vec::new());
        let open = insulr_core::terminals::Open {
            argv: vec!["/bin/sh".into(), "-c".into(), "sleep 600".into()],
            cwd: None,
            env: vec![("PATH".into(), std::env::var("PATH").unwrap())],
            meta: String::new(),
            history: None,
            workspace: None,
            leave_running: false,
            login: false,
            take: Vec::new(),
        };
        let size = insulr_core::terminals::Size { rows: 10, cols: 40, xpixel: 0, ypixel: 0 };
        daemon.terminals.find_or_open("d1", size, Some(open)).await.unwrap();
        let mut idle = tokio::spawn(super::idle(daemon.clone(), Duration::from_secs(60)));
        // Nothing is connected, and the terminal alone keeps it.
        assert!(!gone(&mut idle, Duration::from_secs(3600)).await);
        daemon.terminals.close("d1").unwrap();
        while daemon.in_use() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        assert!(!gone(&mut idle, Duration::from_secs(58)).await);
        assert!(gone(&mut idle, Duration::from_secs(3)).await);
    }
}
