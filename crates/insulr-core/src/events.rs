//! Events: what insulrd says happened, as it happens. `insulr event list`
//! prints each as a line of JSON, and scripts depend on the names and
//! fields here, so they only grow, and [`VERSION`] says which format a line
//! has.
//!
//! insulrd numbers the events from when it started and keeps the last few
//! thousand. A reader that says where it had got to ([`Cursor`]) gets what
//! it missed since, or is told [`MISSED`] when that's gone.

use std::fmt;
use std::str::FromStr;

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

/// The format's version, `v` in every event.
pub const VERSION: u32 = 1;

pub const WORKSPACE_CREATED: &str = "workspace.created";
pub const WORKSPACE_DELETED: &str = "workspace.deleted";
/// What `insulr workspace list` says of a workspace changed. One that got
/// another name or profile has the key it had as `renamed_from`.
pub const WORKSPACE_CHANGED: &str = "workspace.changed";
/// With `pid` and the `directory` it started in.
pub const TERMINAL_OPENED: &str = "terminal.opened";
/// With `status`, as a shell gives it: the exit status, or 128 and the
/// signal that ended it, which is then `signal` too.
pub const TERMINAL_EXITED: &str = "terminal.exited";
/// With `title`, once it has stayed the same for a moment.
pub const TERMINAL_TITLE: &str = "terminal.title";
/// With the `directory` its shell says it's in (OSC 7), and the `host`
/// that's on when the shell names one.
pub const TERMINAL_DIRECTORY: &str = "terminal.directory";
/// What a program asked to have said (OSC 9, 99 and 777): its `body`, and
/// its `title` when it has one.
pub const TERMINAL_NOTIFICATION: &str = "terminal.notification";
pub const TERMINAL_BELL: &str = "terminal.bell";
/// What an agent in it says it's doing changed (see `crate::agents`): its
/// `state`, and what else it said, as `insulr terminal list --json` has it.
/// A `state` of `none` means it stopped saying.
pub const TERMINAL_STATE: &str = "terminal.state";
/// Its program started or stopped reading a line without showing what's
/// typed, as a password prompt does: `hidden_input`, true or false. It
/// starts once the terminal has shown nothing new for a second.
pub const TERMINAL_HIDDEN_INPUT: &str = "terminal.hidden_input";
/// How far its program says it is (OSC 9;4) changed: its `state`, and
/// `progress` in percent when it says. At most one a second, the latest.
pub const TERMINAL_PROGRESS: &str = "terminal.progress";
/// With `pane`, its number in the app (`INSULR_PANE`), and `pane_kind`.
pub const PANE_OPENED: &str = "pane.opened";
pub const PANE_CLOSED: &str = "pane.closed";
/// Another pane is the one in use: the active pane of the window in use,
/// with the `window` and `tab` it's in.
pub const PANE_FOCUSED: &str = "pane.focused";
/// With the `name` it was given, which is left out when its name went.
pub const PANE_RENAMED: &str = "pane.renamed";
/// With the `color` it was given, an accent's name or `#rrggbb`, which is
/// left out when its color went.
pub const PANE_COLORED: &str = "pane.colored";
/// The program in an application pane asks for attention.
pub const PANE_ATTENTION: &str = "pane.attention";
/// With `tab`, its number in the app.
pub const TAB_OPENED: &str = "tab.opened";
pub const TAB_CLOSED: &str = "tab.closed";
/// With the `name` it was given, which is left out when its name went.
pub const TAB_RENAMED: &str = "tab.renamed";
/// With the `color` it was given, as `pane.colored` has it.
pub const TAB_COLORED: &str = "tab.colored";
/// Its panes were split, moved, stacked, resized, maximized or closed:
/// with the numbers of its `panes` in reading order.
pub const TAB_ARRANGED: &str = "tab.arranged";
/// With `window`, its number in the app, and its `profile`.
pub const WINDOW_OPENED: &str = "window.opened";
pub const WINDOW_CLOSED: &str = "window.closed";
/// It shows another workspace, or the Host view, or another profile's.
pub const WINDOW_CHANGED: &str = "window.changed";
/// A command ended at the prompt of a terminal's shell: the `command` when
/// that's known, its exit `status` when the shell said, and its `duration`
/// in seconds.
pub const COMMAND_FINISHED: &str = "command.finished";
/// With the trigger's `pattern` and `action`, and not what it matched.
pub const TRIGGER_MATCHED: &str = "trigger.matched";
/// The connection of a pane dropped, and is made again by itself: with the
/// `connection`'s name and `why`, as ssh said it.
pub const CONNECTION_DROPPED: &str = "connection.dropped";
/// It's back, `duration` seconds after it dropped.
pub const CONNECTION_BACK: &str = "connection.back";
/// It isn't made again by itself any more, `duration` seconds after it
/// dropped: someone stopped it, or its login needs someone.
pub const CONNECTION_STOPPED: &str = "connection.stopped";
/// A notification of the app's, on the desktop or as a toast in the
/// window in use, with its `title` and `body`.
pub const NOTIFICATION_SENT: &str = "notification.sent";

/// About the stream itself, and so with no number of its own: `seq` is the
/// last event's. One comes as following starts and every 15 seconds, so a
/// quiet stream can be told from a dead one.
pub const HEARTBEAT: &str = "heartbeat";
/// Events were lost: the reader fell too far behind, or asked for what
/// came after an event that insulrd no longer keeps or never had. With the
/// `workspaces` and `terminals` there are now, to start again from.
pub const MISSED: &str = "missed";

/// What every event has, which no kind's own fields are called.
pub const ENVELOPE: [&str; 7] = ["v", "boot", "seq", "time", "kind", "terminal", "workspace"];

/// The kinds insulrd tells of itself.
pub const DAEMON_KINDS: [&str; 13] = [
    WORKSPACE_CREATED,
    WORKSPACE_DELETED,
    WORKSPACE_CHANGED,
    TERMINAL_OPENED,
    TERMINAL_EXITED,
    TERMINAL_TITLE,
    TERMINAL_DIRECTORY,
    TERMINAL_NOTIFICATION,
    TERMINAL_BELL,
    TERMINAL_STATE,
    TERMINAL_HIDDEN_INPUT,
    TERMINAL_PROGRESS,
    COMMAND_FINISHED,
];

/// The kinds the app tells insulrd of ([`crate::api::Request::Emit`]),
/// since only it knows them.
pub const APP_KINDS: [&str; 19] = [
    PANE_OPENED,
    PANE_CLOSED,
    PANE_FOCUSED,
    PANE_RENAMED,
    PANE_COLORED,
    PANE_ATTENTION,
    TAB_OPENED,
    TAB_CLOSED,
    TAB_RENAMED,
    TAB_COLORED,
    TAB_ARRANGED,
    WINDOW_OPENED,
    WINDOW_CLOSED,
    WINDOW_CHANGED,
    TRIGGER_MATCHED,
    CONNECTION_DROPPED,
    CONNECTION_BACK,
    CONNECTION_STOPPED,
    NOTIFICATION_SENT,
];

/// The kinds a reader can ask for.
pub fn kinds() -> impl Iterator<Item = &'static str> {
    DAEMON_KINDS.iter().chain(&APP_KINDS).copied()
}

/// The kind called `name`, if there's one a reader can ask for.
pub fn kind(name: &str) -> Option<&'static str> {
    kinds().find(|kind| *kind == name)
}

/// The kind called `name`, if it's one the app tells of.
pub fn app_kind(name: &str) -> Option<&'static str> {
    APP_KINDS.iter().copied().find(|kind| *kind == name)
}

/// One event, as a line of `insulr event list --json` has it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Event {
    pub v: u32,
    /// Which run of insulrd numbered it.
    pub boot: String,
    /// Its number in that run, from 1.
    pub seq: u64,
    /// When, as `2026-11-15T03:10:22Z`.
    pub time: String,
    pub kind: String,
    /// The terminal it's about, as `insulr terminal list` names it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub terminal: Option<String>,
    /// The workspace it's about, or that its terminal or pane is in.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workspace: Option<String>,
    /// What else its kind says.
    #[serde(flatten)]
    pub fields: Map<String, Value>,
}

impl Event {
    /// Where a reader that has had this event has got to.
    pub fn cursor(&self) -> Cursor {
        Cursor { boot: self.boot.clone(), seq: self.seq }
    }
}

/// A list as `--cursor` prints it: an object with the `cursor` to follow
/// events from, taken before the list was, and the list under `name`.
/// Without a cursor, the list alone.
pub fn listed_after(cursor: Option<&str>, name: &str, list: Value) -> Value {
    match cursor {
        Some(cursor) => {
            let mut listed = Map::new();
            listed.insert("cursor".into(), Value::from(cursor));
            listed.insert(name.into(), list);
            Value::Object(listed)
        }
        None => list,
    }
}

/// How far a reader has got: the event numbered `seq` by the insulrd that
/// was `boot`. Written `BOOT:SEQ`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Cursor {
    pub boot: String,
    pub seq: u64,
}

impl fmt::Display for Cursor {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}:{}", self.boot, self.seq)
    }
}

impl FromStr for Cursor {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        let wrong = || format!("{s:?} isn't BOOT:SEQ, an event's boot and seq");
        let (boot, seq) = s.rsplit_once(':').ok_or_else(wrong)?;
        if boot.is_empty() {
            return Err(wrong());
        }
        Ok(Cursor { boot: boot.to_string(), seq: seq.parse().map_err(|_| wrong())? })
    }
}

/// Which events a connection asks for ([`crate::api::Request::Subscribe`]).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Follow {
    /// Only events of these kinds; of every kind when there are none.
    #[serde(default)]
    pub kinds: Vec<String>,
    /// Start with what insulrd keeps from after this one.
    #[serde(default)]
    pub after: Option<Cursor>,
    /// Without `after`: start with every event insulrd keeps, not with the
    /// next to happen.
    #[serde(default)]
    pub kept: bool,
    /// Carry on with events as they happen. Without it, insulrd closes the
    /// connection after those it keeps.
    #[serde(default)]
    pub follow: bool,
}

/// An event as the app tells insulrd of it, which numbers and times it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Told {
    pub kind: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub terminal: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workspace: Option<String>,
    #[serde(default)]
    pub fields: Map<String, Value>,
}

/// `seconds` since 1970 as an event's `time`, in UTC.
pub fn time(seconds: u64) -> String {
    let (days, rest) = (seconds / 86_400, seconds % 86_400);
    // Days to a date, counting years from March so that a leap day ends
    // one: 146,097 days are 400 years.
    let days = days + 719_468;
    let (era, day_of_era) = (days / 146_097, days % 146_097);
    let year_of_era = (day_of_era - day_of_era / 1460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let from_march = (5 * day_of_year + 2) / 153;
    let day = day_of_year - (153 * from_march + 2) / 5 + 1;
    let month = if from_march < 10 { from_march + 3 } else { from_march - 9 };
    let year = year_of_era + era * 400 + u64::from(month <= 2);
    format!("{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}Z", rest / 3600, rest / 60 % 60, rest % 60)
}

/// An event's `time`, as [`time`] writes it, in seconds since 1970.
pub fn seconds(time: &str) -> Option<u64> {
    let b = time.as_bytes();
    let marks = [(4, b'-'), (7, b'-'), (10, b'T'), (13, b':'), (16, b':'), (19, b'Z')];
    if b.len() != 20 || marks.iter().any(|(at, mark)| b[*at] != *mark) {
        return None;
    }
    let number = |from: usize, to: usize| -> Option<u64> {
        let digits = time.get(from..to)?;
        digits.bytes().all(|d| d.is_ascii_digit()).then(|| digits.parse().ok())?
    };
    let (year, month, day) = (number(0, 4)?, number(5, 7)?, number(8, 10)?);
    let (hour, minute, second) = (number(11, 13)?, number(14, 16)?, number(17, 19)?);
    if year < 1970 || !(1..=12).contains(&month) || !(1..=31).contains(&day) || hour > 23 || minute > 59 || second > 60
    {
        return None;
    }
    // As `time` counts, from March.
    let year = year - u64::from(month <= 2);
    let (era, year_of_era) = (year / 400, year % 400);
    let from_march = if month > 2 { month - 3 } else { month + 9 };
    let day_of_year = (153 * from_march + 2) / 5 + day - 1;
    let day_of_era = year_of_era * 365 + year_of_era / 4 - year_of_era / 100 + day_of_year;
    let days = (era * 146_097 + day_of_era).checked_sub(719_468)?;
    Some(days * 86_400 + hour * 3600 + minute * 60 + second)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn events_are_flat_lines_of_json() {
        let line = r#"{"v":1,"boot":"6f1c","seq":412,"time":"2026-11-15T03:10:22Z","kind":"terminal.exited","terminal":"9a3f","workspace":"app1","status":0}"#;
        let event: Event = serde_json::from_str(line).unwrap();
        assert_eq!(event.kind, TERMINAL_EXITED);
        assert_eq!(event.fields.get("status"), Some(&Value::from(0)));
        assert_eq!(event.cursor().to_string(), "6f1c:412");
        assert_eq!(serde_json::to_string(&event).unwrap(), line);
        // what a later version adds comes through one that doesn't know it
        let later = r#"{"v":2,"boot":"b","seq":1,"time":"t","kind":"pane.moved","pane":3,"to":{"tab":2}}"#;
        assert_eq!(serde_json::to_string(&serde_json::from_str::<Event>(later).unwrap()).unwrap(), later);
    }

    #[test]
    fn cursors_are_a_boot_and_a_number() {
        let cursor = Cursor { boot: "6f1c".into(), seq: 412 };
        assert_eq!("6f1c:412".parse(), Ok(cursor));
        for bad in ["", "6f1c", ":3", "6f1c:", "6f1c:x", "6f1c:-1"] {
            assert!(bad.parse::<Cursor>().is_err(), "{bad:?}");
        }
    }

    #[test]
    fn kinds_have_one_teller() {
        assert_eq!(kind("terminal.exited"), Some(TERMINAL_EXITED));
        assert_eq!(kind("pane.opened"), Some(PANE_OPENED));
        assert_eq!(app_kind("terminal.exited"), None);
        for stream in [HEARTBEAT, MISSED, "terminal", ""] {
            assert_eq!(kind(stream), None);
        }
    }

    #[test]
    fn times_are_utc() {
        assert_eq!(time(0), "1970-01-01T00:00:00Z");
        assert_eq!(time(951_782_400), "2000-02-29T00:00:00Z");
        assert_eq!(time(1_794_712_222), "2026-11-15T03:10:22Z");
        assert_eq!(time(4_107_542_399), "2100-02-28T23:59:59Z");
        assert_eq!(time(4_107_542_400), "2100-03-01T00:00:00Z");
    }

    #[test]
    fn times_read_back() {
        for seconds_then in [0, 951_782_400, 951_868_799, 1_794_712_222, 4_107_542_399, 4_107_542_400] {
            assert_eq!(seconds(&time(seconds_then)), Some(seconds_then), "{}", time(seconds_then));
        }
        for bad in ["", "2026-11-15 03:10:22Z", "2026-11-15T03:10:22", "2026-13-01T00:00:00Z", "1969-12-31T23:59:59Z"] {
            assert_eq!(seconds(bad), None, "{bad:?}");
        }
        assert_eq!(seconds("2026-11-15T+3:10:22Z"), None);
    }
}
