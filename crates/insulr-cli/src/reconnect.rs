//! A connection over ssh that comes back by itself once it drops (see
//! `insulr_core::reconnect`): `insulr terminal attach --here --reconnect`
//! runs its ssh in the terminal this runs in, and stays. When ssh loses
//! the connection, it says so there, tries the machine until a login that
//! can't ask anything gets in, and runs ssh again in the same terminal,
//! under what it showed. Enter tries at once and Escape stops, as the
//! pane's header and `insulr pane reconnect` do from outside.
//!
//! What's typed meanwhile goes nowhere. ssh reads the terminal only once
//! it's in, when it has it pass keys on as they come, so until that shows
//! what's typed is thrown away: by insulrd when it keeps the terminal, and
//! here.
//!
//! `insulr terminal attach --host` waits for its link in the same way (see
//! `until_in`).

use std::ffi::{OsStr, OsString};
use std::io::{BufReader, Write};
use std::os::unix::net::UnixDatagram;
use std::os::unix::process::{CommandExt, ExitStatusExt};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitStatus, Stdio};
use std::sync::atomic::{AtomicI32, Ordering};
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result, bail};
use insulr_core::api::{Client, Reply, Request};
use insulr_core::child::Starts;
use insulr_core::connections::with_directory;
use insulr_core::hosts::{Host, NoInsulr};
use insulr_core::limited;
use insulr_core::reconnect::{self, Answer, Ending, Flow, Login, Shared, Standing, State, Turn, Word};
use insulr_core::signals::{self, Signal, Signals};
use rustix::event::{PollFd, PollFlags, Timespec, poll};
use rustix::termios::{LocalModes, OptionalActions, QueueSelector, Termios, tcflush, tcgetattr, tcsetattr};
use rustix::time::{Itimerspec, TimerfdClockId, TimerfdFlags, TimerfdTimerFlags, timerfd_create, timerfd_settime};

use crate::attach::{Options, PLAIN_KEYS, Raw, chosen, closes, finish, goes, goes_with_it, hold, read_typed, watch};
use insulr_core::terminals::Choice;

/// How long a login nobody sees may take in all: ssh gives up reaching a
/// machine sooner, but not on one that stops answering midway.
const TRY_WITHIN: Duration = Duration::from_secs(45);
/// How long a link nobody sees may take to make, for which the host starts
/// its end of it once ssh is in.
const LINKS_WITHIN: Duration = Duration::from_secs(90);
/// How long the turn to try stays with a terminal that's logging in.
const LOGS_IN_WITHIN: Duration = Duration::from_secs(20);
/// A connection that drops again within this of getting in is waited on
/// for longer, as one that didn't get in.
const HELD: Duration = Duration::from_secs(60);
/// How long Escape is taken for a key meant for what ran there.
const ESCAPE_AFTER: Duration = Duration::from_secs(2);
/// How long the window has to say what the terminal showed last.
const SEEN_WITHIN: Duration = Duration::from_millis(1500);
/// How long a connection is looked at after the computer woke or its
/// network changed.
const LOOKS_FOR: Duration = Duration::from_secs(300);
/// How long this machine may be without the address a connection is from
/// before the connection is given up: one that comes back to its network has
/// it again within this, and the connection goes on.
const HOMELESS: Duration = Duration::from_secs(10);
/// How many of the last lines the terminal shows are read.
const LAST_LINES: usize = 8;
/// Waits that come up often.
const SOON: Duration = Duration::from_millis(50);
const A_SECOND: Duration = Duration::from_secs(1);
/// Puts a terminal a program was cut off in back to its main screen, with
/// the cursor where it was there, and to how one starts out, and takes back
/// what an agent there last said it's doing (see `insulr_core::agents`).
const PLAIN_SCREEN: &[u8] = b"\x1b7\x1b[?1049l\x1b[!p\x1b]7501;state=clear\x1b\\";

/// The `PATH` without the `ssh` Insulr puts there.
fn your_path() -> OsString {
    let ours = reconnect::dir();
    let path = std::env::var_os("PATH").unwrap_or_default();
    let yours = std::env::split_paths(&path).filter(|dir| !dir.starts_with(&ours));
    std::env::join_paths(yours).unwrap_or_default()
}

/// Whether this `insulr` was run as the `ssh` that Insulr puts in the `PATH`
/// of a connection's command.
pub fn is_ssh(name: &OsStr) -> bool {
    Path::new(name).file_name() == Some(OsStr::new("ssh"))
}

/// Runs your ssh, `given` what it's given, in place of this, as the
/// connection whose command ran it needs (see `reconnect::arguments`).
pub fn ssh(given: Vec<OsString>) -> Result<std::convert::Infallible> {
    let login = std::env::var(reconnect::LOGIN_VAR).ok().and_then(|name| Login::named(&name));
    let login = login.unwrap_or(Login::Watched);
    let path = your_path();
    let ssh = std::env::split_paths(&path).map(|dir| dir.join("ssh")).find(|path| path.is_file());
    let ssh = ssh.context("there's no ssh in the PATH")?;
    let words: Option<Vec<String>> = given.iter().map(|word| word.to_str().map(String::from)).collect();
    let words = words.unwrap_or_default();
    let config = Command::new(&ssh).arg("-G").args(&words).stdin(Stdio::null()).stderr(Stdio::null()).output();
    let config = config.map(|said| String::from_utf8_lossy(&said.stdout).into_owned()).unwrap_or_default();
    // What its command has it run there was looked at before this.
    let repeats = !config.is_empty() && reconnect::repeats("", &config);
    if let Ok(id) = std::env::var(reconnect::TELLS_VAR)
        && repeats
    {
        reconnect::tell(&id, &Word::Repeats);
    }
    let mut command = Command::new(&ssh);
    // Not for the one it runs to go through a jump host.
    command.env_remove(reconnect::TELLS_VAR);
    match login {
        // It won't be made again, so it's left as it would be without this,
        // the ssh it runs to go through a jump host too.
        Login::Watched if !repeats => {
            command.env("PATH", path).env_remove(reconnect::LOGIN_VAR).args(&given);
        }
        Login::Unattended if !repeats => bail!("ssh's configuration has it run a command there"),
        _ => {
            command.env(reconnect::LOGIN_VAR, login.of_a_hop().name());
            command.args(reconnect::arguments(login, &words, &config));
        }
    }
    if login != Login::Watched {
        command.env("SSH_ASKPASS_REQUIRE", "never");
    }
    // By this name ssh runs `ssh`, and not the one at its own path, to go
    // through a jump host, which finds this again.
    Err(command.arg0("ssh").exec()).with_context(|| format!("couldn't start {}", ssh.display()))
}

/// How a terminal's connection is known outside it: what it has written
/// down of itself, and the socket it's told things at.
pub struct Post {
    id: String,
    socket: UnixDatagram,
    standing: Standing,
}

impl Post {
    /// For the connection called `name` in terminal `id`.
    pub fn open(id: &str, name: &str) -> Result<Post> {
        reconnect::make_dir()?;
        anyhow::ensure!(insulr_core::terminals::valid_id(id), "{id:?} isn't a terminal's id");
        reconnect::forget(id);
        let socket = UnixDatagram::bind(reconnect::socket(id)).context("listening for what the connection is told")?;
        socket.set_nonblocking(true)?;
        let standing =
            Standing { state: State::Connected, name: name.into(), why: String::new(), since: None, next: None };
        standing.write(id)?;
        let _ = POSTED.set(id.into());
        Ok(Post { id: id.into(), socket, standing })
    }

    /// Writes down how it stands, when that's news.
    fn say(&mut self, state: State, change: impl FnOnce(&mut Standing)) {
        let mut standing = Standing { state, ..self.standing.clone() };
        change(&mut standing);
        if standing != self.standing {
            let _ = standing.write(&self.id);
            self.standing = standing;
        }
    }

    pub fn connected(&mut self) {
        self.say(State::Connected, |standing| {
            (standing.since, standing.next) = (None, None);
            standing.why.clear();
        });
    }

    /// The connection dropped, `why` being what ssh said.
    pub fn dropped(&mut self, why: &str) {
        self.say(State::Waiting, |standing| {
            (standing.since, standing.next) = (Some(now()), None);
            standing.why = why.into();
        });
    }

    /// The next thing it was told, if there's one.
    fn word(&self) -> Option<Word> {
        let mut told = [0u8; 16 * 1024];
        loop {
            let read = self.socket.recv(&mut told).ok()?;
            if let Ok(word) = serde_json::from_slice(&told[..read]) {
                return Some(word);
            }
        }
    }

    /// Passes over what it was told so far.
    fn passed_over(&self) {
        while self.word().is_some() {}
    }
}

/// The terminal this has a `Post` for.
static POSTED: OnceLock<String> = OnceLock::new();

/// The connection of this terminal is over, if it has one: nothing's
/// written down of it any more, and nothing told.
pub fn over() {
    if let Some(id) = POSTED.get() {
        reconnect::forget(id);
    }
}

/// Seconds since 1970.
fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |since| since.as_secs())
}

/// Tries a machine, taking turns with the other terminals that wait for
/// it.
pub struct Prober {
    shared: Shared,
    /// Tries a login that can't ask anything, writing the process group it
    /// runs in where it can be ended from.
    attempt: Arc<dyn Fn(&AtomicI32) -> Answer + Send + Sync>,
    trying: Option<Trying>,
}

/// A try under way, on a thread of its own.
struct Trying {
    turn: Turn,
    came_to: Receiver<Answer>,
    group: Arc<AtomicI32>,
}

/// Where a `Prober` has got to.
enum Step {
    Came(Answer, Option<Turn>),
    /// A try is under way, here or in another terminal.
    Soon,
    /// The next is due then, on `reconnect::clock`.
    Later(u64),
}

impl Prober {
    pub fn new(shared: Shared, attempt: Arc<dyn Fn(&AtomicI32) -> Answer + Send + Sync>) -> Prober {
        Prober { shared, attempt, trying: None }
    }

    /// Goes on towards an answer from after `since`, trying at `due` when
    /// no other terminal has one by then. One that wasn't reached is tried
    /// again later, so it's no answer here.
    fn step(&mut self, since: u64, due: u64) -> Step {
        if let Some(trying) = &self.trying {
            let answer = match trying.came_to.try_recv() {
                Err(TryRecvError::Empty) => return Step::Soon,
                Err(TryRecvError::Disconnected) => Answer::Away("trying it failed".into()),
                Ok(answer) => answer,
            };
            self.shared.came_to(answer.clone());
            let turn = self.trying.take().map(|trying| trying.turn);
            if !matches!(answer, Answer::Away(_)) {
                return Step::Came(answer, turn);
            }
        }
        let tries = self.shared.read();
        let now = reconnect::clock();
        match &tries.answer {
            Some(Answer::Away(_)) if tries.next > now => return Step::Later(tries.next),
            Some(answer) if tries.at >= since && !matches!(answer, Answer::Away(_)) => {
                return Step::Came(answer.clone(), None);
            }
            _ => {}
        }
        if due > now {
            return Step::Later(due);
        }
        let Some(turn) = self.shared.turn() else { return Step::Soon };
        // Another had the turn since.
        if self.shared.read() != tries {
            return Step::Soon;
        }
        let (to, came_to) = mpsc::channel();
        let group = Arc::new(AtomicI32::new(0));
        let (attempt, leads) = (self.attempt.clone(), group.clone());
        std::thread::spawn(move || {
            let _ = to.send(attempt(&leads));
        });
        self.trying = Some(Trying { turn, came_to, group });
        Step::Soon
    }

    /// Ends a try under way.
    fn stop(&mut self) {
        if let Some(trying) = self.trying.take() {
            let group = trying.group.load(Ordering::SeqCst);
            if group > 0 {
                signals::send_group(group, Signal::KILL);
            }
        }
    }
}

/// Why waiting for a machine ended.
pub enum Got {
    /// A login that can't ask anything gets in, and the terminal has the
    /// turn to.
    In(Turn),
    /// One wouldn't.
    Asks(Answer),
    /// Someone stopped it.
    Stopped,
    /// This terminal closed.
    Gone,
}

/// Waits for the machine `prober` tries to let a login in, the connection
/// having dropped `again` times soon after it got in. What the window
/// tells of the terminal meanwhile goes to `seen`.
pub fn until_in(
    post: &mut Post,
    prober: &mut Prober,
    signals: &Signals,
    again: u32,
    seen: &mut dyn FnMut(Word),
) -> Got {
    let dropped = Instant::now();
    let timer = timerfd_create(TimerfdClockId::Boottime, TimerfdFlags::CLOEXEC | TimerfdFlags::NONBLOCK).ok();
    let mut since = reconnect::clock();
    let mut due = since + reconnect::after(again, reconnect::random()).as_millis() as u64;
    let mut typed = [0u8; 1024];
    let got = loop {
        let within = match prober.step(since, due) {
            Step::Came(Answer::In, turn) => match turn.or_else(|| prober.shared.turn()) {
                Some(turn) => break Got::In(turn),
                None => Some(SOON),
            },
            Step::Came(answer, _) => break Got::Asks(answer),
            Step::Soon => {
                post.say(State::Trying, |standing| standing.next = None);
                Some(SOON)
            }
            Step::Later(at) => {
                let wait = Duration::from_millis(at.saturating_sub(reconnect::clock()));
                let why = match prober.shared.read().answer {
                    Some(Answer::Away(why)) if !why.is_empty() => Some(why),
                    _ => None,
                };
                // A few hundred milliseconds one way or the other is no news.
                let next = now() + wait.as_secs_f64().round() as u64;
                post.say(State::Waiting, |standing| {
                    if standing.next.is_none_or(|said| said.abs_diff(next) > 1) {
                        standing.next = Some(next);
                    }
                    if let Some(why) = why {
                        standing.why = why;
                    }
                });
                // By a clock that runs while the computer sleeps, so that a
                // wait that ended meanwhile is over as it wakes.
                match &timer {
                    Some(timer) => {
                        let at = Timespec { tv_sec: (at / 1000) as i64, tv_nsec: (at % 1000) as i64 * 1_000_000 };
                        let once = Itimerspec { it_interval: Timespec { tv_sec: 0, tv_nsec: 0 }, it_value: at };
                        let _ = timerfd_settime(timer, TimerfdTimerFlags::ABSTIME, &once);
                        None
                    }
                    None => Some(wait),
                }
            }
        };
        let stdin = std::io::stdin();
        let mut watched = vec![
            PollFd::new(&stdin, PollFlags::IN),
            PollFd::new(&post.socket, PollFlags::IN),
            PollFd::new(signals, PollFlags::IN),
        ];
        watched.extend(timer.as_ref().map(|timer| PollFd::new(timer, PollFlags::IN)));
        let within = within.and_then(|within| Timespec::try_from(within).ok());
        if poll(&mut watched, within.as_ref()).is_err() {
            continue;
        }
        let input = !watched[0].revents().is_empty();
        if watched.get(3).is_some_and(|timer| !timer.revents().is_empty())
            && let Some(timer) = &timer
        {
            let _ = rustix::io::read(timer, &mut [0u8; 8]);
        }
        if std::iter::from_fn(|| signals.next()).any(goes) {
            break Got::Gone;
        }
        let mut hurry = false;
        let mut stop = false;
        if input {
            match read_typed(&mut typed) {
                0 => break Got::Gone,
                n => match chosen(&typed[..n]) {
                    Some(Choice::Again) => hurry = true,
                    Some(Choice::Back) => stop = dropped.elapsed() > ESCAPE_AFTER,
                    None => {}
                },
            }
        }
        while let Some(word) = post.word() {
            match word {
                Word::Now | Word::Look => hurry = true,
                Word::Stop => stop = true,
                Word::Seen { .. } => seen(word),
                Word::Repeats => {}
            }
        }
        if stop {
            break Got::Stopped;
        }
        if hurry {
            // One under way may wait on a network that's no more.
            prober.stop();
            prober.shared.start_over();
            (since, due) = (reconnect::clock(), 0);
        }
    };
    prober.stop();
    got
}

/// How ssh ended.
struct Ended {
    status: i32,
    /// It had a terminal at the other end.
    was_in: bool,
    /// How long it had, once in.
    held: Duration,
    /// It was ended here, its connection being dead.
    cut: bool,
}

/// A connection that comes back, in this terminal.
struct Here<'a> {
    options: &'a Options,
    name: &'a str,
    /// The words that run a command where the connection's runs, and its
    /// command, for sh.
    place: &'a [String],
    command: &'a str,
    /// The `insulr` this is.
    insulr: String,
    /// The directory its shell starts in at the other end.
    directory: Option<String>,
    signals: Signals,
    post: Post,
    prober: Prober,
    /// ssh said that it may be made again by nobody.
    repeats: bool,
    /// How this terminal was.
    settings: Option<Termios>,
}

/// Runs the connection called `name` in this terminal, again each time it
/// drops. Doesn't return: it ends as the last ssh did.
pub fn run(options: &Options, name: &str) -> Result<()> {
    let Some((command, place)) = options.command.split_last() else { bail!("there's no command to run") };
    let mut here = match here(options, name, place, command) {
        Ok(here) => here,
        // It's a connection all the same.
        Err(e) => {
            eprintln!("insulr: {name} won't be connected again by itself: {e:#}");
            let (program, args) = place.split_first().context("there's no command to run")?;
            return Err(Command::new(program).args(args).arg(with_directory(command, None)).exec())
                .with_context(|| format!("couldn't start {program}"));
        }
    };
    let mut login = Login::Watched;
    let mut turn = None;
    // How many times in a row it dropped soon after it got in.
    let mut again: u32 = 0;
    loop {
        let ended = here.connect(login, turn.take())?;
        let failed = login == Login::Unattended && !ended.was_in && ended.status == UNLINKED;
        let asks = failed || (ended.was_in && ended.status == UNLINKED && !ended.cut);
        let last = if asks { here.last(ended.was_in) } else { String::new() };
        if failed {
            // It got in a moment ago, so this is most often the machine
            // going again.
            let answer = reconnect::answer("", &last);
            here.prober.shared.came_to(answer.clone());
            if !matches!(answer, Answer::Away(_)) {
                here.give_up(&answer);
            }
        } else {
            let dropped = ended.cut
                || match reconnect::ending(ended.status, ended.was_in, &last) {
                    Ending::Dropped => true,
                    Ending::Over => false,
                    Ending::Shared => !here.shares(),
                };
            if !dropped || !here.repeats {
                here.over(ended.status);
            }
            again = if ended.held < HELD { again + 1 } else { 0 };
            let why = if ended.cut { "It stopped answering" } else { reconnect::why(&last) };
            here.post.dropped(why);
            here.say(&format!("{name} dropped. {}", reconnect::BY_ITSELF));
        }
        turn = Some(here.until_in(again.saturating_sub(1)));
        login = Login::Unattended;
    }
}

/// The wait status of an ssh that failed.
const UNLINKED: i32 = 255 << 8;

fn here<'a>(options: &'a Options, name: &'a str, place: &'a [String], command: &'a str) -> Result<Here<'a>> {
    let how = reconnect::reaches(command).context("its command does more than have ssh open a shell")?;
    let insulr = std::env::current_exe().context("finding insulr")?.to_string_lossy().into_owned();
    let post = Post::open(&options.id, name)?;
    let shared = Shared::of(place, &how)?;
    let probe = reconnect::script(&with_directory(command, None), Login::Probe, &insulr)?;
    let words: Vec<String> = place.iter().cloned().chain([probe]).collect();
    let said = |_: Option<ExitStatus>, out: &str, err: &str| reconnect::answer(out, err);
    let signals = watch(&[Signal::HUP, Signal::TERM, Signal::CHILD, Signal::INT, Signal::QUIT])?;
    Ok(Here {
        options,
        name,
        place,
        command,
        insulr,
        directory: options.there.clone(),
        signals,
        post,
        prober: Prober::new(shared, Arc::new(move |group| attempt(&words, TRY_WITHIN, group, &said))),
        repeats: false,
        settings: tcgetattr(std::io::stdin()).ok(),
    })
}

/// Tries a login that can't ask anything with `words`, for as long as
/// `within`, and has `read` say what it came to, by how it ended and what
/// it printed.
fn attempt(
    words: &[String],
    within: Duration,
    group: &AtomicI32,
    read: &dyn Fn(Option<ExitStatus>, &str, &str) -> Answer,
) -> Answer {
    let Some((program, args)) = words.split_first() else { return Answer::Away(String::new()) };
    let mut command = Command::new(program);
    command.args(args).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
    // In a session of its own there's no terminal to ask on.
    command.takes_signals().own_session();
    let mut child = match command.spawn() {
        Ok(child) => child,
        Err(e) => return Answer::Away(format!("couldn't start {program}: {e}")),
    };
    let leads = child.id() as i32;
    group.store(leads, Ordering::SeqCst);
    let (out, err) = (child.stdout.take().expect("piped"), child.stderr.take().expect("piped"));
    // Only the line that says it's in counts, whatever a machine that runs
    // a command of its own prints after it.
    let out = std::thread::spawn(move || {
        let (mut out, mut line, mut said) = (BufReader::new(out), Vec::new(), String::new());
        while limited::line(&mut out, &mut line).unwrap_or(0) > 0 {
            let text = String::from_utf8_lossy(&line);
            if said.is_empty() && text.contains(reconnect::IS_IN) {
                said = text.into_owned();
            }
            line.clear();
        }
        said
    });
    let err = std::thread::spawn(move || String::from_utf8_lossy(&limited::end(err)).into_owned());
    let until = Instant::now() + within;
    let ended = loop {
        match child.try_wait() {
            Ok(None) if Instant::now() < until => std::thread::sleep(SOON),
            ended => break ended.ok().flatten(),
        }
    };
    // Whatever it left running would keep its output open.
    group.store(0, Ordering::SeqCst);
    signals::send_group(leads, Signal::KILL);
    let _ = child.wait();
    let (out, err) = (out.join().unwrap_or_default(), err.join().unwrap_or_default());
    match read(ended, &out, &err) {
        Answer::Away(_) if ended.is_none() => Answer::Away("It stopped answering as ssh logged in".into()),
        answer => answer,
    }
}

impl Here<'_> {
    /// Runs its command for `login` in this terminal until it ends, having
    /// the `turn` to log in until it's in.
    fn connect(&mut self, login: Login, mut turn: Option<Turn>) -> Result<Ended> {
        let command = with_directory(self.command, self.directory.as_deref());
        let script = reconnect::script(&command, login, &self.insulr)?;
        let (program, args) = self.place.split_first().context("there's no command to run")?;
        let mut command = Command::new(program);
        command.args(args).arg(script).env(reconnect::TELLS_VAR, &self.options.id);
        // The program would keep the signals this blocks blocked, hanging
        // up included.
        command.takes_signals();
        let by_nobody = login == Login::Unattended;
        if by_nobody {
            self.drop_typed();
        }
        let started = Instant::now();
        let mut child = match command.spawn() {
            Ok(child) => child,
            Err(e) => {
                eprintln!("insulr: couldn't start {program}: {e}");
                return Ok(Ended { status: 127 << 8, was_in: false, held: Duration::ZERO, cut: false });
            }
        };
        let mut since: Option<Instant> = None;
        let mut look: Option<Look> = None;
        let mut cut = false;
        let status = loop {
            match child.try_wait() {
                Ok(Some(status)) => break status.into_raw(),
                Ok(None) => {}
                Err(_) => break 1 << 8,
            }
            if since.is_none() && passes_keys() {
                since = Some(Instant::now());
                drop(turn.take());
                self.post.connected();
                if !by_nobody {
                    // The machine is there for the others that wait for it.
                    self.prober.shared.start_over();
                }
            }
            if since.is_none() && by_nobody {
                let _ = tcflush(std::io::stdin(), QueueSelector::IFlush);
            }
            if started.elapsed() > LOGS_IN_WITHIN {
                drop(turn.take());
            }
            if let Some(looking) = &mut look {
                match looking.step(&child, &mut self.prober) {
                    None => {}
                    Some(dead) => {
                        look = None;
                        self.prober.stop();
                        if dead {
                            cut = true;
                            // ssh hangs up on what it started, a jump
                            // host's ssh included.
                            signals::send(child.id() as i32, Signal::TERM);
                        }
                    }
                }
            }
            let within = match since {
                None if by_nobody => Some(Duration::from_millis(5)),
                // Someone may take their time over a password.
                None if started.elapsed() < Duration::from_secs(60) => Some(Duration::from_millis(100)),
                None => Some(A_SECOND),
                Some(_) => look.is_some().then_some(A_SECOND),
            };
            let mut watched =
                [PollFd::new(&self.signals, PollFlags::IN), PollFd::new(&self.post.socket, PollFlags::IN)];
            let _ = poll(&mut watched, within.and_then(|within| Timespec::try_from(within).ok()).as_ref());
            while let Some(signal) = self.signals.next() {
                // This terminal has closed, or we're told to go: the program
                // goes too, as it would were this terminal its own.
                if matches!(signal, Signal::HUP | Signal::TERM) {
                    signals::send(child.id() as i32, Signal::HUP);
                    self.gone();
                }
            }
            while let Some(word) = self.post.word() {
                match word {
                    Word::Repeats => self.repeats = true,
                    Word::Look if since.is_some() && self.repeats => {
                        self.prober.stop();
                        look = Some(Look::new(look.and_then(|look| look.homeless)));
                    }
                    _ => {}
                }
            }
        };
        self.prober.stop();
        self.restore();
        if goes_with_it(&self.signals) {
            self.gone();
        }
        let held = since.map_or(Duration::ZERO, |since| since.elapsed());
        Ok(Ended { status, was_in: since.is_some(), held, cut })
    }

    /// Has what's typed go nowhere until ssh is in. ssh would find what's
    /// typed before that waiting for it, and hand it to the shell there.
    fn drop_typed(&self) {
        self.restore();
        if let Some(id) = self.kept()
            && let Ok(mut client) = Client::connect()
        {
            let _ = client.call(&Request::DropTyped { id });
        }
        let _ = tcflush(std::io::stdin(), QueueSelector::IFlush);
    }

    /// Puts this terminal back as it was.
    fn restore(&self) {
        if let Some(settings) = &self.settings {
            let _ = tcsetattr(std::io::stdin(), OptionalActions::Now, settings);
        }
    }

    /// The terminal insulrd keeps this in, when it does.
    fn kept(&self) -> Option<String> {
        std::env::var("INSULR_TERMINAL").ok().filter(|id| *id == self.options.id)
    }

    /// What this terminal showed last, up to the cursor: what insulrd has
    /// of it, or the window that shows it.
    fn last(&mut self, was_in: bool) -> String {
        match self.kept() {
            Some(id) => {
                let read = || {
                    let shown = Client::connect()?.call(&Request::LastLines { id: id.clone(), lines: LAST_LINES })?;
                    let Reply::LastLines { text, directory } = shown else { bail!("insulrd said something else") };
                    anyhow::Ok((text, directory))
                };
                let (last, directory) = read().unwrap_or_default();
                self.directory = directory.or(self.directory.take());
                // insulrd may not have got to what ssh said as it ended.
                if was_in && reconnect::ending(UNLINKED, true, &last) != Ending::Dropped {
                    std::thread::sleep(SOON * 4);
                    return read().map_or(last, |(last, _)| last);
                }
                last
            }
            None => {
                self.post.say(State::Ended, |_| {});
                let until = Instant::now() + SEEN_WITHIN;
                let mut told = 0;
                let mut shown = String::new();
                while let Some(left) = until.checked_duration_since(Instant::now()).filter(|_| told < 2) {
                    let _ = insulr_core::fds::wait_readable(&self.post.socket, Some(left));
                    while let Some(word) = self.post.word() {
                        if let Word::Seen { last, directory } = word {
                            self.directory = directory.or(self.directory.take());
                            told += 1;
                            shown = last;
                            // Told again in a moment when it wasn't drawn yet.
                            if !was_in || reconnect::ending(UNLINKED, true, &shown) != Ending::Over {
                                return shown;
                            }
                        }
                    }
                }
                shown
            }
        }
    }

    /// Whether the connection it shares with others is still there.
    fn shares(&self) -> bool {
        let command = with_directory(self.command, None);
        let Ok(script) = reconnect::script(&command, Login::Check, &self.insulr) else { return true };
        let Some((program, args)) = self.place.split_first() else { return true };
        let mut command = Command::new(program);
        command.args(args).arg(script).takes_signals();
        let said = command.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).status();
        said.map_or(true, |status| status.success())
    }

    /// Shows `text` dimmed, in brackets, on a line of its own, below what
    /// the connection showed.
    fn say(&self, text: &str) {
        let mut out = std::io::stdout().lock();
        let line = format!("\r\n\x1b[2m[{text}.]\x1b[0m\r\n");
        let shown = [PLAIN_SCREEN, PLAIN_KEYS, line.as_bytes()].concat();
        let _ = out.write_all(&shown).and_then(|()| out.flush());
    }

    /// Waits for the machine to let a login in that can't ask anything.
    /// Ends when it won't, when someone stops it, and when this terminal
    /// closes.
    fn until_in(&mut self, again: u32) -> Turn {
        let raw = Raw::enter();
        let directory = &mut self.directory;
        let mut seen = |word| {
            if let Word::Seen { directory: Some(said), .. } = word {
                *directory = Some(said);
            }
        };
        let got = until_in(&mut self.post, &mut self.prober, &self.signals, again, &mut seen);
        drop(raw);
        match got {
            Got::In(turn) => turn,
            Got::Asks(answer) => self.give_up(&answer),
            Got::Stopped => self.over(UNLINKED),
            Got::Gone => self.gone(),
        }
    }

    /// The login needs someone, as `answer` says: it's left to them.
    fn give_up(&self, answer: &Answer) -> ! {
        self.say(&needs_someone(self.name, answer));
        self.over(UNLINKED)
    }

    /// The connection is over, with wait status `status`: this ends as it
    /// did, or when a pane's other terminal shows it, waits for a choice.
    fn over(&self, status: i32) -> ! {
        match &self.options.connection {
            Some(name) if !closes(status, false) => hold(Raw::enter(), &self.signals, name, &self.options.id, status),
            _ => finish(Raw(None), status),
        }
    }

    /// This terminal has closed.
    fn gone(&self) -> ! {
        finish(Raw(None), 0)
    }
}

/// A link to the insulrd of another machine that comes back, for a pane
/// that shows a terminal it keeps.
pub struct Link {
    host: Host,
    post: Post,
    prober: Prober,
    /// When it was last up, and how many times in a row it dropped soon
    /// after that.
    up: Option<Instant>,
    again: u32,
}

/// Whether a link is back.
pub enum Linked {
    Up,
    /// It isn't made again by itself, and why.
    Down(String),
    /// This terminal closed.
    Gone,
}

impl Link {
    /// The link to `host`, for terminal `id` of the pane of what's called
    /// `name`.
    pub fn new(id: &str, name: &str, host: &Host) -> Result<Link> {
        let post = Post::open(id, name)?;
        let shared = Shared::of(&["--host".into(), host.name.clone()], &host.destination)?;
        // By another insulr, which can be stopped.
        let insulr = std::env::current_exe().context("finding insulr")?.to_string_lossy().into_owned();
        let words = [&insulr, "host", "connect", "--name", &host.name, "--", &host.destination].map(String::from);
        let there = host.clone();
        let said = move |ended: Option<ExitStatus>, _: &str, err: &str| match ended {
            Some(status) if status.success() => Answer::In,
            _ => link_said(&there, err),
        };
        let prober = Prober::new(shared, Arc::new(move |group| attempt(&words, LINKS_WITHIN, group, &said)));
        Ok(Link { host: host.clone(), post, prober, up: Some(Instant::now()), again: 0 })
    }

    /// Waits until the link, which dropped for `why`, can be made without
    /// anyone being asked, and is.
    pub fn until_up(&mut self, signals: &Signals, why: &str) -> Linked {
        self.again = match self.up.take() {
            Some(up) if up.elapsed() >= HELD => 0,
            _ => self.again + 1,
        };
        self.post.passed_over();
        self.post.dropped(why);
        match until_in(&mut self.post, &mut self.prober, signals, self.again.saturating_sub(1), &mut |_| {}) {
            Got::In(_) => {
                // What's typed while it was down isn't for what runs there.
                let _ = tcflush(std::io::stdin(), QueueSelector::IFlush);
                self.post.connected();
                self.up = Some(Instant::now());
                Linked::Up
            }
            Got::Asks(answer) => Linked::Down(needs_someone(&self.host.name, &answer)),
            Got::Stopped => Linked::Down("it isn't made again by itself any more".into()),
            Got::Gone => Linked::Gone,
        }
    }
}

/// What `insulr host connect` came to, which asked nothing and failed with
/// `err`: its steps, then why.
fn link_said(host: &Host, err: &str) -> Answer {
    let why = err.split_inclusive('\n').skip_while(|line| !line.starts_with("insulr: ")).collect::<String>();
    let why = why.strip_prefix("insulr: ").unwrap_or(err);
    match why.contains(&NoInsulr { destination: host.destination.clone() }.to_string()) {
        true => Answer::Asks(why.trim().into()),
        false => reconnect::answer("", why),
    }
}

/// What a terminal says of the connection called `name`, whose login needs
/// someone, as `answer` says. What ssh says of a host's key is shown whole,
/// above it.
pub fn needs_someone(name: &str, answer: &Answer) -> String {
    let plain = |text: &str| -> String { text.chars().filter(|c| !c.is_control()).collect() };
    match answer {
        Answer::HostKey(said) => {
            let mut out = std::io::stdout().lock();
            for line in said.lines() {
                let _ = write!(out, "\r\n{}", plain(line));
            }
            let _ = write!(out, "\r\n");
            format!("{name} isn't connected again by itself, as ssh doesn't trust the key it has now")
        }
        Answer::Asks(said) => {
            let said = plain(said);
            format!("{name} can't be connected again without you: {}", said.trim_end_matches(['.', ' ']))
        }
        Answer::Away(_) | Answer::In => format!("{name} isn't connected"),
    }
}

/// Whether this terminal passes keys on as they come, as ssh has it do once
/// there's a terminal at the other end for them.
fn passes_keys() -> bool {
    tcgetattr(std::io::stdin()).is_ok_and(|settings| !settings.local_modes.contains(LocalModes::ICANON))
}

/// Looking whether a connection is still there, after the computer woke or
/// its network changed. ssh would take minutes to notice.
struct Look {
    since: u64,
    until: Instant,
    /// What the connection had in flight as a new one got in.
    then: Option<Flow>,
    /// Since when this machine hasn't had the address it's from.
    homeless: Option<Instant>,
}

impl Look {
    fn new(homeless: Option<Instant>) -> Look {
        Look { since: reconnect::clock(), until: Instant::now() + LOOKS_FOR, then: None, homeless }
    }

    /// Whether the connection `ssh` has is dead, once that's known. Only a
    /// machine that lets a new one in while this one gets no answer says so:
    /// until then its network may just be gone for a while.
    fn step(&mut self, ssh: &Child, prober: &mut Prober) -> Option<bool> {
        if Instant::now() > self.until {
            return Some(false);
        }
        let (flow, at_home) = flow_of(ssh.id() as i32)?;
        self.homeless = if at_home { None } else { self.homeless.or(Some(Instant::now())) };
        if let Some(then) = self.then {
            if let Some(homeless) = self.homeless {
                return (homeless.elapsed() >= HOMELESS).then_some(true);
            }
            match then.dead(flow) {
                // A login from before this says nothing of what comes after.
                Some(false) => (self.then, self.since) = (None, reconnect::clock()),
                other => return other,
            }
        }
        if at_home && !flow.waits() {
            prober.stop();
            return None;
        }
        match prober.step(self.since, 0) {
            Step::Came(Answer::In, _) => self.then = Some(flow),
            Step::Came(..) => return Some(false),
            Step::Soon | Step::Later(_) => {}
        }
        None
    }
}

/// What the connection of the ssh that process `pid` is or started has in
/// flight, and whether it's from an address its machine has. `None` for one
/// without a connection of its own, as one that shares another's.
fn flow_of(pid: i32) -> Option<(Flow, bool)> {
    let proc = PathBuf::from(format!("/proc/{pid}"));
    let read = |name| std::fs::read_to_string(proc.join(name)).unwrap_or_default();
    let tables = ["net/tcp", "net/tcp6"].map(read);
    // The connection is what ssh opened first.
    let found =
        sockets(&proc).into_iter().find_map(|inode| tables.iter().find_map(|table| reconnect::flow(table, inode)));
    let found =
        found.map(|flow| (flow, reconnect::has_address(flow.from, &read("net/fib_trie"), &read("net/if_inet6"))));
    found.or_else(|| {
        let children = std::fs::read_to_string(proc.join(format!("task/{pid}/children"))).ok()?;
        children.split_whitespace().filter_map(|pid| pid.parse().ok()).find_map(flow_of)
    })
}

/// The inodes of the sockets the process at `proc` has open, by the numbers
/// of their descriptors.
fn sockets(proc: &Path) -> Vec<u64> {
    let mut open: Vec<(u32, u64)> = std::fs::read_dir(proc.join("fd"))
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|entry| {
            let to = std::fs::read_link(entry.path()).ok()?;
            let inode = to.to_str()?.strip_prefix("socket:[")?.strip_suffix(']')?.parse().ok()?;
            Some((entry.file_name().to_str()?.parse().ok()?, inode))
        })
        .collect();
    open.sort_unstable();
    open.into_iter().map(|(_, inode)| inode).collect()
}
