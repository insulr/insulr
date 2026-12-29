//! Control socket server; see insulr_core::api for the protocol.

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Duration;

use anyhow::{Context, Result};
use insulr_core::agents::{self, AgentState, Report};
use insulr_core::api::{self, Answered, Refused, Reply, Request, Said, code};
use insulr_core::connections::Launch;
use insulr_core::events::{self, Follow};
use insulr_core::fds::Asker;
use insulr_core::terminals::{self, Open, Size};
use insulr_core::{DEFAULT_PROFILE, EnvSource, EnvVar, Profile, Workspace, paths};
use rustix::fs::Mode;
use rustix::process::{Resource, geteuid, getrlimit};
use serde_json::{Map, Value, json};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::unix::{OwnedReadHalf, OwnedWriteHalf};
use tokio::net::{UnixListener, UnixSocket};
use tokio::sync::broadcast::error::RecvError;
use tokio::sync::{Semaphore, mpsc};
use tokio::time::{Instant, MissedTickBehavior};

use crate::in_workspace::{self, InWorkspace};
use crate::state::{Daemon, Locked, WorkspaceRt, World};
use crate::terminals::{Caller, Gone, Handle, Peek};
use crate::windows::Asking;
use crate::{secrets, session, tail};

/// The longest line taken from a connection, in bytes: four times the most
/// there's a reason to send, which is an Insulr's windows
/// (`shown::LARGEST`), or as many events at once as are taken.
const LONGEST_LINE: usize = 16 << 20;
/// The most connections open at once. Each pane has one or two, and each
/// `insulr` that waits for something has one. One process has half of them
/// at most, which leaves the rest to others: the ssh server that carries
/// another machine's panes here is one process for all of them.
const MOST_CONNECTIONS: usize = 4096;
/// How many connections that are refused are told why at once. Past that
/// they're closed without a word.
const TURNED_AWAY_AT_ONCE: usize = 64;
/// How long a connection that's refused has to send the rest of its line,
/// and how often the log says that some are.
const TURNED_AWAY_WITHIN: Duration = Duration::from_secs(2);
const TURNED_AWAY_SAID: Duration = Duration::from_secs(60);
/// How many connections wait for insulrd to take them, as many as Rust's
/// and tokio's own listeners have.
const BACKLOG: u32 = 1024;
/// How often a connection following events gets a heartbeat.
const HEARTBEAT: Duration = Duration::from_secs(15);
/// The most events the app tells of at once, and the longest one's fields
/// are as JSON, in bytes.
const TOLD_AT_ONCE: usize = 256;
const TOLD_AT_MOST: usize = 16 * 1024;
/// How long a request about a terminal gives it to be there: one a pane
/// was only just made for opens a moment later.
const OPENS_WITHIN: Duration = Duration::from_secs(3);
/// The longest a request waits for a terminal to show something, or to be
/// ready to type into.
const LONGEST_WAIT: Duration = Duration::from_secs(3600);
/// The most typed at once, and the most keys pressed.
const LONGEST_SEND: usize = 256 * 1024;
const MOST_KEYS: usize = 4096;
/// How long a paste has to land before Enter: Claude Code takes an Enter
/// that comes too soon after one as part of it.
const PASTE_LANDS: Duration = Duration::from_millis(200);
/// How often a send waiting for an agent looks again.
const LOOK_AGAIN: Duration = Duration::from_millis(100);
/// How long a send waits for the agent to say it took what was sent, when
/// it's told no other time and the agent says what it's doing.
const TAKES_WITHIN: Duration = Duration::from_secs(10);
/// The longest a command typed at a shell's prompt, or an agent's turn, is
/// waited for, and how often a command's end is looked for.
const LONGEST_RUN: Duration = Duration::from_secs(7 * 86_400);
const LOOK_AGAIN_RUN: Duration = Duration::from_millis(50);
/// How long a shell that has never marked its prompt has to write nothing
/// before it's taken to wait at a prompt it doesn't mark.
const UNMARKED_AFTER: Duration = Duration::from_secs(2);
/// How long the exit status of a command that ended without one has to
/// come: vte.sh's D mark comes in the prompt after its signal that the
/// shell prompts, which ends the command too.
const STATUS_WITHIN: Duration = Duration::from_millis(300);
/// The longest what's asked of the window waits for an Insulr to answer:
/// one that's starting for it.
const LONGEST_OPENING: Duration = Duration::from_secs(60);

/// The name `insulrd.socket` gives the control socket it listens on, in
/// `LISTEN_FDNAMES`. A terminal's id, which names its master in the file
/// descriptor store, can't hold a `.`.
pub const SOCKET_NAME: &str = "daemon.sock";

/// An error that refuses a request, with `code` from [`api::code`].
fn refused(code: &str, message: impl Into<String>) -> anyhow::Error {
    Refused::new(code, message).into()
}

fn no_terminal(id: &str) -> anyhow::Error {
    refused(code::NOT_FOUND, format!("there's no terminal {id}"))
}

/// Why there's no terminal `id`: it couldn't open, or has ended, a moment
/// ago, or there's none by that id.
fn missing(daemon: &Daemon, id: &str) -> anyhow::Error {
    match daemon.terminals.gone(id) {
        Some(Gone::Failed(why)) => refused(code::FAILED, format!("terminal {id} couldn't open: {why}")),
        Some(Gone::NotKept) => refused(
            code::FAILED,
            format!(
                "insulrd doesn't have terminal {id}: it took too long to answer, so the pane runs its program itself"
            ),
        ),
        Some(Gone::Ended) => refused(code::ENDED, format!("terminal {id} has ended")),
        None => no_terminal(id),
    }
}

/// A refusal of a value insulrd won't take, saying why.
fn bad(e: anyhow::Error) -> anyhow::Error {
    refused(code::BAD_REQUEST, format!("{e:#}"))
}

/// What tells the connection of `e`, with its refusal's code, or
/// [`code::FAILED`] when nothing refused it. After a panic insulrd carried
/// on from, it says that too, which may be why.
fn error_reply(e: &anyhow::Error) -> Reply {
    let code = Refused::code_of(e).unwrap_or(code::FAILED);
    let message = match crate::PANIC.get() {
        Some(panicked) => format!("{e:#}; {}", panicked.said_of_insulrd()),
        None => format!("{e:#}"),
    };
    Reply::Error { message, code: code.into() }
}

/// What tells the connection that `line` isn't a request insulrd can
/// read: one it doesn't know, from something newer, or a mistake.
fn unreadable(line: &str, e: &serde_json::Error) -> Reply {
    let op = serde_json::from_str::<Value>(line).ok().and_then(|v| v["op"].as_str().map(String::from));
    let code = match op {
        Some(op) if !api::REQUESTS.contains(&op.as_str()) => code::UNKNOWN_REQUEST,
        _ => code::BAD_REQUEST,
    };
    Reply::Error { message: format!("bad request: {e}"), code: code.into() }
}

/// The control socket: `passed`, the one the service manager listens on
/// for insulrd when it starts insulrd on a connection, or else one bound
/// here. What connects from then on waits for `serve` to take it.
pub fn listen(passed: Option<std::os::fd::OwnedFd>) -> Result<UnixListener> {
    if let Some(socket) = passed {
        let socket = std::os::unix::net::UnixListener::from(socket);
        socket.set_nonblocking(true)?;
        tracing::info!("control socket from the service manager");
        return Ok(UnixListener::from_std(socket)?);
    }
    paths::private_runtime_dir()?;
    let path = paths::own_daemon_socket();
    let _ = fs::remove_file(&path);
    let listener = bind_private(&path).with_context(|| format!("binding {}", path.display()))?;
    tracing::info!("control socket at {}", path.display());
    Ok(listener)
}

/// Listens on a socket at `path` that only you can connect to. Linux makes
/// the socket's file with the mode the socket has as it's bound, less the
/// umask, so nobody else can reach it even for a moment.
fn bind_private(path: &Path) -> std::io::Result<UnixListener> {
    let socket = UnixSocket::new_stream()?;
    let _ = rustix::fs::fchmod(&socket, Mode::RUSR | Mode::WUSR);
    socket.bind(path)?;
    // The umask may have taken away more than it should.
    fs::set_permissions(path, fs::Permissions::from_mode(0o600))?;
    socket.listen(BACKLOG)
}

/// The most connections to have open: `MOST_CONNECTIONS`, or where this
/// process can't have twice as many files open, half of those it can, so
/// that there are some left for terminals.
fn most_connections() -> usize {
    let half = getrlimit(Resource::Nofile).current.map_or(u64::MAX, |limit| limit / 2);
    MOST_CONNECTIONS.min(usize::try_from(half).unwrap_or(usize::MAX))
}

pub async fn serve(daemon: Arc<Daemon>, listener: UnixListener) -> Result<()> {
    serve_at_most(daemon, listener, most_connections()).await
}

/// Answers up to `most` connections at once, and refuses the rest.
async fn serve_at_most(daemon: Arc<Daemon>, listener: UnixListener, most: usize) -> Result<()> {
    let uid = geteuid().as_raw();
    let mut failing = false;
    let turned_away = Arc::new(Semaphore::new(TURNED_AWAY_AT_ONCE));
    let mut said: Option<Instant> = None;
    loop {
        let stream = match listener.accept().await {
            Ok((stream, _)) => stream,
            // Out of file descriptors, most likely. What's open carries on,
            // and what connects waits until there are some again.
            Err(e) => {
                if !std::mem::replace(&mut failing, true) {
                    tracing::warn!("control socket: {e}");
                }
                tokio::time::sleep(Duration::from_millis(100)).await;
                continue;
            }
        };
        failing = false;
        // Only you: a connection starts programs as you, and reads what
        // your terminals show.
        let peer = stream.peer_cred().ok();
        if peer.is_none_or(|peer| peer.uid() != uid) {
            tracing::warn!("control socket: refused uid {:?}", peer.map(|peer| peer.uid()));
            continue;
        }
        let pid = peer.and_then(|peer| peer.pid());
        let daemon = daemon.clone();
        let counted = Counted::new(daemon.clone(), pid);
        if let Err(e) = counted.fits(most) {
            // Not one of those open while it's told.
            drop(counted);
            if said.is_none_or(|at| at.elapsed() >= TURNED_AWAY_SAID) {
                said = Some(Instant::now());
                tracing::warn!("control socket: {e:#}");
            }
            if let Ok(telling) = turned_away.clone().try_acquire_owned() {
                tokio::spawn(async move {
                    let _telling = telling;
                    let (read, write) = stream.into_split();
                    turn_away(BufReader::new(read), write, &e).await;
                });
            }
            continue;
        }
        tokio::spawn(async move {
            let _counted = counted;
            let (read, write) = stream.into_split();
            if let Err(e) = connection(daemon, BufReader::new(read), write).await {
                tracing::debug!("api connection: {e:#}");
            }
        });
    }
}

/// An open connection from process `pid` in `Daemon::connections` and
/// `Daemon::clients`, until it's dropped, which a panic answering it does
/// too.
struct Counted {
    daemon: Arc<Daemon>,
    pid: Option<i32>,
    /// How many were open once this one was, and how many of them were
    /// that process's.
    open: usize,
    theirs: usize,
}

impl Counted {
    fn new(daemon: Arc<Daemon>, pid: Option<i32>) -> Counted {
        let open = daemon.connections.fetch_add(1, Ordering::Relaxed) + 1;
        let theirs = {
            let mut clients = daemon.clients.locked();
            let theirs = clients.entry(pid).or_default();
            *theirs += 1;
            *theirs
        };
        Counted { daemon, pid, open, theirs }
    }

    /// Fails when it's one more than the `most` there can be, or than the
    /// half of them one process can have.
    fn fits(&self, most: usize) -> Result<()> {
        if self.open > most {
            let message = format!("insulrd has {most} connections open, which is as many as it takes");
            return Err(refused(code::FAILED, message));
        }
        let most = most / 2;
        if self.theirs > most {
            let whose = self.pid.map_or("one process".to_string(), |pid| format!("process {pid}"));
            let message = format!("{whose} has {most} connections to insulrd open, which is as many as one can have");
            return Err(refused(code::FAILED, message));
        }
        Ok(())
    }
}

impl Drop for Counted {
    fn drop(&mut self) {
        self.daemon.connections.fetch_sub(1, Ordering::Relaxed);
        let mut clients = self.daemon.clients.locked();
        if let Some(theirs) = clients.get_mut(&self.pid) {
            *theirs -= 1;
            if *theirs == 0 {
                clients.remove(&self.pid);
            }
        }
    }
}

/// The lines a connection sends, none of them longer than `LONGEST_LINE`.
struct LineReader {
    read: BufReader<OwnedReadHalf>,
    /// What has come of the next one. It's kept here, so waiting for a line
    /// can be given up and gone on with later.
    line: Vec<u8>,
}

impl LineReader {
    fn new(read: BufReader<OwnedReadHalf>) -> LineReader {
        LineReader { read, line: Vec::new() }
    }

    /// The next line, without what ends it, or `None` once the other end
    /// has closed. One that's too long is refused with no more of it kept
    /// than that, and there's nothing more to read then.
    async fn next_line(&mut self) -> Result<Option<String>> {
        loop {
            let read = self.read.fill_buf().await?;
            if read.is_empty() && self.line.is_empty() {
                return Ok(None);
            }
            let end = read.iter().position(|b| *b == b'\n');
            let more = &read[..end.unwrap_or(read.len())];
            if self.line.len() + more.len() > LONGEST_LINE {
                let message = format!("a line of more than {LONGEST_LINE} bytes is too long to take");
                return Err(refused(code::TOO_LARGE, message));
            }
            self.line.extend_from_slice(more);
            let (over, taken) = (end.is_some() || read.is_empty(), more.len() + usize::from(end.is_some()));
            self.read.consume(taken);
            if over {
                return Ok(Some(String::from_utf8(std::mem::take(&mut self.line))?));
            }
        }
    }

    fn get_mut(&mut self) -> &mut BufReader<OwnedReadHalf> {
        &mut self.read
    }

    fn into_inner(self) -> BufReader<OwnedReadHalf> {
        self.read
    }
}

/// Tells a connection that it's refused, for `why`, and closes it. The rest
/// of the line it's sending is passed over first, for as long as
/// `TURNED_AWAY_WITHIN`: it may read nothing until it has sent it all.
async fn turn_away(mut read: BufReader<OwnedReadHalf>, mut write: OwnedWriteHalf, why: &anyhow::Error) {
    let told = async {
        send(&mut write, &error_reply(why)).await?;
        loop {
            let rest = read.fill_buf().await?;
            let end = rest.iter().position(|b| *b == b'\n');
            let (over, taken) = (end.is_some() || rest.is_empty(), end.map_or(rest.len(), |end| end + 1));
            read.consume(taken);
            if over {
                return anyhow::Ok(());
            }
        }
    };
    let _ = tokio::time::timeout(TURNED_AWAY_WITHIN, told).await;
}

/// Answers the requests on a connection. The first of them says which
/// terminal they all come from (see [`api::token_beside`]).
async fn connection(
    daemon: Arc<Daemon>,
    read: BufReader<tokio::net::unix::OwnedReadHalf>,
    mut write: OwnedWriteHalf,
) -> Result<()> {
    let mut lines = LineReader::new(read);
    let mut origin = None;
    loop {
        let line = match lines.next_line().await {
            Ok(Some(line)) => line,
            Ok(None) => return Ok(()),
            Err(e) if e.is::<Refused>() => {
                turn_away(lines.into_inner(), write, &e).await;
                return Err(e);
            }
            Err(e) => return Err(e),
        };
        let origin = &*origin.get_or_insert_with(|| {
            api::token_beside(&line).map_or(Caller::Outside, |token| daemon.terminals.caller(&token))
        });
        let request = serde_json::from_str::<Request>(&line);
        if let Some(e) = request.as_ref().ok().and_then(|request| refused_unread(&daemon, request)) {
            if let Ok(Request::Attach { id, open: Some(_), .. }) = &request {
                daemon.terminals.went(id, Gone::Failed(format!("{e:#}")));
            }
            send(&mut write, &error_reply(&e)).await?;
            continue;
        }
        let hello = matches!(request, Ok(Request::Hello));
        let reply = match request {
            Ok(Request::Subscribe { events: None }) => return subscribe(&daemon, lines.into_inner(), write).await,
            Ok(Request::Subscribe { events: Some(follow) }) => {
                return follow_events(&daemon, lines.into_inner(), write, follow).await;
            }
            Ok(Request::Attach { id, size, history, open, from, sizes }) => {
                let read = lines.into_inner();
                let viewer = Viewer { from, sizes };
                return attach(&daemon, read, write, origin, &id, size, history, open, viewer).await;
            }
            Ok(Request::Ask { app, asked, mut caller, wait_ms }) => {
                // As insulrd knows it, whatever the caller says.
                if let (Caller::In { id, .. }, Value::Object(caller)) = (origin, &mut caller) {
                    caller.insert("terminal".into(), id.as_str().into());
                }
                let wait = Duration::from_millis(wait_ms).min(LONGEST_OPENING);
                return ask(&daemon, lines.into_inner(), write, &app, asked, caller, wait).await;
            }
            Ok(Request::Answer { app }) => return answer(&daemon, lines.into_inner(), write, app).await,
            Ok(Request::Link { agent, env, from }) => {
                return link(&daemon, lines.into_inner(), write, agent, env, from).await;
            }
            Ok(Request::WatchWindows { app }) => return watch_windows(&daemon, lines.into_inner(), write, &app).await,
            Ok(Request::ReadLines { id }) => return read_lines(&daemon, lines.into_inner(), write, origin, &id).await,
            // These wait as long as they're told to, unless the connection
            // closes first.
            Ok(
                request @ (Request::Run { .. } | Request::WaitPrompt { .. } | Request::Send { when_idle: true, .. }),
            ) => tokio::select! {
                reply = handle(&daemon, request, origin) => reply.unwrap_or_else(|e| error_reply(&e)),
                () = closed(lines.get_mut()) => return Ok(()),
            },
            Ok(request) => handle(&daemon, request, origin).await.unwrap_or_else(|e| error_reply(&e)),
            Err(e) => unreadable(&line, &e),
        };
        match send(&mut write, &reply).await {
            // A pane that waited too long for this one said so as it went,
            // which is still to be read (see `Request::NotKept`).
            Err(_) if hello => {}
            sent => sent?,
        }
    }
}

/// Why `request` is refused, when it is because insulrd couldn't read its
/// configuration: it then does only what keeps the terminals it has going,
/// and reading and typing into them.
fn refused_unread(daemon: &Daemon, request: &Request) -> Option<anyhow::Error> {
    let unread = daemon.unread.get()?;
    let kept = match request {
        Request::Hello
        | Request::Terminals
        | Request::Terminal { .. }
        | Request::CloseTerminal { .. }
        | Request::NotKept { .. }
        | Request::Apps
        | Request::CloseApp { .. }
        | Request::TakeSize { .. }
        | Request::LastLines { .. }
        | Request::DropTyped { .. }
        | Request::Read { .. }
        | Request::ReadLines { .. }
        | Request::Send { .. }
        | Request::Run { .. }
        | Request::WaitPrompt { .. }
        | Request::Keys { .. }
        | Request::Report { .. }
        | Request::Seen { .. }
        | Request::Log { .. }
        | Request::Copied { .. }
        | Request::Process { .. }
        | Request::Link { .. }
        | Request::Emit { .. }
        | Request::Ask { .. }
        | Request::Answer { .. }
        // Where the terminals it keeps are shown. What an Insulr that can
        // read no more of the configuration than this makes of its windows
        // isn't kept in their place.
        | Request::Windows { .. }
        | Request::WatchWindows { .. }
        | Request::Subscribe { events: Some(_) } => true,
        // A new terminal would start without what its workspace gives it.
        Request::Attach { open, .. } => open.is_none(),
        _ => false,
    };
    let message = format!(
        "insulrd can't read {unread}. It keeps its terminals running and does nothing else until it's restarted"
    );
    (!kept).then(|| refused(code::UNREAD_CONFIG, message))
}

/// Resolves once the other end of `read` has closed, and never once it has
/// sent more, which stays to be read.
async fn closed(read: &mut BufReader<tokio::net::unix::OwnedReadHalf>) {
    if let Ok([_, ..]) = read.fill_buf().await {
        std::future::pending::<()>().await;
    }
}

async fn send(write: &mut OwnedWriteHalf, reply: &Reply) -> Result<()> {
    let mut line = serde_json::to_vec(reply)?;
    line.push(b'\n');
    write.write_all(&line).await?;
    Ok(())
}

async fn subscribe(
    daemon: &Arc<Daemon>,
    mut read: BufReader<tokio::net::unix::OwnedReadHalf>,
    mut write: OwnedWriteHalf,
) -> Result<()> {
    let mut events = daemon.subscribe();
    send(&mut write, &Reply::Status(Box::new(daemon.status()))).await?;
    let mut said = [0u8; 64];
    loop {
        tokio::select! {
            event = events.recv() => match event {
                Ok(reply) => send(&mut write, &reply).await?,
                Err(RecvError::Lagged(_)) => send(&mut write, &Reply::Status(Box::new(daemon.status()))).await?,
                Err(RecvError::Closed) => return Ok(()),
            },
            // The other end says nothing more; it closing is what's
            // waited for, so that it stops counting as a connection
            // without an event to fail to send it.
            read = read.read(&mut said) => if !matches!(read, Ok(n) if n > 0) {
                return Ok(());
            },
        }
    }
}

/// A link in `Daemon::links`, until it's dropped.
struct Linked(Arc<Daemon>, u64);

impl Drop for Linked {
    fn drop(&mut self) {
        self.0.links.remove(self.1);
        tracing::info!("link {} closed; {} open", self.1, self.0.links.count());
    }
}

/// Keeps a link for as long as its connection stays (see
/// `Request::Link`): the terminals opened as logins get its agent and can
/// take from its environment until the other end closes.
async fn link(
    daemon: &Arc<Daemon>,
    mut read: BufReader<tokio::net::unix::OwnedReadHalf>,
    mut write: OwnedWriteHalf,
    agent: Option<PathBuf>,
    env: Vec<(String, String)>,
    from: Option<String>,
) -> Result<()> {
    if let Some(agent) = agent.as_deref().filter(|agent| agent.is_relative()) {
        let refusal = refused(code::BAD_REQUEST, format!("{} isn't a full path", agent.display()));
        return send(&mut write, &error_reply(&refusal)).await;
    }
    let with_agent = if agent.is_some() { "with an ssh agent" } else { "without an ssh agent" };
    let linked = Linked(daemon.clone(), daemon.links.add(agent, env));
    tracing::info!("link {} from {}, {with_agent}", linked.1, from.as_deref().unwrap_or("somewhere it doesn't say"));
    send(&mut write, &Reply::Ok).await?;
    // The other end says nothing more, and closing is how it ends the
    // link.
    let mut said = [0u8; 64];
    while matches!(read.read(&mut said).await, Ok(n) if n > 0) {}
    Ok(())
}

/// Sends a connection the windows of the Insulr with application id
/// `app`: those kept now, then each time they're put. What's sent is the
/// latest there is when the connection can take it, so one slow to take
/// them holds no put up and misses only what was put over since.
async fn watch_windows(
    daemon: &Arc<Daemon>,
    mut read: BufReader<tokio::net::unix::OwnedReadHalf>,
    mut write: OwnedWriteHalf,
    app: &str,
) -> Result<()> {
    let mut put = match daemon.shown.watch(app) {
        Ok(put) => put,
        Err(e) => return send(&mut write, &error_reply(&e)).await,
    };
    let mut said = [0u8; 64];
    loop {
        let document = put.borrow_and_update().clone();
        send(&mut write, &Reply::Windows { revision: document.revision, windows: document.windows.clone() }).await?;
        tokio::select! {
            changed = put.changed() => if changed.is_err() {
                return Ok(());
            },
            // As in `subscribe`: the other end closing is what's waited
            // for.
            read = read.read(&mut said) => if !matches!(read, Ok(n) if n > 0) {
                return Ok(());
            },
        }
    }
}

/// Sends a connection that comes `from` there the lines terminal `id`'s
/// program writes from now on, until it ends or the connection closes.
async fn read_lines(
    daemon: &Arc<Daemon>,
    mut read: BufReader<tokio::net::unix::OwnedReadHalf>,
    mut write: OwnedWriteHalf,
    from: &Caller,
    id: &str,
) -> Result<()> {
    let terminal = match reachable(daemon, from, id).await {
        Ok(terminal) => terminal,
        Err(e) => return send(&mut write, &error_reply(&e)).await,
    };
    let Some(mut written) = terminal.follow_lines() else {
        return send(&mut write, &error_reply(&refused(code::ENDED, format!("terminal {id} has ended")))).await;
    };
    send(&mut write, &Reply::Ok).await?;
    let mut said = [0u8; 64];
    loop {
        tokio::select! {
            lines = written.recv() => {
                // Gone without saying how it ended, as when insulrd ends:
                // closing says so.
                let Some(lines) = lines else { return Ok(()) };
                let over = lines.ended.is_some();
                let tail::Written { first, lines, missed, ended } = lines;
                send(&mut write, &Reply::Lines { first, lines, missed, ended }).await?;
                if over {
                    return Ok(());
                }
            }
            // As in `subscribe`: the other end closing is what's waited
            // for.
            read = read.read(&mut said) => if !matches!(read, Ok(n) if n > 0) {
                return Ok(());
            },
        }
    }
}

/// Sends a connection the events it asked for: those insulrd keeps from
/// where it says, then, if it follows them, each as it happens, with a
/// heartbeat now and then. What's sent comes from what's kept, so a
/// connection slow to take it holds nothing up, and is told once it has
/// fallen further behind than that.
async fn follow_events(
    daemon: &Arc<Daemon>,
    mut read: BufReader<tokio::net::unix::OwnedReadHalf>,
    mut write: OwnedWriteHalf,
    follow: Follow,
) -> Result<()> {
    // A kind this insulrd doesn't know is passed over, as a newer app or
    // insulr asks for kinds only a newer insulrd tells of: none come.
    let every = follow.kinds.is_empty();
    let kinds: Vec<&str> = follow.kinds.iter().filter_map(|name| events::kind(name)).collect();
    if kinds.len() < follow.kinds.len() {
        let unknown: Vec<&str> =
            follow.kinds.iter().map(String::as_str).filter(|name| events::kind(name).is_none()).collect();
        tracing::debug!("events: passing over kinds this insulrd doesn't know: {}", unknown.join(", "));
    }
    let log = &daemon.events;
    let mut told = log.watch();
    // The number of the last event it has had. `None` when that was
    // another insulrd's, or one this insulrd can't give what came after.
    let mut at = match &follow.after {
        Some(cursor) if cursor.boot == log.boot() => Some(cursor.seq).filter(|seq| log.keeps_since(*seq)),
        Some(_) => None,
        None if follow.kept => Some(log.before_kept()),
        None => Some(log.last()),
    };
    // Where it starts from, should it come back before any event.
    if let Some(at) = at.filter(|_| follow.follow) {
        write.write_all(&log.line(events::HEARTBEAT, at, None, None, Map::new()).unwrap_or_default()).await?;
    }
    let mut heartbeat = tokio::time::interval_at(Instant::now() + HEARTBEAT, HEARTBEAT);
    heartbeat.set_missed_tick_behavior(MissedTickBehavior::Delay);
    let mut said = [0u8; 64];
    loop {
        // Seen before what's kept is read, so one told of meanwhile wakes
        // this again.
        told.borrow_and_update();
        let mut lines = Vec::new();
        match at.and_then(|at| log.since(at)) {
            Some(entries) => {
                at = entries.last().map(|last| last.seq).or(at);
                for entry in entries.iter().filter(|entry| every || kinds.contains(&entry.kind)) {
                    lines.extend_from_slice(&entry.line);
                }
            }
            // As things are after the last event told of so far: what
            // changes while they're read comes again as events.
            None => {
                let last = log.last();
                lines.extend_from_slice(&missed(daemon, last).unwrap_or_default());
                at = Some(last);
            }
        }
        if !lines.is_empty() {
            write.write_all(&lines).await?;
        }
        if !follow.follow {
            return Ok(());
        }
        tokio::select! {
            more = told.changed() => if more.is_err() {
                return Ok(());
            },
            _ = heartbeat.tick() => {
                let line = log.line(events::HEARTBEAT, at.unwrap_or_default(), None, None, Map::new());
                write.write_all(&line.unwrap_or_default()).await?;
            }
            // As in `subscribe`: its closing is what's waited for.
            read = read.read(&mut said) => if !matches!(read, Ok(n) if n > 0) {
                return Ok(());
            },
        }
    }
}

/// The line that tells a connection it missed events, the last of them
/// number `seq`: with the workspaces there are and the terminals that
/// run, to start again from.
fn missed(daemon: &Daemon, seq: u64) -> Option<Arc<[u8]>> {
    let workspaces: Vec<String> = daemon.with_world(|w| w.workspaces.keys().cloned().collect());
    let terminals: Vec<Value> = daemon
        .terminals
        .list()
        .into_iter()
        .filter(|terminal| terminal.ended.is_none())
        .map(|terminal| {
            let mut said = Map::new();
            said.insert("terminal".into(), terminal.id.into());
            if let Some(workspace) = terminal.workspace {
                said.insert("workspace".into(), workspace.into());
            }
            said.insert("title".into(), crate::events::text(&terminal.title).into());
            Value::Object(said)
        })
        .collect();
    let Value::Object(fields) = json!({ "workspaces": workspaces, "terminals": terminals }) else { return None };
    daemon.events.line(events::MISSED, seq, None, None, fields)
}

/// Hands what's asked of the window to the Insulr that answers for
/// application id `app`, waiting up to `wait` for one, and sends the
/// connection what it says until it's done, or it or the connection goes.
/// A window that passes it on (see `Said::pass`) has the one before it
/// asked, and so on, without waiting for others to come.
async fn ask(
    daemon: &Arc<Daemon>,
    mut read: BufReader<tokio::net::unix::OwnedReadHalf>,
    mut write: OwnedWriteHalf,
    app: &str,
    asked: Value,
    caller: Value,
    wait: Duration,
) -> Result<()> {
    let until = Instant::now() + wait;
    let mut passed = Vec::new();
    let mut gone = [0u8; 64];
    'windows: loop {
        let (answers, mut said) = mpsc::unbounded_channel();
        let asking = Asking { asked: asked.clone(), caller: caller.clone(), answers };
        // What leaves while it waits for an Insulr has nothing handed on.
        let handed = tokio::select! {
            handed = daemon.windows.ask(app, asking, until, &passed) => handed,
            _ = async { while matches!(read.read(&mut gone).await, Ok(n) if n > 0) {} } => return Ok(()),
        };
        let Ok(window) = handed else {
            let refusal = refused(code::NOT_OPEN, format!("no Insulr {app} is open to answer"));
            return send(&mut write, &error_reply(&refusal)).await;
        };
        loop {
            tokio::select! {
                answer = said.recv() => match answer {
                    Some(answer) if answer.pass => {
                        passed.push(window);
                        continue 'windows;
                    }
                    Some(answer) => {
                        let done = answer.code.is_some();
                        send(&mut write, &Reply::Said(answer)).await?;
                        if done {
                            return Ok(());
                        }
                    }
                    None => {
                        let refusal = refused(code::CLOSED, "Insulr closed before it answered");
                        return send(&mut write, &error_reply(&refusal)).await;
                    }
                },
                // As in `subscribe`: its closing is what's waited for.
                read = read.read(&mut gone) => if !matches!(read, Ok(n) if n > 0) {
                    return Ok(());
                },
            }
        }
    }
}

/// Makes the connection the window that answers for application id `app`
/// while it's open: sends it what's asked of that Insulr, each numbered,
/// and hands what it says back to what asked.
async fn answer(
    daemon: &Arc<Daemon>,
    read: BufReader<tokio::net::unix::OwnedReadHalf>,
    mut write: OwnedWriteHalf,
    app: String,
) -> Result<()> {
    if !insulr_core::asked::app_id_is_valid(&app) {
        let refusal = refused(code::BAD_REQUEST, format!("{app:?} isn't an application id"));
        return send(&mut write, &error_reply(&refusal)).await;
    }
    let (asks, mut asked) = mpsc::unbounded_channel();
    tracing::info!("Insulr {app} answers what's asked of its window");
    let _answering = daemon.windows.answer(app, asks);
    send(&mut write, &Reply::Ok).await?;
    let mut waiting: std::collections::HashMap<u64, mpsc::UnboundedSender<Said>> = Default::default();
    let mut numbers = 1..;
    let mut lines = LineReader::new(read);
    loop {
        tokio::select! {
            asking = asked.recv() => {
                let Some(Asking { asked, caller, answers }) = asking else { return Ok(()) };
                let number = numbers.next().unwrap_or_default();
                // What was passed on or has gone waits for nothing here.
                waiting.retain(|_, answers| !answers.is_closed());
                waiting.insert(number, answers);
                let status = daemon.status_number();
                send(&mut write, &Reply::Asked { number, asked, caller, status }).await?;
            }
            line = lines.next_line() => {
                let Some(line) = line? else { return Ok(()) };
                let Answered { number, said } = match serde_json::from_str(&line) {
                    Ok(answered) => answered,
                    Err(e) => {
                        tracing::debug!("window answer: {e}");
                        continue;
                    }
                };
                let done = said.code.is_some();
                // What asked may have gone.
                let gone = waiting.get(&number).is_none_or(|answers| answers.send(said).is_err());
                if done || gone {
                    waiting.remove(&number);
                }
            }
        }
    }
}

/// What an attaching connection says of itself: what it is, and whether
/// to tell it who has the terminal's size.
struct Viewer {
    from: Option<String>,
    sizes: bool,
}

/// Carries a terminal's frames for as long as the connection stays: its
/// output to the connection, and what's typed and its size from it.
#[allow(clippy::too_many_arguments)]
async fn attach(
    daemon: &Arc<Daemon>,
    mut read: BufReader<tokio::net::unix::OwnedReadHalf>,
    mut write: OwnedWriteHalf,
    from: &Caller,
    id: &str,
    size: Size,
    history: bool,
    open: Option<Open>,
    viewer: Viewer,
) -> Result<()> {
    // One opened from another machine gets this machine's environment, not
    // its opener's.
    let open = open.map(|open| if open.login { daemon.links.login(open) } else { open });
    let claim = daemon.terminals.claim(id);
    let asker = open.is_some().then(|| Asker::of(read.get_ref().as_ref())).transpose()?;
    let (terminal, created) = match daemon.terminals.find_or_open_for(id, size, open, asker).await {
        Ok(found) => found,
        Err(e) => return send(&mut write, &error_reply(&e)).await,
    };
    if !created && let Err(e) = may_attach(from, id, &terminal) {
        return send(&mut write, &error_reply(&e)).await;
    }
    if let Err(e) = send(&mut write, &Reply::Attached { pid: terminal.info().pid, created }).await {
        // It went as the terminal opened, which nothing else knows of then.
        daemon.terminals.close_unseen(&claim).await;
        return Err(e);
    }
    claim.set_unseen(false);
    // One just opened has nothing to redraw, unless its program has
    // written something already.
    let (client, mut frames) = terminal.attach_as(size, (!created).then_some(history), viewer.from, viewer.sizes);
    // Ends when the terminal does, and the other end hears it from the
    // close.
    let writer = tokio::spawn(async move {
        while let Some(frame) = frames.recv().await {
            if write.write_all(&frame).await.is_err() {
                break;
            }
        }
    });
    let taken = take_frames(&mut read, &terminal, client).await;
    terminal.detach(client);
    writer.abort();
    taken
}

/// Passes on what's typed at connection `client` of `terminal`, and its
/// size, until it closes or sends what isn't a frame.
async fn take_frames(
    read: &mut BufReader<tokio::net::unix::OwnedReadHalf>,
    terminal: &Handle,
    client: u64,
) -> Result<()> {
    let mut header = [0u8; 5];
    while read.read_exact(&mut header).await.is_ok() {
        let mut payload = vec![0; terminals::frame_length(&header)?];
        if read.read_exact(&mut payload).await.is_err() {
            break;
        }
        match header[0] {
            // Nothing more is read until there's room for it.
            terminals::INPUT => terminal.input(client, payload).await,
            terminals::RESIZE => {
                if let Some(size) = Size::from_bytes(&payload) {
                    terminal.resize(client, size);
                }
            }
            _ => {}
        }
    }
    Ok(())
}

/// Refuses to show `terminal`, which is there already by the id `id`, in
/// the terminal the request comes `from` when that's the same one, or one of
/// another workspace. A Host view's shows any, as a terminal outside Insulr
/// does: that's where a person attaches one.
fn may_attach(from: &Caller, id: &str, terminal: &Handle) -> Result<()> {
    match from {
        // Shown inside itself, a terminal would draw itself again and
        // again, as fast as it can.
        Caller::In { id: here, .. } if here == id && !terminal.has_ended() => {
            Err(refused(code::CONFLICT, format!("this runs in terminal {id}, which can't be shown inside itself")))
        }
        Caller::In { workspace: None, .. } => Ok(()),
        _ => in_its_own(
            from,
            terminal.info().workspace,
            &format!("terminal {id} is"),
            "it attaches to terminals of its own only",
        ),
    }
}

/// Terminal `id`, for a request that comes `from` there to read or type
/// into: a terminal of the workspace of the one it comes from, or any, when
/// it comes from none. It keeps an agent in one workspace from wandering
/// into another's screens, which can show secrets.
async fn reachable(daemon: &Daemon, from: &Caller, id: &str) -> Result<Handle> {
    let target = daemon.terminals.wait_for(id, OPENS_WITHIN).await.ok_or_else(|| missing(daemon, id))?;
    in_its_own(from, target.info().workspace, &format!("terminal {id} is"), "it reads and types only in its own")?;
    Ok(target)
}

/// Refuses a request that comes `from` a terminal of another workspace than
/// `there`, saying that `what` is in that one and `only` what it may do.
/// One that shows the token of a terminal insulrd doesn't know is refused
/// everywhere: it started in a workspace, or a Host view, and there's no
/// telling which.
fn in_its_own(from: &Caller, there: Option<String>, what: &str, only: &str) -> Result<()> {
    let named =
        |workspace: &Option<String>| workspace.as_ref().map_or("the Host view".into(), |w| format!("workspace {w}"));
    let here = match from {
        Caller::Outside => return Ok(()),
        Caller::In { workspace, .. } if *workspace == there => return Ok(()),
        Caller::In { workspace, .. } => format!("this runs in {}: {only}", named(workspace)),
        Caller::Unknown => {
            format!(
                "this was started in a terminal insulrd no longer knows, so there's no telling its workspace: {only}"
            )
        }
    };
    Err(refused(code::OTHER_WORKSPACE, format!("{what} in {}, and {here}", named(&there))))
}

/// `text` as it goes inside a bracketed paste, with nothing in it that ends
/// the paste early: neither the sequence that does, however it's put
/// together, nor a key such as Ctrl+C that the terminal acts on before the
/// program reads it. No control characters are left but tabs and line
/// breaks, as when VTE pastes.
fn inside_paste(text: &str) -> String {
    text.chars().filter(|c| !c.is_control() || matches!(c, '\t' | '\n' | '\r')).collect()
}

/// What came of typing into a terminal as `Request::Send` asks.
struct Sent {
    /// The agent there said it took it.
    taken: bool,
    /// How many turns the agent there had finished, and stopped, as it
    /// was typed.
    turns: u64,
    stops: u64,
}

/// Waits until `until` for the others that wait to type into `terminal`.
async fn turn_to_type(terminal: &Handle, until: Instant) -> Result<tokio::sync::MutexGuard<'_, ()>> {
    tokio::time::timeout_at(until, terminal.waiting.lock()).await.map_err(|_| {
        let id = terminal.info().id;
        refused(code::TIMEOUT, format!("something else still waits to type into terminal {id}"))
    })
}

/// Types `text` into `terminal` as `Request::Send` asks. Says whether the
/// agent there said it took it, which it waits up to `confirm` for.
async fn send_text(
    terminal: &Handle,
    text: String,
    paste: bool,
    when_idle: bool,
    wait: Duration,
    confirm: Option<Duration>,
) -> Result<Sent> {
    if text.len() > LONGEST_SEND {
        let message = format!("{} bytes is too much to send at once: {LONGEST_SEND} at most", text.len());
        return Err(refused(code::TOO_LARGE, message));
    }
    let gone = || refused(code::ENDED, format!("terminal {} has ended", terminal.info().id));
    // Keeps back the others that wait for the agent, and not what's typed
    // at once, as Escape is to stop it.
    let until = Instant::now() + wait.min(LONGEST_WAIT);
    let id = terminal.info().id;
    let _turn = match when_idle {
        true => Some(turn_to_type(terminal, until).await?),
        false => None,
    };
    let no_agent = || refused(code::NO_AGENT, format!("no agent runs in terminal {id}: its shell is at its prompt"));
    let (typing, peek) = loop {
        // Nothing else types between this look and what's typed after it.
        let typing = terminal.sending.clone().lock_owned().await;
        let peek = terminal.peek().await.ok_or_else(gone)?;
        if when_idle && peek.shell_waits {
            return Err(no_agent());
        }
        let working = peek.state.as_deref().filter(|state| !matches!(*state, "done" | "idle"));
        if !when_idle || (working.is_none() && !peek.busy) {
            break (typing, peek);
        }
        if Instant::now() >= until {
            return Err(match working {
                Some(state @ "blocked") => {
                    refused(code::BLOCKED, format!("the agent in terminal {id} is still {state}"))
                }
                Some(state) => refused(code::TIMEOUT, format!("the agent in terminal {id} is still {state}")),
                None => {
                    refused(code::TIMEOUT, format!("someone has typed at the prompt in terminal {id} and not sent it"))
                }
            });
        }
        drop(typing);
        tokio::time::sleep(LOOK_AGAIN).await;
    };
    let bytes = if paste || when_idle {
        if peek.bracketed { format!("\x1b[200~{}\x1b[201~", inside_paste(&text)) } else { text }
    } else {
        text.replace("\r\n", "\r").replace('\n', "\r")
    };
    terminal.type_bytes(bytes.into_bytes());
    let untaken = Sent { taken: false, turns: peek.turns, stops: peek.stops };
    if !when_idle {
        return Ok(untaken);
    }
    // In a task of its own: Enter follows even when what asked goes now.
    let there = terminal.clone();
    let entered = tokio::spawn(async move {
        tokio::time::sleep(PASTE_LANDS).await;
        there.type_bytes(b"\r".to_vec());
        drop(typing);
    });
    entered.await?;
    let confirm = match confirm {
        Some(confirm) => confirm.min(LONGEST_WAIT),
        None if peek.state.is_some() => TAKES_WITHIN,
        None => return Ok(untaken),
    };
    if confirm.is_zero() {
        return Ok(untaken);
    }
    // Taken once it says it's at work, waits on a person or failed, or has
    // stopped a turn since: a quick one may be over before it's looked at.
    let until = Instant::now() + confirm;
    loop {
        tokio::time::sleep(LOOK_AGAIN).await;
        let now = terminal.peek().await.ok_or_else(gone)?;
        if now.state.as_deref().is_some_and(|state| !matches!(state, "done" | "idle")) || now.stops > peek.stops {
            return Ok(Sent { taken: true, turns: peek.turns, stops: peek.stops });
        }
        if now.shell_waits {
            let message = format!("the agent in terminal {id} was sent it, and its shell is at its prompt again");
            return Err(refused(code::NOT_TAKEN, message));
        }
        if Instant::now() >= until {
            let message = format!(
                "the agent in terminal {id} was sent it, and didn't say it was working within {} seconds",
                confirm.as_secs_f64()
            );
            return Err(refused(code::NOT_TAKEN, message));
        }
    }
}

/// Waits until `until` for the shell in `terminal` to wait at its prompt,
/// and gives what it peeked then. With `typing`, for something to be typed
/// there: it waits for nobody to be typing there too, and refuses at once
/// while an agent says what it's doing there. A shell that has never
/// marked its prompt is refused once it has written something and then
/// nothing for `UNMARKED_AFTER`, as it then waits at a prompt it doesn't
/// mark.
async fn at_prompt(terminal: &Handle, until: Instant, typing: bool) -> Result<Peek> {
    let id = terminal.info().id;
    let gone = || refused(code::ENDED, format!("terminal {id} has ended"));
    // The revision it last saw, and since when.
    let mut quiet = (0, Instant::now());
    loop {
        let peek = terminal.peek().await.ok_or_else(gone)?;
        if peek.shell_waits && !(typing && peek.busy) {
            return Ok(peek);
        }
        if typing && !peek.shell_waits && peek.state.is_some() {
            let message =
                format!("an agent runs in terminal {id}, rather than its shell at its prompt: use --when-idle for it");
            return Err(refused(code::NO_PROMPT, message));
        }
        if peek.revision != quiet.0 {
            quiet = (peek.revision, Instant::now());
        }
        if !peek.marks.any && peek.revision > 0 && quiet.1.elapsed() >= UNMARKED_AFTER {
            let message = match peek.state {
                Some(_) => format!("an agent runs in terminal {id}, with no shell there that marks its prompt"),
                None => format!(
                    "the shell in terminal {id} doesn't mark its prompt (OSC 133), so insulrd can't tell where a \
                     command starts and ends: turn on Shell integration in Insulr's preferences, or have the shell \
                     load vte.sh"
                ),
            };
            return Err(refused(code::NO_PROMPT, message));
        }
        if Instant::now() >= until {
            let message = match peek.shell_waits {
                true => format!("someone has typed at the prompt in terminal {id} and not sent it"),
                false => format!("the shell in terminal {id} wasn't at its prompt in time"),
            };
            return Err(refused(code::TIMEOUT, message));
        }
        tokio::time::sleep(LOOK_AGAIN.min(until.saturating_duration_since(Instant::now()))).await;
    }
}

/// Types command line `text` at the prompt of `terminal`'s shell, as
/// `Request::Run` asks, and waits until `until` for the command to end.
async fn run_command(terminal: &Handle, text: String, until: Instant) -> Result<Reply> {
    let id = terminal.info().id;
    let gone = || refused(code::ENDED, format!("terminal {id} has ended"));
    let text = text.trim_end_matches(['\r', '\n']).to_string();
    if text.trim().is_empty() {
        return Err(refused(code::BAD_REQUEST, "there's no command to run"));
    }
    if text.contains(['\r', '\n']) {
        let message = "a command line to wait for can't have a line break in it: join its commands with ; or &&";
        return Err(refused(code::BAD_REQUEST, message));
    }
    if text.len() > LONGEST_SEND {
        let message = format!("{} bytes is too much to send at once: {LONGEST_SEND} at most", text.len());
        return Err(refused(code::TOO_LARGE, message));
    }
    let before = {
        // Only until it's typed: what the command asks for may be typed
        // while it runs.
        let _turn = turn_to_type(terminal, until).await?;
        loop {
            at_prompt(terminal, until, true).await?;
            let _typing = terminal.sending.lock().await;
            // Something else may have been typed there since.
            let before = terminal.peek().await.ok_or_else(gone)?;
            if before.shell_waits && !before.busy {
                terminal.type_bytes(format!("{text}\r").into_bytes());
                break before.marks;
            }
        }
    };
    // The first command to start from now is the one typed.
    let ours = before.started + 1;
    // Since when it has looked to have ended.
    let mut ended_at = None;
    loop {
        tokio::time::sleep(LOOK_AGAIN_RUN).await;
        let marks = terminal.peek().await.ok_or_else(gone)?.marks;
        let started = marks.started >= ours;
        let (ended, status) = match started {
            true => (marks.ended >= ours, finished_status(&marks).filter(|_| marks.ended == ours)),
            // Back at its prompt without a command starting: the line
            // wasn't one the shell could run, or it doesn't mark where a
            // command's output starts. A line editor that draws its prompt
            // again as Enter is pressed marks it too, before the command
            // starts, which a moment tells apart.
            false => (
                marks.prompts > before.prompts,
                marks.said.filter(|_| marks.statuses > before.statuses).map(|said| (said, true)),
            ),
        };
        if !ended {
            ended_at = None;
        } else {
            let at = *ended_at.get_or_insert_with(Instant::now);
            if (started && status.is_some_and(|(_, sure)| sure)) || at.elapsed() >= STATUS_WITHIN {
                let status = status.map(|(status, _)| status);
                let (shown, _) = terminal.read(0, true, false, None, Duration::ZERO).await.ok_or_else(gone)?;
                let (text, command) = match started {
                    true => (shown.text, shown.command.filter(|line| !line.is_empty()).or(Some(text))),
                    false => (String::new(), Some(text)),
                };
                return Ok(Reply::Ran { text, command, status, state: None });
            }
        }
        if Instant::now() >= until {
            return Err(refused(code::TIMEOUT, format!("the command in terminal {id} hadn't ended in time")));
        }
    }
}

/// The exit status the last command to end had, as `marks` say it, and
/// whether it's sure: a D mark's, or what vte.sh's hook said from a shell
/// that sends no D mark. What the hook said from one that does is taken
/// only once its D mark hasn't come in time.
fn finished_status(marks: &crate::screen::Marks) -> Option<(i32, bool)> {
    match (marks.status, marks.postexec) {
        (Some(status), _) => Some((status, true)),
        (None, Some(status)) => Some((status, marks.statuses == 0)),
        (None, None) => None,
    }
}

/// Sends `text` to the agent in `terminal` once it's idle, as `Request::Run`
/// asks with `when_idle`, and waits until `until` for it to end the turn
/// that starts.
async fn run_turn(terminal: &Handle, text: String, until: Instant, confirm: Option<Duration>) -> Result<Reply> {
    let id = terminal.info().id;
    let gone = || refused(code::ENDED, format!("terminal {id} has ended"));
    let before = terminal.peek().await.ok_or_else(gone)?;
    if before.state.is_none() && !before.shell_waits {
        let message = format!(
            "nothing in terminal {id} says what it's doing, as an agent's hooks do, so the end of its turn can't be \
             told: send it without --wait"
        );
        return Err(refused(code::FAILED, message));
    }
    let wait = until.saturating_duration_since(Instant::now());
    let sent = send_text(terminal, text, false, true, wait, confirm).await?;
    loop {
        let now = terminal.peek().await.ok_or_else(gone)?;
        let state = now.state.as_deref();
        // What it said as the turn ended, finished or stopped short, as
        // its pane may show something else: idle once someone has seen
        // it, or done for an earlier turn nobody has.
        let ended = if state == Some(agents::ERROR) {
            Some(agents::ERROR)
        } else if now.turns > sent.turns {
            Some(agents::DONE)
        } else if now.stops > sent.stops {
            Some(agents::IDLE)
        } else {
            None
        };
        if let Some(ended) = ended {
            let state = terminal.info().state.map(|state| AgentState { state: ended.to_string(), ..state });
            return Ok(Reply::Ran { text: String::new(), command: None, status: None, state });
        }
        if state == Some(agents::BLOCKED) {
            return Err(refused(code::BLOCKED, format!("the agent in terminal {id} waits on a person")));
        }
        if now.shell_waits {
            let message =
                format!("the agent in terminal {id} went before it ended its turn: its shell is at its prompt");
            return Err(refused(code::NO_AGENT, message));
        }
        if Instant::now() >= until {
            return Err(refused(code::TIMEOUT, format!("the agent in terminal {id} hadn't ended its turn in time")));
        }
        tokio::time::sleep(LOOK_AGAIN).await;
    }
}

async fn handle(daemon: &Arc<Daemon>, request: Request, from: &Caller) -> Result<Reply> {
    match request {
        Request::Status => return Ok(Reply::Status(Box::new(daemon.status()))),
        Request::Hello => {
            let requests = api::REQUESTS.iter().map(|op| op.to_string()).collect();
            let panicked = crate::PANIC.get().cloned();
            return Ok(Reply::Hello { version: env!("CARGO_PKG_VERSION").into(), requests, panicked });
        }
        Request::Read { id, history, last_command, after, wait_ms, colored } => {
            let terminal = reachable(daemon, from, &id).await?;
            let wait = Duration::from_millis(wait_ms).min(LONGEST_WAIT);
            let (shown, changed) = terminal
                .read(history, last_command, colored, after, wait)
                .await
                .ok_or_else(|| refused(code::ENDED, format!("terminal {id} has ended")))?;
            let size = colored.then(|| terminal.info().size);
            let (revision, text, command) = (shown.revision, shown.text, shown.command);
            return Ok(Reply::Screen { revision, text, changed, size, command });
        }
        Request::Send { id, text, paste, when_idle, wait_ms, confirm_ms } => {
            let terminal = reachable(daemon, from, &id).await?;
            let (wait, confirm) = (Duration::from_millis(wait_ms), confirm_ms.map(Duration::from_millis));
            if send_text(&terminal, text, paste, when_idle, wait, confirm).await?.taken {
                return Ok(Reply::Taken);
            }
        }
        Request::Run { id, text, when_idle, wait_ms, confirm_ms } => {
            let terminal = reachable(daemon, from, &id).await?;
            let until = Instant::now() + Duration::from_millis(wait_ms).min(LONGEST_RUN);
            let confirm = confirm_ms.map(Duration::from_millis);
            return match when_idle {
                true => run_turn(&terminal, text, until, confirm).await,
                false => run_command(&terminal, text, until).await,
            };
        }
        Request::WaitPrompt { id, wait_ms } => {
            let terminal = reachable(daemon, from, &id).await?;
            let until = Instant::now() + Duration::from_millis(wait_ms).min(LONGEST_RUN);
            at_prompt(&terminal, until, false).await?;
        }
        Request::Keys { id, keys } => {
            if keys.len() > MOST_KEYS {
                let message = format!("{} keys is too many to press at once: {MOST_KEYS} at most", keys.len());
                return Err(refused(code::TOO_LARGE, message));
            }
            let keys = keys.iter().map(|key| insulr_core::keys::parse(key)).collect::<Result<Vec<_>, _>>();
            let keys = keys.map_err(|e| refused(code::BAD_REQUEST, e))?;
            let terminal = reachable(daemon, from, &id).await?;
            // After what's being sent there already.
            let _turn = terminal.sending.lock().await;
            if !terminal.press(keys).await {
                return Err(refused(code::ENDED, format!("terminal {id} has ended")));
            }
        }
        Request::Report { id, data } => {
            let terminal = match id {
                Some(id) => daemon.terminals.get(&id).ok_or_else(|| no_terminal(&id))?,
                None => match from {
                    Caller::In { id, .. } => reachable(daemon, from, id).await?,
                    _ => return Err(refused(code::NOT_FOUND, "this doesn't run in a terminal insulrd keeps")),
                },
            };
            let report = Report::parse(data.as_bytes())
                .ok_or_else(|| refused(code::BAD_REQUEST, format!("{data:?} isn't a report")))?;
            terminal.report(report);
        }
        Request::Seen { id } => {
            daemon.terminals.get(&id).ok_or_else(|| no_terminal(&id))?.seen();
        }
        Request::Log { id, on, path } => {
            let terminal = reachable(daemon, from, &id).await?;
            let path = match path {
                Some(path) if path.is_relative() => {
                    return Err(refused(code::BAD_REQUEST, format!("{} isn't a full path", path.display())));
                }
                Some(path) => path,
                None => terminals::logs_dir().join(format!("{id}.log")),
            };
            let path = terminal.log(on.then_some(path)).await?;
            return Ok(Reply::Log { path });
        }
        Request::Copied { id } => {
            let terminal = reachable(daemon, from, &id).await?;
            return Ok(Reply::Copied { copy: terminal.copied().await });
        }
        Request::TakeSize { id, connection } => reachable(daemon, from, &id).await?.take_size(connection),
        Request::LastLines { id, lines } => {
            let terminal = reachable(daemon, from, &id).await?;
            let shown = terminal.last_lines(lines).await;
            let (text, directory) = shown.ok_or_else(|| refused(code::ENDED, format!("terminal {id} has ended")))?;
            return Ok(Reply::LastLines { text, directory });
        }
        Request::DropTyped { id } => reachable(daemon, from, &id).await?.drop_typed(),
        Request::Subscribe { .. }
        | Request::Attach { .. }
        | Request::Ask { .. }
        | Request::Answer { .. }
        | Request::Link { .. }
        | Request::WatchWindows { .. }
        | Request::ReadLines { .. } => {
            unreachable!()
        }
        Request::Emit { events: told } => {
            if told.len() > TOLD_AT_ONCE {
                let message = format!("{} events at once is too many: {TOLD_AT_ONCE} at most", told.len());
                return Err(refused(code::TOO_LARGE, message));
            }
            // Checked first, so that all are kept or none.
            let mut kinds = Vec::new();
            for event in &told {
                let kind = events::app_kind(&event.kind).ok_or_else(|| {
                    refused(code::BAD_REQUEST, format!("{} isn't an event the app tells of", event.kind))
                })?;
                if let Some(terminal) = event.terminal.as_deref().filter(|id| !terminals::valid_id(id)) {
                    return Err(refused(code::BAD_REQUEST, format!("{terminal:?} isn't a terminal's id")));
                }
                if let Some(workspace) = &event.workspace {
                    Workspace::validate_key(workspace).map_err(bad)?;
                }
                let length = serde_json::to_vec(&event.fields)?.len();
                if length > TOLD_AT_MOST {
                    let message = format!("an event of {length} bytes is too long: {TOLD_AT_MOST} at most");
                    return Err(refused(code::TOO_LARGE, message));
                }
                kinds.push(kind);
            }
            for (kind, event) in kinds.into_iter().zip(told) {
                let fields = Value::Object(event.fields);
                daemon.events.tell(kind, event.terminal.as_deref(), event.workspace.as_deref(), fields);
            }
        }
        Request::Windows { app } => {
            let document = daemon.shown.get(&app)?;
            return Ok(Reply::Windows { revision: document.revision, windows: document.windows.clone() });
        }
        Request::PutWindows { app, base, windows } => {
            let revision = daemon.shown.put(&app, base, windows)?;
            tracing::debug!("windows: {app} put revision {revision}");
            return Ok(Reply::Windows { revision, windows: Value::Null });
        }
        Request::Process { id } => {
            let terminal = reachable(daemon, from, &id).await?;
            let process =
                terminal.process().await.ok_or_else(|| refused(code::ENDED, format!("terminal {id} has ended")))?;
            return Ok(Reply::Process(Box::new(process)));
        }
        Request::Apps => return Ok(Reply::Apps { apps: insulr_core::apps::list() }),
        Request::CloseApp { id } => {
            let app = insulr_core::apps::get(&id)
                .ok_or_else(|| refused(code::NOT_FOUND, format!("there's no kept program {id}")))?;
            insulr_core::apps::close(&app)?;
        }
        Request::Terminals => return Ok(Reply::Terminals { terminals: daemon.terminals.list() }),
        Request::Terminal { id, wait_ms } => {
            // No longer than a caller would sensibly wait.
            let wait = Duration::from_millis(wait_ms.min(60_000));
            let terminal = daemon.terminals.wait_for(&id, wait).await.ok_or_else(|| missing(daemon, &id))?;
            return Ok(Reply::Terminals { terminals: vec![terminal.listed()] });
        }
        Request::CloseTerminal { id } => daemon.terminals.close(&id)?,
        Request::NotKept { id } => {
            if !terminals::valid_id(&id) {
                return Err(refused(code::BAD_REQUEST, format!("{id:?} isn't a terminal's id")));
            }
            daemon.terminals.not_kept(&id).await;
        }
        Request::Create { name, directory, profile, environment, connection } => {
            let profile = profile.unwrap_or_else(|| DEFAULT_PROFILE.into());
            create(daemon, name, profile, directory, environment, connection).await?;
        }
        Request::Remove { name, purge, close } => {
            Workspace::validate_key(&name).map_err(bad)?;
            remove(daemon, &name, purge, close).await?;
        }
        Request::CreateProfile { name } => {
            let id = daemon.with_world(|w| -> Result<String> {
                unique_name(w, &name, None)?;
                let taken: Vec<&str> = w.profiles.keys().map(String::as_str).collect();
                let profile = Profile::new(&name, &taken)?;
                profile.save()?;
                let id = profile.id.clone();
                w.profiles.insert(id.clone(), profile);
                Ok(id)
            })?;
            daemon.changed();
            return Ok(Reply::Profile { id });
        }
        Request::RenameProfile { id, name } => {
            Profile::validate_name(&name).map_err(bad)?;
            daemon.with_world(|w| unique_name(w, &name, Some(&id)))?;
            edit_profile(daemon, &id, |p| p.name = name.trim().to_string())?;
            daemon.changed();
        }
        Request::RemoveProfile { id, close } => {
            Profile::validate_id(&id).map_err(bad)?;
            remove_profile(daemon, &id, close).await?;
        }
        Request::RenameWorkspace { name, new_name, close } => {
            Workspace::validate_key(&name).map_err(bad)?;
            let new_name = new_name.trim();
            Workspace::validate_name(new_name).map_err(bad)?;
            let (profile, _) = Workspace::parse_key(&name);
            rekey(daemon, &name, &Workspace::key(profile, new_name), None, close).await?;
        }
        Request::SetWorkspaceProfile { name, profile, close } => {
            Workspace::validate_key(&name).map_err(bad)?;
            daemon.with_world(|w| has_profile(w, &profile))?;
            let to = Workspace::key(&profile, Workspace::short(&name));
            rekey(daemon, &name, &to, Some(&profile), close).await?;
        }
        Request::SetEnvironment { name, environment: defs } => {
            Workspace::validate_key(&name).map_err(bad)?;
            secrets::validate(&defs).map_err(bad)?;
            let stored = daemon.secrets.stored(&name, &defs).await;
            daemon.with_world(|w| -> Result<()> {
                let p = w
                    .workspaces
                    .get_mut(&name)
                    .ok_or_else(|| refused(code::NOT_FOUND, format!("no workspace named {name}")))?;
                let mut changed = p.workspace.clone();
                changed.environment = defs;
                changed.save()?;
                p.workspace = changed;
                p.stored_secrets = stored;
                Ok(())
            })?;
            daemon.workspace_changed(&name);
        }
        Request::SetDirectory { name, directory } => {
            Workspace::validate_key(&name).map_err(bad)?;
            let directory = Workspace::tidy_directory(directory).map_err(bad)?;
            daemon.with_world(|w| -> Result<()> {
                let p = w
                    .workspaces
                    .get_mut(&name)
                    .ok_or_else(|| refused(code::NOT_FOUND, format!("no workspace named {name}")))?;
                let mut changed = p.workspace.clone();
                changed.directory = directory;
                changed.save()?;
                p.workspace = changed;
                Ok(())
            })?;
            daemon.workspace_changed(&name);
        }
        Request::SetConnection { name, connection } => {
            Workspace::validate_key(&name).map_err(bad)?;
            let connection = Workspace::tidy_connection(connection).map_err(bad)?;
            daemon.with_world(|w| -> Result<()> {
                let p = w
                    .workspaces
                    .get_mut(&name)
                    .ok_or_else(|| refused(code::NOT_FOUND, format!("no workspace named {name}")))?;
                let mut changed = p.workspace.clone();
                changed.connection = connection;
                changed.save()?;
                p.workspace = changed;
                Ok(())
            })?;
            daemon.workspace_changed(&name);
        }
        Request::SetSecretValue { name, secret, value } => {
            Workspace::validate_key(&name).map_err(bad)?;
            let defs = daemon
                .with_workspace(&name, |p| p.workspace.environment.clone())
                .ok_or_else(|| refused(code::NOT_FOUND, format!("no workspace named {name}")))?;
            // A value is stored for a secret, and deleted whatever the name
            // is now, as once a variable has gone or become plain text.
            if value.is_some() {
                let Some(def) = defs.iter().find(|d| d.name == secret) else {
                    return Err(refused(code::NOT_FOUND, format!("{name} has no variable {secret}")));
                };
                if def.source != EnvSource::Secret {
                    return Err(refused(
                        code::CONFLICT,
                        format!("{secret} isn't a secret, so its value isn't stored apart from its definition"),
                    ));
                }
            }
            daemon.secrets.set(&name, &secret, value.as_deref()).await?;
            let stored = daemon.secrets.stored(&name, &defs).await;
            daemon.with_workspace(&name, |p| p.stored_secrets = stored);
            daemon.workspace_changed(&name);
        }
        Request::MoveSecretValues { name, renamed } => {
            Workspace::validate_key(&name).map_err(bad)?;
            let defs = daemon
                .with_workspace(&name, |p| p.workspace.environment.clone())
                .ok_or_else(|| refused(code::NOT_FOUND, format!("no workspace named {name}")))?;
            for new in renamed.values() {
                if !defs.iter().any(|d| d.name == *new && d.source == EnvSource::Secret) {
                    return Err(refused(code::NOT_FOUND, format!("{name} has no secret {new}")));
                }
            }
            daemon.secrets.renamed(&name, &renamed).await?;
            let stored = daemon.secrets.stored(&name, &defs).await;
            daemon.with_workspace(&name, |p| p.stored_secrets = stored);
            daemon.workspace_changed(&name);
        }
        Request::StageSession { name, env: wanted, dotenv } => {
            Workspace::validate_key(&name).map_err(bad)?;
            let defs = daemon
                .with_workspace(&name, |p| p.workspace.environment.clone())
                .ok_or_else(|| refused(code::NOT_FOUND, format!("no workspace named {name}")))?;
            let names = wanted.unwrap_or_else(|| defs.iter().filter(|d| d.default).map(|d| d.name.clone()).collect());
            if names.is_empty() {
                return Ok(Reply::Session { id: None });
            }
            let vars = daemon.secrets.resolve(&name, &defs, &names).await?;
            let id = session_id();
            let workspace = daemon.with_workspace(&name, |p| p.workspace.clone()).context("workspace disappeared")?;
            session::stage(&workspace, &id, &vars, dotenv.as_deref().filter(|p| !p.trim().is_empty()))?;
            return Ok(Reply::Session { id: Some(id) });
        }
        Request::SecretValue { name, secret } => {
            Workspace::validate_key(&name).map_err(bad)?;
            in_its_own(
                from,
                Some(name.clone()),
                &format!("{secret} is a variable"),
                "it takes secrets only from its own",
            )?;
            let defs = daemon
                .with_workspace(&name, |p| p.workspace.environment.clone())
                .ok_or_else(|| refused(code::NOT_FOUND, format!("no workspace named {name}")))?;
            let mut values = daemon.secrets.resolve(&name, &defs, &[secret]).await?;
            let (_, value) = values.pop().context("no value")?;
            return Ok(Reply::Secret { value });
        }
    }
    Ok(Reply::Ok)
}

/// Changes a profile and saves it.
fn edit_profile(daemon: &Daemon, id: &str, edit: impl FnOnce(&mut Profile)) -> Result<()> {
    daemon.with_world(|w| {
        let profile =
            w.profiles.get_mut(id).ok_or_else(|| refused(code::NOT_FOUND, format!("there's no profile {id}")))?;
        let mut edited = profile.clone();
        edit(&mut edited);
        edited.save()?;
        *profile = edited;
        Ok(())
    })
}

/// Two profiles called the same would be told apart only by their ids.
fn unique_name(w: &World, name: &str, except: Option<&str>) -> Result<()> {
    let name = name.trim();
    let clash = w.profiles.values().any(|p| Some(p.id.as_str()) != except && p.name.eq_ignore_ascii_case(name));
    if clash {
        return Err(refused(code::EXISTS, format!("there's already a profile called {name}")));
    }
    Ok(())
}

/// Unguessable enough to name a file only you can read anyway.
fn session_id() -> String {
    use std::hash::{BuildHasher, Hasher};
    let mut h = std::collections::hash_map::RandomState::new().build_hasher();
    h.write_u128(std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_nanos());
    format!("{:016x}", h.finish())
}

async fn create(
    daemon: &Arc<Daemon>,
    name: String,
    profile: String,
    directory: Option<PathBuf>,
    defs: Vec<EnvVar>,
    connection: Option<Launch>,
) -> Result<()> {
    Workspace::validate_name(&name).map_err(bad)?;
    secrets::validate(&defs).map_err(bad)?;
    let connection = Workspace::tidy_connection(connection).map_err(bad)?;
    let directory = Workspace::tidy_directory(directory).map_err(bad)?;
    // Its key has its profile in it, outside the default profile.
    let name = Workspace::key(&profile, &name);
    let _held = daemon.keys.hold(&[&name]).await;
    daemon.with_world(|w| has_profile(w, &profile))?;
    // Values a workspace of this name left behind count as stored.
    let stored = daemon.secrets.stored(&name, &defs).await;
    daemon.with_world(|w| -> Result<()> {
        // It may have been deleted meanwhile.
        has_profile(w, &profile)?;
        if w.workspaces.contains_key(&name) {
            return Err(refused(code::EXISTS, format!("workspace {name} already exists")));
        }
        let workspace = Workspace { name: name.clone(), profile, directory, environment: defs, connection };
        workspace.save()?;
        w.workspaces.insert(name.clone(), WorkspaceRt { workspace, stored_secrets: stored });
        Ok(())
    })?;
    daemon.changed();
    daemon.events.tell(events::WORKSPACE_CREATED, None, Some(&name), Value::Null);
    Ok(())
}

fn has_profile(w: &World, id: &str) -> Result<()> {
    match w.profiles.contains_key(id) {
        true => Ok(()),
        false => Err(refused(code::NOT_FOUND, format!("there's no profile {id}"))),
    }
}

/// Gives the workspace with key `from` the key `to`, in profile `profile`
/// if given, as renaming it or moving it to another profile does: its
/// file, then what's kept under its key, its stored secrets, its browser
/// data and the application profiles and editor data the app keeps for it
/// (`<name>` and `<name>-2` and on in each of `apps/`), each where nothing's
/// in the way. What's open in it runs under its old key, so that closes,
/// and it's refused while anything is unless `close` says that's meant.
pub async fn rekey(daemon: &Arc<Daemon>, from: &str, to: &str, profile: Option<&str>, close: bool) -> Result<()> {
    Workspace::validate_key(to).map_err(bad)?;
    let _held = daemon.keys.hold(&[from, to]).await;
    let free = |w: &World| match w.workspaces.contains_key(from) {
        true if from != to && w.workspaces.contains_key(to) => {
            Err(refused(code::EXISTS, format!("there's already a workspace called {}", Workspace::short(to))))
        }
        true => Ok(()),
        false => Err(no_workspace(from)),
    };
    let mut open = None;
    if from != to {
        daemon.with_world(|w| free(w))?;
        open = Some(may_close(daemon, from, Workspace::short(from), close).await?);
    }
    let names = daemon.with_world(|w| -> Result<Vec<String>> {
        // Another request may have come first.
        free(w)?;
        if let Some(profile) = profile {
            has_profile(w, profile)?;
        }
        let p = w.workspaces.get_mut(from).ok_or_else(|| no_workspace(from))?;
        // A newer Insulr may have written its file since it was read.
        Workspace::not_newer(from)?;
        let mut moved = p.workspace.clone();
        moved.name = to.to_string();
        if let Some(profile) = profile {
            moved.profile = profile.to_string();
        }
        moved.save()?;
        if from != to {
            Workspace::move_kept_copies(from, to);
            if let Err(e) = Workspace::delete(from) {
                Workspace::move_kept_copies(to, from);
                let _ = Workspace::delete(to);
                return Err(e);
            }
        }
        let mut rt = w.workspaces.remove(from).expect("it was there");
        rt.workspace = moved;
        let names = rt.workspace.environment.iter().map(|d| d.name.clone()).collect();
        w.workspaces.insert(to.to_string(), rt);
        Ok(names)
    })?;
    daemon.changed();
    let renamed = if from == to { Value::Null } else { json!({ "renamed_from": from }) };
    daemon.events.tell(events::WORKSPACE_CHANGED, None, Some(to), renamed);
    let Some(open) = open else { return Ok(()) };
    open.close(daemon, from);
    let ((from_base, from_name), (to_base, to_name)) = (paths::workspace_data(from), paths::workspace_data(to));
    let mut moves = vec![
        (paths::browser_dir(from), paths::browser_dir(to)),
        (paths::startup_layout(from), paths::startup_layout(to)),
    ];
    if let Ok(programs) = fs::read_dir(from_base.join("apps")) {
        for program in programs.flatten() {
            let Ok(dirs) = fs::read_dir(program.path()) else { continue };
            for dir in dirs.flatten() {
                let file_name = dir.file_name().to_string_lossy().into_owned();
                let suffix = match file_name.strip_prefix(from_name) {
                    Some("") => "",
                    Some(rest) if rest.strip_prefix('-').is_some_and(|n| n.parse::<u32>().is_ok()) => rest,
                    _ => continue,
                };
                let into = to_base.join("apps").join(program.file_name()).join(format!("{to_name}{suffix}"));
                moves.push((dir.path(), into));
            }
        }
    }
    // One that can't move keeps none of the others back, as the workspace
    // has its new name. The secrets come last: the keyring may have to be
    // unlocked first.
    let mut moved: Vec<Result<()>> = moves.iter().map(|(from, into)| move_kept(from, into)).collect();
    moved.push(daemon.secrets.rename(from, to, &names).await);
    all(moved).with_context(|| format!("{from} is {to} now, but not all that was kept for it moved"))
}

/// Moves `from` to `into`, unless something's there.
fn move_kept(from: &Path, into: &Path) -> Result<()> {
    if !from.exists() || into.exists() {
        return Ok(());
    }
    if let Some(dir) = into.parent() {
        fs::create_dir_all(dir).with_context(|| format!("making {}", dir.display()))?;
    }
    fs::rename(from, into).with_context(|| format!("moving {} to {}", from.display(), into.display()))
}

/// Whether all of `done` went well, or else what went wrong with each that
/// didn't.
fn all(done: Vec<Result<()>>) -> Result<()> {
    let failed: Vec<String> = done.into_iter().filter_map(Result::err).map(|e| format!("{e:#}")).collect();
    if failed.is_empty() { Ok(()) } else { Err(anyhow::Error::msg(failed.join("; "))) }
}

fn no_workspace(name: &str) -> anyhow::Error {
    refused(code::NOT_FOUND, format!("no workspace named {name}"))
}

/// What's open in the view with key `view`, a workspace's or a profile's Host
/// view, which is about to close with it. Refused while anything is, unless
/// `close` says that's meant: `called` is what the refusal calls the view.
async fn may_close(daemon: &Arc<Daemon>, view: &str, called: &str, close: bool) -> Result<InWorkspace> {
    let open = InWorkspace::of(daemon, view).await;
    match open.listed() {
        Some(listed) if !close => Err(refused(code::OPEN, format!("close what's open in {called} first: {listed}"))),
        _ => Ok(open),
    }
}

/// The name of profile `id`, which can be deleted: it isn't the default
/// one, and has no workspaces.
fn deletable(world: &World, id: &str) -> Result<String> {
    if id == DEFAULT_PROFILE {
        return Err(refused(code::CONFLICT, "the default profile can't be deleted"));
    }
    let Some(profile) = world.profiles.get(id) else {
        return Err(refused(code::NOT_FOUND, format!("there's no profile {id}")));
    };
    let left: Vec<&str> =
        world.workspaces.values().filter(|p| p.workspace.profile == id).map(|p| p.workspace.name.as_str()).collect();
    if !left.is_empty() {
        let message = format!("move or delete its workspaces first: {}", left.join(", "));
        return Err(refused(code::CONFLICT, message));
    }
    Ok(profile.name.clone())
}

async fn remove_profile(daemon: &Arc<Daemon>, id: &str, close: bool) -> Result<()> {
    let name = daemon.with_world(|w| deletable(w, id))?;
    let view = in_workspace::host_view(id);
    let open = may_close(daemon, &view, &format!("the Host view of {name}"), close).await?;
    let removed = daemon.with_world(|w| -> Result<Result<()>> {
        deletable(w, id)?;
        Profile::delete(id)?;
        w.profiles.remove(id);
        // Its Host view's startup layout, and the directory its workspaces'
        // were in.
        let layout = paths::host_startup_layout(id);
        let removed = match layout.exists() {
            true => fs::remove_file(&layout).with_context(|| format!("removing {}", layout.display())),
            false => Ok(()),
        };
        if let Some(dir) = layout.parent() {
            let _ = fs::remove_dir(dir);
        }
        Ok(removed)
    })?;
    open.close(daemon, &view);
    // It's gone, whether or not its layout is.
    daemon.changed();
    removed
}

async fn remove(daemon: &Arc<Daemon>, name: &str, purge: bool, close: bool) -> Result<()> {
    let _held = daemon.keys.hold(&[name]).await;
    if !daemon.with_world(|w| w.workspaces.contains_key(name)) {
        return Err(no_workspace(name));
    }
    let open = may_close(daemon, name, Workspace::short(name), close).await?;
    daemon.with_world(|w| -> Result<()> {
        if !w.workspaces.contains_key(name) {
            return Err(no_workspace(name));
        }
        Workspace::delete(name)?;
        w.workspaces.remove(name);
        Ok(())
    })?;
    open.close(daemon, name);
    let purged = if purge { purge_kept(daemon, name).await } else { Ok(()) };
    // It's gone, whether or not all that was kept for it is.
    daemon.changed();
    daemon.events.tell(events::WORKSPACE_DELETED, None, Some(name), Value::Null);
    purged
}

/// Deletes what's kept under the key of workspace `name`: its stored
/// secrets, its browser data and its startup layout, each whether or not
/// the others could be.
async fn purge_kept(daemon: &Daemon, name: &str) -> Result<()> {
    let mut done = vec![daemon.secrets.forget(name).await];
    let dir = paths::browser_dir(name);
    if dir.exists() {
        done.push(fs::remove_dir_all(&dir).with_context(|| format!("removing {}", dir.display())));
    }
    let layout = paths::startup_layout(name);
    if layout.exists() {
        done.push(fs::remove_file(&layout).with_context(|| format!("removing {}", layout.display())));
    }
    all(done)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::alone::alone;
    use insulr_core::Config;
    use insulr_core::events::{Cursor, Event, Told};
    use tokio::io::Lines;
    use tokio::net::UnixStream;
    use tokio::net::unix::OwnedReadHalf;

    fn daemon() -> Arc<Daemon> {
        Daemon::new(Config::default(), Vec::new(), Vec::new())
    }

    /// What an insulrd that couldn't read its configuration answers on a
    /// connection, a line for each of `requests`.
    async fn answers_unread(requests: &[Request]) -> Vec<Reply> {
        let daemon = daemon();
        daemon.unread.set("/c/workspaces/app1.toml, line 3: unknown field `directry`".into()).unwrap();
        let (ours, theirs) = UnixStream::pair().unwrap();
        let (read, write) = theirs.into_split();
        tokio::spawn(async move { connection(daemon, BufReader::new(read), write).await });
        let (read, mut write) = ours.into_split();
        let mut lines = BufReader::new(read).lines();
        let mut replies = Vec::new();
        for request in requests {
            let mut line = serde_json::to_vec(request).unwrap();
            line.push(b'\n');
            write.write_all(&line).await.unwrap();
            replies.push(serde_json::from_str(&lines.next_line().await.unwrap().unwrap()).unwrap());
        }
        replies
    }

    #[tokio::test]
    async fn without_its_configuration_it_keeps_the_terminals_alone() {
        let open = Open {
            argv: vec!["/bin/true".into()],
            cwd: None,
            env: Vec::new(),
            meta: "{}".into(),
            history: None,
            workspace: None,
            leave_running: false,
            login: false,
            take: Vec::new(),
        };
        let attach = |open: Option<Open>| Request::Attach {
            id: "t1".into(),
            size: Size::default(),
            history: false,
            open,
            from: None,
            sizes: false,
        };
        let replies = answers_unread(&[
            Request::Status,
            Request::Terminals,
            Request::Subscribe { events: None },
            attach(Some(open)),
        ])
        .await;
        let refused = |reply: &Reply| match reply {
            Reply::Error { message, code } => {
                assert!(message.contains("can't read /c/workspaces/app1.toml, line 3: unknown field"), "{message}");
                code == code::UNREAD_CONFIG
            }
            _ => false,
        };
        assert!(refused(&replies[0]), "{:?}", replies[0]);
        assert!(matches!(&replies[1], Reply::Terminals { terminals } if terminals.is_empty()), "{:?}", replies[1]);
        assert!(refused(&replies[2]), "{:?}", replies[2]);
        assert!(refused(&replies[3]), "{:?}", replies[3]);
    }

    /// A connection to `daemon`: where its replies arrive, and where
    /// requests go.
    fn connected(daemon: &Arc<Daemon>) -> (Lines<BufReader<OwnedReadHalf>>, OwnedWriteHalf) {
        let (ours, theirs) = UnixStream::pair().unwrap();
        let (read, write) = theirs.into_split();
        let daemon = daemon.clone();
        tokio::spawn(async move { connection(daemon, BufReader::new(read), write).await });
        let (read, write) = ours.into_split();
        (BufReader::new(read).lines(), write)
    }

    async fn says(write: &mut OwnedWriteHalf, request: &Request) {
        let mut line = serde_json::to_vec(request).unwrap();
        line.push(b'\n');
        write.write_all(&line).await.unwrap();
    }

    async fn reply(lines: &mut Lines<BufReader<OwnedReadHalf>>) -> Reply {
        let line = tokio::time::timeout(Duration::from_secs(5), lines.next_line()).await.unwrap().unwrap().unwrap();
        serde_json::from_str(&line).unwrap()
    }

    fn refused_with(reply: &Reply) -> Option<&str> {
        match reply {
            Reply::Error { code, .. } => Some(code.as_str()),
            _ => None,
        }
    }

    #[tokio::test]
    async fn windows_are_kept_as_they_were_put_and_told_to_those_watching() {
        let daemon = daemon();
        let app = "dev.insulr.Insulr.Devel".to_string();
        let windows = || Request::Windows { app: app.clone() };
        let put = |base: u64, windows: Value| Request::PutWindows { app: app.clone(), base, windows };
        let (mut one, mut to_one) = connected(&daemon);
        let (mut other, mut to_other) = connected(&daemon);

        // None yet: an empty document at revision 0.
        says(&mut to_one, &windows()).await;
        let kept = reply(&mut one).await;
        assert!(matches!(&kept, Reply::Windows { revision: 0, windows } if *windows == json!({})), "{kept:?}");

        // One watching has those at once, then each put.
        let (mut watching, to_watching) = connected(&daemon);
        let mut to_watching = to_watching;
        says(&mut to_watching, &Request::WatchWindows { app: app.clone() }).await;
        assert!(matches!(reply(&mut watching).await, Reply::Windows { revision: 0, .. }));

        let first = json!({"version": 1, "windows": [{"id": "w1", "profile": "default", "later": [1, 2]}]});
        says(&mut to_one, &put(0, first.clone())).await;
        let done = reply(&mut one).await;
        assert!(matches!(&done, Reply::Windows { revision: 1, windows: Value::Null }), "{done:?}");
        let told = reply(&mut watching).await;
        assert!(matches!(&told, Reply::Windows { revision: 1, windows } if *windows == first), "{told:?}");

        // The other Insulr, which still has revision 0, is refused, and
        // takes what's kept, whole, before it puts again.
        says(&mut to_other, &put(0, json!({"windows": []}))).await;
        assert_eq!(refused_with(&reply(&mut other).await), Some(code::CONFLICT));
        says(&mut to_other, &windows()).await;
        let kept = reply(&mut other).await;
        assert!(matches!(&kept, Reply::Windows { revision: 1, windows } if *windows == first), "{kept:?}");
        let second = json!({"version": 1, "windows": []});
        says(&mut to_other, &put(1, second.clone())).await;
        assert!(matches!(reply(&mut other).await, Reply::Windows { revision: 2, .. }));
        let told = reply(&mut watching).await;
        assert!(matches!(&told, Reply::Windows { revision: 2, windows } if *windows == second), "{told:?}");

        // What isn't an application id, or a document, is refused.
        says(&mut to_one, &Request::Windows { app: "../session".into() }).await;
        assert_eq!(refused_with(&reply(&mut one).await), Some(code::BAD_REQUEST));
        says(&mut to_one, &Request::PutWindows { app: "dev.insulr/../x".into(), base: 0, windows: json!({}) }).await;
        assert_eq!(refused_with(&reply(&mut one).await), Some(code::BAD_REQUEST));
        says(&mut to_one, &put(2, json!([1, 2]))).await;
        assert_eq!(refused_with(&reply(&mut one).await), Some(code::BAD_REQUEST));
        says(&mut to_one, &put(2, json!({"windows": "x".repeat(crate::shown::LARGEST)}))).await;
        assert_eq!(refused_with(&reply(&mut one).await), Some(code::TOO_LARGE));
        let (mut nobody, mut to_nobody) = connected(&daemon);
        says(&mut to_nobody, &Request::WatchWindows { app: "nobody".into() }).await;
        assert_eq!(refused_with(&reply(&mut nobody).await), Some(code::BAD_REQUEST));
        assert!(nobody.next_line().await.unwrap().is_none());

        // One that stopped watching stops counting, with nothing put to
        // find it gone by.
        drop(to_watching);
        assert!(tokio::time::timeout(Duration::from_secs(5), watching.next_line()).await.unwrap().unwrap().is_none());
    }

    /// An insulrd with workspaces app1 and app2 in a state directory of the
    /// test's own.
    fn with_workspaces() -> Arc<Daemon> {
        let workspace = |name: &str| Workspace {
            name: name.into(),
            profile: DEFAULT_PROFILE.into(),
            directory: None,
            environment: Vec::new(),
            connection: None,
        };
        Daemon::new(Config::default(), Vec::new(), vec![workspace("app1"), workspace("app2")])
    }

    #[tokio::test]
    async fn variables_that_couldnt_be_saved_arent_the_workspaces() {
        alone("api::tests::variables_that_couldnt_be_saved_arent_the_workspaces", async {
            let daemon = with_workspaces();
            let set = |value: &str| {
                let source = EnvSource::Value { value: value.into() };
                Request::SetEnvironment {
                    name: "app1".into(),
                    environment: vec![EnvVar { name: "PORT".into(), source, default: true }],
                }
            };
            let has = || daemon.with_workspace("app1", |p| p.workspace.environment.clone()).unwrap();
            handle(&daemon, set("8000"), &Caller::Outside).await.unwrap();
            let saved = has();
            assert_eq!(Workspace::load_all().unwrap()[0].environment, saved);
            // Its file can't be written where a file has its directory's
            // place.
            fs::remove_dir_all(paths::workspaces_dir()).unwrap();
            fs::write(paths::workspaces_dir(), "").unwrap();
            handle(&daemon, set("9000"), &Caller::Outside).await.unwrap_err();
            assert_eq!(has(), saved);
        })
        .await;
    }

    #[tokio::test]
    async fn a_workspace_made_again_loses_nothing_to_the_one_before() {
        alone("api::tests::a_workspace_made_again_loses_nothing_to_the_one_before", async {
            // Both let go of the key at once, and see to what's kept under
            // it once the keyring has answered.
            let requests = [
                Request::Remove { name: "app1".into(), purge: true, close: true },
                Request::RenameWorkspace { name: "app1".into(), new_name: "billing".into(), close: true },
            ];
            for request in requests {
                let daemon = with_workspaces();
                daemon.with_world(|w| w.workspaces.values().for_each(|p| p.workspace.save().unwrap()));
                let has = |name: &str| daemon.with_world(|w| w.workspaces.contains_key(name));
                let keyring = daemon.secrets.busy.hold(&["app1"]).await;
                let going = tokio::spawn({
                    let daemon = daemon.clone();
                    async move { handle(&daemon, request, &Caller::Outside).await }
                });
                eventually(|| !has("app1")).await;
                let layout = paths::startup_layout("app1");
                let making = tokio::spawn({
                    let (daemon, layout) = (daemon.clone(), layout.clone());
                    let create = Request::Create {
                        name: "app1".into(),
                        directory: None,
                        profile: None,
                        environment: Vec::new(),
                        connection: None,
                    };
                    async move {
                        handle(&daemon, create, &Caller::Outside).await.unwrap();
                        fs::create_dir_all(layout.parent().unwrap()).unwrap();
                        fs::write(layout, "").unwrap();
                    }
                });
                tokio::time::sleep(Duration::from_millis(100)).await;
                drop(keyring);
                going.await.unwrap().unwrap();
                making.await.unwrap();
                assert!(has("app1") && layout.exists());
            }
        })
        .await;
    }

    /// A file with something in it at `path`, in directories made for it.
    fn put(path: &Path) {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, "{}").unwrap();
    }

    #[tokio::test]
    async fn what_cant_follow_a_workspace_leaves_the_rest_to() {
        alone("api::tests::what_cant_follow_a_workspace_leaves_the_rest_to", async {
            let daemon = with_workspaces();
            daemon.with_world(|w| w.workspaces.values().for_each(|p| p.workspace.save().unwrap()));
            let secrets = |name: &str| paths::data_dir().join("secrets").join(format!("{name}.json"));
            let kept = |name: &str| {
                let (data, called) = paths::workspace_data(name);
                let app = data.join("apps/firefox").join(called).join("prefs.js");
                [paths::browser_dir(name).join("cookies"), paths::startup_layout(name), app]
            };
            for path in kept("app1").iter().chain([&secrets("app1")]) {
                put(path);
            }
            // Its secrets can't go where a directory is.
            fs::create_dir_all(secrets("billing")).unwrap();
            let ask = async |request: Request| handle(&daemon, request, &Caller::Outside).await;
            let rename = |name: &str, new_name: &str| Request::RenameWorkspace {
                name: name.into(),
                new_name: new_name.into(),
                close: true,
            };
            let e = format!("{:#}", ask(rename("app1", "billing")).await.unwrap_err());
            assert!(e.contains("app1 is billing now") && e.contains("secrets/app1.json"), "{e}");
            assert_eq!(kept("billing").map(|path| path.exists()), [true; 3]);
            assert!(secrets("app1").exists());

            // Once nothing is in the way, there and back brings the rest.
            fs::remove_dir(secrets("billing")).unwrap();
            for (from, to) in [("billing", "app1"), ("app1", "billing")] {
                ask(rename(from, to)).await.unwrap();
                assert_eq!(kept(to).map(|path| path.exists()), [true; 3]);
                assert!(secrets(to).exists());
            }

            // Deleted, it leaves what can't be deleted and no more.
            fs::remove_file(secrets("billing")).unwrap();
            fs::create_dir_all(secrets("billing")).unwrap();
            let e = ask(Request::Remove { name: "billing".into(), purge: true, close: true }).await.unwrap_err();
            assert!(format!("{e:#}").contains("secrets/billing.json"), "{e:#}");
            assert_eq!(kept("billing").map(|path| path.exists())[..2], [false; 2]);

            // A profile that's gone is told of, whatever it leaves.
            let Reply::Profile { id } = ask(Request::CreateProfile { name: "Work".into() }).await.unwrap() else {
                panic!()
            };
            fs::create_dir_all(paths::host_startup_layout(&id)).unwrap();
            let before = daemon.status_number();
            ask(Request::RemoveProfile { id: id.clone(), close: true }).await.unwrap_err();
            assert!(!daemon.with_world(|w| w.profiles.contains_key(&id)));
            assert!(daemon.status_number() > before);
        })
        .await;
    }

    /// Why `request` is refused while something's open, or how else it's
    /// answered.
    async fn asked_to_close(daemon: &Arc<Daemon>, request: &Request) -> Result<(), String> {
        let (mut one, mut to_one) = connected(daemon);
        says(&mut to_one, request).await;
        match reply(&mut one).await {
            Reply::Error { message, code } if code == code::OPEN => Err(message),
            Reply::Error { code, .. } => Err(code),
            _ => Ok(()),
        }
    }

    #[tokio::test]
    async fn a_workspace_with_something_open_is_neither_renamed_moved_nor_deleted_unasked() {
        let daemon = with_workspaces();
        let requests = [
            Request::RenameWorkspace { name: "app1".into(), new_name: "billing".into(), close: false },
            Request::Remove { name: "app1".into(), purge: false, close: false },
        ];
        // What's in another workspace, or in none, is no reason.
        let open = |script: &str, workspace: &str| Open {
            argv: vec!["/bin/sh".into(), "-c".into(), script.into()],
            cwd: None,
            env: Vec::new(),
            meta: "{}".into(),
            history: None,
            workspace: Some(workspace.into()),
            leave_running: false,
            login: false,
            take: Vec::new(),
        };
        daemon.terminals.find_or_open("in1", Size::default(), Some(open("exec sleep 30", "app1"))).await.unwrap();
        daemon.terminals.find_or_open("in2", Size::default(), Some(open("exec sleep 30", "app2"))).await.unwrap();
        let view = |name: &str, shape: Value| json!({"name": name, "tabs": [{"shape": shape}]});
        let views = [
            view("app1", json!({"stack": {"front": 0, "panes": [{"terminal": "in1"}, {"viewer": "/src/notes.md"}]}})),
            view("app2", json!({"viewer": "/src/other.md"})),
        ];
        let windows = json!({"version": 1, "windows": [{"id": "w1", "profile": "default", "views": views}]});
        daemon.shown.put("dev.insulr.Insulr", 0, windows).unwrap();
        for request in &requests {
            assert_eq!(
                asked_to_close(&daemon, request).await.unwrap_err(),
                "close what's open in app1 first: a terminal running sleep, a viewer of notes.md"
            );
        }

        // An Insulr that's open says itself what it has, whatever is kept of
        // its windows. A terminal insulrd has isn't listed twice.
        let (mut window, mut to_window) = connected(&daemon);
        says(&mut to_window, &Request::Answer { app: "dev.insulr.Insulr".into() }).await;
        assert!(matches!(reply(&mut window).await, Reply::Ok));
        let answers = tokio::spawn(async move {
            for _ in 0..requests.len() {
                let Reply::Asked { number, asked, .. } = reply(&mut window).await else { panic!() };
                assert_eq!(asked, json!({"InWorkspace": "app1"}));
                let panes = json!([
                    {"what": "a terminal running sleep", "kept": "in1"},
                    {"what": "a browser showing \u{1b}[31mDocs"},
                ]);
                let said = Said { text: panes.to_string(), code: Some(0), ..Said::default() };
                let mut line = serde_json::to_vec(&Answered { number, said }).unwrap();
                line.push(b'\n');
                to_window.write_all(&line).await.unwrap();
            }
            requests
        });
        let rename = Request::RenameWorkspace { name: "app1".into(), new_name: "billing".into(), close: false };
        let delete = Request::Remove { name: "app1".into(), purge: false, close: false };
        for request in [rename, delete] {
            assert_eq!(
                asked_to_close(&daemon, &request).await.unwrap_err(),
                "close what's open in app1 first: a terminal running sleep, a browser showing [31mDocs"
            );
        }
        answers.await.unwrap();

        // What can't be done at all is said first.
        let taken = Request::RenameWorkspace { name: "app1".into(), new_name: "app2".into(), close: false };
        assert_eq!(asked_to_close(&daemon, &taken).await.unwrap_err(), code::EXISTS);
        let missing = Request::Remove { name: "app3".into(), purge: false, close: true };
        assert_eq!(asked_to_close(&daemon, &missing).await.unwrap_err(), code::NOT_FOUND);
        assert!(daemon.terminals.get("in1").is_some());

        // Closed, it's out of the windows of an Insulr that isn't open too.
        InWorkspace::of(&daemon, "app1").await.close(&daemon, "app1");
        let until = Instant::now() + Duration::from_secs(10);
        while daemon.terminals.get("in1").is_some_and(|terminal| !terminal.has_ended()) {
            assert!(Instant::now() < until);
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        assert!(daemon.terminals.get("in2").is_some_and(|terminal| !terminal.has_ended()));
        let left = daemon.shown.get("dev.insulr.Insulr").unwrap();
        let views = left.windows["windows"][0]["views"].as_array().unwrap();
        assert_eq!(views.iter().map(|view| &view["name"]).collect::<Vec<_>>(), ["app2"]);
        assert!(InWorkspace::of(&daemon, "app1").await.listed().is_none());
    }

    #[tokio::test]
    async fn a_profile_with_something_open_in_its_host_view_is_not_deleted_unasked() {
        let daemon = with_workspaces();
        let profile = Profile { id: "work".into(), name: "Work things".into() };
        daemon.with_world(|w| w.profiles.insert("work".into(), profile));
        let open = |view: &str| Open {
            argv: vec!["/bin/sh".into(), "-c".into(), "exec sleep 30".into()],
            cwd: None,
            env: Vec::new(),
            meta: json!({"app": "dev.insulr.Insulr", "view": view}).to_string(),
            history: None,
            workspace: None,
            leave_running: false,
            login: false,
            take: Vec::new(),
        };
        let delete = Request::RemoveProfile { id: "work".into(), close: false };
        daemon.terminals.find_or_open("in1", Size::default(), Some(open("@host:work"))).await.unwrap();
        daemon.terminals.find_or_open("in2", Size::default(), Some(open("@host:default"))).await.unwrap();
        assert_eq!(
            asked_to_close(&daemon, &delete).await.unwrap_err(),
            "close what's open in the Host view of Work things first: a terminal running sleep"
        );
        // What --yes doesn't get past is said first.
        daemon.with_world(|w| w.workspaces.get_mut("app1").unwrap().workspace.profile = "work".into());
        assert_eq!(asked_to_close(&daemon, &delete).await.unwrap_err(), code::CONFLICT);
        let default = Request::RemoveProfile { id: DEFAULT_PROFILE.into(), close: true };
        assert_eq!(asked_to_close(&daemon, &default).await.unwrap_err(), code::CONFLICT);
        let missing = Request::RemoveProfile { id: "play".into(), close: true };
        assert_eq!(asked_to_close(&daemon, &missing).await.unwrap_err(), code::NOT_FOUND);
        assert!(daemon.with_world(|w| w.profiles.contains_key("work")));
        assert!(daemon.terminals.get("in1").is_some_and(|terminal| !terminal.has_ended()));
    }

    #[tokio::test]
    async fn one_slow_to_take_the_windows_holds_no_put_up() {
        let daemon = daemon();
        let app = "dev.insulr.Insulr".to_string();
        let (mut watching, mut to_watching) = connected(&daemon);
        says(&mut to_watching, &Request::WatchWindows { app: app.clone() }).await;
        assert!(matches!(reply(&mut watching).await, Reply::Windows { revision: 0, .. }));
        // It reads nothing while more is put than its socket holds.
        let (mut one, mut to_one) = connected(&daemon);
        let large = "x".repeat(256 * 1024);
        for base in 0..40 {
            let windows = json!({"n": base, "large": large});
            says(&mut to_one, &Request::PutWindows { app: app.clone(), base, windows }).await;
            assert!(matches!(reply(&mut one).await, Reply::Windows { revision, .. } if revision == base + 1));
        }
        // It then has some of them, and the last one last.
        let mut last = 0;
        while last < 40 {
            let Reply::Windows { revision, windows } = reply(&mut watching).await else { panic!() };
            assert!(revision > last && windows["n"] == revision - 1, "{revision} after {last}");
            last = revision;
        }
    }

    #[tokio::test]
    async fn without_its_configuration_the_windows_are_shown_and_not_changed() {
        let app = "dev.insulr.Insulr".to_string();
        let replies = answers_unread(&[
            Request::Windows { app: app.clone() },
            Request::PutWindows { app: app.clone(), base: 0, windows: json!({}) },
            Request::WatchWindows { app },
        ])
        .await;
        assert!(matches!(&replies[0], Reply::Windows { revision: 0, .. }), "{:?}", replies[0]);
        assert_eq!(refused_with(&replies[1]), Some(code::UNREAD_CONFIG));
        assert!(matches!(&replies[2], Reply::Windows { revision: 0, .. }), "{:?}", replies[2]);
    }

    // The programs kept for application panes are their keepers' records,
    // and closing one tells its keeper over its socket.
    #[tokio::test]
    async fn kept_programs_are_listed_and_closed_through_their_keepers() {
        use std::io::Read;
        let id = format!("test-{}", insulr_core::terminals::new_id());
        let dir = insulr_core::apps::make_dir().unwrap();
        let socket = dir.join(format!("{id}.sock"));
        let listener = std::os::unix::net::UnixListener::bind(&socket).unwrap();
        let app =
            insulr_core::apps::Info { id: id.clone(), pid: std::process::id() as i32, socket, ..Default::default() };
        insulr_core::apps::write(&app).unwrap();
        let daemon = daemon();
        let listed = handle(&daemon, Request::Apps, &Caller::Outside).await.unwrap();
        assert!(matches!(&listed, Reply::Apps { apps } if apps.contains(&app)), "{listed:?}");
        let closed = handle(&daemon, Request::CloseApp { id: id.clone() }, &Caller::Outside).await.unwrap();
        assert!(matches!(closed, Reply::Ok));
        let (mut keeper, _) = listener.accept().unwrap();
        let mut said = Vec::new();
        keeper.read_to_end(&mut said).unwrap();
        assert_eq!(&said[8..], insulr_core::apps::CLOSE);
        insulr_core::apps::remove(&id);
        let unknown = handle(&daemon, Request::CloseApp { id }, &Caller::Outside).await;
        assert!(unknown.is_err());
    }

    // A panic while the world was being changed leaves it to the next
    // request, and the connection it was answering isn't counted after.
    #[tokio::test]
    async fn a_panic_answering_leaves_the_daemon_working() {
        let daemon = daemon();
        let panicked =
            std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| daemon.with_world(|_| panic!("half way"))));
        assert!(panicked.is_err());
        assert!(daemon.with_world(|w| w.profiles.contains_key(DEFAULT_PROFILE)));

        let counted = Counted::new(daemon.clone(), None);
        assert_eq!(daemon.connections.load(Ordering::Relaxed), 1);
        let answering = tokio::spawn(async move {
            let _counted = counted;
            panic!("answering");
        });
        assert!(answering.await.unwrap_err().is_panic());
        assert_eq!(daemon.connections.load(Ordering::Relaxed), 0);
        assert!(daemon.clients.locked().is_empty());
    }

    // The longest line is taken, and one longer is refused before it's
    // all there, whether or not it ever ends.
    #[tokio::test]
    async fn a_line_that_is_too_long_is_refused_and_closes_the_connection() {
        let daemon = daemon();
        let (mut lines, mut write) = connected(&daemon);
        let mut longest = br#"{"op":"hello"}"#.to_vec();
        longest.resize(LONGEST_LINE, b' ');
        longest.push(b'\n');
        write.write_all(&longest).await.unwrap();
        assert!(matches!(reply(&mut lines).await, Reply::Hello { .. }));

        longest.insert(LONGEST_LINE, b' ');
        write.write_all(&longest).await.unwrap();
        assert_eq!(refused_with(&reply(&mut lines).await), Some(code::TOO_LARGE));
        assert!(lines.next_line().await.unwrap().is_none());

        let (mut lines, mut write) = connected(&daemon);
        let endless = tokio::spawn(async move {
            let mut sent = 0;
            while write.write_all(&[b' '; 64 * 1024]).await.is_ok() {
                sent += 64 * 1024;
            }
            sent
        });
        assert_eq!(refused_with(&reply(&mut lines).await), Some(code::TOO_LARGE));
        let sent = tokio::time::timeout(TURNED_AWAY_WITHIN * 3, endless).await.expect("it still takes more").unwrap();
        assert!(sent >= LONGEST_LINE, "{sent}");
    }

    // A window that answers with a line that's too long is no longer the
    // one that answers.
    #[tokio::test]
    async fn an_answer_that_is_too_long_closes_the_connection() {
        let daemon = daemon();
        let (mut lines, mut write) = connected(&daemon);
        says(&mut write, &Request::Answer { app: "dev.insulr.Insulr".into() }).await;
        assert!(matches!(reply(&mut lines).await, Reply::Ok));
        let _ = write.write_all(&vec![b' '; LONGEST_LINE + 1]).await;
        // However it hears of it, what it sent being left unread.
        let closed = tokio::time::timeout(Duration::from_secs(5), lines.next_line()).await.unwrap();
        assert!(!matches!(closed, Ok(Some(_))), "{closed:?}");
    }

    // The window has what a command changed before it answers the next one:
    // what's asked has the number of a status with that change in it, and
    // the statuses of an insulrd started later go on above those.
    #[tokio::test]
    async fn what_is_asked_says_which_status_has_what_was_changed_before_it() {
        let daemon = daemon();
        let (mut statuses, mut to_statuses) = connected(&daemon);
        says(&mut to_statuses, &Request::Subscribe { events: None }).await;
        let Reply::Status(first) = reply(&mut statuses).await else { panic!() };
        let (mut window, mut to_window) = connected(&daemon);
        says(&mut to_window, &Request::Answer { app: "dev.insulr.Insulr".into() }).await;
        assert!(matches!(reply(&mut window).await, Reply::Ok));

        let workspace = Workspace {
            name: "app1".into(),
            profile: DEFAULT_PROFILE.into(),
            directory: None,
            environment: Vec::new(),
            connection: None,
        };
        daemon.with_world(|w| w.workspaces.insert("app1".into(), WorkspaceRt::new(workspace)));
        daemon.changed();
        let (_asking, mut to_asking) = connected(&daemon);
        let ask = Request::Ask {
            app: "dev.insulr.Insulr".into(),
            asked: json!({ "Show": { "view": "app1", "profile": false } }),
            caller: json!({}),
            wait_ms: 0,
        };
        says(&mut to_asking, &ask).await;
        let Reply::Asked { status, .. } = reply(&mut window).await else { panic!() };
        let Reply::Status(changed) = reply(&mut statuses).await else { panic!() };
        assert_eq!(changed.workspaces.len(), 1);
        assert_eq!(status, changed.number);
        assert!(first.number > 0 && first.number < changed.number);

        assert!(Daemon::new(Config::default(), Vec::new(), Vec::new()).status_number() > changed.number);
    }

    // A line that comes in pieces is whole, though waiting for it was
    // given up in between, as `answer` does each time something is asked.
    #[tokio::test]
    async fn a_line_waited_for_twice_is_whole() {
        let (ours, theirs) = UnixStream::pair().unwrap();
        let (read, _write) = theirs.into_split();
        let mut lines = LineReader::new(BufReader::new(read));
        let (_read, mut write) = ours.into_split();
        write.write_all(b"one ").await.unwrap();
        assert!(tokio::time::timeout(Duration::from_millis(50), lines.next_line()).await.is_err());
        write.write_all(b"line\nand the last").await.unwrap();
        assert_eq!(lines.next_line().await.unwrap().as_deref(), Some("one line"));
        drop(write);
        assert_eq!(lines.next_line().await.unwrap().as_deref(), Some("and the last"));
        assert_eq!(lines.next_line().await.unwrap(), None);
    }

    #[tokio::test]
    async fn past_the_most_connections_one_is_told_why_and_closed() {
        let path = std::env::temp_dir().join(format!("insulrd-crowded-{}.sock", std::process::id()));
        let _ = fs::remove_file(&path);
        let daemon = daemon();
        let serving = tokio::spawn(serve_at_most(daemon.clone(), bind_private(&path).unwrap(), 4));
        let connect = async || {
            let (read, mut write) = UnixStream::connect(&path).await.unwrap().into_split();
            says(&mut write, &Request::Hello).await;
            let mut lines = BufReader::new(read).lines();
            let said = reply(&mut lines).await;
            (said, lines, write)
        };
        // Half of them are as many as one process has, as this one is.
        let one = connect().await;
        let two = connect().await;
        assert!(matches!((&one.0, &two.0), (Reply::Hello { .. }, Reply::Hello { .. })));
        let (said, mut lines, _write) = connect().await;
        let Reply::Error { message, code } = &said else { panic!("{said:?}") };
        assert_eq!(code, code::FAILED);
        assert!(message.contains(&format!("process {} has 2 connections", std::process::id())), "{message}");
        assert!(lines.next_line().await.unwrap().is_none());

        // Others have the rest, and then nobody has more.
        let others: Vec<Counted> = (1..=2).map(|pid| Counted::new(daemon.clone(), Some(-pid))).collect();
        assert!(others.iter().all(|other| other.fits(4).is_ok()));
        let more = Counted::new(daemon.clone(), Some(-3)).fits(4).unwrap_err();
        assert!(more.to_string().contains("insulrd has 4 connections"), "{more}");

        // One that closes leaves room for the next.
        drop((others, one));
        while daemon.connections.load(Ordering::Relaxed) > 1 {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        assert!(matches!(connect().await.0, Reply::Hello { .. }));
        serving.abort();
        fs::remove_file(&path).unwrap();
    }

    #[tokio::test]
    async fn the_socket_is_yours_alone_whatever_the_umask() {
        let path = std::env::temp_dir().join(format!("insulrd-private-{}.sock", std::process::id()));
        let _ = fs::remove_file(&path);
        let _listener = bind_private(&path).unwrap();
        assert_eq!(fs::metadata(&path).unwrap().permissions().mode() & 0o777, 0o600);
        UnixStream::connect(&path).await.unwrap();
        fs::remove_file(&path).unwrap();
    }

    // What's pasted can't end the paste, so nothing after it is typed.
    #[tokio::test]
    async fn nothing_pasted_ends_the_paste_early() {
        let daemon = daemon();
        let script = r"stty -echo -icanon -isig -ixon; printf '\033[?2004h'; exec cat -v";
        let terminal = open(&daemon, "b1", None, script).await;
        while !terminal.info().bracketed_paste {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        let paste = |text: &str| Request::Send {
            id: "b1".into(),
            text: text.into(),
            paste: true,
            when_idle: false,
            wait_ms: 0,
            confirm_ms: None,
        };
        // One inside another, the one character that starts it, and Ctrl+C.
        handle(&daemon, paste("a\x1b[20\x1b[201~1~b\u{9b}201~c\x03d\te\n"), &Caller::Outside).await.unwrap();
        handle(&daemon, paste("last"), &Caller::Outside).await.unwrap();
        let text = shows(&daemon, "b1", "last^[[201~").await;
        let first: Vec<&str> = text.lines().next().unwrap().split_whitespace().collect();
        assert_eq!(first, ["^[[200~a[20[201~1~b201~cd", "e"], "{text}");
        assert_eq!(text.matches("^[").count(), 4, "{text}");
        daemon.terminals.close("b1").unwrap();
    }

    /// A connection that asked for events as `follow` says: where its
    /// lines arrive, and the end that closing hangs up.
    fn following(daemon: &Arc<Daemon>, follow: Follow) -> (Lines<BufReader<OwnedReadHalf>>, OwnedWriteHalf) {
        let (ours, theirs) = UnixStream::pair().unwrap();
        let (read, write) = theirs.into_split();
        let daemon = daemon.clone();
        tokio::spawn(async move { follow_events(&daemon, BufReader::new(read), write, follow).await });
        let (read, write) = ours.into_split();
        (BufReader::new(read).lines(), write)
    }

    /// The next event on a connection, or `None` once insulrd closed it.
    async fn next(lines: &mut Lines<BufReader<OwnedReadHalf>>) -> Option<Event> {
        let line = tokio::time::timeout(Duration::from_secs(5), lines.next_line()).await.unwrap().unwrap()?;
        match serde_json::from_str(&line).unwrap() {
            Reply::Event { event } => Some(event),
            other => panic!("{other:?}"),
        }
    }

    /// A shell script run in a terminal insulrd keeps, as `id`, in
    /// `workspace`.
    async fn open(daemon: &Daemon, id: &str, workspace: Option<&str>, script: &str) -> Handle {
        let open = Open {
            argv: vec!["/bin/sh".into(), "-c".into(), script.into()],
            cwd: None,
            env: vec![("PATH".into(), std::env::var("PATH").unwrap()), ("TERM".into(), "xterm-256color".into())],
            meta: String::new(),
            history: None,
            workspace: workspace.map(String::from),
            leave_running: false,
            login: false,
            take: Vec::new(),
        };
        let size = Size { rows: 10, cols: 60, ..Size::default() };
        daemon.terminals.find_or_open(id, size, Some(open)).await.unwrap().0
    }

    /// Waits for `so`, which something else is to bring about.
    async fn eventually(so: impl Fn() -> bool) {
        let done = async {
            while !so() {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        };
        tokio::time::timeout(Duration::from_secs(5), done).await.unwrap();
    }

    /// What terminal `id` shows, once it shows `wanted`.
    async fn shows(daemon: &Arc<Daemon>, id: &str, wanted: &str) -> String {
        let read = |after| Request::Read {
            id: id.into(),
            history: 0,
            last_command: false,
            after,
            wait_ms: 2000,
            colored: false,
        };
        let mut after = None;
        for _ in 0..10 {
            let Ok(Reply::Screen { revision, text, .. }) = handle(daemon, read(after), &Caller::Outside).await else {
                panic!("no screen")
            };
            if text.contains(wanted) {
                return text;
            }
            after = Some(revision);
        }
        panic!("terminal {id} never showed {wanted:?}");
    }

    #[tokio::test]
    async fn a_connection_with_a_frame_too_long_shows_the_terminal_no_more() {
        let daemon = daemon();
        let terminal = open(&daemon, "f1", None, "cat").await;
        let (mut lines, mut write) = connected(&daemon);
        let size = Size { rows: 10, cols: 60, ..Size::default() };
        let attach = Request::Attach { id: "f1".into(), size, history: false, open: None, from: None, sizes: false };
        says(&mut write, &attach).await;
        assert!(matches!(reply(&mut lines).await, Reply::Attached { .. }));
        eventually(|| terminal.info().attached == 1).await;
        let mut header = [terminals::INPUT, 0, 0, 0, 0];
        header[1..].copy_from_slice(&u32::MAX.to_le_bytes());
        write.write_all(&header).await.unwrap();
        eventually(|| terminal.info().attached == 0).await;
        // The other end hears of it.
        let over =
            tokio::time::timeout(Duration::from_secs(5), async { while let Ok(Some(_)) = lines.next_line().await {} });
        over.await.unwrap();
        daemon.terminals.close("f1").unwrap();
    }

    /// A shell that marks its prompt and each command, as OSC 133 has it,
    /// with the exit status at the end.
    const MARKED: &str = r#"while :; do printf '\033]133;A\007$ \033]133;B\007'; IFS= read -r line || exit; printf '\033]133;C\007'; eval "$line"; printf '\033]133;D;%s\007' $?; done"#;

    fn run(id: &str, text: &str, when_idle: bool, wait_ms: u64) -> Request {
        Request::Run { id: id.into(), text: text.into(), when_idle, wait_ms, confirm_ms: None }
    }

    #[tokio::test]
    async fn runs_a_command_at_the_prompt_and_says_how_it_ended() {
        let daemon = daemon();
        open(&daemon, "r1", None, MARKED).await;
        let at_prompt = Request::WaitPrompt { id: "r1".into(), wait_ms: 5000 };
        assert!(matches!(handle(&daemon, at_prompt, &Caller::Outside).await, Ok(Reply::Ok)));
        let Ok(Reply::Ran { text, command, status, .. }) =
            handle(&daemon, run("r1", "echo hello; false", false, 10_000), &Caller::Outside).await
        else {
            panic!("not run")
        };
        assert_eq!((text.as_str(), command.as_deref(), status), ("hello", Some("echo hello; false"), Some(1)));
        let Ok(Reply::Ran { status, .. }) =
            handle(&daemon, run("r1", "(exit 3)", false, 10_000), &Caller::Outside).await
        else {
            panic!("not run")
        };
        assert_eq!(status, Some(3));
        // one line, which has something to run
        for text in ["echo a\necho b", "  "] {
            let refused = handle(&daemon, run("r1", text, false, 1000), &Caller::Outside).await.unwrap_err();
            assert_eq!(Refused::code_of(&refused), Some(code::BAD_REQUEST), "{refused}");
        }
        // what runs on is waited for until the time runs out
        let refused = handle(&daemon, run("r1", "sleep 2", false, 300), &Caller::Outside).await.unwrap_err();
        assert_eq!(Refused::code_of(&refused), Some(code::TIMEOUT), "{refused}");
        // and what comes next waits for the prompt
        let Ok(Reply::Ran { text, status, .. }) =
            handle(&daemon, run("r1", "echo after", false, 10_000), &Caller::Outside).await
        else {
            panic!("not run")
        };
        assert_eq!((text.as_str(), status), ("after", Some(0)));
        daemon.terminals.close("r1").unwrap();
    }

    #[tokio::test]
    async fn a_shell_that_marks_nothing_is_refused_rather_than_waited_on() {
        let daemon = daemon();
        open(&daemon, "u1", None, "printf '$ '; exec cat").await;
        let started = Instant::now();
        for request in [run("u1", "ls", false, 20_000), Request::WaitPrompt { id: "u1".into(), wait_ms: 20_000 }] {
            let refused = handle(&daemon, request, &Caller::Outside).await.unwrap_err();
            assert_eq!(Refused::code_of(&refused), Some(code::NO_PROMPT), "{refused}");
        }
        assert!(started.elapsed() < Duration::from_secs(10));
        // nor is a command typed into an agent
        let agent = open(&daemon, "u2", None, r"printf '\033]7501;state=working\033\\'; exec cat").await;
        while agent.info().state.is_none() {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        let refused = handle(&daemon, run("u2", "ls", false, 20_000), &Caller::Outside).await.unwrap_err();
        assert_eq!(Refused::code_of(&refused), Some(code::NO_PROMPT), "{refused}");
        assert!(refused.to_string().contains("--when-idle"), "{refused}");
        for id in ["u1", "u2"] {
            daemon.terminals.close(id).unwrap();
        }
    }

    #[tokio::test]
    async fn waits_for_the_turn_it_sent() {
        let daemon = daemon();
        let script = r"stty -echo -icanon; printf '\033]7501;state=done\033\\'; while read -r line; do printf '\033]7501;state=working\033\\'; sleep 0.5; printf '\033]7501;state=done\033\\'; done";
        let terminal = open(&daemon, "t1", None, script).await;
        while terminal.info().state.is_none() {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        let started = Instant::now();
        let ran = handle(&daemon, run("t1", "it", true, 10_000), &Caller::Outside).await;
        let Ok(Reply::Ran { state: Some(state), .. }) = ran else { panic!("no turn: {ran:?}") };
        assert_eq!(state.state, "done");
        assert!(started.elapsed() >= Duration::from_millis(500));
        // what doesn't say what it's doing has no turn to wait for
        open(&daemon, "t2", None, "exec cat").await;
        let refused = handle(&daemon, run("t2", "it", true, 10_000), &Caller::Outside).await.unwrap_err();
        assert_eq!(Refused::code_of(&refused), Some(code::FAILED), "{refused}");
        for id in ["t1", "t2"] {
            daemon.terminals.close(id).unwrap();
        }
    }

    #[tokio::test]
    async fn says_at_once_what_became_of_a_terminal_that_went() {
        let daemon = daemon();
        let size = Size { rows: 10, cols: 60, ..Size::default() };
        let open_with = |argv: &[&str]| Open {
            argv: argv.iter().map(|word| word.to_string()).collect(),
            cwd: None,
            env: vec![("PATH".into(), std::env::var("PATH").unwrap())],
            meta: String::new(),
            history: None,
            workspace: None,
            leave_running: false,
            login: false,
            take: Vec::new(),
        };
        let failed = daemon.terminals.find_or_open("g1", size, Some(open_with(&["/nonexistent/insulr-test"]))).await;
        assert!(failed.is_err());
        daemon.terminals.find_or_open("g2", size, Some(open_with(&["true"]))).await.unwrap();
        let started = Instant::now();
        let asked = |id: &str| Request::Terminal { id: id.into(), wait_ms: 10_000 };
        let refused = handle(&daemon, asked("g1"), &Caller::Outside).await.unwrap_err();
        assert_eq!(Refused::code_of(&refused), Some(code::FAILED), "{refused}");
        assert!(refused.to_string().contains("terminal g1 couldn't open"), "{refused}");
        let refused = loop {
            match handle(&daemon, asked("g2"), &Caller::Outside).await {
                Ok(_) => tokio::time::sleep(Duration::from_millis(20)).await,
                Err(e) => break e,
            }
        };
        assert_eq!(Refused::code_of(&refused), Some(code::ENDED), "{refused}");
        assert!(started.elapsed() < Duration::from_secs(5));
    }

    #[tokio::test]
    async fn types_once_an_agent_is_done_and_nobody_is_typing() {
        let daemon = daemon();
        let script = r"stty -echo -icanon; printf '\033]7501;state=working\033\\'; while read -r line; do printf 'got %s\n' $line; done";
        let terminal = open(&daemon, "s1", None, script).await;
        while terminal.info().state.is_none() {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        let send = |text: &str, when_idle| Request::Send {
            id: "s1".into(),
            text: text.into(),
            paste: false,
            when_idle,
            wait_ms: 300,
            confirm_ms: Some(0),
        };
        // still working
        let refused = handle(&daemon, send("later", true), &Caller::Outside).await.unwrap_err();
        assert!(refused.to_string().contains("still working"), "{refused}");
        assert_eq!(Refused::code_of(&refused), Some(code::TIMEOUT));
        // done: pasted, then Enter
        terminal.report(Report::parse(b"state=done").unwrap());
        handle(&daemon, send("now", true), &Caller::Outside).await.unwrap();
        shows(&daemon, "s1", "got now").await;
        // plain, a line break is Enter
        handle(&daemon, send("typed\n", false), &Caller::Outside).await.unwrap();
        shows(&daemon, "s1", "got typed").await;
        daemon.terminals.close("s1").unwrap();
    }

    #[tokio::test]
    async fn sends_nothing_for_what_stopped_waiting() {
        let daemon = daemon();
        let script = r"stty -echo -icanon; printf '\033]7501;state=working\033\\'; while read -r line; do printf 'got %s\n' $line; done";
        let terminal = open(&daemon, "q1", None, script).await;
        eventually(|| terminal.info().state.is_some()).await;
        let send = |text: &str| Request::Send {
            id: "q1".into(),
            text: text.into(),
            paste: false,
            when_idle: true,
            wait_ms: 10_000,
            confirm_ms: Some(0),
        };
        let (lines, mut write) = connected(&daemon);
        says(&mut write, &send("dropped")).await;
        eventually(|| terminal.waiting.try_lock().is_err()).await;
        drop((lines, write));
        eventually(|| terminal.waiting.try_lock().is_ok()).await;

        // One that goes once its text is there has Enter after it still.
        terminal.report(Report::parse(b"state=done").unwrap());
        let (lines, mut write) = connected(&daemon);
        says(&mut write, &send("sent")).await;
        eventually(|| terminal.sending.try_lock().is_err()).await;
        tokio::time::sleep(PASTE_LANDS / 2).await;
        drop((lines, write));
        let text = shows(&daemon, "q1", "got").await;
        assert_eq!(text.trim(), "got sent");
        daemon.terminals.close("q1").unwrap();
    }

    #[tokio::test]
    async fn what_waits_to_be_sent_keeps_no_key_back() {
        let daemon = daemon();
        let script = r"stty -echo -icanon; printf '\033]7501;state=working\033\\'; while read -r line; do printf 'got %s\n' $line; done";
        let terminal = open(&daemon, "q2", None, script).await;
        eventually(|| terminal.info().state.is_some()).await;
        let send = |text: &str, when_idle| Request::Send {
            id: "q2".into(),
            text: text.into(),
            paste: false,
            when_idle,
            wait_ms: 10_000,
            confirm_ms: Some(0),
        };
        let (_lines, mut write) = connected(&daemon);
        says(&mut write, &send("first", true)).await;
        eventually(|| terminal.waiting.try_lock().is_err()).await;
        let (_lines, mut write) = connected(&daemon);
        says(&mut write, &send("second", true)).await;
        // Typed at once, though the agent works on.
        let at_once = async {
            let keys = Request::Keys { id: "q2".into(), keys: vec!["x".into(), "enter".into()] };
            handle(&daemon, keys, &Caller::Outside).await.unwrap();
            handle(&daemon, send("plain\n", false), &Caller::Outside).await.unwrap();
        };
        tokio::time::timeout(Duration::from_secs(2), at_once).await.unwrap();
        shows(&daemon, "q2", "got plain").await;
        assert!(terminal.waiting.try_lock().is_err());
        terminal.report(Report::parse(b"state=done").unwrap());
        let text = shows(&daemon, "q2", "got second").await;
        assert_eq!(text.trim().lines().collect::<Vec<_>>(), ["got x", "got plain", "got first", "got second"]);
        daemon.terminals.close("q2").unwrap();
    }

    #[tokio::test]
    async fn what_a_terminal_that_ended_shows_isnt_waited_for() {
        let daemon = daemon();
        let read = |after| Request::Read {
            id: "e1".into(),
            history: 0,
            last_command: false,
            after,
            wait_ms: 60_000,
            colored: false,
        };
        // One waits as it ends, and one asks once it has.
        let terminal = open(&daemon, "e1", None, "read -r line; echo failed; exit 1").await;
        let waits = tokio::spawn({
            let (daemon, read) = (daemon.clone(), read(Some(100)));
            async move { handle(&daemon, read, &Caller::Outside).await }
        });
        tokio::time::sleep(Duration::from_millis(100)).await;
        terminal.type_bytes(b"\r".to_vec());
        let soon = async {
            [waits.await.unwrap().unwrap(), handle(&daemon, read(Some(100)), &Caller::Outside).await.unwrap()]
        };
        for reply in tokio::time::timeout(Duration::from_secs(5), soon).await.unwrap() {
            let Reply::Screen { text, changed, .. } = reply else { panic!("{reply:?}") };
            assert!(text.contains("failed") && !changed, "{text}");
        }
        assert!(terminal.has_ended());
        daemon.terminals.close("e1").unwrap();
    }

    #[tokio::test]
    async fn what_a_program_without_its_terminal_shows_is_waited_for() {
        let daemon = daemon();
        open(&daemon, "e2", None, "trap '' HUP; echo gone; exec sleep 60 <&- >&- 2>&-").await;
        let read = |wait_ms| Request::Read {
            id: "e2".into(),
            history: 0,
            last_command: false,
            after: Some(1000),
            wait_ms,
            colored: false,
        };
        // Long enough for it to have closed it.
        handle(&daemon, read(500), &Caller::Outside).await.unwrap();
        let asked = Instant::now();
        let reply = handle(&daemon, read(400), &Caller::Outside).await.unwrap();
        assert!(matches!(reply, Reply::Screen { changed: false, .. }), "{reply:?}");
        assert!(asked.elapsed() >= Duration::from_millis(400), "{:?}", asked.elapsed());
        daemon.terminals.close("e2").unwrap();
    }

    #[tokio::test]
    async fn says_whether_the_agent_took_what_was_sent() {
        let daemon = daemon();
        let send = |id: &str, confirm_ms| Request::Send {
            id: id.into(),
            text: "go".into(),
            paste: false,
            when_idle: true,
            wait_ms: 300,
            confirm_ms,
        };
        // one that works on it, and one so quick it's done before it's looked at
        let working = r"stty -echo -icanon; printf '\033]7501;state=done\033\\'; while read -r line; do printf '\033]7501;state=working\033\\got %s\n' $line; done";
        let quick = r"stty -echo -icanon; printf '\033]7501;state=done\033\\'; while read -r line; do printf '\033]7501;state=working\033\\\033]7501;state=done\033\\got %s\n' $line; done";
        let idle = r"stty -echo -icanon; printf '\033]7501;state=done\033\\'; while read -r line; do printf 'got %s\n' $line; done";
        for (id, script) in [("c1", working), ("c2", quick), ("c3", idle)] {
            let terminal = open(&daemon, id, None, script).await;
            while terminal.info().state.is_none() {
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        }
        assert!(matches!(handle(&daemon, send("c1", Some(3000)), &Caller::Outside).await, Ok(Reply::Taken)));
        assert!(matches!(handle(&daemon, send("c2", Some(3000)), &Caller::Outside).await, Ok(Reply::Taken)));
        let refused = handle(&daemon, send("c3", Some(300)), &Caller::Outside).await.unwrap_err();
        assert_eq!(Refused::code_of(&refused), Some(code::NOT_TAKEN), "{refused}");
        // sent all the same
        shows(&daemon, "c3", "got go").await;
        // told not to wait
        assert!(matches!(handle(&daemon, send("c3", Some(0)), &Caller::Outside).await, Ok(Reply::Ok)));
        for id in ["c1", "c2", "c3"] {
            daemon.terminals.close(id).unwrap();
        }
    }

    #[tokio::test]
    async fn waits_while_a_line_that_was_sent_has_no_enter() {
        let daemon = daemon();
        let script =
            r"stty -echo -icanon; printf '\033]7501;state=done\033\\'; while read -r line; do echo got $line; done";
        let terminal = open(&daemon, "d2", None, script).await;
        eventually(|| terminal.info().state.is_some()).await;
        let send = |text: &str, when_idle| Request::Send {
            id: "d2".into(),
            text: text.into(),
            paste: false,
            when_idle,
            wait_ms: 300,
            confirm_ms: Some(0),
        };
        handle(&daemon, send("half a line", false), &Caller::Outside).await.unwrap();
        let refused = handle(&daemon, send("whole", true), &Caller::Outside).await.unwrap_err();
        assert_eq!(Refused::code_of(&refused), Some(code::TIMEOUT), "{refused}");
        let enter = Request::Keys { id: "d2".into(), keys: vec!["enter".into()] };
        handle(&daemon, enter, &Caller::Outside).await.unwrap();
        handle(&daemon, send("whole", true), &Caller::Outside).await.unwrap();
        let text = shows(&daemon, "d2", "got whole").await;
        assert_eq!(text.trim().lines().collect::<Vec<_>>(), ["got half a line", "got whole"]);
        daemon.terminals.close("d2").unwrap();
    }

    #[tokio::test]
    async fn waits_while_someone_has_typed_at_the_prompt() {
        let daemon = daemon();
        let script = r"stty -echo -icanon; printf '\033]7501;state=done\033\\'; while read -r line; do echo got; done";
        let terminal = open(&daemon, "d1", None, script).await;
        while terminal.info().state.is_none() {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        let (client, _frames) = terminal.attach(Size { rows: 5, cols: 40, xpixel: 0, ypixel: 0 }, None);
        let send = || Request::Send {
            id: "d1".into(),
            text: "go".into(),
            paste: false,
            when_idle: true,
            wait_ms: 1500,
            confirm_ms: Some(0),
        };
        terminal.input(client, b"half a thou".to_vec()).await;
        let refused = handle(&daemon, send(), &Caller::Outside).await.unwrap_err();
        assert!(refused.to_string().contains("typed at the prompt"), "{refused}");
        assert_eq!(Refused::code_of(&refused), Some(code::TIMEOUT));
        // cleared, it's sent once the keys are a moment old
        terminal.input(client, b"\x15".to_vec()).await;
        handle(&daemon, send(), &Caller::Outside).await.unwrap();
        shows(&daemon, "d1", "got").await;
        daemon.terminals.close("d1").unwrap();
    }

    #[tokio::test]
    async fn sends_nothing_to_a_shell_at_its_prompt() {
        let daemon = daemon();
        // a command has ended, and the shell prompts again
        let script = r"stty -echo -icanon; printf '\033]133;C\033\\'; sleep 0.2; printf '\033]133;D;0\033\\\033]133;A\033\\$ '; read -r line; echo typed $line; sleep 30";
        open(&daemon, "p1", None, script).await;
        shows(&daemon, "p1", "$").await;
        let send = Request::Send {
            id: "p1".into(),
            text: "go".into(),
            paste: false,
            when_idle: true,
            wait_ms: 300,
            confirm_ms: None,
        };
        let refused = handle(&daemon, send, &Caller::Outside).await.unwrap_err();
        assert_eq!(Refused::code_of(&refused), Some(code::NO_AGENT), "{refused}");
        // typing without waiting still works
        let typed = Request::Send {
            id: "p1".into(),
            text: "x\n".into(),
            paste: false,
            when_idle: false,
            wait_ms: 0,
            confirm_ms: None,
        };
        handle(&daemon, typed, &Caller::Outside).await.unwrap();
        let text = shows(&daemon, "p1", "typed x").await;
        assert!(!text.contains("go"), "{text}");
        daemon.terminals.close("p1").unwrap();
    }

    #[tokio::test]
    async fn reads_and_types_only_in_the_callers_workspace() {
        let daemon = daemon();
        open(&daemon, "w1", Some("app1"), "echo one; sleep 30").await;
        open(&daemon, "w2", Some("app2"), "echo two; sleep 30").await;
        open(&daemon, "w3", Some("app2"), "echo three; sleep 30").await;
        shows(&daemon, "w2", "two").await;
        // what runs in terminal w2, reading w1 and w3
        let from = Caller::In { id: "w2".into(), workspace: Some("app2".into()) };
        let read = |id: &str| Request::Read {
            id: id.into(),
            history: 0,
            last_command: false,
            after: None,
            wait_ms: 0,
            colored: false,
        };
        let refused = handle(&daemon, read("w1"), &from).await.unwrap_err();
        assert!(refused.to_string().contains("workspace app1"), "{refused}");
        assert_eq!(Refused::code_of(&refused), Some(code::OTHER_WORKSPACE));
        assert!(handle(&daemon, read("w3"), &from).await.is_ok());
        // one that runs in no terminal reads any
        assert!(handle(&daemon, read("w1"), &Caller::Outside).await.is_ok());
        // and one started in a terminal that's gone, none
        let refused = handle(&daemon, read("w1"), &Caller::Unknown).await.unwrap_err();
        assert_eq!(Refused::code_of(&refused), Some(code::OTHER_WORKSPACE), "{refused}");
        for id in ["w1", "w2", "w3"] {
            daemon.terminals.close(id).unwrap();
        }
    }

    /// What `request` is answered on a connection of its own, from something
    /// that has `token`.
    async fn asked_with(daemon: &Arc<Daemon>, token: &str, request: &Request) -> Reply {
        let (mut lines, mut write) = connected(daemon);
        let mut line = serde_json::to_value(request).unwrap();
        line["token"] = token.into();
        write.write_all(format!("{line}\n").as_bytes()).await.unwrap();
        reply(&mut lines).await
    }

    #[tokio::test]
    async fn holds_what_has_a_terminals_token_to_its_workspace() {
        let daemon = daemon();
        for name in ["app1", "app2"] {
            let source = EnvSource::Value { value: format!("of {name}") };
            let environment = vec![EnvVar { name: "KEY".into(), source, default: true }];
            let (directory, connection) = (None, None);
            let workspace =
                Workspace { name: name.into(), profile: DEFAULT_PROFILE.into(), directory, environment, connection };
            daemon.with_world(|w| w.workspaces.insert(name.into(), WorkspaceRt::new(workspace)));
        }
        // In two lines, as one is wider than the terminal.
        let script =
            "t=${INSULR_TERMINAL_TOKEN%@*}; echo \"$t\" | cut -c1-32; echo \"$t\" | cut -c33-; echo end; sleep 30";
        let mut tokens = Vec::new();
        for (id, workspace) in [("k1", Some("app1")), ("k2", Some("app2")), ("k3", Some("app2")), ("kh", None)] {
            open(&daemon, id, workspace, script).await;
            let shown = shows(&daemon, id, "end").await;
            tokens.push(shown.lines().take(2).collect::<String>());
        }
        let [_, two, _, host] = &tokens[..] else { panic!() };
        let size = Size { rows: 10, cols: 60, ..Size::default() };
        let attach =
            |id: &str| Request::Attach { id: id.into(), size, history: false, open: None, from: None, sizes: false };
        let value = |name: &str| Request::SecretValue { name: name.into(), secret: "KEY".into() };
        let keys = |id: &str| Request::Keys { id: id.into(), keys: vec!["a".into()] };
        let follow = |id: &str| Request::ReadLines { id: id.into() };

        for refused in [attach("k1"), value("app1"), keys("k1"), follow("k1"), keys("kh")] {
            let reply = asked_with(&daemon, two, &refused).await;
            assert_eq!(refused_with(&reply), Some(code::OTHER_WORKSPACE), "{refused:?} {reply:?}");
            let reply = asked_with(&daemon, "5ec4e7", &refused).await;
            assert_eq!(refused_with(&reply), Some(code::OTHER_WORKSPACE), "{refused:?} {reply:?}");
        }
        assert!(matches!(asked_with(&daemon, two, &attach("k3")).await, Reply::Attached { created: false, .. }));
        assert!(
            matches!(asked_with(&daemon, two, &value("app2")).await, Reply::Secret { value } if value == "of app2")
        );
        assert!(matches!(asked_with(&daemon, two, &keys("k3")).await, Reply::Ok));
        assert!(matches!(asked_with(&daemon, two, &follow("k3")).await, Reply::Ok));
        // not inside itself
        assert_eq!(refused_with(&asked_with(&daemon, two, &attach("k2")).await), Some(code::CONFLICT));
        // A person at a Host view's prompt shows any there, and reads and
        // types only in a Host view's.
        assert!(matches!(asked_with(&daemon, host, &attach("k1")).await, Reply::Attached { .. }));
        for refused in [keys("k1"), value("app1")] {
            let reply = asked_with(&daemon, host, &refused).await;
            assert_eq!(refused_with(&reply), Some(code::OTHER_WORKSPACE), "{refused:?} {reply:?}");
        }

        // The token holds for what follows it on the connection.
        let (mut lines, mut write) = connected(&daemon);
        write.write_all(format!("{{\"op\":\"hello\",\"token\":\"{two}\"}}\n").as_bytes()).await.unwrap();
        assert!(matches!(reply(&mut lines).await, Reply::Hello { .. }));
        says(&mut write, &keys("k1")).await;
        assert_eq!(refused_with(&reply(&mut lines).await), Some(code::OTHER_WORKSPACE));

        // What it asks of the window comes from its terminal, whatever it
        // says, and from where it says when there's no telling.
        let (mut window, mut to_window) = connected(&daemon);
        says(&mut to_window, &Request::Answer { app: "dev.insulr.Insulr".into() }).await;
        assert!(matches!(reply(&mut window).await, Reply::Ok));
        for (token, from) in [(two.as_str(), "k2"), ("5ec4e7", "k1")] {
            let (_asking, mut to_asking) = connected(&daemon);
            let ask = json!({
                "op": "ask", "app": "dev.insulr.Insulr", "asked": {}, "wait_ms": 0, "token": token,
                "caller": { "terminal": "k1", "json": true },
            });
            to_asking.write_all(format!("{ask}\n").as_bytes()).await.unwrap();
            let Reply::Asked { caller, .. } = reply(&mut window).await else { panic!() };
            assert_eq!(caller, json!({ "terminal": from, "json": true }));
        }
        for id in ["k1", "k2", "k3", "kh"] {
            daemon.terminals.close(id).unwrap();
        }
    }

    #[tokio::test]
    async fn what_nobody_waits_on_a_window_for_any_more_is_forgotten() {
        let daemon = daemon();
        let (mut window, mut to_window) = connected(&daemon);
        says(&mut to_window, &Request::Answer { app: "dev.insulr.Insulr".into() }).await;
        assert!(matches!(reply(&mut window).await, Reply::Ok));
        let ask = || {
            let (answers, said) = mpsc::unbounded_channel();
            let kept = answers.downgrade();
            let asking = Asking { asked: json!({}), caller: json!({}), answers };
            daemon.windows.every()[0].1.send(asking).unwrap();
            (said, kept)
        };
        // One is passed on, one was asked by what has gone since, and one
        // still waits.
        let (mut passed, passed_kept) = ask();
        let Reply::Asked { number, .. } = reply(&mut window).await else { panic!() };
        let pass = Answered { number, said: Said { pass: true, ..Said::default() } };
        to_window.write_all(format!("{}\n", serde_json::to_string(&pass).unwrap()).as_bytes()).await.unwrap();
        assert!(passed.recv().await.unwrap().pass);
        drop(passed);
        let (gone, gone_kept) = ask();
        reply(&mut window).await;
        drop(gone);
        let (_waits, waits_kept) = ask();
        reply(&mut window).await;
        let (_last, _) = ask();
        reply(&mut window).await;
        assert_eq!([passed_kept, gone_kept, waits_kept].map(|kept| kept.strong_count()), [0, 0, 1]);
    }

    /// Sends `request` on a connection and gives what it answers.
    async fn asked(
        lines: &mut Lines<BufReader<OwnedReadHalf>>,
        write: &mut OwnedWriteHalf,
        request: &Request,
    ) -> Reply {
        let mut line = serde_json::to_vec(request).unwrap();
        line.push(b'\n');
        write.write_all(&line).await.unwrap();
        let line = tokio::time::timeout(Duration::from_secs(5), lines.next_line()).await.unwrap().unwrap().unwrap();
        serde_json::from_str(&line).unwrap()
    }

    /// Waits until `daemon` has `count` links.
    async fn links(daemon: &Daemon, count: usize) {
        let until = Instant::now() + Duration::from_secs(5);
        while daemon.links.count() != count {
            assert!(Instant::now() < until, "{} links, not {count}", daemon.links.count());
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    }

    #[tokio::test]
    async fn a_link_lasts_as_long_as_its_connection() {
        let daemon = daemon();
        let name = daemon.links.agent().to_path_buf();
        let link = |agent: &str| Request::Link {
            agent: Some(agent.into()),
            env: Vec::new(),
            from: Some("10.0.0.2 50022 10.0.0.9 22".into()),
        };
        let (mut first, mut first_end) = connected(&daemon);
        assert!(matches!(asked(&mut first, &mut first_end, &link("/tmp/ssh-a/agent.1")).await, Reply::Ok));
        assert_eq!((daemon.links.count(), fs::read_link(&name).ok()), (1, Some("/tmp/ssh-a/agent.1".into())));
        let (mut second, mut second_end) = connected(&daemon);
        assert!(matches!(asked(&mut second, &mut second_end, &link("/tmp/ssh-b/agent.2")).await, Reply::Ok));
        assert_eq!((daemon.links.count(), fs::read_link(&name).ok()), (2, Some("/tmp/ssh-b/agent.2".into())));
        // The newer one closing leaves the agent of the one that's left.
        drop((second, second_end));
        links(&daemon, 1).await;
        assert_eq!(fs::read_link(&name).ok(), Some("/tmp/ssh-a/agent.1".into()));
        drop((first, first_end));
        links(&daemon, 0).await;
        assert!(fs::symlink_metadata(&name).is_err());

        // An agent that isn't a full path is no link.
        let (mut bad, mut bad_end) = connected(&daemon);
        let refused = asked(&mut bad, &mut bad_end, &link("agent.sock")).await;
        assert!(matches!(&refused, Reply::Error { code, .. } if code == code::BAD_REQUEST), "{refused:?}");
        assert_eq!(daemon.links.count(), 0);
        let _ = fs::remove_dir(name.parent().unwrap());
    }

    #[tokio::test]
    async fn a_terminal_opened_as_a_login_has_this_machines_environment() {
        let daemon = daemon();
        let account = crate::links::Account::own().unwrap();
        let name = daemon.links.agent().to_path_buf();
        let (mut link, mut link_end) = connected(&daemon);
        let env = vec![("EDITOR".to_string(), "nvim".to_string()), ("OTHER".to_string(), "kept back".to_string())];
        let linked = Request::Link { agent: Some("/tmp/ssh-a/agent.1".into()), env, from: None };
        assert!(matches!(asked(&mut link, &mut link_end, &linked).await, Reply::Ok));

        let script = r#"test "$HOME" = "$1" && echo home-is-the-accounts
            test "$PATH" != /opener/bin && echo path-is-not-the-openers
            test "$SSH_AUTH_SOCK" = "$2" && echo agent-is-insulrds
            test "$PWD" = "$3" && echo starts-where-asked
            echo editor=$EDITOR other=${OTHER-none} only=${OPENER_ONLY-none}
            echo term=$TERM pane=$INSULR_PANE id=$INSULR_TERMINAL
            sleep 30"#;
        let tmp = std::env::temp_dir().canonicalize().unwrap();
        let argv = ["/bin/sh", "-c", script, "sh", &account.home, &name.to_string_lossy(), &tmp.to_string_lossy()];
        let sent = [
            ("HOME", "/opener/home"),
            ("PATH", "/opener/bin"),
            ("SSH_AUTH_SOCK", "/opener/agent"),
            ("OPENER_ONLY", "1"),
            ("TERM", "xterm-256color"),
            ("INSULR_PANE", "p7"),
            ("INSULR_TERMINAL", "another"),
        ];
        let open = Open {
            argv: argv.iter().map(|word| word.to_string()).collect(),
            cwd: Some(tmp),
            env: sent.iter().map(|(name, value)| (name.to_string(), value.to_string())).collect(),
            meta: String::new(),
            history: None,
            workspace: None,
            leave_running: false,
            login: true,
            take: vec!["EDITOR".into()],
        };
        let size = Size { rows: 12, cols: 80, ..Size::default() };
        let attach =
            Request::Attach { id: "l1".into(), size, history: false, open: Some(open), from: None, sizes: false };
        let (mut lines, mut end) = connected(&daemon);
        let attached = asked(&mut lines, &mut end, &attach).await;
        assert!(matches!(attached, Reply::Attached { created: true, .. }), "{attached:?}");
        let text = shows(&daemon, "l1", "id=l1").await;
        for line in [
            "home-is-the-accounts",
            "path-is-not-the-openers",
            "agent-is-insulrds",
            "starts-where-asked",
            "editor=nvim other=none only=none",
            "term=xterm-256color pane=p7 id=l1",
        ] {
            assert!(text.contains(line), "{line} isn't in:\n{text}");
        }
        assert!(daemon.terminals.get("l1").unwrap().info().login);
        daemon.terminals.close("l1").unwrap();
        drop((link, link_end));
        links(&daemon, 0).await;
        let _ = fs::remove_dir(name.parent().unwrap());
    }

    #[tokio::test]
    async fn a_terminal_isnt_opened_for_a_pane_that_has_gone() {
        let daemon = daemon();
        let attach = |id: &str| Request::Attach {
            id: id.into(),
            size: Size { rows: 10, cols: 60, ..Size::default() },
            history: true,
            open: Some(Open {
                argv: ["/bin/sh", "-c", "sleep 30; :"].map(String::from).to_vec(),
                cwd: None,
                env: Vec::new(),
                meta: String::new(),
                history: None,
                workspace: None,
                leave_running: false,
                login: false,
                take: Vec::new(),
            }),
            from: None,
            sizes: true,
        };
        // insulrd takes up what each asked only once it has gone, on a socket
        // it accepted, as its own are.
        let at = std::env::temp_dir().join(format!("insulrd-gone-{}", std::process::id()));
        let listener = tokio::net::UnixListener::bind(&at).unwrap();
        let asks = |lines: &[Request]| {
            let mut end = std::os::unix::net::UnixStream::connect(&at).unwrap();
            for line in lines {
                std::io::Write::write_all(&mut end, format!("{}\n", serde_json::to_string(line).unwrap()).as_bytes())
                    .unwrap();
            }
            // Dropped alone, it stays open while a program that another test
            // starts has a copy.
            end.shutdown(std::net::Shutdown::Both).unwrap();
        };
        for n in 0..40 {
            asks(&[attach(&format!("g{n}"))]);
        }
        asks(&[Request::Hello, Request::NotKept { id: "n1".into() }]);
        for _ in 0..41 {
            let (read, write) = listener.accept().await.unwrap().0.into_split();
            let _ = connection(daemon.clone(), BufReader::new(read), write).await;
        }
        fs::remove_file(&at).unwrap();
        for n in 0..40 {
            let id = format!("g{n}");
            assert!(daemon.terminals.get(&id).is_none());
            assert_eq!(daemon.terminals.gone(&id), Some(Gone::Failed("what asked for it has gone".into())));
        }
        // A pane that runs its program itself says so.
        let e = handle(&daemon, Request::Terminal { id: "n1".into(), wait_ms: 0 }, &Caller::Outside).await.unwrap_err();
        assert!(e.to_string().ends_with("the pane runs its program itself"), "{e}");
        // One that waits has its own, which stays once it goes.
        let (mut lines, mut end) = connected(&daemon);
        let attached = asked(&mut lines, &mut end, &attach("g2")).await;
        assert!(matches!(attached, Reply::Attached { created: true, .. }), "{attached:?}");
        drop((lines, end));
        tokio::time::sleep(Duration::from_millis(200)).await;
        assert!(!daemon.terminals.get("g2").unwrap().has_ended());
        // Kept by the insulrd before this one, one is closed once its pane
        // says that it runs the program itself.
        handle(&daemon, Request::NotKept { id: "g2".into() }, &Caller::Outside).await.unwrap();
        assert!(daemon.terminals.get("g2").is_none());
        assert_eq!(daemon.terminals.gone("g2"), Some(Gone::NotKept));
    }

    #[tokio::test]
    async fn says_what_runs_in_a_terminal_of_the_callers_workspace() {
        let daemon = daemon();
        open(&daemon, "r1", Some("app1"), "cd /etc; sleep 30; :").await;
        open(&daemon, "r2", Some("app2"), "sleep 30; :").await;
        let asks = |id: &str| Request::Process { id: id.into() };
        let pid = daemon.terminals.get("r1").unwrap().info().pid;
        let from = Caller::In { id: "r1".into(), workspace: Some("app1".into()) };
        let until = Instant::now() + Duration::from_secs(5);
        loop {
            let Ok(Reply::Process(process)) = handle(&daemon, asks("r1"), &Caller::Outside).await else {
                panic!("no process")
            };
            assert_eq!((process.pid, process.busy), (pid, false));
            if process.cwd.as_deref() == Some(std::path::Path::new("/etc")) {
                break;
            }
            assert!(Instant::now() < until, "{process:?}");
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        // what runs in r1 asks about r2, in another workspace
        let refused = handle(&daemon, asks("r2"), &from).await.unwrap_err();
        assert_eq!(Refused::code_of(&refused), Some(code::OTHER_WORKSPACE), "{refused}");
        assert!(handle(&daemon, asks("r1"), &from).await.is_ok());
        let refused = handle(&daemon, asks("none"), &Caller::Outside).await.unwrap_err();
        assert_eq!(Refused::code_of(&refused), Some(code::NOT_FOUND), "{refused}");
        for id in ["r1", "r2"] {
            daemon.terminals.close(id).unwrap();
        }
    }

    fn bell(daemon: &Daemon, terminal: &str) {
        daemon.events.tell(events::TERMINAL_BELL, Some(terminal), None, Value::Null);
    }

    #[tokio::test]
    async fn sends_what_is_kept_and_closes() {
        let daemon = daemon();
        bell(&daemon, "a1");
        daemon.events.tell(events::WORKSPACE_CREATED, None, Some("app1"), Value::Null);
        bell(&daemon, "a2");
        let (mut lines, _write) = following(&daemon, Follow { kept: true, ..Follow::default() });
        let mut seen = Vec::new();
        while let Some(event) = next(&mut lines).await {
            seen.push((event.seq, event.kind));
        }
        assert_eq!(
            seen,
            [
                (1, events::TERMINAL_BELL.to_string()),
                (2, events::WORKSPACE_CREATED.to_string()),
                (3, events::TERMINAL_BELL.to_string())
            ]
        );
        // only those of a kind, after one of them
        let after = Some(Cursor { boot: daemon.events.boot().to_string(), seq: 1 });
        let asked = Follow { kinds: vec![events::TERMINAL_BELL.into()], after, ..Follow::default() };
        let (mut lines, _write) = following(&daemon, asked);
        assert_eq!(next(&mut lines).await.map(|event| event.seq), Some(3));
        assert!(next(&mut lines).await.is_none());
        // and nothing from now on, without following
        let (mut lines, _write) = following(&daemon, Follow::default());
        assert!(next(&mut lines).await.is_none());
    }

    #[tokio::test]
    async fn follows_from_now_with_where_that_is() {
        let daemon = daemon();
        bell(&daemon, "a1");
        let (mut lines, write) = following(&daemon, Follow { follow: true, ..Follow::default() });
        let start = next(&mut lines).await.unwrap();
        assert_eq!((start.kind.as_str(), start.seq, start.boot.as_str()), (events::HEARTBEAT, 1, daemon.events.boot()));
        bell(&daemon, "a2");
        daemon.events.tell(events::TERMINAL_TITLE, Some("a2"), Some("app1"), json!({ "title": "vim" }));
        let event = next(&mut lines).await.unwrap();
        assert_eq!((event.seq, event.terminal.as_deref()), (2, Some("a2")));
        let event = next(&mut lines).await.unwrap();
        assert_eq!((event.seq, event.fields.get("title")), (3, Some(&json!("vim"))));
        // the reader going ends it
        let before = Arc::strong_count(&daemon);
        drop((lines, write));
        for _ in 0..200 {
            if Arc::strong_count(&daemon) < before {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        assert!(Arc::strong_count(&daemon) < before);
    }

    #[tokio::test(start_paused = true)]
    async fn a_quiet_stream_has_a_heartbeat() {
        let daemon = daemon();
        let (mut lines, _write) = following(&daemon, Follow { follow: true, ..Follow::default() });
        assert_eq!(next(&mut lines).await.unwrap().kind, events::HEARTBEAT);
        bell(&daemon, "a1");
        assert_eq!(next(&mut lines).await.unwrap().seq, 1);
        // with the clock stopped, waiting passes the time
        let line = lines.next_line().await.unwrap().unwrap();
        let Ok(Reply::Event { event: beat }) = serde_json::from_str(&line) else { panic!("{line}") };
        assert_eq!((beat.kind.as_str(), beat.seq), (events::HEARTBEAT, 1));
    }

    #[tokio::test]
    async fn says_when_events_were_missed() {
        let daemon = daemon();
        for _ in 0..5000 {
            bell(&daemon, "a1");
        }
        let last = daemon.events.last();
        let boot = daemon.events.boot().to_string();
        // from another insulrd, from before what's kept, and from one that
        // hasn't happened
        for after in [
            Cursor { boot: "another".into(), seq: 3 },
            Cursor { boot: boot.clone(), seq: 3 },
            Cursor { boot: boot.clone(), seq: last + 10 },
        ] {
            let asked = Follow { after: Some(after), follow: true, ..Follow::default() };
            let (mut lines, _write) = following(&daemon, asked);
            let missed = next(&mut lines).await.unwrap();
            assert_eq!((missed.kind.as_str(), missed.seq, missed.boot.as_str()), (events::MISSED, last, boot.as_str()));
            assert_eq!(Value::Object(missed.fields), json!({ "workspaces": [], "terminals": [] }));
        }
        // one that's still kept isn't
        let asked = Follow { after: Some(Cursor { boot, seq: last - 2 }), follow: true, ..Follow::default() };
        let (mut lines, _write) = following(&daemon, asked);
        assert_eq!(next(&mut lines).await.unwrap().kind, events::HEARTBEAT);
        assert_eq!(next(&mut lines).await.unwrap().seq, last - 1);
        assert_eq!(next(&mut lines).await.unwrap().seq, last);
        // and one slow to read gets what was kept meanwhile, in order
        let (mut lines, _write) = following(&daemon, Follow { follow: true, ..Follow::default() });
        assert_eq!(next(&mut lines).await.unwrap().kind, events::HEARTBEAT);
        for _ in 0..3000 {
            bell(&daemon, "a2");
        }
        for seq in last + 1..=last + 3000 {
            assert_eq!(next(&mut lines).await.unwrap().seq, seq);
        }
    }

    #[tokio::test]
    async fn missed_events_come_with_what_runs_now() {
        let daemon = daemon();
        let open = Open {
            argv: vec!["/bin/sh".into(), "-c".into(), "sleep 10".into()],
            cwd: None,
            env: vec![("PATH".into(), std::env::var("PATH").unwrap())],
            meta: String::new(),
            history: None,
            workspace: Some("app1".into()),
            leave_running: false,
            login: false,
            take: Vec::new(),
        };
        let size = Size { rows: 10, cols: 40, xpixel: 0, ypixel: 0 };
        daemon.terminals.find_or_open("m1", size, Some(open)).await.unwrap();
        let asked = Follow { after: Some(Cursor { boot: "another".into(), seq: 3 }), ..Follow::default() };
        let (mut lines, _write) = following(&daemon, asked);
        let missed = next(&mut lines).await.unwrap();
        assert_eq!(
            missed.fields.get("terminals"),
            Some(&json!([{ "terminal": "m1", "workspace": "app1", "title": "" }]))
        );
        assert!(next(&mut lines).await.is_none());
        daemon.terminals.close("m1").unwrap();
    }

    #[tokio::test]
    async fn passes_over_kinds_it_doesnt_know() {
        let daemon = daemon();
        bell(&daemon, "a1");
        daemon.events.tell(events::WORKSPACE_CREATED, None, Some("app1"), Value::Null);
        // as a newer app asks for a kind only a newer insulrd has
        let kinds = vec!["terminal.dreamed".into(), events::TERMINAL_BELL.into()];
        let (mut lines, _write) = following(&daemon, Follow { kinds, kept: true, ..Follow::default() });
        assert_eq!(next(&mut lines).await.map(|event| event.kind), Some(events::TERMINAL_BELL.to_string()));
        assert!(next(&mut lines).await.is_none());
        // asked for only kinds it doesn't know, it sends none, rather than
        // every kind
        let kinds = vec!["terminal.dreamed".into()];
        let (mut lines, _write) = following(&daemon, Follow { kinds, kept: true, ..Follow::default() });
        assert!(next(&mut lines).await.is_none());
        // nor is the stream's own a kind to ask for
        let kinds = vec![events::HEARTBEAT.into()];
        let (mut lines, _write) = following(&daemon, Follow { kinds, kept: true, ..Follow::default() });
        assert!(next(&mut lines).await.is_none());
    }

    #[tokio::test]
    async fn takes_the_apps_events_and_no_others() {
        let daemon = daemon();
        let told = |kind: &str, fields: Value| Told {
            kind: kind.into(),
            terminal: Some("a1".into()),
            workspace: Some("app1".into()),
            fields: fields.as_object().cloned().unwrap_or_default(),
        };
        let emit = |events: Vec<Told>| handle(&daemon, Request::Emit { events }, &Caller::Outside);
        let took = emit(vec![
            told(events::PANE_OPENED, json!({ "pane": 4, "pane_kind": "terminal" })),
            told(events::TRIGGER_MATCHED, json!({ "pattern": "error", "action": "notify", "pane": 4 })),
        ]);
        assert!(matches!(took.await, Ok(Reply::Ok)));
        let (mut lines, _write) = following(&daemon, Follow { kept: true, ..Follow::default() });
        let opened = next(&mut lines).await.unwrap();
        assert_eq!(
            (opened.seq, opened.kind.as_str(), opened.terminal.as_deref()),
            (1, events::PANE_OPENED, Some("a1"))
        );
        assert_eq!(Value::Object(opened.fields), json!({ "pane": 4, "pane_kind": "terminal" }));
        assert_eq!(next(&mut lines).await.unwrap().fields.get("action"), Some(&json!("notify")));
        // insulrd's own kinds aren't the app's to tell of, and one refused
        // keeps the rest out
        let mixed =
            vec![told(events::TAB_OPENED, json!({ "tab": 1 })), told(events::TERMINAL_EXITED, json!({ "status": 0 }))];
        assert!(emit(mixed).await.is_err());
        assert!(emit(vec![told(events::COMMAND_FINISHED, json!({ "duration": 1.0 }))]).await.is_err());
        assert!(emit(vec![told("heartbeat", Value::Null)]).await.is_err());
        let mut bad = told(events::TAB_OPENED, Value::Null);
        bad.terminal = Some("../x".into());
        assert!(emit(vec![bad]).await.is_err());
        let mut bad = told(events::TAB_OPENED, Value::Null);
        bad.workspace = Some("a/b/c".into());
        assert!(emit(vec![bad]).await.is_err());
        let long = told(events::NOTIFICATION_SENT, json!({ "body": "x".repeat(TOLD_AT_MOST) }));
        assert!(emit(vec![long]).await.is_err());
        let many = (0..=TOLD_AT_ONCE).map(|_| told(events::TAB_OPENED, Value::Null)).collect();
        assert!(emit(many).await.is_err());
        assert_eq!(daemon.events.last(), 2);
    }
}
