//! `insulr event list` and `insulr event wait`: what insulrd says happened (see
//! `insulr_core::events`), printed as it's told, or waited for.
//!
//! Following carries on through an insulrd that restarts: it asks the new
//! one for what came after the last event it had, which that one can't
//! know, and so prints `missed` with what there is now.

use std::process::ExitCode;
use std::time::{Duration, Instant};

use anyhow::{Result, bail};
use insulr_core::api::{Client, Events, Next, Request};
use insulr_core::events::{self, Cursor, Event, Follow};
use insulr_core::printed::Stdout;
use serde_json::Value;

use crate::control::exit::{GONE, TIMED_OUT};

/// How long following waits for an insulrd that went away to come back: a
/// restart, or an upgrade.
pub const BACK_WITHIN: Duration = Duration::from_secs(30);
/// How long `wait` gives a terminal to be there, in milliseconds: one a
/// pane was only just made for opens a moment later.
pub const OPENS_WITHIN: u64 = 3000;
/// How long insulrd has to answer besides, when `wait` has a time to be
/// over in.
pub const ANSWERS_WITHIN: Duration = Duration::from_secs(1);

/// The cursor of the last event insulrd told of, from which following
/// picks up with what happens next: as a stream that follows starts, it's
/// told where it starts from.
pub fn cursor_now() -> Result<Cursor> {
    let mut events = Client::connect()?.events(Follow { follow: true, ..Follow::default() })?;
    events.wait_at_most(Some(Duration::from_secs(5)))?;
    match events.wait()? {
        Next::Event(event) if event.kind == events::HEARTBEAT => Ok(Cursor { boot: event.boot, seq: event.seq }),
        Next::Event(event) => bail!("insulrd started with a {} event rather than where it starts from", event.kind),
        Next::TimedOut => bail!("insulrd didn't say where events start from in time"),
        Next::Closed => bail!("insulrd went away"),
    }
}

pub struct Options {
    pub follow: bool,
    pub json: bool,
    pub kinds: Vec<String>,
    pub after: Option<Cursor>,
    /// Only events about this workspace, by its key.
    pub workspace: Option<String>,
    pub matching: Vec<Matching>,
}

/// What `--where FIELD=VALUE`, or `FIELD!=VALUE`, asks of an event: that
/// it has the field, with that value or another.
#[derive(Debug, Clone, PartialEq)]
pub struct Matching {
    field: String,
    value: String,
    equal: bool,
}

impl std::str::FromStr for Matching {
    type Err = String;

    fn from_str(said: &str) -> Result<Matching, String> {
        let Some(at) = said.find('=') else { return Err(format!("{said} isn't FIELD=VALUE or FIELD!=VALUE")) };
        let (field, equal) = match said[..at].strip_suffix('!') {
            Some(field) => (field, false),
            None => (&said[..at], true),
        };
        if field.is_empty() || !field.bytes().all(|b| b.is_ascii_lowercase() || b == b'_') {
            return Err(format!("{field:?} isn't the name of an event's field, such as status or pane"));
        }
        Ok(Matching { field: field.to_string(), value: said[at + 1..].to_string(), equal })
    }
}

impl Matching {
    /// Whether `event` has the field, and with the value asked, or with
    /// another. A number matches one written another way, as 2.0 is 2.
    pub fn matches(&self, event: &Event) -> bool {
        let value = match self.field.as_str() {
            "kind" => Some(Value::from(event.kind.as_str())),
            "terminal" => event.terminal.as_deref().map(Value::from),
            "workspace" => event.workspace.as_deref().map(Value::from),
            field => event.fields.get(field).cloned(),
        };
        let Some(value) = value else { return false };
        let same = match (&value, self.value.parse::<f64>()) {
            (Value::String(text), _) => *text == self.value,
            (Value::Number(n), Ok(wanted)) => n.as_f64() == Some(wanted),
            (other, _) => serde_json::to_string(other).is_ok_and(|text| text == self.value),
        };
        same == self.equal
    }
}

/// Whether `event` is one the reader asked for: about `workspace`, with
/// each field `matching` asks for. Those about the stream always are.
fn wanted(event: &Event, workspace: Option<&str>, matching: &[Matching]) -> bool {
    if [events::HEARTBEAT, events::MISSED].contains(&event.kind.as_str()) {
        return true;
    }
    workspace.is_none_or(|key| event.workspace.as_deref() == Some(key)) && matching.iter().all(|m| m.matches(event))
}

/// Prints the events insulrd keeps, or with `follow`, each as it happens.
pub fn run(options: Options) -> Result<()> {
    let mut asked =
        Follow { kinds: options.kinds, after: options.after, kept: !options.follow, follow: options.follow };
    let mut events = Client::connect()?.events(asked.clone())?;
    loop {
        match events.wait()? {
            Next::Event(event) => {
                asked.after = Some(event.cursor());
                if wanted(&event, options.workspace.as_deref(), &options.matching) {
                    print(&event, options.json);
                }
            }
            Next::TimedOut => {}
            Next::Closed if !options.follow => return Ok(()),
            Next::Closed => events = reconnect(&asked, Instant::now() + BACK_WITHIN)?,
        }
    }
}

/// Asks the insulrd that comes back for `asked`, if one does by `until`.
fn reconnect(asked: &Follow, until: Instant) -> Result<Events> {
    loop {
        match Client::connect().and_then(|client| client.events(asked.clone())) {
            Ok(events) => return Ok(events),
            Err(_) if Instant::now() < until => std::thread::sleep(Duration::from_millis(200)),
            Err(e) => return Err(e.context("insulrd went away")),
        }
    }
}

fn print(event: &Event, json: bool) {
    if json {
        print!("{}", Stdout::here().json(event));
    } else if event.kind != events::HEARTBEAT {
        println!("{}", line(event));
    }
}

/// An event as a person reads it: when, what, and the rest as `name=value`.
fn line(event: &Event) -> String {
    let mut line = format!("{}  {}", event.time, event.kind);
    if event.kind == events::MISSED {
        let count =
            |name: &str| match event.fields.get(&format!("{name}s")).and_then(Value::as_array).map_or(0, Vec::len) {
                1 => format!("1 {name}"),
                n => format!("{n} {name}s"),
            };
        line.push_str(&format!("  events were lost; now there's {} and {}", count("workspace"), count("terminal")));
        return line;
    }
    let named = [("terminal", &event.terminal), ("workspace", &event.workspace)];
    let named = named.into_iter().filter_map(|(name, value)| Some((name, Value::from(value.clone()?))));
    for (name, value) in named.chain(event.fields.iter().map(|(name, value)| (name.as_str(), value.clone()))) {
        let value = match &value {
            Value::String(text) if !text.is_empty() && !text.contains([' ', '"', '=']) => text.clone(),
            other => other.to_string(),
        };
        line.push_str(&format!("  {name}={value}"));
    }
    line
}

/// Waits for the next event of `kind`, after the one `after` names or from
/// now, about `terminal` if one is given, with the fields `matching` asks
/// for, and prints it as JSON. Says how it went as the exit status.
pub fn wait(
    kind: &str,
    terminal: Option<&str>,
    matching: &[Matching],
    after: Option<Cursor>,
    timeout: Option<f64>,
) -> Result<ExitCode> {
    wait_for(kind, terminal, matching, after, timeout, false)
}

/// Waits for terminal `id`'s program to end, or finds that it has, prints
/// its `terminal.exited` event as JSON and exits as the program did, as a
/// shell's `wait` does.
pub fn wait_exit(id: &str, timeout: Option<f64>) -> Result<ExitCode> {
    wait_for(events::TERMINAL_EXITED, Some(id), &[], None, timeout, true)
}

/// `wait`, and with `exit`, `wait_exit`.
fn wait_for(
    kind: &str,
    terminal: Option<&str>,
    matching: &[Matching],
    after: Option<Cursor>,
    timeout: Option<f64>,
    exit: bool,
) -> Result<ExitCode> {
    let until = match timeout {
        Some(seconds) if seconds.is_finite() && seconds >= 0.0 => {
            Some(Instant::now() + Duration::from_secs_f64(seconds))
        }
        Some(seconds) => bail!("{seconds} isn't a time to wait, in seconds"),
        None => None,
    };
    // Events about a terminal come while insulrd has it, but for the one
    // that says it opened.
    let about_it = kind == events::COMMAND_FINISHED || kind.starts_with("terminal.");
    let needs = terminal.filter(|_| about_it && kind != events::TERMINAL_OPENED);
    let from = after.clone();
    let mut asked = Follow { kinds: vec![kind.to_string()], kept: after.is_some(), after, follow: true };
    let mut events = Client::connect()?.events(asked.clone())?;
    // Looked for once following has started, so that its ending meanwhile
    // isn't missed, and again when events may have been.
    let mut look = true;
    loop {
        let left = until.map(|until| until.saturating_duration_since(Instant::now()));
        if left.is_some_and(|left| left.is_zero()) {
            eprintln!("insulr: no {kind} in time");
            return Ok(ExitCode::from(TIMED_OUT));
        }
        events.wait_at_most(left)?;
        let event = match events.wait()? {
            Next::Event(event) => event,
            Next::TimedOut => continue,
            Next::Closed => {
                let back = Instant::now() + BACK_WITHIN;
                match reconnect(&asked, until.map_or(back, |until| until.min(back))) {
                    Ok(again) => events = again,
                    // Said as the time being over is.
                    Err(_) if until.is_some_and(|until| Instant::now() >= until) => {}
                    Err(e) => return Err(e),
                }
                continue;
            }
        };
        // Some of what came after the cursor it was given is lost, as when
        // insulrd has restarted since, so what it waits for may have come
        // and gone.
        if let Some(cursor) = from.as_ref().filter(|_| event.kind == events::MISSED) {
            bail!("insulrd no longer has the events after {cursor}, as it has restarted since or has kept newer ones");
        }
        asked.after = Some(event.cursor());
        if event.kind == kind
            && terminal.is_none_or(|id| event.terminal.as_deref() == Some(id))
            && matching.iter().all(|m| m.matches(&event))
        {
            print(&event, true);
            return Ok(if exit { exited_as(&event) } else { ExitCode::SUCCESS });
        }
        look |= event.kind == events::MISSED;
        let Some(id) = needs.filter(|_| std::mem::take(&mut look)) else { continue };
        // It may have ended before this followed events, and insulrd
        // tells of that before it lets the terminal go.
        if exit && let Some(event) = exited(id, left) {
            print(&event, true);
            return Ok(exited_as(&event));
        }
        match gone(id, left) {
            None => {}
            Some(_) if exit && let Some(event) = exited(id, left) => {
                print(&event, true);
                return Ok(exited_as(&event));
            }
            Some(Gone::Ended(status)) if exit => {
                let status = insulr_core::terminals::shell_status(status);
                eprintln!("insulr: terminal {id} had already ended, with exit status {status}");
                return Ok(ExitCode::from(status));
            }
            Some(gone) => {
                eprintln!("insulr: {}", gone.why(id));
                return Ok(ExitCode::from(GONE));
            }
        }
    }
}

/// Why no more can happen to a terminal.
enum Gone {
    /// Its program ended, with this wait status, and insulrd keeps what it
    /// showed.
    Ended(i32),
    /// insulrd doesn't have it, as this says.
    Missing(String),
}

impl Gone {
    fn why(&self, id: &str) -> String {
        match self {
            Gone::Ended(_) => format!("terminal {id} has ended"),
            Gone::Missing(why) => why.clone(),
        }
    }
}

/// Why no more can happen to terminal `id`, if that's so: insulrd doesn't
/// have it, having given it a moment to open and no longer than `left`,
/// or its program has ended. An insulrd that doesn't answer says neither.
fn gone(id: &str, left: Option<Duration>) -> Option<Gone> {
    let mut client = Client::connect().ok()?;
    let wait_ms = left.map_or(OPENS_WITHIN, |left| OPENS_WITHIN.min(left.as_millis() as u64));
    if left.is_some() {
        client.set_timeout(Duration::from_millis(wait_ms) + ANSWERS_WITHIN).ok()?;
    }
    match client.call(&Request::Terminal { id: id.to_string(), wait_ms }) {
        Ok(insulr_core::api::Reply::Terminals { terminals }) => {
            terminals.first().and_then(|t| t.ended).map(Gone::Ended)
        }
        Ok(_) => None,
        Err(e) if insulr_core::api::timed_out(&e) => None,
        Err(e) => Some(Gone::Missing(format!("{e:#}"))),
    }
}

/// The `terminal.exited` event of terminal `id`, while insulrd keeps it.
/// It's given up when insulrd doesn't answer for as long as `left`.
fn exited(id: &str, left: Option<Duration>) -> Option<Box<Event>> {
    let asked = Follow { kinds: vec![events::TERMINAL_EXITED.into()], kept: true, ..Follow::default() };
    let mut events = Client::connect().ok()?.events(asked).ok()?;
    events.wait_at_most(left).ok()?;
    loop {
        match events.wait().ok()? {
            Next::Event(event) if event.terminal.as_deref() == Some(id) => return Some(event),
            Next::Event(_) => {}
            Next::Closed | Next::TimedOut => return None,
        }
    }
}

/// The exit status a `terminal.exited` event tells of.
fn exited_as(event: &Event) -> ExitCode {
    status_of(event).map_or(ExitCode::SUCCESS, ExitCode::from)
}

fn status_of(event: &Event) -> Option<u8> {
    event.fields.get("status").and_then(Value::as_u64).and_then(|status| u8::try_from(status).ok())
}

/// The exit status terminal `id`'s program ended with, while insulrd
/// keeps the event that tells of it.
pub fn exit_status(id: &str) -> Option<u8> {
    status_of(&*exited(id, None)?)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn events_read_as_a_line() {
        let event = |json: &str| serde_json::from_str::<Event>(json).unwrap();
        let exited = event(
            r#"{"v":1,"boot":"6f1c","seq":412,"time":"2026-11-15T03:10:22Z","kind":"terminal.exited","terminal":"9a3f","workspace":"app1","status":0}"#,
        );
        assert_eq!(line(&exited), "2026-11-15T03:10:22Z  terminal.exited  terminal=9a3f  workspace=app1  status=0");
        let titled =
            event(r#"{"v":1,"boot":"b","seq":1,"time":"t","kind":"terminal.title","terminal":"a1","title":"vim a b"}"#);
        assert_eq!(line(&titled), r#"t  terminal.title  terminal=a1  title="vim a b""#);
        let missed = event(
            r#"{"v":1,"boot":"b","seq":9,"time":"t","kind":"missed","workspaces":["app1"],"terminals":[{"terminal":"a1"},{"terminal":"a2"}]}"#,
        );
        assert_eq!(line(&missed), "t  missed  events were lost; now there's 1 workspace and 2 terminals");
    }

    #[test]
    fn events_are_picked_by_their_fields() {
        let event = |json: &str| serde_json::from_str::<Event>(json).unwrap();
        let finished = event(
            r#"{"v":1,"boot":"b","seq":5,"time":"t","kind":"command.finished","terminal":"9a3f","workspace":"app1","command":"make","duration":12.5,"status":2}"#,
        );
        let is = |said: &str| said.parse::<Matching>().unwrap().matches(&finished);
        assert!(is("status=2") && is("status!=0") && is("command=make") && is("duration=12.5"));
        assert!(is("workspace=app1") && is("terminal=9a3f") && is("kind=command.finished") && is("status=2.0"));
        assert!(!is("status=3") && !is("status=0") && !is("command!=make"));
        // a field the event hasn't matches neither way
        assert!(!is("title=x") && !is("title!=x") && !is("pane=4") && !is("pane!=4"));
        let titled =
            event(r#"{"v":1,"boot":"b","seq":6,"time":"t","kind":"terminal.title","terminal":"a1","title":"a=b"}"#);
        assert!("title=a=b".parse::<Matching>().unwrap().matches(&titled));
        assert!("title!=a".parse::<Matching>().unwrap().matches(&titled));
        assert!("title=".parse::<Matching>().unwrap().matches(&event(
            r#"{"v":1,"boot":"b","seq":7,"time":"t","kind":"terminal.title","terminal":"a1","title":""}"#
        )));
        for bad in ["status", "=0", "!=0", "Status=0", "a b=1"] {
            assert!(bad.parse::<Matching>().is_err(), "{bad}");
        }
        // heartbeats come whatever's asked, and other workspaces' events don't
        let beat = event(r#"{"v":1,"boot":"b","seq":5,"time":"t","kind":"heartbeat"}"#);
        let pane3 = ["pane=3".parse::<Matching>().unwrap()];
        assert!(wanted(&beat, Some("other"), &pane3));
        assert!(!wanted(&finished, Some("other"), &[]) && wanted(&finished, Some("app1"), &[]));
        assert!(!wanted(&finished, None, &pane3));
    }

    #[test]
    fn a_program_that_ended_exits_as_a_shell_says() {
        let event = |json: &str| serde_json::from_str::<Event>(json).unwrap();
        let failed =
            event(r#"{"v":1,"boot":"b","seq":3,"time":"t","kind":"terminal.exited","terminal":"a1","status":2}"#);
        assert_eq!(exited_as(&failed), ExitCode::from(2));
        let killed = event(
            r#"{"v":1,"boot":"b","seq":4,"time":"t","kind":"terminal.exited","terminal":"a1","status":143,"signal":15}"#,
        );
        assert_eq!(exited_as(&killed), ExitCode::from(143));
    }
}
