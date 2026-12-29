//! The terminals insulrd keeps running, so that what runs in them outlives
//! the window that shows them.
//!
//! Each is a pseudoterminal whose master insulrd holds, the process started
//! on its other end, and a `Screen` that follows what the process writes.
//! Connections attach to one (`Request::Attach`): they get what redraws
//! its screen, then its output as it comes, and send it what's typed and
//! its size. A terminal with nothing attached keeps running.
//!
//! Under systemd, insulrd also gives each master to the service manager's
//! file descriptor store, and writes down what the terminal is in
//! `$XDG_RUNTIME_DIR/insulr/terminals`. The insulrd started next gets the
//! masters back and carries on with them (`Terminals::adopt`). What runs
//! in each terminal is in a scope of its own (see `scopes`).

use std::collections::{HashMap, HashSet, VecDeque};
use std::future::Future;
use std::io;
use std::os::fd::{AsFd, OwnedFd};
use std::os::unix::process::ExitStatusExt;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::process::Stdio;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use anyhow::{Context, Result, bail};
use insulr_core::agents::{self, AgentState, Report, Said};
use insulr_core::api::{Refused, code};
use insulr_core::child::Starts;
use insulr_core::fds::Asker;
use insulr_core::signals::{self, Signal};
use insulr_core::terminals::{self, Info, Open, Size};
use insulr_core::{Workspace, events, keys, paths, units, whole};
use rustix::fs::{Mode, OFlags};
use rustix::io::ioctl_fionbio;
use rustix::process::{Pid, PidfdFlags, Resource, Rlimit, getrlimit, pidfd_open, setrlimit};
use rustix::pty::{OpenptFlags, grantpt, openpt, ptsname, unlockpt};
use rustix::termios::{
    InputModes, LocalModes, OptionalActions, Winsize, tcgetattr, tcgetpgrp, tcgetsid, tcgetwinsize, tcsetattr,
    tcsetwinsize,
};
use sd_notify::NotifyState;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use tokio::io::Interest;
use tokio::io::unix::AsyncFd;
use tokio::sync::mpsc::error::TrySendError;
use tokio::sync::{Notify, Semaphore, mpsc, oneshot};
use tokio::time::Instant;

use crate::draft::Draft;
use crate::events::{Log, text};
use crate::scopes::Scopes;
use crate::screen::{self, ColorAnswers, DEFAULT_HISTORY, Screen};
use crate::state::Locked;
use crate::tail::{self, Tail};

/// The size of a terminal nothing has given a size.
const DEFAULT_SIZE: Size = Size { rows: 24, cols: 80, xpixel: 0, ypixel: 0 };
/// How much output can wait for a connection, in bytes and in messages,
/// before it counts as behind. What the program writes after that isn't
/// sent to it: once it has taken what was waiting, it gets what redraws
/// the screen instead, as with tmux.
const BEHIND: usize = 4 << 20;
const BEHIND_MESSAGES: usize = 1024;
/// How often a connection that's behind is looked at, to redraw it once it
/// has caught up.
const CATCH_UP: Duration = Duration::from_millis(50);
/// How long the frame that ends a terminal waits for a connection with no
/// room for it.
const LAST_FRAME: Duration = Duration::from_secs(5);
/// The most kept of what's typed while the program isn't reading. While
/// that much waits, what a connection sends isn't read.
const TYPED_AHEAD: usize = 1 << 20;
/// The longest output frame of a redraw.
const REDRAW_FRAME: usize = 32 * 1024;
/// How many times what a program wrote is read, a few KB each, before what
/// was read is let go on to the connections.
const READS_AT_ONCE: usize = 8;
/// How long a title stays the same before an event tells of it. Programs
/// that animate theirs change it several times a second while they work.
const TITLE_SETTLES: Duration = Duration::from_secs(1);
/// Someone pressed a key in the terminal this recently: they're typing
/// there, whatever the keys did.
const TYPING: Duration = Duration::from_secs(1);
/// How long after the terminal changes size a prompt mark is the shell
/// drawing its prompt again for the new size, as bash and zsh do, rather
/// than prompting anew. Over ssh the far shell's can take a while.
const REDRAWN_WITHIN: Duration = Duration::from_secs(2);
/// How long after a shell says where it is an event tells of it, when
/// that's somewhere else by then: shells say at every prompt.
const DIRECTORY_SETTLES: Duration = Duration::from_millis(100);
/// How long after an event told of a bell the next one waits, and the most
/// notifications events tell of in that time: a program can ask for either
/// as fast as it writes.
const BELL_EVERY: Duration = Duration::from_secs(1);
/// How often a terminal tells how far its program is, at most: the
/// latest, once it has changed.
const PROGRESS_EVERY: Duration = Duration::from_secs(1);
/// How often a terminal tells what its agent says while its state stays
/// the same, at most: an agent can say what it's doing as fast as it
/// writes. A new state is told at once.
const SAID_EVERY: Duration = Duration::from_secs(1);
const NOTIFICATIONS_EVERY: Duration = Duration::from_secs(1);
const NOTIFICATIONS_AT_ONCE: u32 = 4;
/// The most commands a terminal tells have finished in a second: a script
/// pasted at the prompt runs a line after another.
const FINISHED_AT_ONCE: u32 = 8;
/// How long a command has run when its program is looked at, for what
/// `command.finished` calls it: long enough for the shell to have started
/// it in the foreground.
const NAMED_AFTER: Duration = Duration::from_millis(400);
/// How long the D mark of a command that ended without one has to come
/// before `command.finished` tells of it without its status, or with the
/// one vte.sh's hook said: vte.sh's D mark comes in the prompt after its
/// signal that the shell prompts, which ends the command too.
const STATUS_WITHIN: Duration = Duration::from_millis(300);
/// The most connections waiting for a terminal to show something new.
const READERS: usize = 64;
/// How long a terminal shows nothing new before insulrd looks at whether
/// its program reads a line without showing it, and how often it looks
/// again while one does: a program can stop reading without writing.
const HIDDEN_INPUT_SETTLES: Duration = Duration::from_secs(1);
const HIDDEN_INPUT_EVERY: Duration = Duration::from_secs(2);
/// How long what outlives a closed terminal's hang-up has to end by itself
/// before insulrd ends it, and how long what it then asks to end has before
/// it's killed, when the terminal has no scope to stop.
const LEFTOVERS_WITHIN: Duration = Duration::from_secs(1);
const TERM_WITHIN: Duration = Duration::from_secs(2);
/// The longest `Terminals::close_unseen` waits for the terminal to have
/// gone, which takes no time while its task runs.
const CLOSES_WITHIN: Duration = Duration::from_secs(5);

/// Why a terminal isn't opened for a connection that has closed.
const ASKER_GONE: &str = "what asked for it has gone";

/// How many terminals that are gone are kept in mind, with what became of
/// them.
const GONE_KEPT: usize = 64;

/// The limit on open files insulrd started with, which the programs it
/// starts get back: a program using `select` breaks on more.
static STARTING_FILES: OnceLock<Rlimit> = OnceLock::new();

/// Raises the limit on open files as far as it goes, since every terminal
/// and connection holds some.
pub fn raise_file_limit() {
    let limit = getrlimit(Resource::Nofile);
    if limit.current == limit.maximum {
        return;
    }
    if setrlimit(Resource::Nofile, Rlimit { current: limit.maximum, ..limit }).is_ok() {
        let _ = STARTING_FILES.set(limit);
    }
}

/// Which of its terminals insulrd is asked from, as the token beside the
/// request says.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Caller {
    /// None: there's no token.
    Outside,
    /// This one, which is in this workspace, or in a Host view.
    In { id: String, workspace: Option<String> },
    /// One insulrd doesn't know the token of, as when it has ended and
    /// what was started there goes on.
    Unknown,
}

pub struct Terminals {
    known: Mutex<HashMap<String, Handle>>,
    /// Which terminal each token is of, by the token's hash, so that neither
    /// what's written down nor how long a look takes gives a token away.
    tokens: Mutex<HashMap<String, Caller>>,
    /// For each id something asks for a terminal by, or shows one of, the
    /// turn to open it, and what else its claims share (see `Claim`).
    claimed: Mutex<HashMap<String, Claimed>>,
    /// Told when a terminal opens.
    opened: Notify,
    store: Arc<Store>,
    /// Where what happens to a terminal is told of.
    events: Arc<Log>,
    /// What puts each terminal in a scope of its own, once there's that.
    scopes: OnceLock<Scopes>,
    /// What became of the last few terminals that are gone, by id, for
    /// what waits for one of them to be told (see `gone`).
    gone: Mutex<VecDeque<(String, Gone)>>,
    /// How many closed terminals have what's left of them still to end.
    ending: AtomicUsize,
}

/// What reaches a terminal's task, and what it last said of itself.
#[derive(Clone)]
pub struct Handle {
    commands: mpsc::UnboundedSender<Command>,
    info: Arc<Mutex<Info>>,
    /// Room in what's typed ahead, a permit a byte.
    room: Arc<Semaphore>,
    /// Held by what waits for an agent to be done, or for the shell's
    /// prompt, to type something, so that each has its turn.
    pub waiting: Arc<tokio::sync::Mutex<()>>,
    /// Held while something types into it for a connection, so that what
    /// two send doesn't interleave.
    pub sending: Arc<tokio::sync::Mutex<()>>,
}

enum Command {
    Attach {
        client: Client,
        replay: Option<bool>,
    },
    Detach(u64),
    /// Give it this connection's size.
    TakeSize(u64),
    Input(u64, Vec<u8>),
    Resize(u64, Size),
    /// Hang up.
    Close,
    /// Write down what it shows, for the insulrd that takes over.
    Save(oneshot::Sender<()>),
    /// Say what it shows (see `Handle::read`).
    Read(Reader),
    /// Say the last lines it shows, this many, down to the cursor's, and
    /// the directory a shell on another machine is in.
    LastLines(usize, oneshot::Sender<(String, Option<String>)>),
    /// Drop what's typed until its program reads keys as they come.
    DropTyped,
    /// Type this, for insulrd itself: no connection typed it.
    Type(Vec<u8>),
    /// Press these keys, as the program's modes say to send them; say
    /// whether there was a program to send them to.
    Keys(Vec<keys::Key>, oneshot::Sender<bool>),
    /// Send what the program writes from now on to this, a line at a time.
    Follow(mpsc::Sender<tail::Written>),
    /// Say what `Peek` has.
    Peek(oneshot::Sender<Peek>),
    /// An agent's report from elsewhere than its output.
    Report(Report),
    /// Someone has seen it.
    Seen,
    /// Append its output to a file, or with `None` stop; say which file.
    Log(Option<PathBuf>, oneshot::Sender<Result<Option<PathBuf>, String>>),
    /// Say what its program last copied with OSC 52.
    Copied(oneshot::Sender<Option<terminals::Copy>>),
    /// Say which process group is in its foreground.
    Foreground(oneshot::Sender<Option<i32>>),
}

/// A connection waiting to be told what a terminal shows.
struct Reader {
    history: usize,
    last_command: bool,
    /// The screen with its colors (see `Screen::colored`).
    colored: bool,
    /// Once it shows more than at this revision.
    after: Option<u64>,
    reply: oneshot::Sender<Shown>,
}

/// What a terminal showed when it was read.
pub struct Shown {
    pub revision: u64,
    pub text: String,
    /// When the last command was read, its command line, as far as the
    /// shell's marks say.
    pub command: Option<String>,
}

/// What `Handle::send` looks at before typing into a terminal.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Peek {
    /// What an agent in it last said, as its pane shows it, while it's
    /// there.
    pub state: Option<String>,
    /// Someone has typed at its program's prompt and not sent it, or
    /// pressed a key there just now.
    pub busy: bool,
    /// Its program takes pastes bracketed.
    pub bracketed: bool,
    /// How many turns the agent in it has finished (see `Agent::turns`).
    pub turns: u64,
    /// How many it has stopped, finished or not (see `Agent::stops`).
    pub stops: u64,
    /// Its shell waits at its prompt in the foreground, so no agent runs
    /// there, as far as the shell's OSC 133 marks say.
    pub shell_waits: bool,
    /// What its shell's marks have said of the commands at its prompt.
    pub marks: screen::Marks,
    /// Counts what its program wrote (see `Terminal::revision`).
    pub revision: u64,
}

/// A connection attached to a terminal.
struct Client {
    id: u64,
    /// Where its frames go.
    frames: mpsc::Sender<Vec<u8>>,
    /// The bytes of them it hasn't taken yet.
    waiting: Arc<AtomicUsize>,
    size: Size,
    /// When it last attached or typed, in turns: the terminal has the size
    /// of the one that did last.
    turn: u64,
    /// Output was dropped for it. Once it has taken what was queued, it's
    /// redrawn.
    behind: bool,
    answers: ColorAnswers,
    /// What it said it is, which the others are told while it has the size.
    from: String,
    /// It's told with `SIZED` frames who has the size.
    sizes: bool,
}

/// Where the frames for a connection arrive, as `Handle::attach` gives
/// them.
pub struct Frames {
    receiver: mpsc::Receiver<Vec<u8>>,
    waiting: Arc<AtomicUsize>,
}

impl Frames {
    /// The next frames, one or more, or `None` once the terminal is over.
    pub async fn recv(&mut self) -> Option<Vec<u8>> {
        let frames = self.receiver.recv().await?;
        self.waiting.fetch_sub(frames.len(), Ordering::Relaxed);
        Some(frames)
    }
}

impl Client {
    /// Queues `frames` for it, unless that would leave more than `limit`
    /// bytes waiting.
    fn send(&self, frames: Vec<u8>, limit: usize) -> Result<(), TrySendError<Vec<u8>>> {
        let len = frames.len();
        if self.waiting.load(Ordering::Relaxed).saturating_add(len) > limit {
            return Err(TrySendError::Full(frames));
        }
        self.waiting.fetch_add(len, Ordering::Relaxed);
        self.frames.try_send(frames).inspect_err(|_| {
            self.waiting.fetch_sub(len, Ordering::Relaxed);
        })
    }

    /// Whether it has taken all that was queued for it.
    fn caught_up(&self) -> bool {
        self.waiting.load(Ordering::Relaxed) == 0
    }
}

/// What's written down of a terminal for the insulrd that takes over.
#[derive(Clone, Serialize, Deserialize)]
struct Record {
    info: Info,
    /// When its process started, in clock ticks since boot: a process with
    /// its pid and another start isn't it.
    started: u64,
    history: usize,
    /// The hash of its token (see `Terminals::tokens`): none for one opened
    /// by an insulrd from before tokens, or that nothing was known of.
    #[serde(default)]
    token: Option<String>,
}

/// The service manager's store of file descriptors, which keeps the
/// masters for the insulrd started next.
struct Store {
    /// Whether there's a service manager to keep them.
    on: bool,
    /// The most it keeps, `FileDescriptorStoreMax`, which systemd gives as
    /// `$FDSTORE`. It closes any it's given past that, and says so only in
    /// its own log.
    max: Option<usize>,
    /// The terminals it has the masters of.
    held: Mutex<HashSet<String>>,
}

impl Handle {
    pub fn info(&self) -> Info {
        self.info.locked().clone()
    }

    /// Its `info`, in the directory its program is in now while it runs,
    /// else the one it started in.
    pub fn listed(&self) -> Info {
        let mut info = self.info();
        if info.ended.is_none()
            && let Some(dir) = directory(info.pid)
        {
            info.cwd = Some(dir);
        }
        info
    }

    /// Attaches a connection of `size`: its frames arrive on what's
    /// returned, after what redraws the screen (`replay`, with the lines
    /// that scrolled out of view when true). With no `replay` it's redrawn
    /// only if the program wrote something while nothing was attached. The
    /// number is for the calls that follow.
    #[cfg(test)]
    pub fn attach(&self, size: Size, replay: Option<bool>) -> (u64, Frames) {
        self.attach_as(size, replay, None, false)
    }

    /// Attaches a connection that says what it is, `from`, which the others
    /// are told while it has the size, and with `sizes`, is told itself
    /// who has it (see `terminals::SIZED`).
    pub fn attach_as(&self, size: Size, replay: Option<bool>, from: Option<String>, sizes: bool) -> (u64, Frames) {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        let id = NEXT.fetch_add(1, Ordering::Relaxed);
        let (frames, receiver) = mpsc::channel(BEHIND_MESSAGES);
        let waiting = Arc::new(AtomicUsize::new(0));
        let client = Client {
            id,
            frames,
            waiting: waiting.clone(),
            size,
            turn: 0,
            behind: false,
            answers: ColorAnswers::default(),
            from: from.unwrap_or_else(|| "another window".into()),
            sizes,
        };
        let _ = self.commands.send(Command::Attach { client, replay });
        (id, Frames { receiver, waiting })
    }

    pub fn detach(&self, client: u64) {
        let _ = self.commands.send(Command::Detach(client));
    }

    /// Gives the terminal the size of connection `client`, as its typing
    /// would.
    pub fn take_size(&self, client: u64) {
        let _ = self.commands.send(Command::TakeSize(client));
    }

    /// Passes on what was typed at `client`, once there's room for it.
    /// Until then the connection's next frames wait, and as its socket
    /// fills, so does what's typed there.
    pub async fn input(&self, client: u64, bytes: Vec<u8>) {
        let Ok(room) = self.room.acquire_many(permits(&bytes) as u32).await else { return };
        room.forget();
        let _ = self.commands.send(Command::Input(client, bytes));
    }

    pub fn resize(&self, client: u64, size: Size) {
        let _ = self.commands.send(Command::Resize(client, size));
    }

    /// Whether its program has ended, and it's kept for what it printed.
    pub fn has_ended(&self) -> bool {
        self.info.locked().ended.is_some()
    }

    /// What the terminal shows as text, with at most `history` lines from
    /// above it, or with `last_command` what the last command at its
    /// prompt printed and its command line; and its revision. With `after`,
    /// it first waits up to `wait` for it to show more than at that
    /// revision, unless its program has ended, and says whether it did.
    /// `None` once it has gone.
    pub async fn read(
        &self,
        history: usize,
        last_command: bool,
        colored: bool,
        after: Option<u64>,
        wait: Duration,
    ) -> Option<(Shown, bool)> {
        let ask = |after| {
            let (reply, answer) = oneshot::channel();
            let sent = self.commands.send(Command::Read(Reader { history, last_command, colored, after, reply }));
            sent.ok().map(|()| answer)
        };
        if after.is_some()
            && let Ok(Ok(shown)) = tokio::time::timeout(wait, ask(after)?).await
        {
            let more = after.is_none_or(|after| shown.revision > after);
            return Some((shown, more));
        }
        let shown = ask(None)?.await.ok()?;
        Some((shown, after.is_none()))
    }

    /// The last `lines` of what the terminal shows, down to the one its
    /// cursor is on, and the directory a shell on another machine is in
    /// (see `far_directory`). `None` once it has ended.
    pub async fn last_lines(&self, lines: usize) -> Option<(String, Option<String>)> {
        let (reply, answer) = oneshot::channel();
        self.commands.send(Command::LastLines(lines, reply)).ok()?;
        answer.await.ok()
    }

    /// Drops what's typed into the terminal until its program reads keys
    /// as they come (see `Terminal::deaf`).
    pub fn drop_typed(&self) {
        let _ = self.commands.send(Command::DropTyped);
    }

    /// Types `bytes` into the terminal, as insulrd: what's typed ahead
    /// already comes first.
    pub fn type_bytes(&self, bytes: Vec<u8>) {
        let _ = self.commands.send(Command::Type(bytes));
    }

    /// Presses `keys` in the terminal, after what's typed ahead, sent as
    /// the modes its program has set say. False when its program has
    /// ended.
    pub async fn press(&self, keys: Vec<keys::Key>) -> bool {
        let (reply, answer) = oneshot::channel();
        self.commands.send(Command::Keys(keys, reply)).is_ok() && answer.await.unwrap_or(false)
    }

    /// The lines its program writes from now on, a lot at a time, the last
    /// with how it ended. `None` once it has gone.
    pub fn follow_lines(&self) -> Option<mpsc::Receiver<tail::Written>> {
        let (to, from) = mpsc::channel(tail::QUEUED);
        self.commands.send(Command::Follow(to)).ok()?;
        Some(from)
    }

    /// What decides whether and how to type into it. `None` once it has
    /// ended.
    pub async fn peek(&self) -> Option<Peek> {
        let (reply, answer) = oneshot::channel();
        self.commands.send(Command::Peek(reply)).ok()?;
        answer.await.ok()
    }

    /// Takes an agent's report, as its output would carry it.
    pub fn report(&self, report: Report) {
        let _ = self.commands.send(Command::Report(report));
    }

    /// Someone has seen the terminal: an agent there that's done is idle,
    /// one that failed has been seen to, and one that has gone is
    /// forgotten.
    pub fn seen(&self) {
        let _ = self.commands.send(Command::Seen);
    }

    /// Appends what its program writes to the file at `path`, or with
    /// `None` stops. Says the file it appends to now.
    pub async fn log(&self, path: Option<PathBuf>) -> Result<Option<PathBuf>> {
        let (reply, answer) = oneshot::channel();
        self.commands.send(Command::Log(path, reply)).ok().context("the terminal has ended")?;
        answer.await.context("the terminal has ended")?.map_err(anyhow::Error::msg)
    }

    /// What its program last copied with OSC 52.
    pub async fn copied(&self) -> Option<terminals::Copy> {
        let (reply, answer) = oneshot::channel();
        self.commands.send(Command::Copied(reply)).ok()?;
        answer.await.ok().flatten()
    }

    /// What runs in it now: the process insulrd started and where it is,
    /// and the program in the terminal's foreground while that's another.
    /// `None` once its program has ended.
    pub async fn process(&self) -> Option<terminals::Process> {
        let (reply, answer) = oneshot::channel();
        self.commands.send(Command::Foreground(reply)).ok()?;
        let group = answer.await.ok()?;
        let pid = {
            let info = self.info.locked();
            if info.ended.is_some() {
                return None;
            }
            info.pid
        };
        // What leads the foreground group is the program a shell started
        // there, as the app took it to be when it read this itself.
        let foreground = group.filter(|group| *group > 0 && *group != pid);
        Some(terminals::Process {
            pid,
            argv: command_line(pid),
            busy: foreground.is_some(),
            foreground: foreground.map(|pid| terminals::Running { pid, argv: command_line(pid), cwd: directory(pid) }),
            cwd: directory(pid),
            editor_cwd: directory(last_of_its_name(pid)),
        })
    }
}

/// The room `typed` takes in what's typed ahead.
fn permits(typed: &[u8]) -> usize {
    typed.len().min(TYPED_AHEAD)
}

impl Terminals {
    pub fn new(events: Arc<Log>) -> Arc<Terminals> {
        Arc::new(Terminals {
            known: Mutex::default(),
            tokens: Mutex::default(),
            claimed: Mutex::default(),
            opened: Notify::new(),
            store: Arc::new(Store::new()),
            events,
            scopes: OnceLock::new(),
            gone: Mutex::default(),
            ending: AtomicUsize::new(0),
        })
    }

    /// Whether what's left of a terminal closed a moment ago is still to
    /// end.
    pub fn ending_leftovers(&self) -> bool {
        self.ending.load(Ordering::Relaxed) > 0
    }

    /// Waits, `within` at most, until nothing's left of closed terminals to
    /// end.
    pub async fn leftovers_ended(&self, within: Duration) {
        let until = Instant::now() + within;
        while self.ending_leftovers() && Instant::now() < until {
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    }

    /// Ends what still runs of a terminal closed a moment ago, `left`, once
    /// it has had `LEFTOVERS_WITHIN` to end by itself: the service manager
    /// stops its scope, or, where terminals have none or it doesn't, what's
    /// still in its session is asked to end and then killed.
    async fn end_leftovers(&self, left: Leftovers) {
        tokio::time::sleep(LEFTOVERS_WITHIN).await;
        if let Some(scopes) = self.scopes.get() {
            let names = left.scope.map_or_else(
                || {
                    vec![
                        units::terminal_scope(&left.id),
                        units::terminal_scope(&format!("{}_{}", left.id, left.leader)),
                    ]
                },
                |scope| vec![scope],
            );
            if scopes.stop(names).await {
                tracing::debug!("terminal {}: stopped its scope", left.id);
                return;
            }
        }
        let ended = in_session(left.leader, left.started);
        if ended.is_empty() {
            return;
        }
        tracing::debug!("terminal {}: ending {ended:?}, left in its session", left.id);
        for pid in &ended {
            signals::send(*pid, Signal::TERM);
        }
        tokio::time::sleep(TERM_WITHIN).await;
        for pid in in_session(left.leader, left.started) {
            signals::send(pid, Signal::KILL);
        }
    }

    /// Puts what runs in each terminal opened from now on in a scope of
    /// its own.
    pub fn use_scopes(&self, scopes: Scopes) {
        let _ = self.scopes.set(scopes);
    }

    pub fn is_empty(&self) -> bool {
        self.known.locked().is_empty()
    }

    /// Whether the service manager keeps the terminals for the insulrd
    /// started next.
    pub fn outlive_insulrd(&self) -> bool {
        self.store.on
    }

    /// Oldest first, each in the directory its program is in now.
    pub fn list(&self) -> Vec<Info> {
        let mut all: Vec<Info> = self.known.locked().values().map(Handle::listed).collect();
        all.sort_by(|a, b| (a.created, &a.id).cmp(&(b.created, &b.id)));
        all
    }

    pub fn get(&self, id: &str) -> Option<Handle> {
        self.known.locked().get(id).cloned()
    }

    /// The terminal `token` is of.
    pub fn caller(&self, token: &str) -> Caller {
        self.tokens.locked().get(&hash_of(token)).cloned().unwrap_or(Caller::Unknown)
    }

    /// Forgets the token of terminal `id`. What still has it, though the
    /// terminal is gone, is `Caller::Unknown`.
    fn forget_token(&self, id: &str) {
        self.tokens.locked().retain(|_, of| !matches!(of, Caller::In { id: known, .. } if known == id));
    }

    /// The terminal `id`, once there is one, if that's within `wait` and
    /// it isn't gone (see `gone`).
    pub async fn wait_for(&self, id: &str, wait: Duration) -> Option<Handle> {
        let deadline = Instant::now() + wait;
        loop {
            let opened = self.opened.notified();
            tokio::pin!(opened);
            // Registered before looking, so one opened meanwhile isn't
            // missed.
            opened.as_mut().enable();
            if let Some(handle) = self.get(id) {
                return Some(handle);
            }
            if self.gone(id).is_some() {
                return None;
            }
            if tokio::time::timeout_at(deadline, opened).await.is_err() {
                return self.get(id);
            }
        }
    }

    /// What became of terminal `id`, when it's among the last `GONE_KEPT`
    /// to go and none by its id has opened since.
    pub fn gone(&self, id: &str) -> Option<Gone> {
        self.gone.locked().iter().rev().find(|(gone, _)| gone == id).map(|(_, how)| how.clone())
    }

    /// Keeps what became of terminal `id`, and tells what waits for it.
    pub fn went(&self, id: &str, how: Gone) {
        let mut gone = self.gone.locked();
        if gone.len() >= GONE_KEPT {
            gone.pop_front();
        }
        gone.push_back((id.to_string(), how));
        drop(gone);
        self.opened.notify_waiters();
    }

    /// A claim to terminal `id`, whether or not there's one yet.
    pub fn claim(self: &Arc<Self>, id: &str) -> Claim {
        let mut claimed = self.claimed.locked();
        let entry = claimed.entry(id.to_string()).or_default();
        entry.claims += 1;
        Claim { id: id.to_string(), turn: entry.turn.clone(), terminals: self.clone() }
    }

    /// Closes the terminal of `claim`, if it was opened and nothing has
    /// shown it, and there's no other claim to it. Once this returns it has
    /// gone, so that what claims the id from then on opens its own.
    pub async fn close_unseen(&self, claim: &Claim) {
        let _turn = claim.turn.lock().await;
        let alone = self.claimed.locked().get(&claim.id).is_some_and(|entry| entry.unseen && entry.claims == 1);
        let Some(handle) = self.get(&claim.id).filter(|_| alone) else { return };
        tracing::info!("terminal {} is closed: what asked for it has gone, and nothing shows it", claim.id);
        let _ = handle.commands.send(Command::Close);
        let until = Instant::now() + CLOSES_WITHIN;
        while self.get(&claim.id).is_some() && Instant::now() < until {
            tokio::time::sleep(Duration::from_millis(2)).await;
        }
    }

    /// The pane that was to show terminal `id` runs its program itself, so
    /// one of that id, which the insulrd before this opened for the pane,
    /// is closed unless something shows it.
    pub async fn not_kept(self: &Arc<Self>, id: &str) {
        let claim = self.claim(id);
        claim.set_unseen(true);
        self.close_unseen(&claim).await;
        if self.get(id).is_none() {
            self.went(id, Gone::NotKept);
        }
    }

    /// `find_or_open_for`, for nobody who could go.
    #[cfg(test)]
    pub async fn find_or_open(self: &Arc<Self>, id: &str, size: Size, open: Option<Open>) -> Result<(Handle, bool)> {
        self.find_or_open_for(id, size, open, None).await
    }

    /// The terminal `id`, opened as `open` says when there's none, and
    /// whether this opened it. Its program starts on a blocking thread, as
    /// it waits there for its scope, and the terminal's task starts here,
    /// so that on a runtime of one thread, what attaches as soon as this
    /// returns is there before any output is read. Two that ask at once get
    /// the same one, without `known` held while it starts. Its program
    /// isn't started once `asker` has gone.
    pub async fn find_or_open_for(
        self: &Arc<Self>,
        id: &str,
        size: Size,
        open: Option<Open>,
        asker: Option<Asker>,
    ) -> Result<(Handle, bool)> {
        if !terminals::valid_id(id) {
            let message = format!("{id:?} can't name a terminal: 1 to 64 letters, digits, dashes and underscores");
            bail!(Refused::new(code::BAD_REQUEST, message));
        }
        let claim = self.claim(id);
        let _turn = claim.turn.lock().await;
        match (self.get(id), open) {
            (Some(handle), _) => Ok((handle, false)),
            (None, None) => Err(Refused::new(code::NOT_FOUND, format!("there's no terminal {id}")).into()),
            (None, Some(open)) => {
                let (terminals, owned) = (self.clone(), id.to_string());
                let asker = asker.map(Arc::new);
                let starting = tokio::task::spawn_blocking(move || terminals.start(&owned, size, open, asker));
                match starting.await.unwrap_or_else(|e| Err(anyhow::anyhow!("opening it failed: {e}"))) {
                    Ok(Started { record, master, screen, exited }) => {
                        let handle = self.run(record, master, screen, true, exited);
                        self.known.locked().insert(id.to_string(), handle.clone());
                        self.gone.locked().retain(|(gone, _)| gone != id);
                        claim.set_unseen(true);
                        self.opened.notify_waiters();
                        Ok((handle, true))
                    }
                    Err(e) => {
                        self.forget_token(id);
                        self.went(id, Gone::Failed(format!("{e:#}")));
                        Err(e)
                    }
                }
            }
        }
    }

    fn start(self: &Arc<Self>, id: &str, size: Size, open: Open, asker: Option<Arc<Asker>>) -> Result<Started> {
        let Some(program) = open.argv.first() else { bail!("nothing to run") };
        let size = if size.rows == 0 || size.cols == 0 { DEFAULT_SIZE } else { size };
        let (master, slave) = open_pty(size).context("opening a pseudoterminal")?;
        let home = open.env.iter().find(|(name, _)| name == "HOME").map(|(_, home)| PathBuf::from(home));
        let cwd = open.cwd.clone().filter(|dir| dir.is_dir()).or(home.filter(|dir| dir.is_dir()));
        // Only what could be one's key: events carry it as given.
        let workspace = open.workspace.filter(|key| Workspace::validate_key(key).is_ok());
        let token = terminals::new_token().context("making the terminal's token")?;
        // Known before the program starts, which can ask something at once.
        let of = Caller::In { id: id.to_string(), workspace: workspace.clone() };
        self.tokens.locked().insert(hash_of(&token), of);
        let info = Info {
            id: id.to_string(),
            pid: 0,
            argv: open.argv.clone(),
            cwd: cwd.clone(),
            meta: open.meta,
            size,
            title: String::new(),
            attached: 0,
            ended: None,
            created: now(),
            workspace,
            state: None,
            log: None,
            leave_running: open.leave_running,
            hidden_input: false,
            bracketed_paste: false,
            login: open.login,
        };
        let history = open.history.unwrap_or(DEFAULT_HISTORY);
        let mut record = Record { info, started: 0, history, token: Some(hash_of(&token)) };
        let mut command = tokio::process::Command::new(program);
        command
            .args(&open.argv[1..])
            .env_clear()
            .envs(open.env.iter().map(|(name, value)| (name, value)))
            .env("INSULR_TERMINAL", id)
            .env(terminals::TOKEN_VAR, terminals::token_value(&token, &paths::own_daemon_socket()))
            .current_dir(cwd.as_deref().unwrap_or(Path::new("/")))
            .stdin(Stdio::from(slave.try_clone()?))
            .stdout(Stdio::from(slave.try_clone()?))
            .stderr(Stdio::from(slave));
        // Outside the service, once the thread that makes scopes has gone,
        // as a panic there ends it, terminals start without one, as they do
        // where scopes can't be made at all.
        let scopes = self.scopes.get().filter(|scopes| self.store.on || !scopes.gone());
        if scopes.is_none() && self.scopes.get().is_some() {
            tracing::warn!("terminal {id} has no scope of its own: the thread that makes them has stopped");
        }
        // The terminal is the controlling terminal of a session the process
        // leads, as a terminal's shell does, and the process is in its
        // scope before it runs anything.
        let process = command.as_std_mut().own_terminal();
        let starting = match scopes {
            Some(scopes) => {
                // Kept before the program runs, so that the insulrd after this
                // one has it, however soon this one stops, and whoever asks
                // for it again doesn't have the program run twice.
                let (terminals, mut record) = (self.clone(), record.clone());
                let (master, asker) = (master.try_clone()?, asker.clone());
                let last = move |pid| {
                    if asker.is_some_and(|asker| asker.has_gone()) {
                        return Err(ASKER_GONE.into());
                    }
                    record.runs_as(pid);
                    terminals.keep(&record, &master);
                    Ok(())
                };
                Some(scopes.starting(id, process, Box::new(last)).context("asking for the terminal's scope")?)
            }
            None => None,
        };
        if let Some(limit) = STARTING_FILES.get() {
            process.limits_files(*limit);
        }
        let gone = || asker.as_ref().is_some_and(|asker| asker.has_gone());
        if gone() {
            bail!(ASKER_GONE);
        }
        let mut child = match command.spawn() {
            Ok(child) => child,
            Err(e) => {
                self.store.forget(id);
                if gone() {
                    bail!(ASKER_GONE);
                }
                match starting.as_ref().and_then(|starting| starting.why(&e)) {
                    Some(why) => bail!("couldn't start {program} in a scope of its own: {why}"),
                    None => return Err(anyhow::Error::new(e).context(format!("couldn't start {program}"))),
                }
            }
        };
        let pid = child.id().context("the process ended as it started")? as i32;
        record.runs_as(pid);
        // Not its arguments, which may have a password in them.
        tracing::info!("terminal {id}: {} (pid {pid})", record.info.argv[0]);
        let exited = Box::pin(async move { child.wait().await.map_or(0, ExitStatusExt::into_raw) });
        let mut opened = json!({ "pid": pid });
        if let Some(directory) = &record.info.cwd {
            opened["directory"] = text(&directory.to_string_lossy()).into();
        }
        self.events.tell(events::TERMINAL_OPENED, Some(id), record.info.workspace.as_deref(), opened);
        Ok(Started { record, master, screen: Screen::new(size, history), exited })
    }

    /// Has the terminal of `record` outlive this insulrd, where one can.
    fn keep(&self, record: &Record, master: &OwnedFd) {
        if self.store.on
            && let Err(e) = record.write().and_then(|()| self.store.keep(&record.info.id, master))
        {
            tracing::warn!("terminal {} won't outlive this insulrd: {e:#}", record.info.id);
        }
    }

    /// Takes over the terminals the insulrd before this one kept: the
    /// service manager hands back their masters, `passed` by name, and
    /// that insulrd wrote down what each is and, when it had the time,
    /// what it shows. One whose program still runs is taken over even when
    /// what was written down of it is missing.
    pub fn adopt(self: &Arc<Self>, passed: Vec<(OwnedFd, String)>) {
        let dir = paths::terminals_dir();
        for (master, name) in passed {
            let name = name.as_str();
            if !terminals::valid_id(name) {
                let _ = sd_notify::notify(&[NotifyState::FdStoreRemove, NotifyState::FdName(name)]);
                continue;
            }
            self.store.kept(name);
            // What it was opened to run leads the session it's the
            // controlling terminal of, for as long as that runs.
            let leader = session_leader(&master);
            let written = Record::read(name)
                .filter(|r| start_time(r.info.pid) == Some(r.started) && leader.is_none_or(|pid| pid == r.info.pid));
            let found = written.is_none();
            let mut record = match (written, leader) {
                (Some(record), _) => record,
                (None, Some(pid)) => {
                    tracing::warn!(
                        "terminal {name}: nothing that fits was written down of it; taken over as pid {pid}"
                    );
                    Record::found(name, pid)
                }
                (None, None) => {
                    tracing::info!("terminal {name} ended while insulrd was away");
                    self.store.forget(name);
                    continue;
                }
            };
            // Outside one, it's in insulrd's own control group, and ends
            // with the next stop or restart.
            if self.scopes.get().is_some() && !units::in_terminal_scope(record.info.pid) {
                tracing::warn!(
                    "terminal {name} (pid {}) isn't in a scope of its own, so it ends when insulrd next stops",
                    record.info.pid
                );
            }
            let _ = ioctl_fionbio(&master, true);
            // As the kernel has it, which is what its program has.
            if let Some(size) = window_size(&master) {
                record.info.size = size;
            }
            if found && let Err(e) = record.write() {
                tracing::warn!("terminal {name}: {e:#}");
            }
            let size = record.info.size;
            let screen_file = dir.join(format!("{name}.screen"));
            let (screen, shown) = match std::fs::read(&screen_file) {
                Ok(saved) => (Screen::load(size, record.history, &saved), true),
                Err(_) => (Screen::new(size, record.history), false),
            };
            record.info.bracketed_paste = screen.bracketed_paste();
            let _ = std::fs::remove_file(&screen_file);
            tracing::info!("terminal {name} taken over (pid {})", record.info.pid);
            let exited = Box::pin(gone(record.info.pid));
            if let Some(token) = &record.token {
                let of = Caller::In { id: name.to_string(), workspace: record.info.workspace.clone() };
                self.tokens.locked().insert(token.clone(), of);
            }
            let handle = self.run(record, master, screen, shown, exited);
            self.known.locked().insert(name.to_string(), handle);
        }
        // What's written down of terminals that didn't come back.
        let Ok(entries) = std::fs::read_dir(&dir) else { return };
        for entry in entries.flatten() {
            let path = entry.path();
            let id = path.file_stem().and_then(|s| s.to_str()).unwrap_or_default();
            if !self.known.locked().contains_key(id) {
                let _ = std::fs::remove_file(&path);
            }
        }
    }

    /// Has every terminal write down what it shows, for the insulrd that
    /// takes over. Without a service manager keeping their masters there's
    /// nothing to take over: they end with this insulrd.
    pub async fn save(&self) {
        if !self.store.on {
            return;
        }
        let handles: Vec<Handle> = self.known.locked().values().cloned().collect();
        let saved: Vec<oneshot::Receiver<()>> = handles
            .iter()
            .filter_map(|handle| {
                let (done, saved) = oneshot::channel();
                handle.commands.send(Command::Save(done)).ok().map(|()| saved)
            })
            .collect();
        for saved in saved {
            let _ = tokio::time::timeout(Duration::from_secs(2), saved).await;
        }
    }

    /// Hangs up terminal `id`.
    pub fn close(&self, id: &str) -> Result<()> {
        let handle = self.get(id).ok_or_else(|| Refused::new(code::NOT_FOUND, format!("there's no terminal {id}")))?;
        let _ = handle.commands.send(Command::Close);
        Ok(())
    }

    /// Starts the task that is a terminal while it runs.
    fn run(self: &Arc<Self>, record: Record, master: OwnedFd, screen: Screen, shown: bool, exited: Exited) -> Handle {
        let (commands, receiver) = mpsc::unbounded_channel();
        let info = Arc::new(Mutex::new(record.info.clone()));
        let room = Arc::new(Semaphore::new(TYPED_AHEAD));
        let handle = Handle {
            commands,
            info: info.clone(),
            room: room.clone(),
            waiting: Arc::default(),
            sending: Arc::default(),
        };
        let told =
            Told { title: record.info.title.clone(), directory: screen.directory().to_string(), ..Told::default() };
        // Logged by the insulrd before this one, it still is.
        let log = record.info.log.as_deref().and_then(|path| match open_log(path) {
            Ok(file) => Some(file),
            Err(e) => {
                tracing::warn!("terminal {}: {e:#}", record.info.id);
                None
            }
        });
        if log.is_none() {
            info.locked().log = None;
        }
        let terminal = Terminal {
            id: record.info.id.clone(),
            record,
            info,
            master: watched(master, Interest::READABLE | Interest::WRITABLE),
            screen,
            shown,
            clients: Vec::new(),
            turns: 0,
            typed: VecDeque::new(),
            draft: Draft::default(),
            keys_at: None,
            resized_at: None,
            owed: 0,
            room,
            store: self.store.clone(),
            events: self.events.clone(),
            told,
            revision: 0,
            missed: false,
            readers: Vec::new(),
            agent: None,
            log,
            copied: None,
            sized_by: None,
            // As the insulrd before this one may have left it.
            deaf: false,
            hidden_look: Some(Instant::now() + HIDDEN_INPUT_SETTLES),
            tail: None,
        };
        let terminals = Arc::downgrade(self);
        tokio::spawn(async move {
            let id = terminal.id.clone();
            let store = terminal.store.clone();
            // When it's insulrd that's ending, what's written down of the
            // terminal and its master in the store are for the next one.
            let left = match terminal.serve(receiver, exited).await {
                Over::Kept => return,
                Over::Ended => None,
                Over::Closed(left) => left,
            };
            store.forget(&id);
            let Some(terminals) = terminals.upgrade() else { return };
            // First, as another opened by its id has a token of its own.
            terminals.forget_token(&id);
            terminals.known.locked().remove(&id);
            terminals.went(&id, Gone::Ended);
            tracing::info!("terminal {id} ended");
            if let Some(left) = left {
                terminals.ending.fetch_add(1, Ordering::Relaxed);
                terminals.end_leftovers(left).await;
                terminals.ending.fetch_sub(1, Ordering::Relaxed);
            }
        });
        handle
    }
}

/// Resolves to the wait status a terminal's process ended with.
type Exited = Pin<Box<dyn Future<Output = i32> + Send>>;

/// A terminal whose program has started, for `run` to serve.
struct Started {
    record: Record,
    master: OwnedFd,
    screen: Screen,
    exited: Exited,
}

/// What the claims to one id share.
#[derive(Default)]
struct Claimed {
    /// Held while a terminal of that id is looked for and opened, or closed
    /// for want of anything to show it.
    turn: Arc<tokio::sync::Mutex<()>>,
    claims: usize,
    /// It was opened since there were claims to it, and nothing has shown
    /// it yet.
    unseen: bool,
}

/// Held by what asks for a terminal, or shows it, for as long as it does,
/// so that one opened for something that has gone isn't closed under
/// another that asked for it meanwhile (see `Terminals::close_unseen`).
pub struct Claim {
    id: String,
    turn: Arc<tokio::sync::Mutex<()>>,
    terminals: Arc<Terminals>,
}

impl Claim {
    /// Whether nothing has shown the terminal since it was opened.
    pub fn set_unseen(&self, unseen: bool) {
        if let Some(entry) = self.terminals.claimed.locked().get_mut(&self.id) {
            entry.unseen = unseen;
        }
    }
}

impl Drop for Claim {
    fn drop(&mut self) {
        let mut claimed = self.terminals.claimed.locked();
        if let Some(entry) = claimed.get_mut(&self.id) {
            entry.claims -= 1;
            if entry.claims == 0 {
                claimed.remove(&self.id);
            }
        }
    }
}

/// What became of a terminal that's gone.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Gone {
    /// It couldn't open, for this reason.
    Failed(String),
    /// Its pane runs its program itself, as insulrd took too long.
    NotKept,
    /// Its program ended, or it was closed.
    Ended,
}

/// How a terminal's task came to an end.
enum Over {
    /// insulrd is ending, and the terminal goes on for the next one.
    Kept,
    /// Its program ended.
    Ended,
    /// It was closed, which hangs up on its program, with what's left of it
    /// to end then, unless it was opened to leave that running.
    Closed(Option<Leftovers>),
}

/// What may still run of terminal `id` once it has been hung up on: in
/// the scope it has, if it has one, else in the session its process
/// `leader` led.
struct Leftovers {
    id: String,
    leader: i32,
    /// When `leader` started, as `Record::started`.
    started: u64,
    scope: Option<String>,
}

/// The processes in the session `leader` led, but for insulrd: none once
/// another process has its number, which none gets while the session has any.
fn in_session(leader: i32, started: u64) -> Vec<i32> {
    if start_time(leader).is_some_and(|now| now != started) {
        return Vec::new();
    }
    let own = std::process::id() as i32;
    let Ok(entries) = std::fs::read_dir("/proc") else { return Vec::new() };
    entries
        .flatten()
        .filter_map(|entry| entry.file_name().to_str()?.parse().ok())
        .filter(|pid| *pid != own && *pid > 1 && units::session_of(*pid) == Some(leader))
        .collect()
}

struct Terminal {
    id: String,
    record: Record,
    info: Arc<Mutex<Info>>,
    /// Gone once it's hung up or its process has ended.
    master: Option<AsyncFd<OwnedFd>>,
    screen: Screen,
    /// Whether `screen` is what the terminal shows. It isn't for one taken
    /// over from an insulrd that didn't get to write its screen down,
    /// until something has attached and its program has drawn again.
    shown: bool,
    clients: Vec<Client>,
    /// The turns given out, the last of them the latest.
    turns: u64,
    /// Typed and not yet written to the program.
    typed: VecDeque<u8>,
    /// What's typed at its program's prompt and not sent, as the keys say,
    /// and when someone last pressed one.
    draft: Draft,
    keys_at: Option<Instant>,
    /// When the terminal last changed size (see `REDRAWN_WITHIN`).
    resized_at: Option<Instant>,
    /// How much of `typed` holds room in `room`: answers insulrd gave
    /// itself don't.
    owed: usize,
    room: Arc<Semaphore>,
    /// What's typed is dropped until its program reads keys as they come:
    /// a connection is being made again, and what's typed before it's in
    /// isn't for the shell at the other end.
    deaf: bool,
    store: Arc<Store>,
    events: Arc<Log>,
    told: Told,
    /// Counts what its program wrote, for `read` to wait on.
    revision: u64,
    /// Whether its program wrote something while nothing was attached. The
    /// next to attach is redrawn then, even one that asked not to be.
    missed: bool,
    /// Connections waiting for it to show something new.
    readers: Vec<Reader>,
    /// What an agent in it last said it's doing.
    agent: Option<Agent>,
    /// Where its output is appended, while it's logged.
    log: Option<std::fs::File>,
    /// What its program last copied with OSC 52.
    copied: Option<terminals::Copy>,
    /// The connection whose size it has, as the connections were last
    /// told (see `tell_sizes`).
    sized_by: Option<u64>,
    /// When to look next at whether its program reads a hidden line (see
    /// `look_for_hidden_input`).
    hidden_look: Option<Instant>,
    /// Its output a line at a time, while something follows that.
    tail: Option<Tail>,
}

/// What insulrd keeps of an agent's reports.
struct Agent {
    /// What it last said: working, blocked, done, idle or error.
    said: String,
    /// What its pane shows, as `Info` has it.
    state: AgentState,
    /// How many turns it has finished, and how many of those someone has
    /// seen: it's done while it has finished one nobody has seen.
    turns: u64,
    seen: u64,
    /// How many turns it has stopped: those it finished, and those it
    /// went idle in, as when someone cancels it.
    stops: u64,
    /// It has said it's working, or waits on a person, since it last
    /// finished a turn.
    worked: bool,
    /// The process group in the foreground of the terminal when it last
    /// said, which is the agent's. Once the terminal's first process has
    /// it back from another, the agent has gone.
    group: Option<i32>,
    /// Someone has seen that it failed, as it last said.
    failure_seen: bool,
    /// It has gone, and what it said last is kept until someone sees it:
    /// a turn it ended, or that it failed.
    gone: bool,
    /// What events last told of it: its state and what it waits for.
    told: (String, Option<String>),
}

impl Agent {
    /// What its pane shows of what it said.
    fn shown(&self) -> &str {
        match self.said.as_str() {
            "done" | "idle" if self.turns > self.seen => agents::DONE,
            "done" | "idle" => agents::IDLE,
            said => said,
        }
    }
}

/// What events have told of a terminal, and what they're still to.
#[derive(Default)]
struct Told {
    /// The title and the directory (as its shell gave it) they last told
    /// of.
    title: String,
    directory: String,
    /// When each is told of next, having changed, unless it changes again
    /// first.
    title_due: Option<Instant>,
    directory_due: Option<Instant>,
    /// When they last told of a bell.
    bell: Option<Instant>,
    /// When they told of the first of the latest notifications, and of
    /// how many since.
    notified: Option<(Instant, u32)>,
    /// They told that its program ended.
    exited: bool,
    /// How far its program said it is that they last told of, when, and
    /// when they tell of it next, having changed.
    progress: Option<screen::Progress>,
    progress_at: Option<Instant>,
    progress_due: Option<Instant>,
    /// What its agent said that they last told of, when, and when they
    /// tell of it next, having changed in the same state.
    state: Option<AgentState>,
    state_at: Option<Instant>,
    state_due: Option<Instant>,
    /// What the shell's marks had said when they were last looked at, the
    /// command running at its prompt, and the one that ended and waits
    /// for its exit status before they tell of it.
    marks: screen::Marks,
    running: Option<Running>,
    finished: Option<Finished>,
    /// When they told of the first of the latest commands to finish, and
    /// of how many since.
    finishes: Option<(Instant, u32)>,
}

/// A command running at the shell's prompt, as its marks say: when it
/// started, its command line, and its program, once that has been looked
/// at.
struct Running {
    since: Instant,
    line: Option<String>,
    program: Option<String>,
    named: bool,
}

/// A command that ended, for `command.finished`: how long it ran, what it
/// was, its command line, how many exit statuses the shell's D marks had
/// said when it ended, the one vte.sh's hook said, and when it's told of
/// without a D mark's.
struct Finished {
    took: Duration,
    command: Option<String>,
    line: Option<String>,
    statuses: u64,
    postexec: Option<i32>,
    due: Instant,
}

impl Told {
    /// When there's next a title, a directory, progress or what an agent
    /// said to tell of, a running command's program to look at, or a
    /// command that ended to tell of.
    fn due(&self) -> Option<Instant> {
        let naming = self.running.as_ref().filter(|running| !running.named).map(|running| running.since + NAMED_AFTER);
        let finished = self.finished.as_ref().map(|finished| finished.due);
        [self.title_due, self.directory_due, self.progress_due, self.state_due, naming, finished]
            .into_iter()
            .flatten()
            .min()
    }
}

impl Terminal {
    /// Runs the terminal until it's over: its process ended, or it was hung
    /// up. False when it isn't over but nothing can reach it any more,
    /// which is insulrd ending.
    async fn serve(mut self, mut commands: mpsc::UnboundedReceiver<Command>, mut exited: Exited) -> Over {
        let mut buffer = vec![0u8; 64 * 1024];
        // The wait status, once the process has ended with nothing attached
        // to tell: kept until something attaches and is told.
        let mut ended: Option<i32> = None;
        let mut reads = 0;
        loop {
            // Waiting on a master that has more to read doesn't wait, so
            // this lets the rest run now and then: the task writing to a
            // connection that this wakes is queued behind it, where no
            // other thread takes it.
            if reads >= READS_AT_ONCE {
                reads = 0;
                tokio::task::yield_now().await;
            }
            let reading = self.master.is_some();
            let writing = reading && !self.typed.is_empty();
            let behind = self.clients.iter().any(|c| c.behind);
            let due = self.told.due();
            let hidden_look = self.hidden_look.filter(|_| reading);
            tokio::select! {
                command = commands.recv() => match command {
                    None => return Over::Kept,
                    Some(Command::Close) => {
                        let left = (!self.record.info.leave_running).then(|| self.leftovers());
                        // Closing the master hangs up on what runs there.
                        self.tell_exited(Signal::HUP.as_raw());
                        self.finish(Signal::HUP.as_raw());
                        return Over::Closed(left);
                    }
                    Some(Command::Attach { client, replay }) => {
                        self.attach(client, replay);
                        if let Some(status) = ended {
                            self.finish(status);
                            return Over::Ended;
                        }
                    }
                    Some(Command::Detach(id)) => self.detach(id),
                    Some(Command::TakeSize(id)) => self.take_size(id),
                    Some(Command::Input(id, bytes)) => self.input(id, bytes),
                    Some(Command::Resize(id, size)) => self.resized(id, size),
                    Some(Command::Save(done)) => {
                        if ended.is_none() {
                            self.save();
                        }
                        let _ = done.send(());
                    }
                    Some(Command::Read(reader)) => self.read(reader),
                    Some(Command::LastLines(lines, reply)) => {
                        let directory = far_directory(self.screen.first_directory(), self.screen.directory());
                        let _ = reply.send((self.screen.last_lines(lines), directory));
                    }
                    Some(Command::DropTyped) => {
                        self.drop_typed();
                        self.deaf = true;
                        self.told.running = None;
                    }
                    Some(Command::Type(bytes)) => self.type_bytes(bytes),
                    Some(Command::Keys(keys, reply)) => {
                        let bytes = keys::encode_all(&keys, self.screen.key_modes());
                        let _ = reply.send(self.master.is_some());
                        self.type_bytes(bytes);
                    }
                    Some(Command::Follow(to)) => self.follow_lines(to, ended),
                    Some(Command::Peek(reply)) => {
                        let state = self.agent.as_ref().filter(|agent| !agent.gone).map(|agent| agent.shown().to_string());
                        let typing = self.keys_at.is_some_and(|at| at.elapsed() < TYPING);
                        let busy = typing || !self.draft.is_empty();
                        let (turns, stops) = self.agent.as_ref().map_or((0, 0), |agent| (agent.turns, agent.stops));
                        let shell_waits = self.shell_waits();
                        let (marks, revision) = (self.screen.marks(), self.revision);
                        let bracketed = self.screen.bracketed_paste();
                        let _ = reply.send(Peek { state, busy, bracketed, turns, stops, shell_waits, marks, revision });
                    }
                    Some(Command::Report(report)) => self.take_report(report),
                    Some(Command::Log(path, reply)) => {
                        let _ = reply.send(self.set_log(path));
                    }
                    Some(Command::Copied(reply)) => {
                        let _ = reply.send(self.copied.clone());
                    }
                    Some(Command::Foreground(reply)) => {
                        let _ = reply.send(self.foreground());
                    }
                    Some(Command::Seen) => {
                        if let Some(agent) = &mut self.agent {
                            agent.seen = agent.turns;
                            agent.failure_seen = agent.said == agents::ERROR;
                            if agent.gone {
                                self.agent = None;
                            }
                            self.show_agent();
                        }
                    }
                },
                read = read_some(self.master.as_ref(), &mut buffer), if reading => match read {
                    // Nothing has the terminal open any more. Its process is
                    // ending, or has left it.
                    Ok(0) | Err(_) => self.hang_up(),
                    Ok(n) => {
                        self.output(&buffer[..n]);
                        reads += 1;
                    }
                },
                written = write_some(self.master.as_ref(), &self.typed), if writing => match written {
                    Ok(n) => self.wrote(n),
                    Err(_) => self.drop_typed(),
                },
                status = &mut exited, if ended.is_none() => {
                    // What it wrote last is still to read.
                    while let Some(Ok(n)) = self.master.as_ref().map(|m| read_now(m.get_ref(), &mut buffer)).filter(|r| !matches!(r, Ok(0))) {
                        self.output(&buffer[..n]);
                    }
                    self.hang_up();
                    self.tell_exited(status);
                    // With nobody to tell that it failed, what it printed
                    // stays for whoever attaches next.
                    if self.clients.is_empty() && status != 0 {
                        ended = Some(status);
                        self.info.locked().ended = Some(status);
                        self.store.forget(&self.id);
                        // They'd wait for more, which doesn't come.
                        for reader in std::mem::take(&mut self.readers) {
                            self.read(reader);
                        }
                        continue;
                    }
                    self.finish(status);
                    return Over::Ended;
                },
                _ = tokio::time::sleep(CATCH_UP), if behind => self.catch_up(),
                _ = tokio::time::sleep_until(due.unwrap_or_else(Instant::now)), if due.is_some() => self.tell_settled(),
                _ = tokio::time::sleep_until(hidden_look.unwrap_or_else(Instant::now)), if hidden_look.is_some() => {
                    self.look_for_hidden_input()
                }
            }
        }
    }

    /// Sends what its program writes from now on to `to`, a line at a time,
    /// or, once it has `ended`, that it has, with its wait status.
    fn follow_lines(&mut self, to: mpsc::Sender<tail::Written>, ended: Option<i32>) {
        if let Some(status) = ended {
            let _ = to.try_send(tail::Written { first: 1, lines: Vec::new(), missed: 0, ended: Some(status) });
            return;
        }
        let tail = self.tail.get_or_insert_with(|| Tail::new(self.screen.size(), self.screen.cursor_line()));
        tail.follow(to);
    }

    /// Tells of an event of `kind` about this terminal.
    fn tell(&self, kind: &'static str, fields: Value) {
        self.events.tell(kind, Some(&self.id), self.record.info.workspace.as_deref(), fields);
    }

    /// Tells, once, that the program ended with wait status `status`.
    fn tell_exited(&mut self, status: i32) {
        if std::mem::replace(&mut self.told.exited, true) {
            return;
        }
        self.tell_finished(None);
        if let Some(mut tail) = self.tail.take() {
            tail.end(status);
        }
        let fields = match status & 0x7f {
            0 => json!({ "status": terminals::shell_status(status) }),
            signal => json!({ "status": terminals::shell_status(status), "signal": signal }),
        };
        self.tell(events::TERMINAL_EXITED, fields);
    }

    /// Tells of the title and the directory that have stayed the same for
    /// long enough, when they aren't what was last told of.
    fn tell_settled(&mut self) {
        let now = Instant::now();
        if self.told.title_due.is_some_and(|due| due <= now) {
            self.told.title_due = None;
            if self.screen.title() != self.told.title {
                self.told.title = self.screen.title().to_string();
                self.tell(events::TERMINAL_TITLE, json!({ "title": text(&self.told.title) }));
            }
        }
        if self.told.directory_due.is_some_and(|due| due <= now) {
            self.told.directory_due = None;
            if self.screen.directory() != self.told.directory {
                self.told.directory = self.screen.directory().to_string();
                if let Some((host, directory)) = reported_directory(&self.told.directory) {
                    let mut fields = json!({ "directory": text(&directory) });
                    if !host.is_empty() {
                        fields["host"] = text(&host).into();
                    }
                    self.tell(events::TERMINAL_DIRECTORY, fields);
                }
            }
        }
        if self.told.progress_due.is_some_and(|due| due <= now) {
            self.told.progress_due = None;
            let progress = self.screen.progress();
            if progress != self.told.progress {
                self.told.progress = progress;
                self.told.progress_at = Some(now);
                self.tell(events::TERMINAL_PROGRESS, progress_fields(progress));
            }
        }
        if self.told.state_due.is_some_and(|due| due <= now) {
            self.told.state_due = None;
            if self.info.locked().state != self.told.state {
                self.tell_state();
            }
        }
        if let Some(running) = self.told.running.as_mut().filter(|r| !r.named && r.since + NAMED_AFTER <= now) {
            running.named = true;
            let group = self.master.as_ref().and_then(foreground).filter(|group| *group != self.record.info.pid);
            running.program = group.map(command_line).and_then(program_of);
        }
        if self.told.finished.as_ref().is_some_and(|finished| finished.due <= now) {
            self.tell_finished(None);
        }
    }

    /// Follows the commands run at the shell's prompt, as its marks say,
    /// and tells of each that finishes: with its exit status, when the
    /// shell says it.
    fn follow_commands(&mut self) {
        let (marks, now) = (self.screen.marks(), Instant::now());
        // A C mark after vte.sh's signal that the command starts, as
        // Insulr's zsh hook sends, gives its command line.
        if let Some(running) = self.told.running.as_mut().filter(|running| running.line.is_none())
            && marks.started == self.told.marks.started
        {
            running.line = self.screen.last_command_line();
        }
        let seen = std::mem::replace(&mut self.told.marks, marks);
        if marks == seen {
            return;
        }
        // The exit status of the one that ended, which comes after.
        if let Some(finished) = &self.told.finished {
            if marks.statuses > finished.statuses {
                self.tell_finished(marks.status);
            } else if marks.started > seen.started {
                self.tell_finished(None);
            }
        }
        if marks.ended > seen.ended {
            // One that started and ended in what was just read ran for no
            // time at all.
            let running = self.told.running.take().or_else(|| {
                let line = self.screen.last_command_line();
                (marks.started > seen.started).then_some(Running { since: now, line, program: None, named: true })
            });
            if let Some(running) = running {
                let named = running.line.as_deref().and_then(terminals::command_name);
                let command = running.program.or(named);
                let line = running.line.filter(|line| !line.trim().is_empty());
                let took = now.duration_since(running.since);
                let postexec = marks.postexec;
                let due = now + STATUS_WITHIN;
                self.told.finished = Some(Finished { took, command, line, statuses: seen.statuses, postexec, due });
                // A shell that has never sent a D mark won't send one now.
                if marks.statuses > seen.statuses || (marks.statuses == 0 && postexec.is_some()) {
                    self.tell_finished(marks.status);
                }
            }
        }
        if marks.started > marks.ended && self.told.running.is_none() {
            let line = self.screen.last_command_line();
            self.told.running = Some(Running { since: now, line, program: None, named: false });
        }
    }

    /// Tells that the command that ended finished, with exit status
    /// `status` when its D mark said one, else the one vte.sh's hook said.
    fn tell_finished(&mut self, status: Option<i32>) {
        let Some(finished) = self.told.finished.take() else { return };
        let status = status.or(finished.postexec);
        let now = Instant::now();
        let (since, count) = match self.told.finishes {
            Some((since, count)) if now.duration_since(since) < Duration::from_secs(1) => (since, count),
            _ => (now, 0),
        };
        if count >= FINISHED_AT_ONCE {
            return;
        }
        self.told.finishes = Some((since, count + 1));
        let mut fields = json!({ "duration": (finished.took.as_secs_f64() * 1000.0).round() / 1000.0 });
        if let Some(command) = finished.command {
            fields["command"] = text(&command).into();
        }
        if let Some(line) = finished.line {
            fields["line"] = text(&line).into();
        }
        if let Some(status) = status {
            fields["status"] = status.into();
        }
        self.tell(events::COMMAND_FINISHED, fields);
    }

    /// Has how far its program says it is told of, when that has changed:
    /// now, or once `PROGRESS_EVERY` has passed since it last was.
    fn progress_changed(&mut self) {
        if self.told.progress_due.is_some() || self.screen.progress() == self.told.progress {
            return;
        }
        let now = Instant::now();
        self.told.progress_due = Some(self.told.progress_at.map_or(now, |at| (at + PROGRESS_EVERY).max(now)));
    }

    /// Tells of what the program did besides writing, as the screen saw
    /// it: now, or for what programs can do as fast as they write, in a
    /// while or only now and then.
    fn tell_happened(&mut self, titled: bool) {
        let happened = self.screen.happened();
        if !titled && happened == screen::Happened::default() {
            return;
        }
        let now = Instant::now();
        if titled {
            self.told.title_due = Some(now + TITLE_SETTLES);
        }
        if happened.directory && self.told.directory_due.is_none() {
            self.told.directory_due = Some(now + DIRECTORY_SETTLES);
        }
        if happened.bell && self.told.bell.is_none_or(|at| now.duration_since(at) >= BELL_EVERY) {
            self.told.bell = Some(now);
            self.tell(events::TERMINAL_BELL, Value::Null);
        }
        for heard in happened.reports {
            match heard {
                screen::Heard::Report(report) => self.take_report(report),
                screen::Heard::Prompt => self.prompted(),
            }
        }
        for notification in happened.notifications {
            let (since, count) = match self.told.notified {
                Some((since, count)) if now.duration_since(since) < NOTIFICATIONS_EVERY => (since, count),
                _ => (now, 0),
            };
            if count >= NOTIFICATIONS_AT_ONCE {
                break;
            }
            self.told.notified = Some((since, count + 1));
            let mut fields = json!({ "body": notification.body });
            if !notification.title.is_empty() {
                fields["title"] = notification.title.into();
            }
            self.tell(events::TERMINAL_NOTIFICATION, fields);
        }
    }

    /// Appends its output to the file at `path` from now, or with `None`
    /// stops, and writes that down for the insulrd that takes over.
    fn set_log(&mut self, path: Option<PathBuf>) -> Result<Option<PathBuf>, String> {
        let file = path.as_deref().map(open_log).transpose().map_err(|e| format!("{e:#}"))?;
        self.log = file;
        self.info.locked().log = path.clone();
        if self.store.on {
            self.record.info = self.info.locked().clone();
            self.record.info.attached = 0;
            if let Err(e) = self.record.write() {
                tracing::warn!("terminal {}: {e:#}", self.id);
            }
        }
        Ok(path)
    }

    /// Appends `bytes` to the log, stopping it when that fails.
    fn write_log(&mut self, bytes: &[u8]) {
        use std::io::Write;
        let Some(log) = &mut self.log else { return };
        if let Err(e) = log.write_all(bytes) {
            tracing::warn!("terminal {}: stopped logging its output: {e}", self.id);
            self.log = None;
            self.info.locked().log = None;
        }
    }

    /// Takes what the program wrote: to the screen, to what's attached, and
    /// to what follows its lines.
    fn output(&mut self, bytes: &[u8]) {
        self.write_log(bytes);
        self.missed |= self.clients.is_empty();
        let replies = self.screen.feed(bytes);
        if let Some(tail) = &mut self.tail {
            tail.feed(bytes);
            if !tail.followed() {
                self.tail = None;
            }
        }
        let titled = {
            let mut info = self.info.locked();
            info.bracketed_paste = self.screen.bracketed_paste();
            let titled = self.screen.title() != info.title;
            if titled {
                info.title = self.screen.title().to_string();
            }
            titled
        };
        self.tell_happened(titled);
        self.follow_commands();
        self.progress_changed();
        let frames = self.frames_of(bytes);
        let reached = self.tell_all(frames);
        // What a window's terminal doesn't know to answer, insulrd answers
        // whether or not there's one. It comes first, as a program asks for
        // the device attributes right after, which every terminal answers,
        // and takes no answer before that one for a no.
        let answers = self.screen.answers();
        if self.master.is_some() && self.typed.len() < TYPED_AHEAD {
            self.typed.extend(answers);
        }
        // The rest the window's terminal answers. With none to see the
        // question, these are the answers.
        if reached == 0 && self.typed.len() < TYPED_AHEAD {
            self.typed.extend(replies);
        }
        self.catch_up();
        self.revision += 1;
        self.hidden_look = Some(Instant::now() + HIDDEN_INPUT_SETTLES);
        let readers = std::mem::take(&mut self.readers);
        for reader in readers {
            self.read(reader);
        }
        self.agent_gone();
    }

    /// The frames that carry `bytes` to what's attached, each aside the
    /// program made in them right after the sequence that made it, where
    /// nothing else is under way: the number of a copy, which the app asks
    /// for the text of, and as termprops VTE takes, its progress and
    /// whether it's on the alternate screen. What insulrd answers in the
    /// place of a window's terminal is left out.
    fn frames_of(&mut self, bytes: &[u8]) -> Vec<u8> {
        let asides = self.screen.asides();
        if asides.is_empty() {
            return terminals::frame(terminals::OUTPUT, bytes);
        }
        let mut frames = Vec::with_capacity(bytes.len() + 64 * (asides.len() + 1));
        let mut from = 0;
        for (end, aside) in asides {
            let mut until = end;
            let said = match aside {
                screen::Aside::Copied(copied) => {
                    let number = self.copied.as_ref().map_or(0, |c| c.number) + 1;
                    self.copied = Some(terminals::Copy { number, text: copied.text, primary: copied.primary });
                    format!("\x1b]666;{}={number}\x1b\\", terminals::COPIED_TERMPROP)
                }
                screen::Aside::Progress(progress) => progress.termprops(),
                screen::Aside::Alternate(on) => terminals::alternate_termprop(on),
                screen::Aside::Answered(start) => {
                    until = start;
                    String::new()
                }
            };
            frames.extend(terminals::frame(terminals::OUTPUT, &[&bytes[from..until], said.as_bytes()].concat()));
            from = end;
        }
        if from < bytes.len() {
            frames.extend(terminals::frame(terminals::OUTPUT, &bytes[from..]));
        }
        frames
    }

    /// Tells `reader` what the terminal shows, now, or once it shows more
    /// than it had at the revision it asked after, which it doesn't once its
    /// program has ended.
    fn read(&mut self, reader: Reader) {
        if reader.reply.is_closed() {
            return;
        }
        // One that has closed its terminal can go on running, and says no more.
        let runs = self.info.locked().ended.is_none();
        if runs && reader.after.is_some_and(|after| after >= self.revision) {
            self.readers.retain(|waiting| !waiting.reply.is_closed());
            if self.readers.len() < READERS {
                self.readers.push(reader);
            }
            return;
        }
        let (text, command) = if reader.colored {
            (self.screen.colored(), None)
        } else if reader.last_command {
            (self.screen.last_command().unwrap_or_default(), self.screen.last_command_line())
        } else {
            (self.screen.as_text(reader.history), None)
        };
        let _ = reader.reply.send(Shown { revision: self.revision, text, command });
    }

    /// Types what insulrd was asked to, after what's typed ahead already,
    /// while there's room.
    fn type_bytes(&mut self, bytes: Vec<u8>) {
        if self.master.is_some() && self.typed.len() + bytes.len() <= TYPED_AHEAD && !self.is_deaf() {
            // A key for a program, such as the q that leaves a pager, is
            // nothing at a prompt.
            let prompts = self.agent.as_ref().is_some_and(|agent| !agent.gone && agent.said != agents::BLOCKED);
            if prompts || !self.draft.is_empty() || self.shell_waits() {
                self.draft.take(&bytes);
            }
            self.typed.extend(bytes);
        }
    }

    /// Whether what's typed now is dropped, as `deaf` says.
    fn is_deaf(&mut self) -> bool {
        self.deaf = self.deaf && self.master.as_ref().is_some_and(|master| reads_lines(master.get_ref()));
        self.deaf
    }

    /// Takes what an agent said it's doing. A sub-agent's says nothing of
    /// the pane.
    fn take_report(&mut self, report: Report) {
        if report.id.is_some() {
            return;
        }
        let said = match report.said {
            Said::Clear => {
                self.agent = None;
                return self.show_agent();
            }
            Said::State(said) => said,
        };
        let group = self.foreground();
        let mut agent = self.agent.take().unwrap_or_else(|| Agent {
            said: String::new(),
            state: AgentState {
                state: String::new(),
                waiting_for: None,
                app: None,
                title: None,
                message: None,
                progress: None,
                since: now(),
            },
            turns: 0,
            seen: 0,
            stops: 0,
            worked: false,
            group: None,
            failure_seen: false,
            gone: false,
            told: (String::new(), None),
        });
        // A turn is finished when it says it's done. Idle after working
        // stops one without finishing it, as when someone cancels it, so
        // its pane isn't marked done. Saying either twice, or done after
        // idle with no work between, finishes or stops none.
        let finished = said == agents::DONE && (agent.worked || !matches!(agent.said.as_str(), "done" | "idle"));
        let stopped = said == agents::IDLE && matches!(agent.said.as_str(), "working" | "blocked");
        if finished {
            agent.turns += 1;
            agent.worked = false;
        }
        if finished || stopped {
            agent.stops += 1;
        }
        if matches!(said.as_str(), "working" | "blocked") {
            agent.worked = true;
        }
        agent.said = said;
        agent.failure_seen = false;
        agent.gone = false;
        agent.group = group;
        agent.state.waiting_for = report.kind.filter(|_| agent.said == agents::BLOCKED);
        agent.state.app = report.app.or(agent.state.app.take());
        agent.state.title = report.title;
        agent.state.message = report.message;
        agent.state.progress = report.progress;
        self.agent = Some(agent);
        self.show_agent();
    }

    /// The shell is prompting again (OSC 133;A): what an agent said it was
    /// working on, or waiting for, is over, as when a shell function that
    /// reports is interrupted. What it finished, or failed at, stays. Only
    /// a prompt with the shell in the foreground counts, as some agents
    /// mark prompts of their own, and not one drawn again as the terminal
    /// changes size.
    fn prompted(&mut self) {
        if !self.agent.as_ref().is_some_and(|agent| matches!(agent.said.as_str(), "working" | "blocked")) {
            return;
        }
        if self.resized_at.is_some_and(|at| at.elapsed() < REDRAWN_WITHIN) {
            return;
        }
        if self.foreground() == Some(self.record.info.pid) {
            self.agent = None;
            self.show_agent();
        }
    }

    /// The process group in the terminal's foreground.
    fn foreground(&self) -> Option<i32> {
        self.master.as_ref().and_then(foreground)
    }

    /// Whether the terminal's shell waits at its prompt: its marks say so,
    /// and it has the foreground, which an agent that marks prompts of its
    /// own doesn't. An agent that's the terminal's first process isn't a
    /// shell at its prompt.
    fn shell_waits(&self) -> bool {
        let pid = self.record.info.pid;
        self.screen.prompting()
            && self.agent.as_ref().and_then(|agent| agent.group) != Some(pid)
            && self.foreground() == Some(pid)
    }

    /// Clears what an agent said once it has gone: the terminal's first
    /// process, a shell, has the foreground back from it. A turn it ended,
    /// or that it failed, stays until someone has seen it, as a program
    /// that says so as it exits means it to. An agent that's that process
    /// itself goes with the terminal.
    fn agent_gone(&mut self) {
        let has = self.foreground();
        let Some(agent) = &mut self.agent else { return };
        let Some(group) = agent.group else { return };
        let pid = self.record.info.pid;
        if group == pid || has != Some(pid) {
            return;
        }
        let unseen = match agent.shown() {
            agents::DONE => true,
            agents::ERROR => !agent.failure_seen,
            _ => false,
        };
        if unseen {
            agent.group = None;
            agent.gone = true;
            return;
        }
        self.agent = None;
        self.show_agent();
    }

    /// Puts what the agent's pane shows where `Info` has it, and tells of
    /// it: at once when its state, or what it waits for, changed, and
    /// otherwise when what it said did (see `said_changed`).
    fn show_agent(&mut self) {
        let state = self.agent.as_mut().map(|agent| {
            let shown = agent.shown().to_string();
            if agent.state.state != shown {
                agent.state.since = now();
                agent.state.state = shown;
            }
            agent.state.clone()
        });
        let told = state.as_ref().map(|state| (state.state.clone(), state.waiting_for.clone()));
        let was = std::mem::replace(&mut self.info.locked().state, state.clone());
        let before = match (&was, &self.agent) {
            (Some(_), Some(agent)) => Some(agent.told.clone()),
            (Some(was), None) => Some((was.state.clone(), was.waiting_for.clone())),
            (None, _) => None,
        };
        if before == told {
            return self.said_changed();
        }
        if let (Some(agent), Some(told)) = (&mut self.agent, &told) {
            agent.told = told.clone();
        }
        self.tell_state();
    }

    /// Has what the agent said in the same state told of, when that has
    /// changed: now, or once `SAID_EVERY` has passed since what it said
    /// was last told of.
    fn said_changed(&mut self) {
        if self.told.state_due.is_some() || self.info.locked().state == self.told.state {
            return;
        }
        let now = Instant::now();
        self.told.state_due = Some(self.told.state_at.map_or(now, |at| (at + SAID_EVERY).max(now)));
    }

    /// Tells what the agent says it's doing, as `Info` has it, or that
    /// none says.
    fn tell_state(&mut self) {
        let state = self.info.locked().state.clone();
        self.told.state = state.clone();
        self.told.state_at = Some(Instant::now());
        self.told.state_due = None;
        let fields = match state {
            Some(state) => {
                let mut fields = serde_json::to_value(&state).unwrap_or(Value::Null);
                if let Some(message) = fields.get_mut("message") {
                    *message = text(message.as_str().unwrap_or_default()).into();
                }
                fields
            }
            None => json!({ "state": "none" }),
        };
        self.tell(events::TERMINAL_STATE, fields);
    }

    /// Looks at whether the program in the terminal's foreground reads a
    /// line without showing what's typed, as a password prompt does, and
    /// tells when that has changed. While one does, it looks again now and
    /// then.
    fn look_for_hidden_input(&mut self) {
        let hidden = self.master.as_ref().is_some_and(|master| reads_hidden_line(master.get_ref()));
        self.hidden_look = hidden.then(|| Instant::now() + HIDDEN_INPUT_EVERY);
        let was = std::mem::replace(&mut self.info.locked().hidden_input, hidden);
        if was != hidden {
            tracing::debug!("terminal {}: hidden input {hidden}", self.id);
            self.tell(events::TERMINAL_HIDDEN_INPUT, json!({ "hidden_input": hidden }));
        }
    }

    /// Sends `client` what redraws the screen, and counts it among those
    /// that get the output from here on. The terminal takes its size when
    /// nothing else shows it, and otherwise once it types or asks: one
    /// attaching from elsewhere leaves the others as they were.
    fn attach(&mut self, mut client: Client, replay: Option<bool>) {
        tracing::debug!("terminal {}: attached, redrawn {replay:?}", self.id);
        if self.clients.is_empty() {
            self.turns += 1;
            client.turn = self.turns;
            self.resize(client.size);
        }
        // The one that opened it, which asks for no redraw, gets what its
        // program wrote before it attached.
        let replay = replay.or(self.missed.then_some(true));
        self.missed = false;
        let redraw = replay.filter(|_| self.shown).map(|history| output_frames(&self.screen.replay(history)));
        // Nothing is queued for it yet, so there's room, however long it is.
        if redraw.is_none_or(|frames| client.send(frames, usize::MAX).is_ok()) {
            self.clients.push(client);
        }
        self.count();
        self.tell_sizes(true);
        // A program that draws the whole screen draws it again when the
        // size changes, so it's told it did. From here `screen` follows
        // what the terminal shows.
        if !self.shown {
            self.shown = true;
            if let Some(group) = self.foreground() {
                signals::send_group(group, Signal::WINCH);
            }
        }
    }

    fn detach(&mut self, id: u64) {
        self.clients.retain(|c| c.id != id);
        self.count();
        self.follow();
    }

    fn input(&mut self, id: u64, bytes: Vec<u8>) {
        let permits = permits(&bytes);
        if self.is_deaf() {
            self.room.add_permits(permits);
            return;
        }
        if let Some(i) = self.clients.iter().position(|c| c.id == id) {
            for (index, color) in self.clients[i].answers.find(&bytes) {
                self.screen.remember_color(index, color);
            }
            // What its terminal answers of itself isn't someone typing
            // there.
            if !screen::only_answers(&bytes) {
                if self.clients[i].turn != self.turns {
                    self.turns += 1;
                    self.clients[i].turn = self.turns;
                    self.follow();
                }
                // Keys pressed while an agent waits on a person answer it,
                // as in a dialog, rather than type at its prompt.
                if !self.agent.as_ref().is_some_and(|agent| agent.said == agents::BLOCKED) {
                    self.draft.take(&bytes);
                }
                self.keys_at = Some(Instant::now());
            }
        }
        if self.master.is_none() {
            self.room.add_permits(permits);
            return;
        }
        self.typed.extend(bytes);
        self.owed += permits;
    }

    fn resized(&mut self, id: u64, size: Size) {
        let Some(i) = self.clients.iter().position(|c| c.id == id) else { return };
        self.clients[i].size = size;
        if self.latest() == Some(i) {
            self.resize(size);
        }
    }

    /// The connection that attached or typed last.
    fn latest(&self) -> Option<usize> {
        (0..self.clients.len()).max_by_key(|i| self.clients[*i].turn)
    }

    /// Gives the terminal the size of the connection that attached or
    /// typed last, and when that's a change redraws that one: what it
    /// shows was drawn at another size.
    fn follow(&mut self) {
        let Some(i) = self.latest() else { return };
        if self.resize(self.clients[i].size) {
            self.redraw(i);
        }
        self.tell_sizes(false);
    }

    /// Gives the terminal connection `id`'s size, as its typing would.
    fn take_size(&mut self, id: u64) {
        let Some(i) = self.clients.iter().position(|c| c.id == id) else { return };
        if self.latest() == Some(i) {
            return;
        }
        self.turns += 1;
        self.clients[i].turn = self.turns;
        self.follow();
    }

    /// Tells the connections that asked who has the size, when that has
    /// changed since they were told, or `attached` one may not know yet.
    fn tell_sizes(&mut self, attached: bool) {
        let owner = self.latest().map(|i| self.clients[i].id);
        if owner == self.sized_by && !attached {
            return;
        }
        self.sized_by = owner;
        let by = self.clients.iter().find(|c| Some(c.id) == owner).map(|c| c.from.clone());
        for client in self.clients.iter().filter(|c| c.sizes) {
            let sizing = terminals::Sizing { you: client.id, by: by.clone().filter(|_| Some(client.id) != owner) };
            let _ = client.send(terminals::sized_frame(&sizing), usize::MAX);
        }
    }

    /// Sends every attached connection a frame. One that's behind misses
    /// it, and one that has gone is dropped. Says how many it reached.
    fn tell_all(&mut self, frame: Vec<u8>) -> usize {
        let before = self.clients.len();
        let mut reached = 0;
        let id = &self.id;
        self.clients.retain_mut(|client| {
            if client.frames.is_closed() {
                return false;
            }
            if client.behind {
                return true;
            }
            match client.send(frame.clone(), BEHIND) {
                Ok(()) => reached += 1,
                Err(TrySendError::Full(_)) => {
                    tracing::debug!("terminal {id}: connection {} fell behind", client.id);
                    client.behind = true;
                }
                Err(TrySendError::Closed(_)) => return false,
            }
            true
        });
        if self.clients.len() != before {
            self.count();
            self.follow();
        }
        reached
    }

    /// Redraws the connections that fell behind and have since taken all
    /// that was queued for them.
    fn catch_up(&mut self) {
        for i in 0..self.clients.len() {
            if self.clients[i].behind && self.clients[i].caught_up() {
                tracing::debug!("terminal {}: connection {} caught up", self.id, self.clients[i].id);
                self.clients[i].behind = false;
                self.redraw(i);
            }
        }
    }

    /// Sends connection `i` what redraws the screen, after what waits for
    /// it already.
    fn redraw(&mut self, i: usize) {
        let frames = output_frames(&self.screen.replay(false));
        if let Err(TrySendError::Full(_)) = self.clients[i].send(frames, usize::MAX) {
            self.clients[i].behind = true;
        }
    }

    /// Tells every attached connection that the program ended with wait
    /// status `status`, redrawing first those that are behind. One with no
    /// room for that gets a while longer to take it, though the terminal
    /// is over.
    fn finish(&mut self, status: i32) {
        let exit = terminals::exit_frame(status);
        for client in std::mem::take(&mut self.clients) {
            let mut last = if client.behind { output_frames(&self.screen.replay(false)) } else { Vec::new() };
            last.extend_from_slice(&exit);
            if let Err(TrySendError::Full(last)) = client.send(last, usize::MAX) {
                client.waiting.fetch_add(last.len(), Ordering::Relaxed);
                tokio::spawn(async move {
                    let _ = tokio::time::timeout(LAST_FRAME, client.frames.send(last)).await;
                });
            }
        }
        self.count();
    }

    fn count(&self) {
        self.info.locked().attached = self.clients.len();
    }

    /// Gives the terminal another size: its program at once, which the
    /// kernel tells, and the screen as soon as it can take it. Says whether
    /// it was a change.
    fn resize(&mut self, size: Size) -> bool {
        if size.rows == 0 || size.cols == 0 || size == self.screen.size() {
            return false;
        }
        tracing::debug!("terminal {}: {}x{}", self.id, size.cols, size.rows);
        if let Some(master) = &self.master {
            let _ = set_size(master.get_ref(), size);
        }
        self.screen.resize(size);
        if let Some(tail) = &mut self.tail {
            tail.resize(size);
        }
        self.info.locked().size = size;
        self.resized_at = Some(Instant::now());
        true
    }

    fn wrote(&mut self, n: usize) {
        self.typed.drain(..n);
        let freed = n.min(self.owed);
        self.owed -= freed;
        self.room.add_permits(freed);
    }

    /// Forgets what's typed and not yet written, freeing its room.
    fn drop_typed(&mut self) {
        self.typed.clear();
        self.room.add_permits(std::mem::take(&mut self.owed));
    }

    /// What may still run of it once it's hung up on, for `end_leftovers`:
    /// its scope, while its process is there to say which that is.
    fn leftovers(&self) -> Leftovers {
        let (id, leader) = (self.id.clone(), self.record.info.pid);
        let own = [units::terminal_scope(&id), units::terminal_scope(&format!("{id}_{leader}"))];
        let scope = units::cgroup_of(leader)
            .and_then(|group| group.rsplit('/').next().map(str::to_string))
            .filter(|unit| own.contains(unit));
        Leftovers { id, leader, started: self.record.started, scope }
    }

    fn hang_up(&mut self) {
        self.master = None;
        self.drop_typed();
        // Its ending says it's over.
        self.hidden_look = None;
        self.info.locked().hidden_input = false;
    }

    /// Writes down what it is now and what it shows.
    fn save(&mut self) {
        self.record.info = self.info.locked().clone();
        self.record.info.attached = 0;
        let saved = self.record.write().and_then(|()| {
            let path = paths::terminals_dir().join(format!("{}.screen", self.id));
            Ok(whole::write_private(&path, &self.screen.replay(true))?)
        });
        if let Err(e) = saved {
            tracing::warn!("terminal {}: {e:#}", self.id);
        }
    }
}

impl Drop for Terminal {
    /// Input waiting for room gives up.
    fn drop(&mut self) {
        self.room.close();
    }
}

/// Opens the file at `path` to append a terminal's output to, made only
/// you can read, as is the directory logs go in by default.
fn open_log(path: &Path) -> Result<std::fs::File> {
    use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
    if let Some(dir) = path.parent() {
        std::fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(dir)
            .with_context(|| format!("couldn't make {}", dir.display()))?;
    }
    std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .mode(0o600)
        .open(path)
        .with_context(|| format!("couldn't open {}", path.display()))
}

/// `bytes` as the output frames that carry them, one after another.
fn output_frames(bytes: &[u8]) -> Vec<u8> {
    bytes.chunks(REDRAW_FRAME).flat_map(|part| terminals::frame(terminals::OUTPUT, part)).collect()
}

impl Record {
    fn read(id: &str) -> Option<Record> {
        let text = std::fs::read(paths::terminals_dir().join(format!("{id}.json"))).ok()?;
        serde_json::from_slice(&text).ok()
    }

    /// What's known of terminal `id` when nothing that fits was written
    /// down of it: the process that leads its session, as `/proc` has it.
    fn found(id: &str, pid: i32) -> Record {
        let info = Info {
            id: id.to_string(),
            pid,
            argv: command_line(pid),
            cwd: None,
            meta: String::new(),
            size: DEFAULT_SIZE,
            title: String::new(),
            attached: 0,
            ended: None,
            created: now(),
            workspace: None,
            state: None,
            log: None,
            leave_running: false,
            hidden_input: false,
            bracketed_paste: false,
            login: false,
        };
        Record { info, started: start_time(pid).unwrap_or(0), history: DEFAULT_HISTORY, token: None }
    }

    /// Has its program be the process `pid`.
    fn runs_as(&mut self, pid: i32) {
        self.info.pid = pid;
        self.started = start_time(pid).unwrap_or(0);
    }

    fn write(&self) -> Result<()> {
        let path = paths::terminals_dir().join(format!("{}.json", self.info.id));
        Ok(whole::write_private(&path, &serde_json::to_vec(self)?)?)
    }
}

impl Store {
    fn new() -> Store {
        let on = std::env::var_os("NOTIFY_SOCKET").is_some();
        let max = std::env::var("FDSTORE").ok().and_then(|max| max.parse().ok());
        Store { on, max, held: Mutex::default() }
    }

    /// Gives it terminal `id`'s master.
    fn keep(&self, id: &str, master: &OwnedFd) -> Result<()> {
        let mut held = self.held.locked();
        if let Some(max) = self.max.filter(|max| held.len() >= *max) {
            bail!("the service manager keeps {max} at most (FileDescriptorStoreMax)");
        }
        sd_notify::notify_with_fds(&[NotifyState::FdStore, NotifyState::FdName(id)], &[master.as_fd()])?;
        held.insert(id.to_string());
        Ok(())
    }

    /// Counts a master it handed back, which it still has.
    fn kept(&self, id: &str) {
        self.held.locked().insert(id.to_string());
    }

    /// Drops what was written down of terminal `id`, and its master from
    /// the store.
    fn forget(&self, id: &str) {
        let dir = paths::terminals_dir();
        for extension in ["json", "screen"] {
            let _ = std::fs::remove_file(dir.join(format!("{id}.{extension}")));
        }
        if self.held.locked().remove(id) {
            let _ = sd_notify::notify(&[NotifyState::FdStoreRemove, NotifyState::FdName(id)]);
        }
    }
}

/// Reads what the terminal's program wrote, once there's something. 0 or
/// an error (EIO) means nothing has the terminal open any more.
async fn read_some(master: Option<&AsyncFd<OwnedFd>>, buffer: &mut [u8]) -> io::Result<usize> {
    let Some(master) = master else { return std::future::pending().await };
    loop {
        let mut ready = master.readable().await?;
        match ready.try_io(|master| read_now(master.get_ref(), buffer)) {
            Ok(read) => return read,
            Err(_would_block) => continue,
        }
    }
}

fn read_now(master: &OwnedFd, buffer: &mut [u8]) -> io::Result<usize> {
    Ok(rustix::io::read(master, buffer)?)
}

/// Writes the start of what's typed to the terminal's program, once it
/// takes some.
async fn write_some(master: Option<&AsyncFd<OwnedFd>>, typed: &VecDeque<u8>) -> io::Result<usize> {
    let Some(master) = master else { return std::future::pending().await };
    let (first, _) = typed.as_slices();
    loop {
        let mut ready = master.writable().await?;
        match ready.try_io(|master| Ok(rustix::io::write(master, first)?)) {
            Ok(written) => return written,
            Err(_would_block) => continue,
        }
    }
}

/// A pseudoterminal of `size`: its master, which doesn't block, and the
/// end a program runs on.
fn open_pty(size: Size) -> io::Result<(OwnedFd, OwnedFd)> {
    let master = openpt(OpenptFlags::RDWR | OpenptFlags::NOCTTY | OpenptFlags::CLOEXEC)?;
    grantpt(&master)?;
    unlockpt(&master)?;
    let name = ptsname(&master, Vec::new())?;
    let slave = rustix::fs::open(name, OFlags::RDWR | OFlags::NOCTTY | OFlags::CLOEXEC, Mode::empty())?;
    set_size(&master, size)?;
    // Erasing a character erases all its bytes, as in the terminals VTE
    // opens.
    if let Ok(mut settings) = tcgetattr(&slave) {
        settings.input_modes |= InputModes::IUTF8;
        let _ = tcsetattr(&slave, OptionalActions::Now, &settings);
    }
    ioctl_fionbio(&master, true)?;
    Ok((master, slave))
}

/// `fd`, for its task to be told when it can be read or written, as
/// `interest` says.
fn watched(fd: OwnedFd, interest: Interest) -> Option<AsyncFd<OwnedFd>> {
    // SAFETY: an `OwnedFd` is open for as long as it's there, and is the
    // same one all along.
    unsafe { AsyncFd::register_with_interest(fd, interest) }.ok()
}

/// The process group in the foreground of the terminal whose master is
/// `master`, if there's one.
fn foreground(master: &AsyncFd<OwnedFd>) -> Option<i32> {
    tcgetpgrp(master).ok().map(Pid::as_raw_pid)
}

/// What a `terminal.progress` event says of `progress`: its `state`, and
/// how far it is in percent, when the program says.
fn progress_fields(progress: Option<screen::Progress>) -> Value {
    let Some(progress) = progress else { return json!({ "state": "none" }) };
    let state = match progress.state {
        2 => "failed",
        3 => "indeterminate",
        4 => "paused",
        _ => "running",
    };
    let mut fields = json!({ "state": state });
    if let Some(value) = progress.value {
        fields["progress"] = value.into();
    }
    fields
}

/// Whether what's typed into the terminal whose master is `master` reaches
/// its program a line at a time, rather than as it comes.
fn reads_lines(master: &OwnedFd) -> bool {
    tcgetattr(master).is_ok_and(|settings| settings.local_modes.contains(LocalModes::ICANON))
}

/// Whether the terminal whose master is `master` reads a line without
/// showing it (see `hides_line`).
fn reads_hidden_line(master: &OwnedFd) -> bool {
    tcgetattr(master).is_ok_and(|settings| hides_line(settings.local_modes))
}

/// Whether a terminal whose local modes are `flags` reads a line without
/// showing it: a whole line, with echo off, as getpass(3) and `read -s`
/// ask for. Line editors such as readline, and full-screen programs, turn
/// both off and show what's typed themselves.
fn hides_line(modes: LocalModes) -> bool {
    modes.contains(LocalModes::ICANON) && !modes.contains(LocalModes::ECHO)
}

/// Gives the terminal a size. The kernel tells what runs in it when that's
/// a change.
fn set_size(master: &OwnedFd, size: Size) -> io::Result<()> {
    let size = Winsize { ws_row: size.rows, ws_col: size.cols, ws_xpixel: size.xpixel, ws_ypixel: size.ypixel };
    Ok(tcsetwinsize(master, size)?)
}

/// The size the kernel has for the terminal.
fn window_size(master: &OwnedFd) -> Option<Size> {
    let size = tcgetwinsize(master).ok().filter(|size| size.ws_row != 0 && size.ws_col != 0)?;
    Some(Size { rows: size.ws_row, cols: size.ws_col, xpixel: size.ws_xpixel, ypixel: size.ws_ypixel })
}

/// The process leading the session the terminal is the controlling
/// terminal of, if there's one.
fn session_leader(master: &OwnedFd) -> Option<i32> {
    tcgetsid(master).ok().map(Pid::as_raw_pid)
}

/// What's kept of a terminal's token: its SHA-256.
fn hash_of(token: &str) -> String {
    Sha256::digest(token).iter().map(|b| format!("{b:02x}")).collect()
}

/// The command line of process `pid`, as `/proc` has it: nothing once it
/// has gone.
fn command_line(pid: i32) -> Vec<String> {
    let Ok(line) = std::fs::read(format!("/proc/{pid}/cmdline")) else { return Vec::new() };
    line.split(|b| *b == 0).filter(|a| !a.is_empty()).map(|a| String::from_utf8_lossy(a).into_owned()).collect()
}

/// The name of the program a command line runs: its first word, without
/// its directory.
fn program_of(argv: Vec<String>) -> Option<String> {
    let first = argv.into_iter().next()?;
    Some(first.rsplit('/').next().unwrap_or(&first).to_string())
}

/// The directory process `pid` is in.
fn directory(pid: i32) -> Option<PathBuf> {
    std::fs::read_link(format!("/proc/{pid}/cwd")).ok()
}

/// The last process down from `pid` that was started under the same name:
/// `pid` itself, unless a child of it has its name. Neovim's interface is a
/// process of its own, whose child (`nvim --embed`) edits and follows
/// `:cd`.
fn last_of_its_name(pid: i32) -> i32 {
    let name = |pid: i32| {
        let first = command_line(pid).into_iter().next()?;
        Some(first.rsplit('/').next().unwrap_or(&first).to_string())
    };
    let named = name(pid);
    let mut last = pid;
    while let Some(child) = std::fs::read_to_string(format!("/proc/{last}/task/{last}/children"))
        .ok()
        .and_then(|children| children.split_whitespace().filter_map(|p| p.parse().ok()).find(|p| name(*p) == named))
    {
        last = child;
    }
    last
}

/// When process `pid` started, in clock ticks since boot.
fn start_time(pid: i32) -> Option<u64> {
    let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    // After the name, which can hold anything: the state is field 3, and
    // the start time field 22.
    stat.rsplit_once(')')?.1.split_whitespace().nth(19)?.parse().ok()
}

/// The directory on another machine a shell is in, `last` being what it
/// said last of where it is and `first` what it said first: on the machine
/// it first said, and not where a shell it went on to, over ssh, is.
fn far_directory(first: &str, last: &str) -> Option<String> {
    let ((first, _), (host, dir)) = (reported_directory(first)?, reported_directory(last)?);
    let far = !host.is_empty() && !host.eq_ignore_ascii_case(&insulr_core::paths::host_name());
    (far && host.eq_ignore_ascii_case(&first)).then_some(dir)
}

/// The host and the directory in what a shell said of where it is (OSC
/// 7): a `file:` URI, whose host may be empty, with what a URI can't hold
/// as `%` and two hex digits.
fn reported_directory(uri: &str) -> Option<(String, String)> {
    let (host, path) = uri.strip_prefix("file://")?.split_once('/')?;
    let mut bytes = Vec::with_capacity(path.len() + 1);
    bytes.push(b'/');
    let mut rest = path.as_bytes();
    while let [first, after @ ..] = rest {
        let hex = |b: u8| (b as char).to_digit(16);
        rest = match (first, after) {
            (b'%', [high, low, after @ ..]) if hex(*high).is_some() && hex(*low).is_some() => {
                bytes.push((hex(*high)? * 16 + hex(*low)?) as u8);
                after
            }
            _ => {
                bytes.push(*first);
                after
            }
        };
    }
    Some((host.to_string(), String::from_utf8_lossy(&bytes).into_owned()))
}

/// Seconds since 1970.
fn now() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_secs()
}

/// Resolves once process `pid`, not a child of this one, has ended. Its
/// status went to whoever its parent was by then, so it counts as 0.
async fn gone(pid: i32) -> i32 {
    if let Some(fd) = Pid::from_raw(pid).and_then(|pid| pidfd_open(pid, PidfdFlags::empty()).ok())
        && let Some(fd) = watched(fd, Interest::READABLE)
    {
        let _ = fd.readable().await;
        return 0;
    }
    // No handle on it: look now and then.
    while start_time(pid).is_some() {
        tokio::time::sleep(Duration::from_secs(1)).await;
    }
    0
}

#[cfg(test)]
mod tests {
    use super::*;

    fn size(rows: u16, cols: u16) -> Size {
        Size { rows, cols, ..Size::default() }
    }

    fn sh(script: &str) -> Open {
        Open {
            argv: vec!["sh".into(), "-c".into(), script.into()],
            cwd: None,
            env: vec![("PATH".into(), std::env::var("PATH").unwrap()), ("TERM".into(), "xterm-256color".into())],
            meta: "{}".into(),
            history: None,
            workspace: None,
            leave_running: false,
            login: false,
            take: Vec::new(),
        }
    }

    #[tokio::test]
    async fn what_has_an_ended_programs_number_since_is_left_alone() {
        use std::os::unix::process::CommandExt;
        let mut other = std::process::Command::new("sleep");
        other.arg("30");
        // SAFETY: setsid is safe to call there.
        unsafe { other.pre_exec(|| Ok(rustix::process::setsid().map(drop)?)) };
        let mut other = other.spawn().unwrap();
        let leader = other.id() as i32;
        let started = start_time(leader).unwrap();
        assert_eq!(in_session(leader, started), [leader]);
        // The terminal whose program had the number was opened before.
        let left = Leftovers { id: "l1".into(), leader, started: started - 1, scope: None };
        Terminals::new(Log::new()).end_leftovers(left).await;
        assert!(other.try_wait().unwrap().is_none());
        other.kill().unwrap();
        other.wait().unwrap();
    }

    /// The frames in what reached a connection at once.
    fn frames_in(message: &[u8]) -> Vec<(u8, Vec<u8>)> {
        let mut from = message;
        std::iter::from_fn(|| terminals::read_frame(&mut from).unwrap()).collect()
    }

    /// What the output frames that arrive say, up to `until` when that's
    /// given, and the status of the frame that ends the terminal when it
    /// comes first.
    async fn frames_until(frames: &mut Frames, until: &str) -> (String, Option<i32>) {
        let mut text = String::new();
        let deadline = Instant::now() + Duration::from_secs(10);
        while let Ok(Some(message)) = tokio::time::timeout_at(deadline, frames.recv()).await {
            for (kind, payload) in frames_in(&message) {
                match kind {
                    terminals::OUTPUT => text.push_str(&String::from_utf8_lossy(&payload)),
                    terminals::SIZED => {}
                    _ => return (text, terminals::status_in(&payload)),
                }
            }
            if !until.is_empty() && text.contains(until) {
                break;
            }
        }
        (text, None)
    }

    /// A program that prints each of `steps` once a line is typed, and ends
    /// once one more is.
    fn printing(steps: &[&str]) -> Open {
        let mut open = sh("stty -opost; for step; do read go; printf %s \"$step\"; done; read go");
        open.argv.push("sh".into());
        open.argv.extend(steps.iter().map(|step| step.to_string()));
        open
    }

    /// Waits for `what` a program does with the paused clock held where it
    /// is, so that however slow the machine is, only the test has time
    /// pass. tokio moves a paused clock on whenever nothing of its own
    /// runs, except while a blocking task does. This one is over after a
    /// minute, and what never comes then times out.
    async fn held<T>(what: impl Future<Output = T>) -> T {
        let (_held, over) = std::sync::mpsc::channel::<()>();
        tokio::task::spawn_blocking(move || over.recv_timeout(Duration::from_secs(60)));
        what.await
    }

    /// Has `test`, on the paused clock, fail once five minutes of the
    /// machine's have gone by. The paused clock doesn't move on while a
    /// terminal never stops to wait, and no limit on it is reached then.
    async fn ends<T>(test: impl Future<Output = T>) -> T {
        let (late, limit) = oneshot::channel();
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_secs(300));
            let _ = late.send(());
        });
        tokio::select! {
            got = test => got,
            _ = limit => panic!("it wasn't over after five minutes"),
        }
    }

    /// Has a `printing` program go on, and waits until it has printed
    /// `step`.
    async fn go_on(handle: &Handle, client: u64, frames: &mut Frames, step: &str) {
        handle.input(client, b"\n".to_vec()).await;
        let (text, _) = held(frames_until(frames, step)).await;
        assert!(text.contains(step), "{text:?}");
    }

    #[tokio::test]
    async fn runs_a_program_and_reports_how_it_ended() {
        let all = Terminals::new(Log::new());
        let (handle, created) = all.find_or_open("t1", size(10, 40), Some(sh("echo hello; exit 3"))).await.unwrap();
        assert!(created);
        let (_, mut frames) = handle.attach(size(10, 40), None);
        let (text, status) = frames_until(&mut frames, "").await;
        assert!(text.contains("hello"), "{text:?}");
        assert_eq!(status, Some(3 << 8));
        // and it's forgotten
        for _ in 0..100 {
            if all.is_empty() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        assert!(all.is_empty());
    }

    #[tokio::test]
    async fn logs_its_output_and_says_what_it_copied() {
        let dir = std::env::temp_dir().join(format!("insulrd-log-test-{}", std::process::id()));
        let path = dir.join("t-log.log");
        let all = Terminals::new(Log::new());
        let script = "read go; printf 'one\\033]52;c;aGVsbG8=\\007two\\n'; read go";
        let (handle, _) = all.find_or_open("t-log", size(10, 40), Some(sh(script))).await.unwrap();
        assert_eq!(handle.log(Some(path.clone())).await.unwrap(), Some(path.clone()));
        assert_eq!(handle.info().log, Some(path.clone()));
        let (client, mut frames) = handle.attach(size(10, 40), None);
        handle.input(client, b"\n".to_vec()).await;
        let (text, _) = frames_until(&mut frames, "two").await;
        // Right after the sequence, where the window's terminal is between
        // sequences.
        let said = format!("\x07\x1b]666;{}=1\x1b\\two", terminals::COPIED_TERMPROP);
        assert!(text.contains(&said), "{text:?}");
        let copy = handle.copied().await.unwrap();
        assert_eq!((copy.number, copy.text.as_str(), copy.primary), (1, "hello", false));
        // The file has what the program wrote, and nothing of insulrd's.
        let logged = std::fs::read_to_string(&path).unwrap();
        assert!(logged.contains("one\x1b]52;c;aGVsbG8=\x07two"), "{logged:?}");
        assert!(!logged.contains("666"));
        assert_eq!(handle.log(None).await.unwrap(), None);
        assert_eq!(handle.info().log, None);
        handle.input(client, b"\n".to_vec()).await;
        frames_until(&mut frames, "").await;
        let _ = std::fs::remove_file(&path);
        let _ = std::fs::remove_dir(&dir);
    }

    #[tokio::test]
    async fn one_nothing_has_shown_is_closed_for_the_last_that_asked_for_it() {
        let all = Terminals::new(Log::new());
        let open = || Some(sh("read go"));
        let (first, second) = (all.claim("u1"), all.claim("u1"));
        let (one, _) = all.find_or_open("u1", size(10, 40), open()).await.unwrap();
        // The second still asks for it.
        all.close_unseen(&first).await;
        assert!(all.get("u1").is_some());
        drop(first);
        all.close_unseen(&second).await;
        assert!(all.get("u1").is_none() && all.claimed.locked().len() == 1);
        // The next to ask opens its own, and once shown, it stays.
        let (other, created) = all.find_or_open("u1", size(10, 40), open()).await.unwrap();
        assert!(created && other.info().pid != one.info().pid);
        second.set_unseen(false);
        all.close_unseen(&second).await;
        assert!(all.get("u1").is_some());
        drop(second);
        assert!(all.claimed.locked().is_empty());
        all.close("u1").unwrap();
    }

    #[tokio::test]
    async fn keeps_running_with_nothing_attached_and_redraws() {
        let all = Terminals::new(Log::new());
        let script = "echo started; read line; echo got $line; read again";
        let (handle, _) = all.find_or_open("t2", size(10, 40), Some(sh(script))).await.unwrap();
        let (first, mut frames) = handle.attach(size(10, 40), None);
        assert!(frames_until(&mut frames, "started").await.0.contains("started"));
        handle.detach(first);
        drop(frames);
        // typed while nothing shows it
        handle.input(first, b"typed\n".to_vec()).await;
        for _ in 0..200 {
            if handle.info().attached == 0 && all.get("t2").is_some() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        tokio::time::sleep(Duration::from_millis(200)).await;
        // a second window gets the screen as it is now
        let (found, created) = all.find_or_open("t2", size(10, 40), None).await.unwrap();
        assert!(!created);
        let (_, mut frames) = found.attach(size(10, 40), Some(true));
        let (text, _) = frames_until(&mut frames, "got typed").await;
        assert!(text.contains("started") && text.contains("got typed"), "{text:?}");
        assert_eq!(found.info().attached, 1);
        all.close("t2").unwrap();
        let (_, status) = frames_until(&mut frames, "").await;
        assert_eq!(status, Some(Signal::HUP.as_raw()));
    }

    /// Outside the service, once the thread that makes scopes has gone, as
    /// a panic there ends it, a terminal opens without a scope.
    #[tokio::test]
    async fn opens_without_a_scope_once_the_thread_making_them_has_gone() {
        let all = Terminals::new(Log::new());
        all.use_scopes(Scopes::gone_already());
        let (handle, created) = all.find_or_open("ns1", size(10, 40), Some(sh("echo up; read go"))).await.unwrap();
        assert!(created);
        let (_, mut frames) = handle.attach(size(10, 40), None);
        frames_until(&mut frames, "up").await;
        all.close("ns1").unwrap();
    }

    /// Opens a terminal that leaves a program behind that ignores the
    /// hang-up, closes it, and says whether that program is still there
    /// a while later. Given `scopes` once it has opened, it has no scope
    /// for them to stop.
    async fn outlives_closing(id: &str, leave_running: bool, scopes: Option<Scopes>) -> bool {
        let all = Terminals::new(Log::new());
        let script = "nohup sleep 30 >/dev/null 2>&1 & echo \"left $! here\"; read go";
        let open = Open { leave_running, ..sh(script) };
        let (handle, _) = all.find_or_open(id, size(10, 40), Some(open)).await.unwrap();
        if let Some(scopes) = scopes {
            all.use_scopes(scopes);
        }
        let (_, mut frames) = handle.attach(size(10, 40), None);
        let (text, _) = frames_until(&mut frames, " here").await;
        let pid: i32 =
            text.split("left ").nth(1).and_then(|rest| rest.split_whitespace().next()?.parse().ok()).unwrap();
        // Once nohup has it ignore the hang-up.
        let ignores = || {
            let status = std::fs::read_to_string(format!("/proc/{pid}/status")).unwrap_or_default();
            let ignored = status.lines().find_map(|line| line.strip_prefix("SigIgn:")).unwrap_or_default();
            u64::from_str_radix(ignored.trim(), 16).is_ok_and(|mask| mask & 1 << (Signal::HUP.as_raw() - 1) != 0)
        };
        while !ignores() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        all.close(id).unwrap();
        let until = Instant::now() + LEFTOVERS_WITHIN + TERM_WITHIN + Duration::from_secs(2);
        while signals::runs(pid) && Instant::now() < until {
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        let there = signals::runs(pid);
        all.leftovers_ended(Duration::from_secs(5)).await;
        assert!(!all.ending_leftovers());
        signals::send(pid, Signal::KILL);
        there
    }

    #[tokio::test]
    async fn closing_ends_what_outlives_the_hang_up() {
        assert!(!outlives_closing("t-left", false, None).await);
    }

    #[tokio::test]
    async fn closing_ends_what_outlives_the_hang_up_when_no_scope_is_stopped() {
        // Whether or not the service manager is on a bus here, it stops no
        // scope of this terminal's.
        let lingering = crate::scopes::LINGERING.read().unwrap_or_else(std::sync::PoisonError::into_inner);
        let scopes = Scopes::start(true).unwrap();
        drop(lingering);
        assert!(!outlives_closing("t-unscoped", false, Some(scopes)).await);
    }

    #[tokio::test]
    async fn closing_one_opened_to_leave_programs_running_leaves_them() {
        assert!(outlives_closing("t-kept", true, None).await);
    }

    /// What its program writes before the one that opened it attaches
    /// isn't lost to it.
    #[tokio::test]
    async fn what_was_written_before_attaching_is_redrawn() {
        let all = Terminals::new(Log::new());
        let (handle, _) = all.find_or_open("t-early", size(10, 40), Some(sh("echo early; read go"))).await.unwrap();
        tokio::time::sleep(Duration::from_millis(300)).await;
        let (_, mut frames) = handle.attach(size(10, 40), None);
        assert!(frames_until(&mut frames, "early").await.0.contains("early"));
        all.close("t-early").unwrap();
    }

    #[tokio::test]
    async fn a_failure_nobody_saw_stays_to_be_read() {
        let all = Terminals::new(Log::new());
        let (handle, _) = all.find_or_open("t3", size(10, 40), Some(sh("echo broke; exit 2"))).await.unwrap();
        for _ in 0..500 {
            if handle.info().ended.is_some() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        assert_eq!(handle.info().ended, Some(2 << 8));
        let (_, mut frames) = handle.attach(size(10, 40), Some(true));
        let (text, status) = frames_until(&mut frames, "").await;
        assert!(text.contains("broke"), "{text:?}");
        assert_eq!(status, Some(2 << 8));
    }

    #[tokio::test]
    async fn takes_the_size_of_what_attaches() {
        let all = Terminals::new(Log::new());
        let (handle, _) = all.find_or_open("t4", size(10, 40), Some(sh("read go; stty size"))).await.unwrap();
        let (client, mut frames) = handle.attach(size(33, 101), None);
        handle.input(client, b"\n".to_vec()).await;
        let (text, _) = frames_until(&mut frames, "").await;
        assert!(text.contains("33 101"), "{text:?}");
        assert!(all.find_or_open("../x", size(1, 1), None).await.is_err());
        assert!(all.find_or_open("missing", size(1, 1), None).await.is_err());
    }

    #[tokio::test]
    async fn takes_the_size_of_whoever_typed_last() {
        let all = Terminals::new(Log::new());
        let (handle, _) =
            all.find_or_open("t5", size(10, 40), Some(sh("while read line; do stty size; done"))).await.unwrap();
        let (a, mut a_frames) = handle.attach(size(24, 80), None);
        let (b, mut b_frames) = handle.attach(size(30, 100), None);
        let said = async |client: u64, frames: &mut Frames, typed: &[u8], size: &str| {
            handle.input(client, typed.to_vec()).await;
            frames_until(frames, size).await.0.contains(size)
        };
        assert!(said(b, &mut b_frames, b"\n", "30 100").await);
        assert!(said(a, &mut a_frames, b"\n", "24 80").await);
        // answers from a terminal aren't typing
        handle.input(b, b"\x1b[?62;22c".to_vec()).await;
        assert!(said(a, &mut a_frames, b"\n", "24 80").await);
        // a size given by one that isn't the latest waits for it to type
        handle.resize(b, size(40, 120));
        assert!(said(a, &mut a_frames, b"\n", "24 80").await);
        assert_eq!(handle.info().size, size(24, 80));
        // without the latest, the one before is the latest, and is redrawn
        handle.detach(a);
        let (redrawn, _) = frames_until(&mut b_frames, "\x18").await;
        assert!(redrawn.contains('\x18'), "{redrawn:?}");
        assert_eq!(handle.info().size, size(40, 120));
        assert!(said(b, &mut b_frames, b"\n", "40 120").await);
        all.close("t5").unwrap();
    }

    /// The latest `SIZED` frame among what reaches `frames` within a
    /// moment.
    async fn sizing(frames: &mut Frames) -> Option<terminals::Sizing> {
        let mut last = None;
        while let Ok(Some(message)) = tokio::time::timeout(Duration::from_millis(300), frames.recv()).await {
            for (kind, payload) in frames_in(&message) {
                if kind == terminals::SIZED {
                    last = serde_json::from_slice(&payload).ok();
                }
            }
        }
        last
    }

    #[tokio::test]
    async fn one_attaching_beside_another_takes_the_size_once_it_types_or_asks() {
        let all = Terminals::new(Log::new());
        let (handle, _) =
            all.find_or_open("t-sz", size(10, 40), Some(sh("while read line; do stty size; done"))).await.unwrap();
        let (a, mut a_frames) = handle.attach_as(size(24, 80), None, Some("the window".into()), true);
        assert_eq!(sizing(&mut a_frames).await, Some(terminals::Sizing { you: a, by: None }));
        assert_eq!(handle.info().size, size(24, 80));
        // attaching from elsewhere leaves it the window's size, and says so
        let (b, mut b_frames) = handle.attach_as(size(30, 100), None, Some("insulr terminal attach".into()), true);
        let told = sizing(&mut b_frames).await;
        assert_eq!(told, Some(terminals::Sizing { you: b, by: Some("the window".into()) }));
        assert_eq!(handle.info().size, size(24, 80));
        // typing there takes it, and the window hears who did
        handle.input(b, b"\n".to_vec()).await;
        assert!(frames_until(&mut b_frames, "30 100").await.0.contains("30 100"));
        let told = sizing(&mut a_frames).await;
        assert_eq!(told, Some(terminals::Sizing { you: a, by: Some("insulr terminal attach".into()) }));
        // and the window takes it back without typing
        handle.take_size(a);
        assert_eq!(sizing(&mut a_frames).await, Some(terminals::Sizing { you: a, by: None }));
        assert_eq!(handle.info().size, size(24, 80));
        all.close("t-sz").unwrap();
    }

    #[tokio::test]
    async fn whats_typed_waits_for_the_program_instead_of_being_dropped() {
        let all = Terminals::new(Log::new());
        // numbered records, read slowly after a pause, and checked
        let records = 200_000;
        let script = format!(
            "stty -echo -icanon; sleep 1; head -c {} | awk '$1 != NR - 1 {{ bad = 1 }} END {{ print (bad ? \"gap\" : \"whole\"), NR }}'",
            records * 16
        );
        let (handle, _) = all.find_or_open("t6", size(10, 40), Some(sh(&script))).await.unwrap();
        let (client, mut frames) = handle.attach(size(10, 40), None);
        let typing = handle.clone();
        tokio::spawn(async move {
            let data: Vec<u8> = (0..records).flat_map(|i| format!("{i:015}\n").into_bytes()).collect();
            for part in data.chunks(16 * 1024) {
                typing.input(client, part.to_vec()).await;
            }
        });
        let (text, status) = frames_until(&mut frames, "").await;
        assert!(text.contains(&format!("whole {records}")), "{text:?}");
        assert_eq!(status, Some(0));
    }

    #[tokio::test]
    async fn whats_typed_before_a_login_is_dropped() {
        let all = Terminals::new(Log::new());
        // It reads a line, then says when it's told, then reads keys as
        // they come, as ssh does once it's in.
        let script = "read -r line; echo \"got $line\"; sleep 0.6; stty -icanon -echo; echo in; head -c 5; echo .";
        let (handle, _) = all.find_or_open("t17", size(10, 40), Some(sh(script))).await.unwrap();
        let (client, mut frames) = handle.attach(size(10, 40), None);
        handle.input(client, b"password\n".to_vec()).await;
        let (text, _) = frames_until(&mut frames, "got password").await;
        assert!(text.contains("got password"), "{text:?}");
        handle.drop_typed();
        handle.input(client, b"rm -rf build\n".to_vec()).await;
        handle.type_bytes(b"make\n".to_vec());
        frames_until(&mut frames, "in\r\n").await;
        handle.input(client, b"hello".to_vec()).await;
        let (text, status) = frames_until(&mut frames, "").await;
        assert_eq!((text.trim_end(), status), ("hello.", Some(0)));
        assert!(all.gone("t17").is_some());
    }

    /// The output in what reached a connection at once.
    fn output_in(message: &[u8]) -> Vec<u8> {
        frames_in(message).into_iter().filter(|(kind, _)| *kind == terminals::OUTPUT).flat_map(|(_, p)| p).collect()
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_connection_that_stops_reading_holds_up_nothing() {
        let all = Terminals::new(Log::new());
        let script = format!("read go; yes {} | head -c 8000000; echo done", "0123456789".repeat(7));
        let (handle, _) = all.find_or_open("t7", size(10, 100), Some(sh(&script))).await.unwrap();
        let (reading, mut frames) = handle.attach(size(10, 100), None);
        let (_, mut stuck) = handle.attach(size(10, 100), None);
        handle.input(reading, b"\n".to_vec()).await;
        let (mut since, mut longest) = (Instant::now(), Duration::ZERO);
        let (mut last, mut status) = (Vec::new(), None);
        while status.is_none() {
            let message = tokio::time::timeout(Duration::from_secs(20), frames.recv()).await.unwrap().unwrap();
            longest = longest.max(since.elapsed());
            since = Instant::now();
            status = frames_in(&message).iter().find(|(kind, _)| *kind == terminals::EXIT).map(|(_, p)| p.clone());
            let output = output_in(&message);
            if !output.is_empty() {
                last = output;
            }
        }
        assert_eq!(terminals::status_in(&status.unwrap()), Some(0));
        assert!(String::from_utf8_lossy(&last).contains("done"));
        // not waited for: no frame of the reading one waited on the stuck
        // one, however long the whole took
        assert!(longest < LAST_FRAME, "{longest:?}");
        // and not dropped either: it gets what was queued, as much as can
        // wait for it, then what redraws the screen, then the end
        let (mut waited, mut message) = (0, Vec::new());
        while let Ok(Some(next)) = tokio::time::timeout(Duration::from_secs(5), stuck.recv()).await {
            waited += message.len();
            message = next;
        }
        assert!(waited <= BEHIND && waited > BEHIND / 2, "{waited}");
        let redraw = output_in(&message);
        assert!(redraw.starts_with(b"\x18") && String::from_utf8_lossy(&redraw).contains("done"));
        let end = frames_in(&message).pop().map(|(kind, p)| (kind, terminals::status_in(&p)));
        assert_eq!(end, Some((terminals::EXIT, Some(0))));
    }

    /// However much of what a program wrote waits to be read, a connection
    /// is sent some before it all has been. Everything here runs on one
    /// thread, and all that's to be read is there from the start, so that
    /// how fast the machine is makes no difference.
    #[tokio::test]
    async fn a_program_writing_all_it_can_leaves_room_to_send_it() {
        const WRITES: usize = 100;
        let all = Terminals::new(Log::new());
        // In place of a pseudoterminal, which holds only a few KB: each
        // write is read by itself, as the few KB are.
        let (master, program) = std::os::unix::net::UnixDatagram::pair().unwrap();
        master.set_nonblocking(true).unwrap();
        program.set_nonblocking(true).unwrap();
        let record = Record::found("t11", std::process::id() as i32);
        let screen = Screen::new(size(10, 100), 100);
        let handle = all.run(record, master.into(), screen, true, Box::pin(std::future::pending()));
        let (_, mut frames) = handle.attach(size(10, 100), None);
        while handle.info().attached == 0 {
            tokio::task::yield_now().await;
        }
        for _ in 1..WRITES {
            program.send(b"y\r\n").unwrap();
        }
        program.send(b"done").unwrap();
        let (mut most, mut done) = (0, false);
        while !done {
            let message = frames.recv().await.unwrap();
            most = most.max(1 + frames.receiver.len());
            done = output_in(&message).ends_with(b"done");
        }
        assert!(most < 2 * READS_AT_ONCE, "{most} of {WRITES} were read before any was sent");
    }

    #[tokio::test]
    async fn a_token_says_which_terminal_it_is_of_while_there_is_one() {
        let all = Terminals::new(Log::new());
        let open = Open { workspace: Some("work/app1".into()), ..sh("echo token=$INSULR_TERMINAL_TOKEN; sleep 10") };
        // The one of the terminal it's opened from isn't handed on.
        let env = vec![(terminals::TOKEN_VAR.to_string(), "another@/s".to_string())];
        let (handle, _) = all.find_or_open("t8", size(10, 200), Some(Open { env, ..open })).await.unwrap();
        let (_, mut frames) = handle.attach(size(10, 200), Some(true));
        let socket = paths::own_daemon_socket();
        let (text, _) = frames_until(&mut frames, "daemon.sock").await;
        let token = text.split_once("token=").unwrap().1.split_once(&format!("@{}", socket.display())).unwrap().0;
        let of = Caller::In { id: "t8".into(), workspace: Some("work/app1".into()) };
        assert_eq!(all.caller(token), of);
        assert_eq!(all.caller("another"), Caller::Unknown);
        assert!(all.tokens.locked().keys().all(|kept| !kept.contains(token)));
        all.close("t8").unwrap();
        let until = Instant::now() + Duration::from_secs(10);
        while all.get("t8").is_some() {
            assert!(Instant::now() < until);
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        assert_eq!(all.caller(token), Caller::Unknown);
        // Nor is there one of a terminal that couldn't open.
        let missing = Open { argv: vec!["/nonexistent".into()], ..sh("") };
        assert!(all.find_or_open("t9", size(10, 40), Some(missing)).await.is_err());
        assert!(all.tokens.locked().is_empty());
    }

    /// What runs in the terminal, once `found` fits it.
    async fn runs(handle: &Handle, found: impl Fn(&terminals::Process) -> bool) -> terminals::Process {
        let until = Instant::now() + Duration::from_secs(10);
        loop {
            let process = handle.process().await.expect("the terminal ended");
            if found(&process) {
                return process;
            }
            assert!(Instant::now() < until, "{process:?}");
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }

    #[tokio::test]
    async fn says_what_runs_in_it_now() {
        let all = Terminals::new(Log::new());
        let tmp = std::env::temp_dir().canonicalize().unwrap();
        // What's typed isn't for the history of whoever runs the tests.
        let env = vec![("HISTFILE".into(), "/dev/null".into())];
        let shell = Open { argv: vec!["/bin/sh".into(), "-i".into()], cwd: Some(tmp.clone()), env, ..sh("") };
        let (handle, _) = all.find_or_open("p1", size(10, 40), Some(shell)).await.unwrap();
        let pid = handle.info().pid;
        let alone = runs(&handle, |process| process.argv.first().is_some_and(|program| program == "/bin/sh")).await;
        assert_eq!((alone.pid, alone.busy, &alone.foreground), (pid, false, &None));
        assert_eq!((alone.cwd.as_ref(), alone.editor_cwd.as_ref()), (Some(&tmp), Some(&tmp)));
        assert_eq!((alone.name().as_deref(), alone.busy_with()), (Some("sh"), None));

        // A job of the shell's has the terminal: a group of its own.
        handle.type_bytes(b"cd /etc; sleep 31\n".to_vec());
        let busy =
            runs(&handle, |process| process.foreground.as_ref().is_some_and(|f| f.argv == ["sleep", "31"])).await;
        let sleep = busy.foreground.clone().unwrap();
        assert!(busy.busy && sleep.pid != pid, "{busy:?}");
        assert_eq!((busy.pid, busy.busy_with().as_deref()), (pid, Some("sleep")));
        assert_eq!((busy.cwd.as_deref(), sleep.cwd.as_deref()), (Some(Path::new("/etc")), Some(Path::new("/etc"))));
        all.close("p1").unwrap();

        // The last process down that has the name of the first is where
        // an editor is.
        let nested = sh("cd /etc; sh -c 'cd /dev; sleep 32; :'; :");
        let (handle, _) = all.find_or_open("p2", size(10, 40), Some(nested)).await.unwrap();
        let inner = runs(&handle, |process| process.editor_cwd.as_deref() == Some(Path::new("/dev"))).await;
        assert_eq!((inner.cwd.as_deref(), inner.busy), (Some(Path::new("/etc")), false));
        all.close("p2").unwrap();

        // One that has ended runs nothing.
        let (handle, _) = all.find_or_open("p3", size(10, 40), Some(sh("exit 3"))).await.unwrap();
        let until = Instant::now() + Duration::from_secs(10);
        while handle.process().await.is_some() {
            assert!(Instant::now() < until);
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }

    #[test]
    fn a_terminal_says_what_leads_it_and_its_size() {
        let (master, slave) = open_pty(size(12, 34)).unwrap();
        let mut command = std::process::Command::new("sleep");
        command.arg("10").stdin(Stdio::from(slave.try_clone().unwrap())).stdout(Stdio::null());
        command.own_terminal();
        let mut child = command.spawn().unwrap();
        let pid = child.id() as i32;
        assert_eq!(session_leader(&master), Some(pid));
        assert_eq!(window_size(&master), Some(size(12, 34)));
        // what's taken over when nothing was written down, once the exec
        // has put the program's arguments where /proc reads them: `spawn`
        // returns as the exec closes the child's files, which comes first
        let cmdline = format!("/proc/{pid}/cmdline");
        let until = std::time::Instant::now() + Duration::from_secs(5);
        while std::fs::read(&cmdline).is_ok_and(|line| line.is_empty()) && std::time::Instant::now() < until {
            std::thread::sleep(Duration::from_millis(5));
        }
        let found = Record::found("t9", pid);
        assert_eq!(found.info.argv, ["sleep", "10"]);
        assert_eq!(Some(found.started), start_time(pid));
        child.kill().unwrap();
        child.wait().unwrap();
    }

    /// The events `log` has told of, oldest first.
    fn told(log: &Log) -> Vec<events::Event> {
        let entries = log.since(0).unwrap();
        entries
            .iter()
            .map(|entry| match serde_json::from_slice(&entry.line).unwrap() {
                insulr_core::api::Reply::Event { event } => event,
                other => panic!("{other:?}"),
            })
            .collect()
    }

    #[tokio::test]
    async fn tells_of_what_happens_to_a_terminal() {
        let log = Log::new();
        let all = Terminals::new(log.clone());
        // two titles at once, where it is twice over, two bells and
        // something to say, then long enough for the title to settle
        let script = r"printf '\033]2;first\007\033]2;second\007\033]7;file://box/tmp/a%%20b\033\\\033]7;file://box/tmp/a%%20b\033\\\007\007\033]9;All done\007'; sleep 1.6; exit 3";
        let open = Open { workspace: Some("work/app1".into()), ..sh(script) };
        let (handle, _) = all.find_or_open("e1", size(10, 40), Some(open)).await.unwrap();
        let (_, mut frames) = handle.attach(size(10, 40), None);
        assert_eq!(frames_until(&mut frames, "").await.1, Some(3 << 8));
        let told = told(&log);
        let kinds: Vec<&str> = told.iter().map(|event| event.kind.as_str()).collect();
        assert_eq!(
            kinds,
            [
                events::TERMINAL_OPENED,
                events::TERMINAL_BELL,
                events::TERMINAL_NOTIFICATION,
                events::TERMINAL_DIRECTORY,
                events::TERMINAL_TITLE,
                events::TERMINAL_EXITED
            ]
        );
        for event in &told {
            assert_eq!((event.terminal.as_deref(), event.workspace.as_deref()), (Some("e1"), Some("work/app1")));
        }
        let fields = |i: usize| Value::Object(told[i].fields.clone());
        assert_eq!(fields(0)["pid"], handle.info().pid);
        assert_eq!(fields(2), json!({ "body": "All done" }));
        assert_eq!(fields(3), json!({ "directory": "/tmp/a b", "host": "box" }));
        assert_eq!(fields(4), json!({ "title": "second" }));
        assert_eq!(fields(5), json!({ "status": 3 }));
        assert_eq!(handle.info().workspace.as_deref(), Some("work/app1"));
    }

    #[tokio::test]
    async fn tells_once_how_a_terminal_ended() {
        let log = Log::new();
        let all = Terminals::new(log.clone());
        let ended = |id: &str| {
            let told = told(&log);
            let ends: Vec<_> = told
                .iter()
                .filter(|event| event.kind == events::TERMINAL_EXITED && event.terminal.as_deref() == Some(id))
                .map(|event| Value::Object(event.fields.clone()))
                .collect();
            ends
        };
        // killed by a signal
        let (handle, _) = all.find_or_open("e2", size(10, 40), Some(sh("kill -TERM $$"))).await.unwrap();
        let (_, mut frames) = handle.attach(size(10, 40), None);
        assert_eq!(frames_until(&mut frames, "").await.1, Some(Signal::TERM.as_raw()));
        assert_eq!(ended("e2"), [json!({ "status": 143, "signal": 15 })]);
        // hung up on
        let (handle, _) = all.find_or_open("e3", size(10, 40), Some(sh("sleep 10"))).await.unwrap();
        let (_, mut frames) = handle.attach(size(10, 40), None);
        all.close("e3").unwrap();
        assert_eq!(frames_until(&mut frames, "").await.1, Some(Signal::HUP.as_raw()));
        assert_eq!(ended("e3"), [json!({ "status": 129, "signal": 1 })]);
        // one that failed unseen says so as it ends, not as it's read
        let open = Open { workspace: Some("../x".into()), ..sh("exit 2") };
        let (handle, _) = all.find_or_open("e4", size(10, 40), Some(open)).await.unwrap();
        for _ in 0..500 {
            if handle.info().ended.is_some() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        assert_eq!(ended("e4"), [json!({ "status": 2 })]);
        let (_, mut frames) = handle.attach(size(10, 40), Some(true));
        assert_eq!(frames_until(&mut frames, "").await.1, Some(2 << 8));
        assert_eq!(ended("e4").len(), 1);
        // and a workspace that couldn't be one isn't passed on
        assert!(
            told(&log).iter().filter(|event| event.terminal.as_deref() == Some("e4")).all(|e| e.workspace.is_none())
        );
    }

    /// The `command.finished` events told of a program that prints `steps`,
    /// going on after each once its milliseconds have passed.
    async fn finished(id: &str, workspace: Option<&str>, steps: &[(&str, u64)]) -> Vec<Value> {
        let log = Log::new();
        let all = Terminals::new(log.clone());
        let prints: Vec<&str> = steps.iter().map(|(step, _)| *step).collect();
        let open = Open { workspace: workspace.map(str::to_string), ..printing(&prints) };
        let (handle, _) = held(all.find_or_open(id, size(10, 40), Some(open))).await.unwrap();
        let (client, mut frames) = handle.attach(size(10, 40), None);
        for (step, passes) in steps {
            go_on(&handle, client, &mut frames, step).await;
            tokio::time::sleep(Duration::from_millis(*passes)).await;
        }
        let finished = told(&log)
            .into_iter()
            .filter(|event| event.kind == events::COMMAND_FINISHED)
            .inspect(|event| assert_eq!((event.terminal.as_deref(), event.workspace.as_deref()), (Some(id), workspace)))
            .map(|event| Value::Object(event.fields))
            .collect();
        handle.input(client, b"\n".to_vec()).await;
        assert_eq!(held(frames_until(&mut frames, "")).await.1, Some(0));
        finished
    }

    #[tokio::test(start_paused = true)]
    async fn tells_of_the_commands_that_finish_at_a_shells_prompt() {
        // a command that fails, one whose status comes after vte.sh's
        // signal that the shell prompts, one whose status never comes, one
        // that only vte.sh's hooks mark, as with zsh's prompt redrawn, one
        // whose D mark puts right what the hook said, and one whose status
        // only the hook says
        let steps = [
            ("\x1b]133;A\x07$ \x1b]133;B\x07make all\r\n\x1b]133;C\x07", 500),
            ("failed\r\n\x1b]133;D;2\x07\x1b]133;A\x07$ \x1b]133;B\x07true\r\n\x1b]133;C\x07", 100),
            ("\x1b]666;vte.shell.precmd!\x1b\\", 100),
            ("\x1b]133;D;0\x07\x1b]133;A\x07$ \x1b]133;B\x07FOO=1 ./run.sh\r\n\x1b]133;C\x07", 100),
            ("\x1b]666;vte.shell.precmd!\x1b\\", 500),
            ("\x1b]666;vte.shell.preexec!\x1b\\", 100),
            ("\x1b]666;vte.shell.precmd!\x1b\\", 500),
            ("\x1b]666;vte.shell.preexec!\x1b\\", 100),
            ("\x1b]666;vte.shell.postexec=0\x1b\\\x1b]666;vte.shell.precmd!\x1b\\", 100),
            ("\x1b]133;D;6\x07\x1b]133;A\x07$ ", 100),
            ("\x1b]666;vte.shell.preexec!\x1b\\", 100),
            ("\x1b]666;vte.shell.postexec=4\x1b\\\x1b]666;vte.shell.precmd!\x1b\\", 500),
        ];
        assert_eq!(
            ends(finished("c1", Some("work/app1"), &steps)).await,
            [
                json!({ "command": "make", "line": "make all", "status": 2, "duration": 0.5 }),
                json!({ "command": "true", "line": "true", "status": 0, "duration": 0.1 }),
                json!({ "command": "run.sh", "line": "FOO=1 ./run.sh", "duration": 0.1 }),
                json!({ "duration": 0.1 }),
                json!({ "status": 6, "duration": 0.1 }),
                json!({ "status": 4, "duration": 0.1 }),
            ]
        );
        // A shell that has never sent a D mark, as with fish's integration
        // and powerlevel10k's prompt, says its statuses with the hook, and
        // they're told at once.
        let steps = [
            ("\x1b]666;vte.shell.precmd!\x1b\\$ ", 100),
            ("\x1b]666;vte.shell.preexec!\x1b\\", 100),
            ("\x1b]666;vte.shell.postexec=3\x1b\\\x1b]666;vte.shell.precmd!\x1b\\$ ", 100),
        ];
        assert_eq!(ends(finished("c2", None, &steps)).await, [json!({ "status": 3, "duration": 0.1 })]);
    }

    #[tokio::test]
    async fn a_command_that_went_with_its_connection_isnt_told_of() {
        let log = Log::new();
        let all = Terminals::new(log.clone());
        let script = r"printf '\033]133;A\007$ \033]133;B\007make all\r\n\033]133;C\007lost\n'; sleep 0.6; printf '\033]133;A\007$ '; sleep 0.4";
        for (id, connects_again, tells) in [("d1", true, 0), ("d2", false, 1)] {
            let (handle, _) = all.find_or_open(id, size(10, 40), Some(sh(script))).await.unwrap();
            let (_, mut frames) = handle.attach(size(10, 40), None);
            frames_until(&mut frames, "lost").await;
            if connects_again {
                handle.drop_typed();
            }
            assert_eq!(frames_until(&mut frames, "").await.1, Some(0));
            let of = |event: &&insulr_core::events::Event| {
                event.kind == events::COMMAND_FINISHED && event.terminal.as_deref() == Some(id)
            };
            assert_eq!(told(&log).iter().filter(of).count(), tells, "{id}");
        }
    }

    #[tokio::test]
    async fn a_program_cant_flood_the_events() {
        let log = Log::new();
        let all = Terminals::new(log.clone());
        // 2,000 each of bells, notifications, titles and directories
        let script = r"i=0; while [ $i -lt 2000 ]; do printf '\007\033]9;n%s\007\033]2;t%s\007\033]7;file:///d%s\033\\' $i $i $i; i=$((i+1)); done";
        let (handle, _) = all.find_or_open("e5", size(10, 40), Some(sh(script))).await.unwrap();
        let (_, mut frames) = handle.attach(size(10, 40), None);
        assert_eq!(frames_until(&mut frames, "").await.1, Some(0));
        let count = |kind: &str| told(&log).iter().filter(|event| event.kind == kind).count();
        assert!(log.last() < 200, "{}", log.last());
        assert!((1..20).contains(&count(events::TERMINAL_BELL)), "{}", count(events::TERMINAL_BELL));
        assert!((1..80).contains(&count(events::TERMINAL_NOTIFICATION)));
        assert_eq!((count(events::TERMINAL_OPENED), count(events::TERMINAL_EXITED)), (1, 1));
    }

    /// The `terminal.state` events `log` has told of: each one's state,
    /// and what the agent waits for.
    fn states(log: &Log) -> Vec<(String, Option<String>)> {
        told(log)
            .into_iter()
            .filter(|event| event.kind == events::TERMINAL_STATE)
            .map(|event| {
                let field = |name: &str| event.fields.get(name).and_then(Value::as_str).map(str::to_string);
                (field("state").unwrap_or_default(), field("waiting_for"))
            })
            .collect()
    }

    /// Waits for terminal `handle`'s agent to show `state`.
    async fn until_state(handle: &Handle, state: Option<&str>) {
        let until = Instant::now() + Duration::from_secs(60);
        while Instant::now() < until {
            if handle.info().state.as_ref().map(|s| s.state.as_str()) == state {
                return;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        panic!("the state stayed {:?}, not {state:?}", handle.info().state);
    }

    #[tokio::test]
    async fn answers_in_the_place_of_a_windows_terminal() {
        let all = Terminals::new(Log::new());
        let script = r"stty -echo -icanon; printf 'before\033]99;i=ab:p=?;\033\\after\n'; answer=$(dd bs=1 count=13 2>/dev/null); printf 'got %s\n' $answer | tr -d '\033'; sleep 30";
        let (handle, _) = all.find_or_open("a1", size(10, 60), Some(sh(script))).await.unwrap();
        let (_, mut frames) = handle.attach(size(10, 60), None);
        // The program is answered, and Kitty as the window's terminal,
        // which would answer too, never sees what it asked.
        let (text, _) = frames_until(&mut frames, "got ]99;i=ab:p=?").await;
        assert!(text.contains("got ]99;i=ab:p=?"), "{text:?}");
        assert!(text.contains("beforeafter"), "{text:?}");
    }

    #[tokio::test]
    async fn answers_for_itself_before_the_device_attributes() {
        let all = Terminals::new(Log::new());
        let script = r"stty -echo -icanon; printf '\033]99;i=ab:p=?;\033\\\033[c'; answer=$(dd bs=1 count=56 2>/dev/null); printf '%s got\n' $answer | tr -d '\033'; sleep 30";
        let (handle, _) = all.find_or_open("a1", size(10, 80), Some(sh(script))).await.unwrap();
        // With nothing attached, both answers are insulrd's.
        for _ in 0..200 {
            let (shown, _) = handle.read(0, false, false, None, Duration::ZERO).await.unwrap();
            let shown = shown.text;
            if shown.contains("got") {
                assert!(shown.starts_with(r"]99;i=ab:p=?;a=focus:o=always:p=title,body,?\[?62;22c got"), "{shown:?}");
                return;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        panic!("no answer came");
    }

    #[tokio::test]
    async fn keeps_what_an_agent_says_its_doing() {
        let log = Log::new();
        let all = Terminals::new(log.clone());
        // an agent that asks whether its reports are read, reads the
        // answer, works, waits for permission, works and ends a turn
        let script = r"stty -echo -icanon; printf '\033]7501;?\033\\'; answer=$(dd bs=1 count=10 2>/dev/null); printf 'got %s\n' $answer | tr -d '\033'; printf '\033]7501;state=idle:app=claude-code\033\\'; printf '\033]7501;state=working:app=claude-code:msg=UmVhZGluZw==\033\\'; printf '\033]7501;state=blocked:kind=permission\033\\'; printf '\033]7501;state=working:id=sub1\033\\'; printf '\033]7501;state=working\033\\'; printf '\033]7501;state=done:msg=QWxsIGRvbmU=\033\\'; sleep 30";
        let (handle, _) = all.find_or_open("a1", size(10, 60), Some(sh(script))).await.unwrap();
        let (_, mut frames) = handle.attach(size(10, 60), None);
        // answered with a window attached, which doesn't answer it itself
        let (text, _) = frames_until(&mut frames, "got ]7501;?:s").await;
        assert!(text.contains("got ]7501;?:s"), "{text:?}");
        until_state(&handle, Some("done")).await;
        let state = handle.info().state.unwrap();
        assert_eq!((state.app.as_deref(), state.message.as_deref()), (Some("claude-code"), Some("All done")));
        assert_eq!(
            states(&log),
            [
                ("idle".to_string(), None),
                ("working".to_string(), None),
                ("blocked".to_string(), Some("permission".to_string())),
                ("working".to_string(), None),
                ("done".to_string(), None),
            ]
        );
        // seen, it's idle, and once more is nothing new
        handle.seen();
        until_state(&handle, Some("idle")).await;
        handle.seen();
        handle.report(Report::parse(b"state=clear").unwrap());
        until_state(&handle, None).await;
        let states = states(&log);
        assert_eq!(states[5..], [("idle".to_string(), None), ("none".to_string(), None)]);
        all.close("a1").unwrap();
    }

    #[tokio::test]
    async fn a_turn_stopped_short_isnt_done() {
        let log = Log::new();
        let all = Terminals::new(log.clone());
        // an agent that blinks to working as it starts, as Codex does, is
        // canceled in its first turn, and finishes its second after a
        // pause, then says it's done again
        let script = r"printf '\033]7501;state=idle\033\\'; printf '\033]7501;state=working\033\\'; printf '\033]7501;state=idle\033\\'; sleep 0.3; printf '\033]7501;state=working\033\\'; printf '\033]7501;state=idle\033\\'; sleep 0.3; printf 'canceled\n'; sleep 0.5; printf '\033]7501;state=working\033\\'; printf '\033]7501;state=idle\033\\'; printf '\033]7501;state=done\033\\'; printf '\033]7501;state=done\033\\'; sleep 30";
        let (handle, _) = all.find_or_open("c1", size(10, 60), Some(sh(script))).await.unwrap();
        let (_, mut frames) = handle.attach(size(10, 60), None);
        frames_until(&mut frames, "canceled").await;
        let peek = handle.peek().await.unwrap();
        assert_eq!((peek.state.as_deref(), peek.turns, peek.stops), (Some("idle"), 0, 2));
        until_state(&handle, Some("done")).await;
        tokio::time::sleep(Duration::from_millis(200)).await;
        let peek = handle.peek().await.unwrap();
        // the idle before done stopped one as well
        assert_eq!((peek.turns, peek.stops), (1, 4));
        // done once, for the turn it finished, and never before
        let states = states(&log);
        assert_eq!(states.iter().filter(|(state, _)| state == "done").count(), 1, "{states:?}");
        assert_eq!(states.last().map(|(state, _)| state.as_str()), Some("done"));
        all.close("c1").unwrap();
    }

    #[tokio::test]
    async fn tells_what_an_agent_says_as_it_works() {
        let log = Log::new();
        let all = Terminals::new(log.clone());
        // an agent that starts working with nothing to say, says two
        // things at once, a third a while later, and the third again
        let script = r"printf '\033]7501;state=working\033\\'; sleep 0.2; printf '\033]7501;state=working:msg=UmVhZGluZw==\033\\\033]7501;state=working:msg=RWRpdGluZw==\033\\'; sleep 1.5; printf '\033]7501;state=working:msg=VGVzdGluZw==\033\\'; sleep 0.5; printf '\033]7501;state=working:msg=VGVzdGluZw==\033\\'; sleep 30";
        all.find_or_open("a3", size(10, 60), Some(sh(script))).await.unwrap();
        let said = || -> Vec<Option<String>> {
            told(&log)
                .into_iter()
                .filter(|event| event.kind == events::TERMINAL_STATE)
                .map(|event| event.fields.get("message").and_then(Value::as_str).map(str::to_string))
                .collect()
        };
        let wanted = [None, Some("Editing".to_string()), Some("Testing".to_string())];
        for _ in 0..200 {
            if said().len() >= wanted.len() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        // the latest of the two said at once, and the same thing said
        // again isn't news
        tokio::time::sleep(Duration::from_millis(1500)).await;
        assert_eq!(said(), wanted);
        assert_eq!(states(&log), vec![("working".to_string(), None); 3]);
        all.close("a3").unwrap();
    }

    #[tokio::test]
    async fn forgets_an_agent_once_its_shell_is_back() {
        let all = Terminals::new(Log::new());
        // an agent in the foreground that says it's working, then is gone
        // without a word, and the shell that started it prompts again and,
        // as a shell at its prompt does, keeps the foreground while it
        // waits for what's typed
        let script =
            r#"set -m; sh -c 'printf "\033]7501;state=working\033\\\\"; sleep 0.5'; sleep 0.3; echo prompt; read line"#;
        let (handle, _) = all.find_or_open("a2", size(10, 60), Some(sh(script))).await.unwrap();
        let (_, mut frames) = handle.attach(size(10, 60), None);
        until_state(&handle, Some("working")).await;
        frames_until(&mut frames, "prompt").await;
        until_state(&handle, None).await;
        all.close("a2").unwrap();
    }

    #[tokio::test]
    async fn keeps_what_a_gone_agent_finished_until_its_seen() {
        let all = Terminals::new(Log::new());
        // an agent that says it's done as it exits, out of sight
        let script =
            r#"set -m; sh -c 'printf "\033]7501;state=done\033\\\\"; sleep 0.3'; sleep 0.3; echo prompt; read line"#;
        let (handle, _) = all.find_or_open("g1", size(10, 60), Some(sh(script))).await.unwrap();
        let (_, mut frames) = handle.attach(size(10, 60), None);
        until_state(&handle, Some("done")).await;
        frames_until(&mut frames, "prompt").await;
        tokio::time::sleep(Duration::from_millis(200)).await;
        assert_eq!(handle.info().state.map(|s| s.state).as_deref(), Some("done"));
        // seen, it's gone
        handle.seen();
        until_state(&handle, None).await;
        all.close("g1").unwrap();
        // one that failed in front of someone goes as it exits
        let script =
            r#"set -m; sh -c 'printf "\033]7501;state=error\033\\\\"; sleep 0.6'; sleep 0.3; echo prompt; read line"#;
        let (handle, _) = all.find_or_open("g2", size(10, 60), Some(sh(script))).await.unwrap();
        let (_, mut frames) = handle.attach(size(10, 60), None);
        until_state(&handle, Some("error")).await;
        handle.seen();
        frames_until(&mut frames, "prompt").await;
        until_state(&handle, None).await;
        all.close("g2").unwrap();
    }

    #[tokio::test]
    async fn a_prompt_from_the_shell_ends_what_was_under_way() {
        let all = Terminals::new(Log::new());
        // a shell that says it's working, as a function in it would, and
        // prompts again without saying it stopped
        let script = r"printf '\033]7501;state=working\033\\'; sleep 0.3; printf '\033]133;A\033\\'; sleep 30";
        let (handle, _) = all.find_or_open("p1", size(10, 60), Some(sh(script))).await.unwrap();
        until_state(&handle, Some("working")).await;
        until_state(&handle, None).await;
        all.close("p1").unwrap();
        // one that's done says so through the prompt
        let script = r"printf '\033]7501;state=done\033\\\033]133;A\033\\'; sleep 30";
        let (handle, _) = all.find_or_open("p2", size(10, 60), Some(sh(script))).await.unwrap();
        until_state(&handle, Some("done")).await;
        tokio::time::sleep(Duration::from_millis(200)).await;
        assert_eq!(handle.info().state.map(|s| s.state).as_deref(), Some("done"));
        all.close("p2").unwrap();
        // and an agent in the foreground that marks prompts of its own
        // carries on working. bash 5.2 runs the last command in its own
        // place, so the agent isn't last.
        let script = r#"set -m; sh -c 'printf "\033]7501;state=working\033\\\\"; sleep 0.3; printf "\033]133;A\033\\\\"; sleep 30'; true"#;
        let (handle, _) = all.find_or_open("p3", size(10, 60), Some(sh(script))).await.unwrap();
        until_state(&handle, Some("working")).await;
        tokio::time::sleep(Duration::from_millis(600)).await;
        assert_eq!(handle.info().state.map(|s| s.state).as_deref(), Some("working"));
        all.close("p3").unwrap();
    }

    #[tokio::test]
    async fn a_prompt_drawn_again_for_a_new_size_ends_nothing() {
        let all = Terminals::new(Log::new());
        // a shell that says it's working, then marks its prompt as it draws
        // it again once its terminal is bigger
        let script = r"printf '\033]7501;state=working\033\\'; sleep 0.5; printf '\033]133;A\033\\'; sleep 30";
        let (handle, _) = all.find_or_open("p4", size(10, 60), Some(sh(script))).await.unwrap();
        let (client, _frames) = handle.attach(size(10, 60), None);
        until_state(&handle, Some("working")).await;
        handle.resize(client, size(12, 70));
        tokio::time::sleep(Duration::from_millis(900)).await;
        assert_eq!(handle.info().state.map(|s| s.state).as_deref(), Some("working"));
        all.close("p4").unwrap();
    }

    #[tokio::test]
    async fn reads_what_it_shows_and_waits_for_more() {
        let all = Terminals::new(Log::new());
        let (handle, _) = all
            .find_or_open("r1", size(5, 30), Some(sh("echo ready; read line; echo got $line; sleep 30")))
            .await
            .unwrap();
        let (_, mut frames) = handle.attach(size(5, 30), None);
        frames_until(&mut frames, "ready").await;
        let (Shown { revision, text, .. }, changed) = handle.read(0, false, false, None, Duration::ZERO).await.unwrap();
        assert!(text.starts_with("ready") && changed, "{text:?}");
        // nothing more for a while
        let (same, changed) = handle.read(0, false, false, Some(revision), Duration::from_millis(200)).await.unwrap();
        assert_eq!((same.revision, changed), (revision, false));
        // typed, as `send` types: what's waited for comes
        let waiting = {
            let handle = handle.clone();
            tokio::spawn(async move { handle.read(0, false, false, Some(revision), Duration::from_secs(10)).await })
        };
        tokio::time::sleep(Duration::from_millis(100)).await;
        handle.type_bytes(b"hello\r".to_vec());
        let (later, changed) = waiting.await.unwrap().unwrap();
        assert!(later.revision > revision && changed);
        frames_until(&mut frames, "got hello").await;
        let (Shown { text, .. }, _) = handle.read(0, false, false, None, Duration::ZERO).await.unwrap();
        assert!(text.contains("got hello"), "{text:?}");
        let peek = handle.peek().await.unwrap();
        let quiet = Peek {
            state: None,
            busy: false,
            bracketed: false,
            turns: 0,
            stops: 0,
            shell_waits: false,
            marks: screen::Marks::default(),
            revision: peek.revision,
        };
        assert_eq!(peek, quiet);
        all.close("r1").unwrap();
        // and once it has ended, there's nothing to read
        for _ in 0..100 {
            if handle.read(0, false, false, None, Duration::ZERO).await.is_none() {
                return;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        panic!("still read after it ended");
    }

    #[test]
    fn reads_where_a_shell_says_it_is() {
        let at = |host: &str, directory: &str| Some((host.to_string(), directory.to_string()));
        assert_eq!(reported_directory("file://box/home/me/src"), at("box", "/home/me/src"));
        assert_eq!(reported_directory("file:///tmp/a%20b/%E2%9C%93"), at("", "/tmp/a b/✓"));
        assert_eq!(reported_directory("file://box/"), at("box", "/"));
        // not an escape
        assert_eq!(reported_directory("file:///100%/%zz"), at("", "/100%/%zz"));
        for other in ["", "/tmp", "file://box", "kitty-shell-cwd://box/tmp"] {
            assert_eq!(reported_directory(other), None, "{other:?}");
        }

        assert_eq!(far_directory("file://box/home/me", "file://Box/tmp"), Some("/tmp".into()));
        assert_eq!(far_directory("file://box/home/me", "file://other/tmp"), None);
        let here = format!("file://{}/tmp", insulr_core::paths::host_name());
        for own in [here.as_str(), "file:///tmp", ""] {
            assert_eq!(far_directory(own, own), None, "{own:?}");
        }
    }

    #[test]
    fn processes_have_a_start_time() {
        assert!(start_time(std::process::id() as i32).is_some());
        assert_eq!(start_time(i32::MAX - 1), None);
    }

    #[tokio::test(start_paused = true)]
    async fn tells_how_far_its_program_is_once_a_second() {
        ends(async {
            let log = Log::new();
            let all = Terminals::new(log.clone());
            let steps = ["\x1b]9;4;1;20\x1b\\", "\x1b]9;4;1;50\x1b\\", "\x1b]9;4;2;60\x07", "\x1b]9;4;0\x1b\\"];
            let (handle, _) = held(all.find_or_open("pr", size(10, 40), Some(printing(&steps)))).await.unwrap();
            let (client, mut frames) = handle.attach(size(10, 40), None);
            let told = || -> Vec<Value> {
                told(&log)
                    .into_iter()
                    .filter(|e| e.kind == events::TERMINAL_PROGRESS)
                    .map(|e| e.fields.into())
                    .collect()
            };
            let expected = [
                json!({ "state": "running", "progress": 20 }),
                json!({ "state": "failed", "progress": 60 }),
                json!({ "state": "none" }),
            ];
            let began = Instant::now();
            let at = |millis| tokio::time::sleep_until(began + Duration::from_millis(millis));
            // the first at once
            go_on(&handle, client, &mut frames, steps[0]).await;
            at(200).await;
            assert_eq!(told(), expected[..1]);
            // then the latest a second after it
            go_on(&handle, client, &mut frames, steps[1]).await;
            at(400).await;
            go_on(&handle, client, &mut frames, steps[2]).await;
            at(990).await;
            assert_eq!(told(), expected[..1]);
            at(1010).await;
            assert_eq!(told(), expected[..2]);
            go_on(&handle, client, &mut frames, steps[3]).await;
            at(1990).await;
            assert_eq!(told(), expected[..2]);
            at(2010).await;
            assert_eq!(told(), expected);
        })
        .await;
    }

    #[test]
    fn a_hidden_line_is_a_whole_line_with_echo_off() {
        use rustix::termios::LocalModes as M;
        // as getpass(3) leaves it, and `read -s`
        assert!(hides_line(M::ICANON | M::ISIG | M::ECHOK));
        assert!(hides_line(M::ICANON));
        // a line as usual
        assert!(!hides_line(M::ICANON | M::ECHO | M::ECHOE | M::ECHOK | M::ISIG));
        // a line editor such as readline, and a full-screen program
        assert!(!hides_line(M::ISIG));
        assert!(!hides_line(M::empty()));
    }

    fn hidden_told(log: &Log) -> Vec<Value> {
        let told = told(log);
        let hidden = told.iter().filter(|event| event.kind == events::TERMINAL_HIDDEN_INPUT);
        hidden.map(|event| event.fields["hidden_input"].clone()).collect()
    }

    #[tokio::test]
    async fn tells_when_its_program_reads_a_hidden_line() {
        let log = Log::new();
        let all = Terminals::new(log.clone());
        let script = r#"printf 'Password: '; stty -echo; read secret; stty echo; echo; printf 'Name: '; read name; echo "[$secret $name]""#;
        let (handle, _) = all.find_or_open("p1", size(10, 60), Some(sh(script))).await.unwrap();
        let (client, mut frames) = handle.attach(size(10, 60), None);
        frames_until(&mut frames, "Password: ").await;
        assert!(!handle.info().hidden_input);
        tokio::time::sleep(HIDDEN_INPUT_SETTLES + Duration::from_millis(500)).await;
        assert!(handle.info().hidden_input);
        handle.input(client, b"hunter2\n".to_vec()).await;
        frames_until(&mut frames, "Name: ").await;
        // a line read as usual isn't hidden
        tokio::time::sleep(HIDDEN_INPUT_SETTLES + Duration::from_millis(500)).await;
        assert!(!handle.info().hidden_input);
        handle.input(client, b"me\n".to_vec()).await;
        let (said, status) = frames_until(&mut frames, "").await;
        assert_eq!(status, Some(0));
        assert!(said.contains("[hunter2 me]") && !said.contains("Password: hunter2"), "{said:?}");
        assert_eq!(hidden_told(&log), [json!(true), json!(false)]);
    }

    #[tokio::test]
    async fn keys_read_one_at_a_time_unseen_are_no_hidden_line() {
        let log = Log::new();
        let all = Terminals::new(log.clone());
        // as a line editor or a full-screen program reads them
        let script = "stty -icanon -echo; printf ready; sleep 2; stty sane";
        let (handle, _) = all.find_or_open("p2", size(10, 40), Some(sh(script))).await.unwrap();
        let (_, mut frames) = handle.attach(size(10, 40), None);
        assert_eq!(frames_until(&mut frames, "").await.1, Some(0));
        assert!(!handle.info().hidden_input);
        assert!(hidden_told(&log).is_empty());
    }

    #[tokio::test]
    async fn a_hidden_line_ends_with_its_terminal() {
        let log = Log::new();
        let all = Terminals::new(log.clone());
        let (handle, _) =
            all.find_or_open("p3", size(10, 40), Some(sh("stty -echo; printf '?'; sleep 2"))).await.unwrap();
        let (_, mut frames) = handle.attach(size(10, 40), None);
        assert_eq!(frames_until(&mut frames, "").await.1, Some(0));
        assert!(!handle.info().hidden_input);
        // told it started, and its ending is told by terminal.exited
        assert_eq!(hidden_told(&log), [json!(true)]);
    }
}
