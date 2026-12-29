//! What the Insulr window does, which `insulr` asks through insulrd: it
//! hands what's asked to the Insulr that answers for its application id,
//! and passes back what that prints and how it ends, so a window command
//! works wherever insulrd's socket is, as over ssh, with no session bus
//! there. A command that opens something starts Insulr when it isn't open,
//! where there's a desktop to show it on, and `insulr` alone opens it there
//! as the desktop's launcher would.

use std::io::{IsTerminal, Write as _};
use std::os::unix::process::CommandExt;
use std::path::PathBuf;
use std::process::{Child, Command, ExitCode, Stdio};
use std::time::{Duration, Instant};

use anyhow::{Result, anyhow, bail};
use insulr_core::api::{Client, NotRunning, Refused, Request, Said, code};
use insulr_core::asked::{self, Asked, Caller};
use insulr_core::child::Starts;
use insulr_core::printed::Stdout;
use insulr_core::windows::Labels;

/// How long an Insulr that this starts has to answer.
const OPENS_WITHIN: Duration = Duration::from_secs(30);
/// How long each time insulrd is asked waits for it, before this looks at
/// whether the `insulr-app` it started is still running.
const LOOK_EVERY: Duration = Duration::from_millis(500);
/// How long an Insulr that was open already has to answer, once the
/// `insulr-app` this started has handed itself over to it and gone.
const HANDED_WITHIN: Duration = Duration::from_secs(5);
/// How long what only asks the window to say something waits for it, so
/// that one which has stopped answering doesn't hold up a shell's
/// completion or a command that finds a pane.
const ANSWERS_WITHIN: Duration = Duration::from_secs(5);

/// Why no Insulr answered.
enum Unanswered {
    /// insulrd can't be reached, for this.
    Daemon(anyhow::Error),
    /// No Insulr answers for the application id asked.
    NotOpen,
}

impl From<Unanswered> for anyhow::Error {
    fn from(why: Unanswered) -> Self {
        match why {
            // One may be open all the same, whose insulrd has gone.
            Unanswered::Daemon(e) => e.context("Insulr can't be asked"),
            Unanswered::NotOpen => anyhow!("Insulr isn't open; insulr alone opens it"),
        }
    }
}

/// What `insulr open` says of the panes it opens, besides what it asks: with
/// `focus`, whether they take the focus, and the labels they're given.
#[derive(Debug, Default)]
pub struct Open {
    pub focus: Option<bool>,
    pub labels: Labels,
}

/// Asks the window for `asked`, printing what it prints as it says it, as
/// JSON with `json` where `asked` has no `json` of its own, and returns its
/// exit status. `open` is what `insulr open` says of the panes it opens.
pub fn ask(asked: &Asked, json: bool, open: &Open) -> Result<ExitCode> {
    let caller = || Caller { json, focus: open.focus, labels: open.labels.clone(), ..Caller::here() };
    // With a host named, the Insulr asked is one that answers at that
    // host's insulrd. None is started here for it: it would answer at the
    // insulrd of this machine.
    if let Some(host) = crate::host::current() {
        if runs_here(asked) {
            bail!("this runs a program on this machine, so --host doesn't go with it");
        }
        let app = match asked {
            Asked::Activate => asked::APP_ID.to_string(),
            _ => asked::asked_app(),
        };
        return match once(&app, asked, &caller(), Duration::ZERO, None, &mut print)? {
            Ok(code) => Ok(ExitCode::from(code)),
            Err(Unanswered::Daemon(e)) => Err(e),
            Err(Unanswered::NotOpen) => {
                bail!(
                    "no Insulr answers at the insulrd of {}; what a window shows needs one open with that host",
                    host.name
                )
            }
        };
    }
    if runs_here(asked) || (*asked == Asked::Activate && desktop()) {
        return Err(here(asked, open));
    }
    // Alone, it opens its own build's Insulr, as insulr-app alone does.
    let app = match asked {
        Asked::Activate => asked::APP_ID.to_string(),
        _ => asked::asked_app(),
    };
    let caller = caller();
    let why = match once(&app, asked, &caller, Duration::ZERO, None, &mut print)? {
        Ok(code) => return Ok(ExitCode::from(code)),
        Err(why) => why,
    };
    // The lists, from the windows insulrd keeps for when it opens.
    if matches!(why, Unanswered::NotOpen)
        && let Some(listed) = crate::kept::listed(&app, asked, caller.stdout)
    {
        print!("{listed}");
        return Ok(ExitCode::SUCCESS);
    }
    // What a bug report needs comes from insulr-app itself then.
    if matches!(asked, Asked::DebugInfo { .. }) {
        return Err(here(asked, open));
    }
    if !asked.opens_insulr() {
        return Err(why.into());
    }
    if !desktop() {
        return Err(match why {
            // The Insulr to open would start this machine's insulrd, and no
            // other.
            Unanswered::Daemon(e) if !NotRunning::of(&e).is_some_and(NotRunning::is_own) => {
                Unanswered::Daemon(e).into()
            }
            _ => anyhow!(
                "Insulr isn't open, and there's no desktop here to open it on: neither WAYLAND_DISPLAY nor DISPLAY is set"
            ),
        });
    }
    open_and_ask(asked, &caller, &mut print).map(ExitCode::from)
}

/// What the window prints for `asked`, from an Insulr that's open, or what
/// it said went wrong: as it prints for a script, to be read.
pub fn answer(asked: &Asked) -> Result<String> {
    let (mut out, mut err) = (String::new(), String::new());
    let mut keep = |said: &Said| match said.err {
        true => err.push_str(&said.text),
        false => out.push_str(&said.text),
    };
    let caller = Caller { stdout: Stdout::Piped, ..Caller::here() };
    match once(&asked::asked_app(), asked, &caller, Duration::ZERO, Some(ANSWERS_WITHIN), &mut keep)? {
        Ok(0) => Ok(out),
        Ok(_) => bail!("{}", err.trim().trim_start_matches("insulr: ")),
        Err(why) => Err(why.into()),
    }
}

/// What `insulr-app` does where `insulr` runs, rather than the Insulr
/// that's open: run a program there for its windows to show in a pane, or
/// print what does that.
fn runs_here(asked: &Asked) -> bool {
    matches!(asked, Asked::App(app) if app.here || app.env)
}

/// Whether there's a desktop here for Insulr to open on.
pub fn desktop() -> bool {
    ["WAYLAND_DISPLAY", "DISPLAY"].iter().any(|var| std::env::var_os(var).is_some_and(|v| !v.is_empty()))
}

fn print(said: &Said) {
    match said.err {
        true => eprint!("{}", said.text),
        false => {
            print!("{}", said.text);
            let _ = std::io::stdout().flush();
        }
    }
}

/// Asks insulrd to hand `asked`, from `caller`, to the Insulr with
/// application id `app`, waiting up to `wait` for it, and hands `said` what
/// it says, giving up after `within`, or once nothing answers any more: its
/// exit status, or why no Insulr answered.
fn once(
    app: &str,
    asked: &Asked,
    caller: &Caller,
    wait: Duration,
    within: Option<Duration>,
    said: &mut dyn FnMut(&Said),
) -> Result<Result<u8, Unanswered>> {
    let client = match Client::connect() {
        Ok(client) => client,
        Err(e) => return Ok(Err(Unanswered::Daemon(e))),
    };
    let request = Request::Ask {
        app: app.into(),
        asked: serde_json::to_value(asked)?,
        caller: serde_json::to_value(caller)?,
        wait_ms: wait.as_millis().try_into().unwrap_or(u64::MAX),
    };
    // The window says something as soon as it takes up what's asked.
    let mut taken = false;
    let asked_opens = asked.opens_insulr();
    match client.ask(&request, within, &mut |answer: &Said| {
        taken = true;
        said(answer);
    }) {
        Ok(code) => Ok(Ok(code)),
        Err(e) if Refused::code_of(&e) == Some(code::NOT_OPEN) => Ok(Err(Unanswered::NotOpen)),
        // An Insulr that was quitting as it was handed what's asked, and
        // never took it up, which another one opened for it can do.
        Err(e) if Refused::code_of(&e) == Some(code::CLOSED) && asked_opens && !taken => Ok(Err(Unanswered::NotOpen)),
        Err(e) => Err(e),
    }
}

/// Starts this build's Insulr, with no window, and asks it for `asked`, from
/// `caller`, once it answers.
fn open_and_ask(asked: &Asked, caller: &Caller, said: &mut dyn FnMut(&Said)) -> Result<u8> {
    let mut app = start()?;
    let until = Instant::now() + OPENS_WITHIN;
    let mut handed = None;
    loop {
        let reached = match once(asked::APP_ID, asked, caller, LOOK_EVERY, None, said)? {
            Ok(code) => return Ok(code),
            Err(why) => !matches!(why, Unanswered::Daemon(_)),
        };
        match app.try_wait() {
            // It found an Insulr open, and handed itself over to it.
            Ok(Some(status)) if status.success() => {
                handed.get_or_insert(Instant::now() + HANDED_WITHIN);
            }
            Ok(Some(status)) => {
                bail!("Insulr didn't answer, and insulr-app ended ({status}); insulr-app run by itself says why")
            }
            _ => {}
        }
        if handed.is_some_and(|by| Instant::now() >= by) {
            bail!(
                "an Insulr is open on this desktop, but it doesn't answer through the insulrd at {}: it uses another \
                 insulrd, or has lost its own",
                insulr_core::paths::daemon_socket().display()
            );
        }
        if Instant::now() >= until {
            bail!("Insulr didn't answer within {} seconds of starting", OPENS_WITHIN.as_secs());
        }
        // An insulrd that the app starts itself isn't there yet.
        if !reached {
            std::thread::sleep(Duration::from_millis(100));
        }
    }
}

/// Starts `insulr-app` with no window, in a session of its own, so it
/// stays when the terminal this runs in closes. Its log goes where this
/// one's does, as to the journal from a desktop's launcher, but not to a
/// terminal, which may close before it does.
fn start() -> Result<Child> {
    let mut command = Command::new(path());
    let log = match std::io::stderr().is_terminal() {
        true => Stdio::null(),
        false => Stdio::inherit(),
    };
    command.arg(asked::NO_WINDOW).stdin(Stdio::null()).stdout(Stdio::null()).stderr(log);
    command.own_session();
    match command.spawn() {
        Ok(child) => Ok(child),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            bail!("Insulr isn't open, and insulr-app isn't installed here to open it")
        }
        Err(e) => bail!("can't run {}: {e}", path().display()),
    }
}

/// Runs `insulr-app` in place of this program, for what it does where
/// `insulr` runs (see `asked::OPTION`), or alone, to open this build's
/// Insulr or bring it forward. It only comes back with what went wrong.
fn here(asked: &Asked, open: &Open) -> anyhow::Error {
    let app = path();
    let mut command = Command::new(&app);
    // For the pane of a program run with --here, which Insulr finds in its
    // environment: one a program runs leaves the focus where it is.
    match open.focus.or_else(|| (!asked::typed()).then_some(false)) {
        Some(focus) => command.env(asked::OPEN_FOCUS, if focus { "yes" } else { "no" }),
        None => command.env_remove(asked::OPEN_FOCUS),
    };
    match open.labels.is_empty() {
        true => command.env_remove(asked::OPEN_LABELS),
        false => command.env(asked::OPEN_LABELS, asked::labels_line(&open.labels)),
    };
    let error = command.args(asked.to_args()).exec();
    if error.kind() == std::io::ErrorKind::NotFound {
        return anyhow!("insulr-app isn't installed here, and this command needs it");
    }
    anyhow!("can't run {}: {error}", app.display())
}

/// insulr-app next to this binary (a cargo build, or where both were
/// installed), else from PATH.
pub fn path() -> PathBuf {
    std::env::current_exe()
        .ok()
        .map(|exe| exe.with_file_name("insulr-app"))
        .filter(|p| p.exists())
        .unwrap_or_else(|| PathBuf::from("insulr-app"))
}
