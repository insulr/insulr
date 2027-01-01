//! `insulr terminal attach`: shows a terminal insulrd keeps in the terminal this
//! runs in, as `tmux attach` does. What's typed here goes to that terminal's
//! program and what it writes comes here, over insulrd's control socket,
//! until the program ends or this terminal goes. The program itself runs
//! under insulrd, so it's still there when this isn't.
//!
//! A connection pane shown by a terminal other than the built-in one runs
//! it with `--connection`: as the built-in terminal does, a connection
//! that fails says so and waits for Enter, to connect again, or Escape, to
//! pick another, which it writes down for the pane (see `hold`).
//!
//! With `--host` the terminal is one the insulrd of another machine keeps,
//! reached through that host's link (see `insulr_core::hosts`). It starts
//! as a login there, with that machine's environment. The link dropping
//! doesn't end it: this links again once, or with `--reconnect` until it's
//! back (see `reconnect::Link`), and when that fails ends with status 255,
//! as a connection that failed does, or in a terminal of one's own waits for
//! Enter (see `unlinked`). A connection's pane whose machine has no Insulr,
//! or one too old for this, offers to install it there (see
//! `offer_install`).

use std::io::{BufReader, IsTerminal, Write};
use std::os::unix::net::UnixStream;
use std::os::unix::process::{CommandExt, ExitStatusExt};
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};
use insulr_core::api::{self, Client, NotRunning, Refused, Request, code};
use insulr_core::child::Starts;
use insulr_core::hosts::{self, Asks, Host};
use insulr_core::reconnect::Answer;
use insulr_core::sharing::{self, End};
use insulr_core::signals::{self, Signal, Signals};
use insulr_core::terminals::{self, Choice, Open, Size};
use insulr_core::typed::Typed;
use rustix::event::{PollFd, PollFlags, Timespec, poll};
use rustix::io::Errno;
use rustix::net::{SendFlags, send};
use rustix::termios::{OptionalActions, Termios, tcgetattr, tcgetwinsize, tcsetattr};

use crate::reconnect::{self, Link, Linked};

/// How long a pane's terminal waits for insulrd, which the app may only
/// just have started, before running its program itself.
const PANE_WAIT: Duration = Duration::from_secs(3);
/// How long it waits in all for an insulrd that listens to answer.
const SLOW_WAIT: Duration = Duration::from_secs(15);
/// How long it waits for an insulrd that went away to come back with the
/// terminal: a restart, or an upgrade.
const BACK_WITHIN: Duration = Duration::from_secs(30);
/// How long a new size waits for the next: a window being laid out or
/// dragged passes through sizes its programs needn't draw for.
const SETTLED: Duration = Duration::from_millis(30);
/// The signals read from a descriptor while this terminal passes every key
/// on, as one that ended this at once would leave it that way.
const WATCHED: [Signal; 5] = [Signal::WINCH, Signal::HUP, Signal::TERM, Signal::INT, Signal::QUIT];
/// How much waits to go to insulrd before what's typed waits too: insulrd
/// takes no more while the program isn't reading.
const UNSENT: usize = 256 * 1024;
/// How long what's typed waits for an app that has stopped reading what's
/// typed here.
const APP_READS_WITHIN: Duration = Duration::from_secs(2);
/// Puts back how keys reach the program as a terminal starts out, which
/// one that ended may have changed: the Kitty keyboard flags, mouse and
/// focus reports, bracketed paste, and application cursor keys and keypad.
pub const PLAIN_KEYS: &[u8] =
    b"\x1b[=0;1u\x1b[?1000l\x1b[?1002l\x1b[?1003l\x1b[?1004l\x1b[?1006l\x1b[?2004l\x1b[?1l\x1b>";

pub struct Options {
    pub id: String,
    /// What to run in the terminal when there's none with that id.
    pub command: Vec<String>,
    pub meta: String,
    pub history: Option<usize>,
    /// Run by the app, in a pane: without insulrd the command runs here
    /// instead, and there's no `~.` to leave by.
    pub pane: bool,
    /// Run by a connection pane, for the connection called this, which
    /// once it has failed says so and waits for Enter or Escape (see
    /// `hold`).
    pub connection: Option<String>,
    /// The command runs here, without asking insulrd to keep it.
    pub here: bool,
    /// What's called this is connected again by itself once it drops (see
    /// `reconnect`): with `here`, the connection that the command is, its
    /// shell starting in `there` at the other end when that's said, and
    /// with `host`, the link.
    pub reconnect: Option<String>,
    pub there: Option<String>,
    /// The host kept this terminal before, so a link that can't be made
    /// at first is waited for as one that dropped.
    pub again: bool,
    /// The workspace a terminal opened here is in.
    pub workspace: Option<String>,
    /// Closing a terminal opened here leaves running what outlives the
    /// hang-up.
    pub leave_running: bool,
    /// The machine whose insulrd keeps the terminal, when it isn't this
    /// one's.
    pub host: Option<Host>,
    /// Where one opened here starts, when it's said.
    pub directory: Option<std::path::PathBuf>,
    /// The variables one opened on a host takes from the login that made
    /// the link.
    pub take: Vec<String>,
}

/// The wait status this ends with when the link to a host is lost or can't
/// be made: the exit status ssh ends with when its connection fails, which
/// a pane takes for a connection to make again, not for a program that
/// ended.
const UNLINKED: i32 = 255 << 8;
/// What a pane says once its link is one that comes back.
const BY_ITSELF: &str = "It shows here again by itself once the link is back. Enter tries now, and Escape stops";

/// Doesn't return once attached: it exits as the terminal's program did.
pub fn run(options: Options) -> Result<()> {
    let ticket = ticket().filter(|_| options.pane && !options.here);
    if !std::io::stdin().is_terminal() {
        bail!("attach shows a terminal in the one it runs in, and its input isn't one");
    }
    // It would show itself again and again, as fast as it can. A terminal
    // of another machine's insulrd with the same id is another terminal.
    // With `here`, it's what runs in it.
    let shown_here = std::env::var_os("INSULR_TERMINAL").is_some_and(|here| here == options.id.as_str());
    if options.host.is_none() && !options.here && shown_here {
        bail!("this is terminal {} already, which can't be shown inside itself", options.id);
    }
    if options.host.is_none() && !options.take.is_empty() {
        bail!("--take is for a terminal on another machine, with --host");
    }
    if options.host.is_some() && options.here {
        bail!("--here runs the command in this terminal, which isn't on a host");
    }
    let env = terminals::sent_env();
    let open = match &options.host {
        // A login there: that machine's environment and home directory,
        // with what describes this terminal, and the account's shell when
        // no command is given. This machine's workspaces aren't that one's.
        Some(_) => Some(Open {
            argv: options.command.clone(),
            cwd: options.directory.clone(),
            env: terminals::login_env(env),
            meta: options.meta.clone(),
            history: options.history,
            workspace: options.workspace.clone(),
            leave_running: options.leave_running,
            login: true,
            take: options.take.clone(),
        }),
        None => (!options.command.is_empty()).then(|| Open {
            argv: options.command.clone(),
            cwd: options.directory.clone().or_else(|| std::env::current_dir().ok()),
            env: env.collect(),
            meta: options.meta.clone(),
            history: options.history,
            // The one this was run in, when it's not said. A pane's says, or
            // is in none, wherever its Insulr was run.
            workspace: options
                .workspace
                .clone()
                .or_else(|| std::env::var("INSULR_WORKSPACE").ok().filter(|_| !options.pane)),
            leave_running: options.leave_running,
            login: false,
            take: Vec::new(),
        }),
    };
    // A connection's terminal is called what the connection is, until its
    // program sets a title, as the built-in terminal does: not after this.
    if let Some(name) = &options.connection {
        let name: String = name.chars().filter(|c| !c.is_control()).collect();
        let mut out = std::io::stdout().lock();
        let _ = write!(out, "\x1b]2;{name}\x1b\\").and_then(|()| out.flush());
    }
    if options.here {
        return match &options.reconnect {
            Some(name) => reconnect::run(&options, name),
            None => run_here(&options),
        };
    }
    // Before anything is run or asked for that could show the ticket first.
    let mut app = ticket.and_then(|ticket| End::connect(&ticket).ok());
    // A link that's down is made here, where ssh can ask what it needs.
    // A pane says nothing of it while it goes well.
    let bring_up = if options.pane { crate::host::bring_up_in_pane } else { crate::host::bring_up };
    if let Some(host) = &options.host
        && host.answers().is_none()
        && let Err(e) = bring_up(host)
        && let Err(e) = link_waited_for(&options, host, e)?
    {
        if let Some(name) = &options.connection {
            let signals = watch(&WATCHED)?;
            if hosts::no_insulr(&e) {
                let why = format!("{} has no Insulr, which keeps the shell there when the connection drops", host.name);
                offer_install(Raw::enter(), &signals, &options.id, host, &why, "install");
            }
            eprintln!("insulr: {e:#}");
            let said = match *name == host.name {
                true => format!("No link to {name}"),
                false => format!("{name} has no link to {}", host.name),
            };
            hold_saying(Raw::enter(), &signals, &options.id, &said);
        }
        eprintln!("insulr: {e:#}");
        std::process::exit(UNLINKED >> 8);
    }
    let asked = size();
    let request = Request::Attach {
        id: options.id.clone(),
        size: asked,
        history: true,
        open,
        from: Some(viewer(options.pane, options.host.is_some())),
        sizes: options.pane,
    };
    // Without an insulrd to keep a pane's program, or with one that won't,
    // it runs here, for as long as this terminal does. What was meant for
    // another machine doesn't.
    let runs_here = options.pane && !options.command.is_empty() && options.host.is_none();
    let (mut reader, mut writer) = match attached(&options, &request, runs_here) {
        Ok(attached) => attached,
        Err(e) if runs_here => {
            let mut out = std::io::stdout().lock();
            let _ = writeln!(out, "\x1b[2m[{}.]\x1b[0m", not_kept(&e)).and_then(|()| out.flush());
            drop((out, app));
            return run_here(&options);
        }
        // An insulrd there too old for what this asks: a connection's pane
        // offers to update it.
        Err(e) if options.connection.is_some() && Refused::code_of(&e) == Some(code::UNKNOWN_REQUEST) => {
            let Some(host) = &options.host else { return Err(e) };
            let signals = watch(&WATCHED)?;
            let why = format!("Insulr on {} is older than this one, and can't keep this shell", host.name);
            offer_install(Raw::enter(), &signals, &options.id, host, &why, "update");
        }
        Err(e) => return Err(e),
    };

    let signals = watch(&WATCHED)?;
    let mut link = link(&options);
    let mut raw = Raw::enter();
    let mut leave = Leave::new(!options.pane);
    let mut typed = vec![0u8; 16 * 1024];
    // Something was typed, which a connection's ending heeds (see
    // `closes`).
    let mut typed_in = false;
    let mut keys = match std::env::var_os("KITTY_WINDOW_ID") {
        Some(_) => Typed::in_kitty(),
        None => Typed::default(),
    };
    // The app shares what's typed here with the other terminals of the tab
    // (see `insulr_core::sharing`).
    let mut shared = false;
    tell(&mut app, sharing::THERE, &[1]);
    // When to tell insulrd this terminal's size, after it changed: at
    // once if it changed while attaching, as a new pane's does when it's
    // laid out, before the signal could be heard.
    let mut resized: Option<Instant> = (size() != asked).then(Instant::now);
    // Frames for insulrd that its socket hasn't taken yet. Writing them
    // doesn't wait, so what comes from insulrd is read meanwhile.
    let mut unsent = Unsent::default();
    loop {
        let within = match resized {
            Some(_) if !reader.buffer().is_empty() => Some(Duration::ZERO),
            Some(at) => Some(at.saturating_duration_since(Instant::now())),
            None => (!reader.buffer().is_empty()).then_some(Duration::ZERO),
        };
        // What's typed waits for an app that's behind, as after a paste of
        // several MB. One that has stopped reading is given up.
        let mut behind = app.as_ref().and_then(End::behind);
        if behind.is_some_and(|behind| behind >= APP_READS_WITHIN) {
            (app, shared, behind) = (None, false, None);
        }
        let within = match behind {
            Some(behind) => Some(within.unwrap_or(APP_READS_WITHIN).min(APP_READS_WITHIN - behind)),
            None => within,
        };
        let room = unsent.frames.len() < UNSENT;
        let fds = Fds {
            typed: room && behind.is_none(),
            socket: Some(reader.get_ref()),
            unsent: (!unsent.frames.is_empty()).then_some(&writer),
            signals: &signals,
            app: app.as_ref().filter(|app| room || app.has_unsent()).map(|app| (app, room)),
        };
        let (input, output, signal, told) = wait(fds, within);
        let output = output || !reader.buffer().is_empty();
        if signal {
            match signals.next() {
                Some(Signal::WINCH) => resized = Some(Instant::now() + SETTLED),
                // This terminal has closed, or we're told to go: the
                // program stays.
                Some(_) => finish(raw, 0),
                None => {}
            }
        }
        if resized.is_some_and(|at| Instant::now() >= at) {
            resized = None;
            unsent.frames.extend(terminals::resize_frame(size()));
        }
        // Before what's typed here, which came after it.
        if told && let Some(end) = &mut app {
            match end.flush().and_then(|()| if room { end.read() } else { Ok(Vec::new()) }) {
                Ok(frames) => {
                    for (kind, payload) in frames {
                        match kind {
                            sharing::SHARED => shared = payload == [1],
                            sharing::TYPED => {
                                typed_in = true;
                                unsent.frames.extend(terminals::frame(terminals::INPUT, &payload));
                            }
                            _ => {}
                        }
                    }
                }
                // It has gone, with whatever its panes showed.
                Err(_) => (app, shared) = (None, false),
            }
        }
        if input {
            let n = read_typed(&mut typed);
            if n == 0 {
                finish(raw, 0);
            }
            let Some(sent) = leave.filter(&typed[..n]) else {
                let _ = std::io::stdout().write_all(b"\r\n[left the terminal running]\r\n");
                finish(raw, 0);
            };
            if !sent.is_empty() {
                let typed = keys.take(&sent);
                typed_in |= !typed.is_empty();
                if shared && !typed.is_empty() {
                    tell(&mut app, sharing::TYPED, &typed);
                }
                unsent.frames.extend(terminals::frame(terminals::INPUT, &sent));
            }
        }
        unsent.send_some(&writer);
        if output {
            match terminals::read_frame(&mut reader) {
                Ok(Some((terminals::OUTPUT, bytes))) => {
                    if shared {
                        keys.shown(&bytes);
                    }
                    let mut out = std::io::stdout().lock();
                    match out.write_all(&bytes).and_then(|()| out.flush()) {
                        Ok(()) => {}
                        // Whoever read it has gone, with the terminal or
                        // the pipe.
                        Err(e) if matches!(Errno::from_io_error(&e), Some(Errno::IO | Errno::PIPE)) => finish(raw, 0),
                        Err(e) => {
                            drop(raw);
                            reconnect::over();
                            insulr_core::printed::unwritten(&e)
                        }
                    }
                }
                Ok(Some((terminals::EXIT, status))) => {
                    drop(app);
                    ended(&options, raw, &signals, terminals::status_in(&status).unwrap_or(0), typed_in)
                }
                // Whether this pane has the terminal's size, for the pane
                // to show, as `terminals::SIZED_TERMPROP`.
                Ok(Some((terminals::SIZED, said))) if options.pane => {
                    if let Some(sizing) = terminals::sizing_in(&said) {
                        let mut out = std::io::stdout().lock();
                        let _ = out.write_all(&sized_termprop(&sizing)).and_then(|()| out.flush());
                    }
                }
                Ok(Some(_)) => {}
                // insulrd went away, or with a host, the link to it. Its
                // terminals come back with the next one when the service
                // manager kept them, and a host's run on without the link.
                Ok(None) | Err(_) => {
                    let away = Instant::now();
                    tell(&mut app, sharing::THERE, &[0]);
                    let (back, entered) = match &options.host {
                        Some(host) => relinked(host, &options, &mut link, raw, &signals, &mut app),
                        None => again(&options, raw, &signals),
                    };
                    raw = entered;
                    match back {
                        Some((r, w)) => {
                            (reader, writer) = (r, w);
                            unsent.again(away.elapsed());
                            tell(&mut app, sharing::THERE, &[1]);
                            resized = Some(Instant::now());
                        }
                        None => {
                            drop(app);
                            let _ = std::io::stdout()
                                .write_all(b"\r\n[insulrd stopped, and this terminal went with it]\r\n");
                            ended(&options, raw, &signals, 1 << 8, typed_in);
                        }
                    }
                }
            }
        }
    }
}

/// The ticket this pane's terminal was given for what's typed in it (see
/// `insulr_core::sharing`), which nothing this runs gets.
fn ticket() -> Option<String> {
    let ticket = std::env::var(sharing::VAR).ok();
    // SAFETY: this has started no other thread.
    unsafe { std::env::remove_var(sharing::VAR) };
    ticket
}

/// Tells the app `payload`. One that no more can wait for is given up.
fn tell(app: &mut Option<End>, kind: u8, payload: &[u8]) {
    if app.as_mut().is_some_and(|app| app.send(kind, payload).is_err()) {
        *app = None;
    }
}

/// The link this pane's terminal is shown through, when it's one that
/// comes back by itself.
fn link(options: &Options) -> Option<Link> {
    let (name, host) = (options.reconnect.as_ref()?, options.host.as_ref()?);
    Link::new(&options.id, name, host).ok()
}

/// The link to `host` couldn't be made for `e`. When the host kept this
/// terminal before, and nobody is needed for it, waits for the link as for
/// one that dropped. Else, and when it's given up, that's why it can't be
/// shown.
fn link_waited_for(options: &Options, host: &Host, e: anyhow::Error) -> Result<Result<()>> {
    if hosts::no_insulr(&e) {
        return Ok(Err(e));
    }
    let why = format!("{e:#}");
    if !options.again || !matches!(insulr_core::reconnect::answer("", &why), Answer::Away(_)) {
        return Ok(Err(anyhow::anyhow!(why)));
    }
    let Some(mut link) = link(options) else { return Ok(Err(anyhow::anyhow!(why))) };
    let signals = watch(&WATCHED)?;
    let plain: String = why.chars().filter(|c| !c.is_control()).collect();
    let text = format!("No link to {}: {}. {BY_ITSELF}", host.name, plain.trim_end_matches(['.', ' ']));
    let raw = say(Raw::enter(), &text);
    match link.until_up(&signals, &plain) {
        Linked::Up => Ok(Ok(())),
        Linked::Down(why) => Ok(Err(anyhow::anyhow!(why))),
        Linked::Gone => finish(raw, 0),
    }
}

/// Runs the command in this terminal, without insulrd: in place of this,
/// or for a connection pane, as a child, to learn how it ended. What's
/// typed reaches it directly, so whether anything was isn't known.
fn run_here(options: &Options) -> Result<()> {
    let Some((program, args)) = options.command.split_first() else { bail!("there's no command to run") };
    let Some(name) = &options.connection else {
        return Err(std::process::Command::new(program).args(args).exec())
            .with_context(|| format!("couldn't start {program}"));
    };
    // Ctrl+C and Ctrl+\ are for the program: they reach this too, which
    // waits on.
    let watched = [Signal::WINCH, Signal::HUP, Signal::TERM, Signal::CHILD, Signal::INT, Signal::QUIT];
    let signals = watch(&watched)?;
    let mut command = std::process::Command::new(program);
    command.args(args);
    // The program would keep the signals this blocks blocked, hanging up
    // included.
    command.takes_signals();
    let status = match command.spawn() {
        Ok(mut child) => loop {
            match child.try_wait() {
                Ok(Some(status)) => break status.into_raw(),
                Ok(None) => {}
                Err(_) => break 1 << 8,
            }
            wait(Fds { typed: false, socket: None, unsent: None, signals: &signals, app: None }, None);
            while let Some(signal) = signals.next() {
                // This terminal has closed, or we're told to go: the program
                // goes too, as it would were this terminal its own.
                if matches!(signal, Signal::HUP | Signal::TERM) {
                    signals::send(child.id() as i32, Signal::HUP);
                    std::process::exit(0);
                }
            }
        },
        Err(e) => {
            eprintln!("insulr: couldn't start {program}: {e}");
            127 << 8
        }
    };
    if goes_with_it(&signals) {
        std::process::exit(0);
    }
    match closes(status, false) {
        true => finish(Raw(None), status),
        false => hold(Raw::enter(), &signals, name, &options.id, status),
    }
}

/// The program ended with wait status `status`, `typed_in` saying whether
/// anything was typed while it ran: this goes as it did, unless it ran a
/// connection that failed (see `hold`).
fn ended(options: &Options, raw: Raw, signals: &Signals, status: i32, typed_in: bool) -> ! {
    match &options.connection {
        Some(name) if !closes(status, typed_in) => hold(raw, signals, name, &options.id, status),
        _ => finish(raw, status),
    }
}

/// Whether a connection that ended with wait status `status` closes its
/// pane, as it does in the built-in terminal: it ended cleanly, or after
/// something was typed, as `exit` does with the last command's status,
/// unless that's the 255 ssh ends with when the connection fails.
pub fn closes(status: i32, typed_in: bool) -> bool {
    status == 0 || (typed_in && status & 0x7f == 0 && (status >> 8) & 0xff != 255)
}

/// Says that the connection called `name` ended with wait status `status`,
/// as the built-in terminal does, and waits for Enter or Escape, which it
/// writes down for the pane showing terminal `id`. It goes once one is
/// pressed, or once this terminal goes. Without a choice written down, the
/// pane closes.
pub fn hold(raw: Raw, signals: &Signals, name: &str, id: &str, status: i32) -> ! {
    let how = match status & 0x7f {
        0 => format!("{name} ended (exit status {})", (status >> 8) & 0xff),
        signal => format!("{name} was killed (signal {signal})"),
    };
    hold_saying(raw, signals, id, &how)
}

/// `hold`, saying `how` the connection of the pane showing terminal `id`
/// ended.
fn hold_saying(raw: Raw, signals: &Signals, id: &str, how: &str) -> ! {
    reconnect::over();
    let raw = say(raw, &format!("{how}. Press Enter to connect again, or Escape to pick another"));
    let (raw, choice) = choose(raw, signals);
    tell_pane(id, choice);
    finish(raw, 0)
}

/// The connection of the pane showing terminal `id` keeps its shell on
/// `host`, which hasn't Insulr, or whose Insulr is too old, as `why` says.
/// Enter has `verb` do it, installing Insulr there as `insulr host
/// install` does, in this terminal, where ssh asks what it needs; then the
/// pane connects again. Escape picks another connection, as at a failed
/// connection's message (see `hold`).
fn offer_install(raw: Raw, signals: &Signals, id: &str, host: &Host, why: &str, verb: &str) -> ! {
    let raw = say(raw, &format!("{why}. Press Enter to {verb} it there, or Escape to pick another connection"));
    let (raw, choice) = choose(raw, signals);
    if choice == Choice::Back {
        tell_pane(id, choice);
        finish(raw, 0);
    }
    let installed = raw.left_for(|| {
        println!();
        crate::host::install(host)
    });
    if let Err(e) = installed {
        let why: String = format!("{e:#}").chars().filter(|c| !c.is_control()).collect();
        let _ = write!(std::io::stdout(), "\r\n\x1b[2m[{}]\x1b[0m", why.trim_end_matches(['.', ' ']));
        let doing = if verb == "update" { "Updating" } else { "Installing" };
        hold_saying(raw, signals, id, &format!("{doing} Insulr on {} failed", host.name));
    }
    tell_pane(id, Choice::Again);
    finish(raw, 0)
}

/// Shows `text` dimmed, in brackets, on a line of its own, with keys put
/// back as a terminal starts out. Once this terminal has gone, ends.
fn say(raw: Raw, text: &str) -> Raw {
    let message = format!("\r\n\x1b[2m[{text}.]\x1b[0m\r\n");
    let mut out = std::io::stdout().lock();
    let shown = out.write_all(PLAIN_KEYS).and_then(|()| out.write_all(message.as_bytes())).and_then(|()| out.flush());
    drop(out);
    if shown.is_err() {
        finish(raw, 0);
    }
    raw
}

/// Waits for Enter or Escape (see `chosen`). Once this terminal has gone,
/// or this is told to go, ends.
fn choose(raw: Raw, signals: &Signals) -> (Raw, Choice) {
    let mut typed = [0u8; 64];
    loop {
        let (input, _, signal, _) = wait(Fds { typed: true, socket: None, unsent: None, signals, app: None }, None);
        if signal {
            while let Some(signal) = signals.next() {
                if goes(signal) {
                    finish(raw, 0);
                }
            }
        }
        if input {
            let n = read_typed(&mut typed);
            if n == 0 {
                finish(raw, 0);
            }
            if let Some(choice) = chosen(&typed[..n]) {
                return (raw, choice);
            }
        }
    }
}

/// Writes `choice` down for the pane showing terminal `id`, which acts on
/// it once this has ended.
fn tell_pane(id: &str, choice: Choice) {
    if let Err(e) = terminals::write_choice(id, choice) {
        let _ = write!(std::io::stderr(), "insulr: couldn't tell the pane: {e:#}\r\n");
    }
}

/// What a key pressed at a failed connection's message chooses, as it
/// arrives once `PLAIN_KEYS` has been sent, or before.
pub fn chosen(key: &[u8]) -> Option<Choice> {
    match key {
        b"\r" | b"\n" | b"\x1bOM" | b"\x1b[13u" => Some(Choice::Again),
        b"\x1b" | b"\x1b[27u" => Some(Choice::Back),
        _ => None,
    }
}

/// Reaches insulrd, trying for as long as `wait`.
fn connect(wait: Duration) -> Result<Client> {
    connect_by(Client::connect, wait)
}

fn connect_by(once: impl Fn() -> Result<Client>, wait: Duration) -> Result<Client> {
    let until = Instant::now() + wait;
    loop {
        match once() {
            Ok(client) => return Ok(client),
            Err(e) if Instant::now() >= until => return Err(e),
            Err(_) => std::thread::sleep(Duration::from_millis(50)),
        }
    }
}

/// What keeps a pane from being kept when the insulrd that was opening its
/// terminal went, and no other answered in time.
#[derive(Debug)]
struct Stopped;

impl std::fmt::Display for Stopped {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("insulrd stopped as it opened this")
    }
}

impl std::error::Error for Stopped {}

/// Attaches as `request` asks, a pane as `opened` does. `runs_here` is for
/// one that runs its program itself when that fails.
fn attached(options: &Options, request: &Request, runs_here: bool) -> Result<(BufReader<UnixStream>, UnixStream)> {
    if options.pane && options.host.is_none() {
        return opened(connect, request, runs_here.then_some(options.id.as_str()), SLOW_WAIT);
    }
    let client = connect(if options.pane { PANE_WAIT } else { Duration::ZERO })?;
    client.attach(request).map(|(_, _, reader, writer)| (reader, writer))
}

/// Attaches a pane as `request` asks, to the insulrd `reach` connects to,
/// trying for as long as it's given. That's `PANE_WAIT` while none listens.
/// When one goes before it has answered, as one that's restarted does, the
/// pane tries the next, `within` in all: what the first had opened, the
/// next has by the same id if it was kept. `runs_itself` is the terminal's
/// id, for a pane that runs its program itself when this fails (see
/// `answers`).
fn opened(
    reach: impl Fn(Duration) -> Result<Client>,
    request: &Request,
    runs_itself: Option<&str>,
    within: Duration,
) -> Result<(BufReader<UnixStream>, UnixStream)> {
    let until = Instant::now() + within;
    let left = || until.saturating_duration_since(Instant::now());
    let mut stopped = false;
    loop {
        let tried = reach(PANE_WAIT.min(left()))
            .and_then(|client| match runs_itself {
                Some(id) => answers(client, id, left()),
                None => Ok(client),
            })
            .and_then(|client| client.attach(request));
        let e = match tried {
            Ok((_, _, reader, writer)) => return Ok((reader, writer)),
            Err(e) => e,
        };
        let cut = api::cut_off(&e);
        stopped |= cut;
        if cut && !left().is_zero() {
            std::thread::sleep(Duration::from_millis(100));
        } else if stopped && (cut || NotRunning::of(&e).is_some()) {
            bail!(Stopped);
        } else {
            return Err(e);
        }
    }
}

/// `client`, once insulrd has answered it, for the pane of terminal `id`,
/// which runs its program itself when that takes longer than `within`.
/// insulrd is asked for nothing else before, so one that answers later
/// doesn't run the program too. Once it has answered, the pane waits for as
/// long as opening the terminal takes, as there's no telling from here
/// whether the program has started.
fn answers(mut client: Client, id: &str, within: Duration) -> Result<Client> {
    // One of no time at all can't be set.
    client.set_timeout(within.max(Duration::from_millis(1)))?;
    match client.hello() {
        Err(e) if api::timed_out(&e) => {
            let _ = client.tell(&Request::NotKept { id: id.into() });
            Err(e)
        }
        Err(e) if api::cut_off(&e) => Err(e),
        // Whatever it said, it's there.
        _ => {
            client.no_timeout()?;
            Ok(client)
        }
    }
}

/// What a pane says when its program runs without insulrd, because of `e`.
fn not_kept(e: &anyhow::Error) -> String {
    let why = if api::timed_out(e) {
        format!("insulrd, which keeps panes, didn't answer in {} seconds", SLOW_WAIT.as_secs())
    } else if NotRunning::of(e).is_some() {
        "insulrd, which keeps panes, isn't running".into()
    } else {
        format!("{e:#}").split(char::is_control).collect::<Vec<_>>().join(" ")
    };
    format!("This pane won't be kept when Insulr closes: {}", why.trim_end_matches('.'))
}

/// What this says it is as it attaches, which the others showing the
/// terminal are told while it has the size: an app's pane, or this
/// command, over ssh from where it came if it did, or with `far`, from
/// this machine, to the insulrd of another.
fn viewer(pane: bool, far: bool) -> String {
    if far {
        let what = if pane { "an Insulr window" } else { "insulr terminal attach" };
        return format!("{what} on {}", insulr_core::paths::host_name());
    }
    if pane {
        return "another Insulr window".into();
    }
    let from = std::env::var("SSH_CONNECTION").ok().and_then(|c| c.split_whitespace().next().map(String::from));
    match from {
        Some(address) => format!("insulr terminal attach over ssh from {address}"),
        None => "insulr terminal attach".into(),
    }
}

/// The termprop sequence that tells a pane what `sizing` says: the
/// connection's number, a space, and who has the size, or nothing after
/// the space while the pane has it.
fn sized_termprop(sizing: &terminals::Sizing) -> Vec<u8> {
    // Nothing that would end the sequence or the value early.
    let by: String = sizing
        .by
        .as_deref()
        .unwrap_or_default()
        .chars()
        .filter(|c| !c.is_control() && !matches!(c, ';' | '\\'))
        .collect();
    format!("\x1b]666;{}={} {by}\x1b\\", terminals::SIZED_TERMPROP, sizing.you).into_bytes()
}

/// Attaches again to a terminal this already shows, once insulrd is back.
/// `None` when it doesn't come back, or comes back without the terminal.
fn again(options: &Options, raw: Raw, signals: &Signals) -> (Option<(BufReader<UnixStream>, UnixStream)>, Raw) {
    let Options { id, pane, .. } = options;
    let until = Instant::now() + BACK_WITHIN;
    while Instant::now() < until {
        std::thread::sleep(Duration::from_millis(200));
        // Its own terminal went meanwhile.
        if signals.next().is_some_and(goes) {
            finish(raw, 0);
        }
        let Ok(client) = Client::connect() else { continue };
        let request = Request::Attach {
            id: id.clone(),
            size: size(),
            history: false,
            open: None,
            from: Some(viewer(*pane, false)),
            sizes: *pane,
        };
        return (client.attach(&request).ok().map(|(_, _, reader, writer)| (reader, writer)), raw);
    }
    (None, raw)
}

/// The link to `host` dropped under a terminal this shows, which runs on
/// there. Says so, links again once, as `insulr host connect` does, with
/// this terminal as it was for what ssh asks, and attaches again, to be
/// redrawn without what scrolled out of view. A `link` that comes back by
/// itself is waited for instead, and ssh asks nothing. `None` when the
/// insulrd there came back without the terminal. When the link can't be
/// made it ends as `unlinked` says, or tries again once Enter is pressed.
fn relinked(
    host: &Host,
    options: &Options,
    link: &mut Option<Link>,
    mut raw: Raw,
    signals: &Signals,
    app: &mut Option<End>,
) -> (Option<(BufReader<UnixStream>, UnixStream)>, Raw) {
    let mut out = std::io::stdout();
    let by_itself = if link.is_some() { format!(" {BY_ITSELF}.") } else { String::new() };
    let dropped = format!("The link to {} dropped", host.name);
    let said = format!("\r\n\x1b[2m[{dropped}. What runs there runs on.{by_itself}]\x1b[0m\r\n");
    let _ = out.write_all(PLAIN_KEYS).and_then(|()| out.write_all(said.as_bytes())).and_then(|()| out.flush());
    loop {
        let linked = match link {
            Some(link) => match link.until_up(signals, &dropped) {
                Linked::Up => Ok(()),
                Linked::Down(why) => {
                    tell(app, sharing::LOST, &[]);
                    raw = unlinked(options, host, raw, signals, &why);
                    continue;
                }
                Linked::Gone => finish(raw, 0),
            },
            None => {
                let linked = raw.left_for(|| match options.pane {
                    true => host.connect(Asks::Here, &mut crate::host::pane_step),
                    false => host.connect(Asks::Here, &mut |step| eprintln!("{step}")),
                });
                linked.map(|_| ())
            }
        };
        // Its own terminal went meanwhile.
        if signals.next().is_some_and(goes) {
            finish(raw, 0);
        }
        let request = Request::Attach {
            id: options.id.clone(),
            size: size(),
            history: false,
            open: None,
            from: Some(viewer(options.pane, true)),
            sizes: options.pane,
        };
        let attached = linked.and_then(|()| host.client()).and_then(|client| client.attach(&request));
        let why = match attached {
            Ok((_, _, reader, writer)) => return (Some((reader, writer)), raw),
            Err(e) if Refused::code_of(&e) == Some(code::NOT_FOUND) => return (None, raw),
            // The link went again before it was of use.
            Err(e) if link.is_some() && Refused::code_of(&e).is_none() => continue,
            Err(e) => format!("{e:#}"),
        };
        tell(app, sharing::LOST, &[]);
        raw = unlinked(options, host, raw, signals, &why);
    }
}

/// The link to `host` couldn't be made, for `why`. A pane ends with status
/// 255, which it takes for a connection that failed: it says so and makes
/// it again on Enter, by running this again. One run for a connection in a
/// terminal that doesn't say how its program ended waits here for the same
/// keys (see `hold`). In a terminal of one's own it waits here too, and
/// returns once Enter is pressed. Escape, q, Ctrl+C or Ctrl+D leave, with
/// status 255.
fn unlinked(options: &Options, host: &Host, raw: Raw, signals: &Signals, why: &str) -> Raw {
    let why: String = why.chars().filter(|c| !c.is_control()).collect();
    // It goes inside a sentence of its own.
    let why = why.trim_end_matches(['.', ' ']);
    if let Some(name) = &options.connection {
        let _ = write!(std::io::stdout(), "\r\n\x1b[2m[{why}]\x1b[0m");
        hold_saying(raw, signals, &options.id, &format!("{name} lost its link to {}", host.name));
    }
    if options.pane {
        let _ = write!(std::io::stdout(), "\r\n\x1b[2m[No link to {}: {why}]\x1b[0m\r\n", host.name);
        finish(raw, UNLINKED);
    }
    let message = format!(
        "\r\n\x1b[2m[No link to {}: {why}. Press Enter to link again, or Escape to leave what runs there.]\x1b[0m\r\n",
        host.name
    );
    let mut out = std::io::stdout().lock();
    if out.write_all(message.as_bytes()).and_then(|()| out.flush()).is_err() {
        finish(raw, 0);
    }
    drop(out);
    let mut typed = [0u8; 64];
    loop {
        let (input, _, signal, _) = wait(Fds { typed: true, socket: None, unsent: None, signals, app: None }, None);
        if signal {
            while let Some(signal) = signals.next() {
                if goes(signal) {
                    finish(raw, 0);
                }
            }
        }
        if input {
            let n = read_typed(&mut typed);
            if n == 0 {
                finish(raw, 0);
            }
            match &typed[..n] {
                key if chosen(key) == Some(Choice::Again) => return raw,
                key if chosen(key) == Some(Choice::Back) => finish(raw, UNLINKED),
                b"q" | b"\x03" | b"\x04" => finish(raw, UNLINKED),
                _ => {}
            }
        }
    }
}

/// Puts this terminal back as it was and exits as a program that ended
/// with wait status `status` did: with its exit status, or killed by the
/// signal that killed it, which is how whoever started us reads it.
pub fn finish(raw: Raw, status: i32) -> ! {
    drop(raw);
    reconnect::over();
    let signal = status & 0x7f;
    if signal == 0 {
        std::process::exit((status >> 8) & 0xff);
    }
    // The program dumped its own core, if any: this has none to add.
    signals::end_by(signal);
    std::process::exit(128 + signal)
}

/// This terminal's size.
fn size() -> Size {
    match tcgetwinsize(std::io::stdin()) {
        Ok(size) => Size { rows: size.ws_row, cols: size.ws_col, xpixel: size.ws_xpixel, ypixel: size.ws_ypixel },
        Err(_) => Size { rows: 0, cols: 0, xpixel: 0, ypixel: 0 },
    }
}

/// Reads what's typed, and says how much there was: none once this
/// terminal has gone.
pub fn read_typed(typed: &mut [u8]) -> usize {
    rustix::io::read(std::io::stdin(), typed).unwrap_or(0)
}

/// What `wait` waits on.
struct Fds<'a> {
    /// What's typed, while there's room for more of it.
    typed: bool,
    socket: Option<&'a UnixStream>,
    /// The socket to write to, while there's something to send it.
    unsent: Option<&'a UnixStream>,
    signals: &'a Signals,
    /// The app, and whether there's room for what it says.
    app: Option<(&'a End, bool)>,
}

/// Waits until there's something typed, something from insulrd, room to
/// send insulrd more, a signal, or something to do with the app, for no
/// longer than `within`. Says whether there's something typed, something
/// from insulrd, a signal, and the app.
fn wait(fds: Fds, within: Option<Duration>) -> (bool, bool, bool, bool) {
    let stdin = std::io::stdin();
    let of_app = |(end, room): (&'_ End, bool)| {
        let (mut flags, unsent) = (PollFlags::empty(), end.has_unsent());
        flags.set(PollFlags::IN, room);
        flags.set(PollFlags::OUT, unsent);
        flags
    };
    let watched = [
        fds.typed.then(|| PollFd::new(&stdin, PollFlags::IN)),
        fds.socket.map(|socket| PollFd::new(socket, PollFlags::IN)),
        Some(PollFd::new(fds.signals, PollFlags::IN)),
        fds.unsent.map(|socket| PollFd::new(socket, PollFlags::OUT)),
        fds.app.map(|app| PollFd::new(app.0, of_app(app))),
    ];
    let mut polled: Vec<PollFd> = watched.iter().flatten().cloned().collect();
    let timeout = within.and_then(|within| Timespec::try_from(within).ok());
    if poll(&mut polled, timeout.as_ref()).is_err() {
        return (false, false, false, false);
    }
    let mut polled = polled.iter().map(|fd| !fd.revents().is_empty());
    let [typed, socket, signal, _, app] = watched.map(|fd| fd.is_some() && polled.next() == Some(true));
    (typed, socket, signal, app)
}

/// Frames for insulrd that have yet to be sent whole.
#[derive(Default)]
struct Unsent {
    frames: Vec<u8>,
    /// How much of the first has been.
    sent: usize,
}

impl Unsent {
    /// Sends what the socket takes now. What's left waits for room; when
    /// the connection has gone, reading from it says so.
    fn send_some(&mut self, socket: &UnixStream) {
        if self.frames.is_empty() {
            return;
        }
        let sent = send(socket, &self.frames[self.sent..], SendFlags::DONTWAIT | SendFlags::NOSIGNAL);
        self.sent += sent.unwrap_or(0);
        let mut whole = 0;
        while let Some(header) = self.frames[whole..].first_chunk::<5>() {
            let end = whole + 5 + u32::from_le_bytes([header[1], header[2], header[3], header[4]]) as usize;
            if end > self.sent {
                break;
            }
            whole = end;
        }
        self.frames.drain(..whole);
        self.sent -= whole;
    }

    /// Another connection takes them, after there was none for `away`. A
    /// frame that was cut off goes again from its start, and what was typed
    /// too long ago doesn't.
    fn again(&mut self, away: Duration) {
        self.sent = 0;
        if away > sharing::WAITS {
            self.frames.clear();
        }
    }
}

/// This terminal passing every key on untouched while attached, and back
/// as it was afterwards.
pub struct Raw(pub Option<Termios>);

impl Raw {
    pub fn enter() -> Raw {
        let raw = Raw(tcgetattr(std::io::stdin()).ok());
        raw.enter_again();
        raw
    }

    /// Puts this terminal back as it was while `asks` runs, which may ask a
    /// question in it. Ctrl+C there ends this, as it would any program.
    fn left_for<T>(&self, asks: impl FnOnce() -> T) -> T {
        self.leave();
        signals::unblock_all();
        signals::block(&[Signal::WINCH, Signal::HUP, Signal::TERM]);
        let answer = asks();
        signals::block(&WATCHED);
        self.enter_again();
        answer
    }

    fn leave(&self) {
        if let Some(settings) = &self.0 {
            let _ = tcsetattr(std::io::stdin(), OptionalActions::Now, settings);
            signals::restore(Signal::PIPE);
        }
    }

    /// Passes every key on untouched, from the start or after `leave`.
    /// Writing where nobody reads any more is an error then, and doesn't
    /// end this before the terminal is as it was.
    fn enter_again(&self) {
        if let Some(settings) = &self.0 {
            signals::ignore(Signal::PIPE);
            let mut raw = settings.clone();
            raw.make_raw();
            let _ = tcsetattr(std::io::stdin(), OptionalActions::Now, &raw);
        }
    }
}

impl Drop for Raw {
    fn drop(&mut self) {
        self.leave();
    }
}

/// The signals that matter here, read from a file descriptor instead of
/// interrupting: this terminal's size changing, being told to go, and
/// with a program run here, its ending and the keys meant for it.
pub fn watch(watched: &[Signal]) -> Result<Signals> {
    Signals::new(watched).context("watching for signals")
}

/// Whether `signal` tells this to go, as a new size and the end of a program
/// run here don't.
pub fn goes(signal: Signal) -> bool {
    matches!(signal, Signal::HUP | Signal::TERM | Signal::INT | Signal::QUIT)
}

/// Reads what has come by the end of a program run here, and says whether
/// this is told to go. Ctrl+C and Ctrl+\ were for the program.
pub fn goes_with_it(signals: &Signals) -> bool {
    let came: Vec<Signal> = std::iter::from_fn(|| signals.next()).collect();
    came.contains(&Signal::HUP) || came.contains(&Signal::TERM)
}

/// Watches what's typed for `~.` at the start of a line, which leaves the
/// terminal running and goes, as it ends an ssh connection. `~~` there
/// types one `~`.
struct Leave {
    on: bool,
    /// At the start of a line.
    fresh: bool,
    /// A `~` typed there, held until the next key says what it's for.
    held: bool,
}

impl Leave {
    fn new(on: bool) -> Leave {
        Leave { on, fresh: true, held: false }
    }

    /// What of `typed` to send on, or `None` to leave.
    fn filter(&mut self, typed: &[u8]) -> Option<Vec<u8>> {
        if !self.on {
            return Some(typed.to_vec());
        }
        let mut sent = Vec::with_capacity(typed.len() + 1);
        for &byte in typed {
            if self.held {
                self.held = false;
                match byte {
                    b'.' => return None,
                    b'~' => {}
                    _ => sent.push(b'~'),
                }
                sent.push(byte);
                self.fresh = matches!(byte, b'\r' | b'\n');
            } else if self.fresh && byte == b'~' {
                self.held = true;
            } else {
                sent.push(byte);
                self.fresh = matches!(byte, b'\r' | b'\n');
            }
        }
        Some(sent)
    }
}

#[cfg(test)]
mod tests {
    use std::io::BufRead;

    use super::*;

    #[test]
    fn tilde_dot_leaves_only_at_the_start_of_a_line() {
        let mut leave = Leave::new(true);
        assert_eq!(leave.filter(b"ls ~/x\r"), Some(b"ls ~/x\r".to_vec()));
        // held until the next key
        assert_eq!(leave.filter(b"~"), Some(Vec::new()));
        assert_eq!(leave.filter(b"/bin\r"), Some(b"~/bin\r".to_vec()));
        assert_eq!(leave.filter(b"~~"), Some(b"~".to_vec()));
        assert_eq!(leave.filter(b"x\r~"), Some(b"x\r".to_vec()));
        assert_eq!(leave.filter(b"."), None);
        // in a pane every key is the program's
        assert_eq!(Leave::new(false).filter(b"\r~."), Some(b"\r~.".to_vec()));
    }

    #[test]
    fn connections_close_as_in_the_built_in_terminal() {
        assert!(closes(0, false));
        assert!(!closes(3 << 8, false));
        // `exit` after a command that failed
        assert!(closes(3 << 8, true));
        // ssh couldn't connect, or lost the connection
        assert!(!closes(255 << 8, true));
        assert!(!closes(Signal::KILL.as_raw(), true));
    }

    /// Opens a pane at an insulrd that says the lines of `connections`, a
    /// list for each connection to it, each once it was asked something,
    /// and then closes it. With none left it's gone. How that went, and
    /// what it was asked on each.
    fn opens(name: &str, connections: &[&[&str]]) -> (Result<()>, Vec<Vec<String>>) {
        let at = std::env::temp_dir().join(format!("insulr-{name}-{}", std::process::id()));
        let listener = std::os::unix::net::UnixListener::bind(&at).unwrap();
        let request = Request::Attach {
            id: "a1".into(),
            size: Size::default(),
            history: true,
            open: None,
            from: None,
            sizes: true,
        };
        let reach = |wait| connect_by(|| Client::connect_at(&at), wait);
        let (opened, asked) = std::thread::scope(|scope| {
            let insulrd = scope.spawn(|| {
                let asked = connections.iter().map(|says| {
                    let (mut end, _) = listener.accept().unwrap();
                    let mut lines = BufReader::new(end.try_clone().unwrap()).lines();
                    let mut asked: Vec<String> = says
                        .iter()
                        .map(|says| {
                            let asked = lines.next().unwrap().unwrap();
                            writeln!(end, "{says}").unwrap();
                            asked
                        })
                        .collect();
                    // One that says nothing hears the rest.
                    if says.is_empty() {
                        asked.extend(lines.map(Result::unwrap));
                    }
                    asked
                });
                let asked: Vec<Vec<String>> = asked.collect();
                std::fs::remove_file(&at).unwrap();
                asked
            });
            let opened = opened(reach, &request, Some("a1"), Duration::from_millis(400)).map(|_| ());
            (opened, insulrd.join().unwrap())
        });
        let ops =
            |line: &String| serde_json::from_str::<serde_json::Value>(line).unwrap()["op"].as_str().unwrap().into();
        (opened, asked.iter().map(|asked| asked.iter().map(ops).collect()).collect())
    }

    #[test]
    fn a_pane_opens_once_at_an_insulrd_that_answers() {
        let hello = r#"{"type":"hello","version":"0.1.0","requests":[]}"#;
        let attached = r#"{"type":"attached","pid":7,"created":false}"#;
        // one that went before it had answered, and the next
        let (opened, said) = opens("restarts", &[&[hello], &[hello, attached]]);
        opened.unwrap();
        assert_eq!(said, [vec!["hello"], vec!["hello", "attach"]]);
        // one that never does is asked for no terminal, and told why
        let (opened, said) = opens("slow", &[&[]]);
        assert!(api::timed_out(&opened.unwrap_err()));
        assert_eq!(said, [["hello", "not_kept"]]);
        // one with none after it
        let (opened, _) = opens("stops", &[&[hello]]);
        assert!(opened.unwrap_err().is::<Stopped>());
        // a refusal isn't asked again
        let refused = r#"{"type":"error","message":"no","code":"failed"}"#;
        let (opened, said) = opens("refuses", &[&[hello, refused]]);
        assert_eq!(opened.unwrap_err().to_string(), "no");
        assert_eq!(said.len(), 1);
    }

    #[test]
    fn a_pane_that_isnt_kept_says_why() {
        let own = NotRunning { at: "/run/none".into() };
        let slow = anyhow::Error::from(std::io::Error::from(std::io::ErrorKind::WouldBlock)).context("reading");
        for (e, why) in [
            (own.into(), "insulrd, which keeps panes, isn't running"),
            (slow, "insulrd, which keeps panes, didn't answer in 15 seconds"),
            (Stopped.into(), "insulrd stopped as it opened this"),
            (Refused::new(code::UNREAD_CONFIG, "insulrd can't read\na.toml.").into(), "insulrd can't read a.toml"),
        ] {
            assert_eq!(not_kept(&e), format!("This pane won't be kept when Insulr closes: {why}"));
        }
    }

    #[test]
    fn a_pane_is_told_who_has_the_size() {
        let told = |by: Option<&str>| {
            String::from_utf8(sized_termprop(&terminals::Sizing { you: 7, by: by.map(String::from) })).unwrap()
        };
        assert_eq!(told(None), "\x1b]666;vte.ext.insulr.sized=7 \x1b\\");
        assert_eq!(
            told(Some("insulr terminal attach")),
            "\x1b]666;vte.ext.insulr.sized=7 insulr terminal attach\x1b\\"
        );
        assert_eq!(told(Some("a;b\x1b\\c")), "\x1b]666;vte.ext.insulr.sized=7 abc\x1b\\");
    }

    #[test]
    fn enter_and_escape_choose() {
        assert_eq!(chosen(b"\r"), Some(Choice::Again));
        assert_eq!(chosen(b"\x1bOM"), Some(Choice::Again));
        assert_eq!(chosen(b"\x1b"), Some(Choice::Back));
        assert_eq!(chosen(b"\x1b[27u"), Some(Choice::Back));
        for other in [&b"q"[..], b"\x1b[A", b"\x1b[I", b"\r\r"] {
            assert_eq!(chosen(other), None, "{other:?}");
        }
    }

    #[test]
    fn a_frame_cut_off_goes_again_whole() {
        let (one, first) = UnixStream::pair().unwrap();
        let mut unsent = Unsent::default();
        let paste = vec![b'x'; 1 << 20];
        for typed in [&b"ls\r"[..], &paste, b"after"] {
            unsent.frames.extend(terminals::frame(terminals::INPUT, typed));
        }
        unsent.send_some(&one);
        // The first has gone, and the next in part.
        assert!(unsent.sent > 0);
        assert_eq!(unsent.frames.len(), (1 << 20) + 5 + 10);
        drop(first);
        let (two, mut second) = UnixStream::pair().unwrap();
        unsent.again(Duration::from_secs(1));
        let reads = std::thread::spawn(move || {
            [terminals::read_frame(&mut second).unwrap(), terminals::read_frame(&mut second).unwrap()]
        });
        while !unsent.frames.is_empty() {
            unsent.send_some(&two);
        }
        assert_eq!(unsent.sent, 0);
        let came = [&paste[..], b"after"].map(|typed| Some((terminals::INPUT, typed.to_vec())));
        assert!(reads.join().unwrap() == came);
        // What was typed long before it's back stays unsaid.
        unsent.frames.extend(terminals::frame(terminals::INPUT, b"ls\r"));
        unsent.again(sharing::WAITS * 2);
        assert!(unsent.frames.is_empty());
    }
}
