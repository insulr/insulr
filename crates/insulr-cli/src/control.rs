//! Reading and typing into the terminals insulrd keeps, waiting for them,
//! and saying what an agent in one is doing: `insulr terminal read`,
//! `send` and `wait`, and `insulr agent state`. insulrd answers each, so they need
//! no window open, and it lets a command read and type only in terminals
//! of the workspace it runs in.

use std::io::{IsTerminal, Read};
use std::process::ExitCode;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};
use insulr_core::agents::{self, Report, Said};
use insulr_core::api::{Client, Next, Refused, Reply, Request, TOO_OLD, code};
use insulr_core::events::{self, Follow};
use insulr_core::printed::Stdout;
use regex_automata::meta::Regex;
use regex_automata::util::syntax;
use serde_json::{Value, json};

use crate::events::{ANSWERS_WITHIN, OPENS_WITHIN};

/// What the commands that wait exit with, besides 0 when what they waited
/// for happened, 1 for an error and 2 for a mistake in how they're run.
pub mod exit {
    /// The terminal isn't there, or has ended.
    pub const GONE: u8 = 3;
    /// The agent waits on a person, and that isn't what was waited for.
    pub const BLOCKED: u8 = 4;
    /// No agent runs in the terminal: its shell is at its prompt.
    pub const NO_AGENT: u8 = 5;
    /// It was sent, and the agent didn't say it was working on it.
    pub const NOT_TAKEN: u8 = 6;
    /// There's no shell at its prompt to run a command at: an agent runs
    /// there, or the shell doesn't mark its prompt.
    pub const NO_PROMPT: u8 = 8;
    /// The command ended without its shell saying its exit status.
    pub const NO_STATUS: u8 = 9;
    /// It didn't happen in time, as `timeout` says.
    pub const TIMED_OUT: u8 = 124;
}

/// How long `state` waits for insulrd: an agent's hooks mustn't hold it up.
const REPORT_WITHIN: Duration = Duration::from_millis(500);
/// How many lines from above the screen `wait --match` looks through.
const MATCH_HISTORY: usize = 200;
/// The longest one wait for output asks insulrd for, so a timeout is
/// noticed in good time.
const LONGEST_ASK: Duration = Duration::from_secs(60);
/// What `send --when-idle` waits for without `--timeout`.
const IDLE_WITHIN: Duration = Duration::from_secs(600);
/// How long insulrd takes to say whether the agent took what it was sent,
/// without `--confirm`, and a little over.
const TAKEN_WITHIN: Duration = Duration::from_secs(12);

/// A connection to insulrd that knows `op`, or a refusal that says it's
/// too old, as insulrd's own would.
fn client_for(op: &str) -> Result<Client> {
    known(Client::connect()?, op)
}

/// `client`, if its insulrd knows `op`.
fn known(mut client: Client, op: &str) -> Result<Client> {
    let (_, requests) = client.hello()?;
    if !requests.iter().any(|known| known == op) {
        bail!(Refused::new(code::UNKNOWN_REQUEST, TOO_OLD));
    }
    Ok(client)
}

/// `client_for`, giving up on an insulrd that doesn't answer (see
/// `answers_in`).
fn client_in(op: &str, most: Option<Duration>) -> Result<Client> {
    let client = Client::connect()?;
    answers_in(&client, most)?;
    known(client, op)
}

/// Has `client` give up on insulrd once it takes longer than `most`, the
/// longest that what it's asked takes, and than it gives a terminal to open.
fn answers_in(client: &Client, most: Option<Duration>) -> Result<()> {
    let besides = Duration::from_millis(OPENS_WITHIN) + ANSWERS_WITHIN;
    match most {
        Some(most) => client.set_timeout(most.saturating_add(besides)),
        None => Ok(()),
    }
}

/// Whether insulrd said a terminal isn't there, or has ended.
fn is_gone(e: &anyhow::Error) -> bool {
    matches!(Refused::code_of(e), Some(code::NOT_FOUND | code::ENDED))
}

/// Prints what terminal `id` shows: the screen, after `history` lines from
/// above it, or what the last command at its prompt printed, with
/// `with_command` after its command line.
pub fn read(id: &str, history: usize, last_command: bool, with_command: bool, json: bool) -> Result<ExitCode> {
    let request = Request::Read { id: id.into(), history, last_command, after: None, wait_ms: 0, colored: false };
    let reply = match client_for("read")?.call(&request) {
        Ok(reply) => reply,
        Err(e) if is_gone(&e) => {
            eprintln!("insulr: {e:#}");
            return Ok(ExitCode::from(exit::GONE));
        }
        Err(e) => return Err(e),
    };
    let Reply::Screen { revision, text, command, .. } = reply else { bail!("unexpected reply {reply:?}") };
    if json {
        let mut said = json!({ "terminal": id, "revision": revision, "text": text });
        if last_command {
            said["command"] = json!(command);
        }
        print!("{}", Stdout::here().json(&said));
    } else if with_command {
        println!("{}", insulr_core::terminals::with_command_line(command.as_deref(), &text));
    } else {
        println!("{text}");
    }
    Ok(ExitCode::SUCCESS)
}

/// Types `text` into terminal `id`: as keys, as a paste, or once an agent
/// there is done and nobody is typing there, as a paste followed by Enter,
/// then waits up to `confirm` for the agent to say it's working on it.
pub fn send(
    id: &str,
    text: String,
    paste: bool,
    when_idle: bool,
    timeout: Option<f64>,
    confirm: Option<f64>,
) -> Result<ExitCode> {
    let wait = match timeout {
        Some(seconds) => seconds_from(seconds)?,
        None => IDLE_WITHIN,
    };
    let confirm = confirm.map(seconds_from).transpose()?;
    let confirm_ms = confirm.map(|confirm| confirm.as_millis() as u64);
    let request = Request::Send { id: id.into(), text, paste, when_idle, wait_ms: wait.as_millis() as u64, confirm_ms };
    // Without --when-idle nothing is waited for.
    let most = timeout.filter(|_| when_idle).map(|_| wait + confirm.unwrap_or(TAKEN_WITHIN));
    match client_in("send", most).and_then(|mut client| client.call(&request)) {
        Ok(_) => Ok(ExitCode::SUCCESS),
        Err(e) => refused_exit(&e).ok_or(e),
    }
}

/// The exit status for a refusal `e` of what waits in a terminal, with
/// what it says printed, for those that have one of their own, or for an
/// insulrd that didn't answer in time.
fn refused_exit(e: &anyhow::Error) -> Option<ExitCode> {
    if insulr_core::api::timed_out(e) {
        return Some(timed_out("insulrd didn't answer"));
    }
    let code = match Refused::code_of(e)? {
        code::NOT_FOUND | code::ENDED => exit::GONE,
        code::BLOCKED => exit::BLOCKED,
        code::NO_AGENT => exit::NO_AGENT,
        code::NOT_TAKEN => exit::NOT_TAKEN,
        code::NO_PROMPT => exit::NO_PROMPT,
        code::TIMEOUT => exit::TIMED_OUT,
        _ => return None,
    };
    eprintln!("insulr: {e:#}");
    Some(ExitCode::from(code))
}

/// `timeout`, in seconds, as insulrd takes it, or the longest it takes.
fn wait_ms(timeout: Option<f64>) -> Result<u64> {
    Ok(timeout.map(seconds_from).transpose()?.map_or(u64::MAX, |wait| wait.as_millis() as u64))
}

/// Types command line `text` at the prompt of terminal `id`'s shell and
/// waits for the command to end, then prints what it printed and exits as
/// it did. With `when_idle`, sends it to the agent there as `send` does and
/// waits for the agent to end the turn it starts, then prints what the
/// agent said, as JSON.
pub fn run(id: &str, text: String, when_idle: bool, timeout: Option<f64>, confirm: Option<f64>) -> Result<ExitCode> {
    let confirm = confirm.map(seconds_from).transpose()?;
    let confirm_ms = confirm.map(|confirm| confirm.as_millis() as u64);
    let most = timeout.map(seconds_from).transpose()?.map(|wait| wait + confirm.unwrap_or(TAKEN_WITHIN));
    let request = Request::Run { id: id.into(), text, when_idle, wait_ms: wait_ms(timeout)?, confirm_ms };
    let reply = match client_in("run", most).and_then(|mut client| client.call(&request)) {
        Ok(reply) => reply,
        Err(e) => return refused_exit(&e).ok_or(e),
    };
    let Reply::Ran { text, status, state, .. } = reply else { bail!("unexpected reply {reply:?}") };
    if when_idle {
        print!("{}", Stdout::here().json(&state));
        match state.map(|state| state.state) {
            Some(said) if said == agents::ERROR => {
                eprintln!("insulr: the agent in terminal {id} says it failed");
                return Ok(ExitCode::FAILURE);
            }
            Some(said) if said == agents::IDLE => {
                eprintln!("insulr: the agent in terminal {id} stopped before it finished, as when it's canceled");
                return Ok(ExitCode::FAILURE);
            }
            _ => {}
        }
        return Ok(ExitCode::SUCCESS);
    }
    if !text.is_empty() {
        println!("{text}");
    }
    match status {
        // As the shell has it in `$?`.
        Some(status) => Ok(ExitCode::from(status.rem_euclid(256) as u8)),
        None => {
            eprintln!(
                "insulr: the command in terminal {id} ended, and its shell didn't say its exit status (OSC 133;D)"
            );
            Ok(ExitCode::from(exit::NO_STATUS))
        }
    }
}

/// Waits for terminal `id`'s shell to be at its prompt.
pub fn wait_prompt(id: &str, timeout: Option<f64>) -> Result<ExitCode> {
    let request = Request::WaitPrompt { id: id.into(), wait_ms: wait_ms(timeout)? };
    let most = timeout.map(seconds_from).transpose()?;
    match client_in("wait_prompt", most).and_then(|mut client| client.call(&request)) {
        Ok(_) => Ok(ExitCode::SUCCESS),
        Err(e) => refused_exit(&e).ok_or(e),
    }
}

/// Pastes the value of variable `secret` of terminal `id`'s workspace, a
/// secret's, say, into it. Reading the terminal first has insulrd say
/// whether this may type there, so that no value is resolved for a
/// terminal it can't.
pub fn send_secret(id: &str, secret: &str) -> Result<ExitCode> {
    let value = match secret_of(id, secret) {
        Ok(value) => value,
        Err(e) if is_gone(&e) => {
            eprintln!("insulr: {e:#}");
            return Ok(ExitCode::from(exit::GONE));
        }
        Err(e) => return Err(e),
    };
    send(id, value, true, false, None, None)
}

fn secret_of(id: &str, secret: &str) -> Result<String> {
    let mut client = client_for("send")?;
    let read =
        Request::Read { id: id.into(), history: 0, last_command: false, after: None, wait_ms: 0, colored: false };
    client.call(&read)?;
    let info = match client.call(&Request::Terminal { id: id.into(), wait_ms: 0 })? {
        Reply::Terminals { terminals } => terminals.into_iter().next().context("no terminal in the reply")?,
        other => bail!("unexpected reply {other:?}"),
    };
    if info.ended.is_some() {
        bail!(Refused::new(code::ENDED, format!("terminal {id} has ended")));
    }
    let workspace =
        info.workspace.with_context(|| format!("terminal {id} is in no workspace, so it has no variables"))?;
    match client.call(&Request::SecretValue { name: workspace, secret: secret.into() })? {
        Reply::Secret { value } => Ok(value),
        other => bail!("unexpected reply {other:?}"),
    }
}

/// Presses `keys` in terminal `id`, as `send --key` names them, sent as
/// the modes its program has set say.
pub fn press(id: &str, keys: &[String]) -> Result<ExitCode> {
    for key in keys {
        insulr_core::keys::parse(key).map_err(anyhow::Error::msg)?;
    }
    match client_for("keys")?.call(&Request::Keys { id: id.into(), keys: keys.to_vec() }) {
        Ok(_) => Ok(ExitCode::SUCCESS),
        Err(e) if is_gone(&e) => {
            eprintln!("insulr: {e:#}");
            Ok(ExitCode::from(exit::GONE))
        }
        Err(e) => Err(e),
    }
}

/// Prints the lines terminal `id`'s program writes from now on, each once
/// it has gone on to the next, until it ends, and then exits as it did, as
/// `wait --exit` does. Through an insulrd that restarts, it carries on with
/// the next one.
pub fn follow(id: &str, json: bool) -> Result<ExitCode> {
    let out = Stdout::here();
    let mut written = match client_for("read_lines")?.read_lines(id) {
        Ok(written) => written,
        Err(e) if is_gone(&e) => return Ok(ended_before(id, &e)),
        Err(e) => return Err(e),
    };
    // The number of the last line printed, and of the last line before
    // the insulrd that sends them now.
    let (mut last, mut before) = (0, 0);
    loop {
        let Some(lines) = written.wait()? else {
            eprintln!("insulr: insulrd went away; what the program writes before it's back isn't here");
            before = last;
            written = match follow_again(id) {
                Ok(written) => written,
                Err(e) if is_gone(&e) => return Ok(ended_before(id, &e)),
                Err(e) => return Err(e),
            };
            continue;
        };
        if lines.missed > 0 {
            eprintln!("insulr: {} lines were written faster than they were read, and are left out", lines.missed);
        }
        for (n, text) in lines.lines.iter().enumerate() {
            last = before + lines.first + n as u64;
            if json {
                print!("{}", out.json(&json!({ "terminal": id, "line": last, "text": text })));
            } else {
                println!("{text}");
            }
        }
        if let Some(status) = lines.ended {
            let code = insulr_core::terminals::shell_status(status);
            if json {
                let mut said = json!({ "terminal": id, "status": code });
                if status & 0x7f != 0 {
                    said["signal"] = json!(status & 0x7f);
                }
                print!("{}", out.json(&said));
            }
            return Ok(ExitCode::from(code));
        }
    }
}

/// Follows terminal `id`'s lines with the insulrd that's back, given time
/// to be.
fn follow_again(id: &str) -> Result<insulr_core::api::Written> {
    let until = Instant::now() + crate::events::BACK_WITHIN;
    loop {
        match client_for("read_lines").and_then(|client| client.read_lines(id)) {
            Ok(written) => return Ok(written),
            Err(e) if Refused::code_of(&e).is_some() => return Err(e),
            Err(_) if Instant::now() < until => std::thread::sleep(Duration::from_millis(200)),
            Err(e) => return Err(e.context("insulrd went away")),
        }
    }
}

/// The exit status for following terminal `id` when insulrd said it isn't
/// there, or has ended, as `e` does: its program's, when insulrd still
/// tells of how that ended.
fn ended_before(id: &str, e: &anyhow::Error) -> ExitCode {
    match crate::events::exit_status(id) {
        Some(status) => {
            eprintln!("insulr: terminal {id} had already ended, with exit status {status}");
            ExitCode::from(status)
        }
        None => {
            eprintln!("insulr: {e:#}");
            ExitCode::from(exit::GONE)
        }
    }
}

/// What `wait ID` waits for.
pub enum Until {
    /// Text the terminal shows matching a regular expression.
    Match(String),
    /// Nothing new shown for this long.
    Settled(Duration),
    /// An agent there in this state.
    State(String),
}

/// `seconds` as a time to wait.
pub fn seconds_from(seconds: f64) -> Result<Duration> {
    if !seconds.is_finite() || seconds < 0.0 {
        bail!("{seconds} isn't a time to wait, in seconds");
    }
    Ok(Duration::from_secs_f64(seconds))
}

/// Waits for terminal `id` as `until` says, and prints what came of it.
/// Says how it went as the exit status (see `exit`).
pub fn wait(id: &str, until: Until, timeout: Option<f64>) -> Result<ExitCode> {
    let deadline = timeout.map(seconds_from).transpose()?.map(|wait| Instant::now() + wait);
    let done = match until {
        Until::Match(pattern) => {
            let regex = by_line(&pattern).with_context(|| format!("{pattern:?} isn't a regular expression"))?;
            wait_for_text(id, &regex, deadline)
        }
        Until::Settled(quiet) => wait_until_settled(id, quiet, deadline),
        Until::State(state) => wait_for_state(id, &state, deadline),
    };
    done.or_else(|e| refused_exit(&e).ok_or(e))
}

fn timed_out(what: &str) -> ExitCode {
    eprintln!("insulr: {what} in time");
    ExitCode::from(exit::TIMED_OUT)
}

/// What's left of the time until `deadline`, when there's one.
fn time_left(deadline: Option<Instant>) -> Option<Duration> {
    deadline.map(|deadline| deadline.saturating_duration_since(Instant::now()))
}

/// `time_left`, at most `most`.
fn left(deadline: Option<Instant>, most: Duration) -> Duration {
    time_left(deadline).map_or(most, |left| left.min(most))
}

fn read_after(
    client: &mut Client,
    id: &str,
    history: usize,
    after: Option<u64>,
    wait: Duration,
) -> Result<(u64, String, bool)> {
    let request = Request::Read {
        id: id.into(),
        history,
        last_command: false,
        after,
        wait_ms: wait.as_millis() as u64,
        colored: false,
    };
    match client.call(&request)? {
        Reply::Screen { revision, text, changed, .. } => Ok((revision, text, changed)),
        other => bail!("unexpected reply {other:?}"),
    }
}

/// `pattern` as a regular expression whose `^` and `$` match at the start
/// and end of each line.
fn by_line(pattern: &str) -> Result<Regex> {
    Ok(Regex::builder().syntax(syntax::Config::new().multi_line(true)).build(pattern)?)
}

/// The line of `text` that `regex` first matches in.
fn matching_line<'a>(regex: &Regex, text: &'a str) -> Option<&'a str> {
    let found = regex.find(text)?;
    let start = text[..found.start()].rfind('\n').map_or(0, |at| at + 1);
    let end = text[found.end()..].find('\n').map_or(text.len(), |at| found.end() + at);
    Some(&text[start..end])
}

/// Waits for the terminal to show text that `regex` matches, on its screen
/// or a little above, and prints the line it's in.
fn wait_for_text(id: &str, regex: &Regex, deadline: Option<Instant>) -> Result<ExitCode> {
    let mut client = client_in("read", time_left(deadline))?;
    let mut after = None;
    loop {
        answers_in(&client, time_left(deadline))?;
        let (revision, text, changed) = read_after(&mut client, id, MATCH_HISTORY, after, left(deadline, LONGEST_ASK))?;
        if let Some(line) = matching_line(regex, &text) {
            println!("{line}");
            return Ok(ExitCode::SUCCESS);
        }
        // It shows no more, though what it showed is kept.
        if !changed && has_ended(&mut client, id)? {
            bail!(Refused::new(code::ENDED, format!("terminal {id} has ended")));
        }
        if deadline.is_some_and(|deadline| Instant::now() >= deadline) {
            return Ok(timed_out("no match"));
        }
        after = Some(revision);
    }
}

/// Whether the program of terminal `id`, which insulrd still has, has ended.
fn has_ended(client: &mut Client, id: &str) -> Result<bool> {
    match client.call(&Request::Terminal { id: id.into(), wait_ms: 0 })? {
        Reply::Terminals { terminals } => Ok(terminals.first().is_some_and(|terminal| terminal.ended.is_some())),
        other => bail!("unexpected reply {other:?}"),
    }
}

/// Waits for the terminal to show nothing new for `quiet`, and prints what
/// it shows then.
fn wait_until_settled(id: &str, quiet: Duration, deadline: Option<Instant>) -> Result<ExitCode> {
    let mut client = client_in("read", time_left(deadline))?;
    let (mut revision, _, _) = read_after(&mut client, id, 0, None, Duration::ZERO)?;
    loop {
        answers_in(&client, time_left(deadline))?;
        if deadline.is_some_and(|deadline| Instant::now() + quiet > deadline) {
            return Ok(timed_out("it didn't settle"));
        }
        let (now, text, changed) = read_after(&mut client, id, 0, Some(revision), quiet)?;
        if !changed {
            println!("{text}");
            return Ok(ExitCode::SUCCESS);
        }
        revision = now;
    }
}

/// Waits for the agent in the terminal to be in `wanted`, and prints what
/// it said as JSON. One that's blocked meanwhile ends the wait for any
/// other state, since it won't get there without a person.
fn wait_for_state(id: &str, wanted: &str, deadline: Option<Instant>) -> Result<ExitCode> {
    if !agents::STATES.contains(&wanted) && wanted != "none" {
        bail!("{wanted} isn't a state; they're {}, and none", agents::STATES.join(", "));
    }
    let asked = Follow {
        kinds: vec![events::TERMINAL_STATE.into(), events::TERMINAL_EXITED.into()],
        follow: true,
        ..Follow::default()
    };
    let connect = || {
        let client = Client::connect()?;
        answers_in(&client, time_left(deadline))?;
        anyhow::Ok(client)
    };
    let mut events = connect()?.events(asked)?;
    // Looked at once following has started, so a change meanwhile isn't
    // missed.
    let wait_ms = left(deadline, Duration::from_millis(OPENS_WITHIN)).as_millis() as u64;
    let info = match connect()?.call(&Request::Terminal { id: id.into(), wait_ms })? {
        Reply::Terminals { terminals } => terminals.into_iter().next().context("no terminal in the reply")?,
        other => bail!("unexpected reply {other:?}"),
    };
    if info.ended.is_some() {
        bail!(Refused::new(code::ENDED, format!("terminal {id} has ended")));
    }
    let now = info.state.map(|state| serde_json::to_value(state).unwrap_or(Value::Null));
    if let Some(code) = reached(id, now.as_ref(), wanted) {
        return Ok(code);
    }
    loop {
        let wait = time_left(deadline);
        if wait.is_some_and(|wait| wait.is_zero()) {
            return Ok(timed_out(&format!("not {wanted}")));
        }
        events.wait_at_most(wait)?;
        let event = match events.wait()? {
            Next::Event(event) => event,
            Next::TimedOut => continue,
            Next::Closed => bail!("insulrd went away"),
        };
        if event.terminal.as_deref() != Some(id) {
            continue;
        }
        if event.kind == events::TERMINAL_EXITED {
            bail!(Refused::new(code::ENDED, format!("terminal {id} has ended")));
        }
        let said = Value::Object(event.fields.clone());
        let said = (said["state"] != "none").then_some(said);
        if let Some(code) = reached(id, said.as_ref(), wanted) {
            return Ok(code);
        }
    }
}

/// How waiting for `wanted` ends, if it does, with the agent's state now.
fn reached(id: &str, state: Option<&Value>, wanted: &str) -> Option<ExitCode> {
    let now = state.and_then(|state| state["state"].as_str()).unwrap_or("none");
    if now == wanted {
        print!("{}", Stdout::here().json(&state.map_or_else(|| json!({ "state": "none" }), Clone::clone)));
        return Some(ExitCode::SUCCESS);
    }
    if now == agents::BLOCKED {
        let waiting_for = state.and_then(|state| state["waiting_for"].as_str()).unwrap_or("a person");
        eprintln!("insulr: the agent in terminal {id} waits for {waiting_for}");
        print!("{}", Stdout::here().json(&state.cloned().unwrap_or(Value::Null)));
        return Some(ExitCode::from(exit::BLOCKED));
    }
    None
}

/// What `insulr agent state` reports.
pub struct Reported {
    pub state: String,
    pub waiting_for: Option<String>,
    pub app: Option<String>,
    pub title: Option<String>,
    pub message: Option<String>,
    /// Take the message from this field of the JSON an agent's hook gets on
    /// its input.
    pub message_field: Option<String>,
    pub terminal: Option<String>,
}

/// Tells insulrd what the agent in the terminal this runs in is doing, for
/// an agent's hooks to run. It never holds the agent up or fails it: away
/// from Insulr's terminals it does nothing, it gives insulrd half a second,
/// and it always exits with 0.
pub fn state(said: Reported) -> ExitCode {
    let terminal = said.terminal.clone().or_else(|| std::env::var("INSULR_TERMINAL").ok());
    let Some(terminal) = terminal.filter(|id| !id.is_empty()) else { return ExitCode::SUCCESS };
    if let Err(e) = report(terminal, said) {
        eprintln!("insulr: {}", crate::host::said(&e));
    }
    ExitCode::SUCCESS
}

fn report(terminal: String, said: Reported) -> Result<()> {
    let state = match said.state.as_str() {
        "clear" => Said::Clear,
        state @ ("working" | "blocked" | "done" | "idle" | "error") => Said::State(state.into()),
        other => bail!("{other} isn't a state; they're working, blocked, done, idle, error, and clear"),
    };
    if let Some(kind) = said.waiting_for.as_deref().filter(|kind| !agents::KINDS.contains(kind)) {
        bail!("{kind} isn't what an agent waits for; that's {}", agents::KINDS.join(", "));
    }
    let message = match &said.message_field {
        // A terminal has no hook's input, and would be waited on for good.
        Some(field) if !std::io::stdin().is_terminal() => {
            let mut payload = String::new();
            std::io::stdin().take(1 << 24).read_to_string(&mut payload)?;
            let payload: Value = serde_json::from_str(&payload).context("the hook's input isn't JSON")?;
            payload.get(field).and_then(Value::as_str).map(str::to_string).or(said.message)
        }
        _ => said.message,
    };
    if let Some(app) = said.app.as_deref().filter(|app| {
        app.is_empty() || app.len() > 32 || !app.bytes().all(|b| b.is_ascii_alphanumeric() || b"-_.+".contains(&b))
    }) {
        bail!("{app:?} isn't an agent's name: 1 to 32 letters, digits, and -_.+");
    }
    // A report is one line, and no longer than its limits.
    let report = Report {
        said: state,
        kind: said.waiting_for,
        app: said.app,
        id: None,
        progress: None,
        title: said.title.and_then(|title| agents::one_line(&title, agents::LONGEST_TITLE)),
        message: message.and_then(|message| agents::one_line(&message, agents::LONGEST_MESSAGE)),
    };
    let mut client = Client::connect()?;
    client.set_timeout(REPORT_WITHIN)?;
    client.call(&Request::Report { id: Some(terminal), data: report.to_data() })?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn states_end_a_wait_or_dont() {
        let state = |state: &str| json!({ "state": state, "waiting_for": "permission" });
        assert_eq!(reached("a1", Some(&state("done")), "done"), Some(ExitCode::SUCCESS));
        assert_eq!(reached("a1", Some(&state("working")), "done"), None);
        assert_eq!(reached("a1", Some(&state("blocked")), "done"), Some(ExitCode::from(exit::BLOCKED)));
        assert_eq!(reached("a1", Some(&state("blocked")), "blocked"), Some(ExitCode::SUCCESS));
        assert_eq!(reached("a1", None, "none"), Some(ExitCode::SUCCESS));
        assert_eq!(reached("a1", None, "idle"), None);
    }

    #[test]
    fn a_pattern_is_tried_on_each_line() {
        let text = "$ make serve\nready in 3 ms\n\nlistening on 8080\n$";
        let line = |pattern: &str| matching_line(&by_line(pattern).unwrap(), text);
        assert_eq!(line("^ready"), Some("ready in 3 ms"));
        assert_eq!(line("ms$"), Some("ready in 3 ms"));
        assert_eq!(line(r"^listening on \d+$"), Some("listening on 8080"));
        assert_eq!(line("^in"), None);
        assert_eq!(line(r"\Aready"), None);
        assert!(by_line("(").is_err());
    }
}
