//! The events insulrd tells of (see `insulr_core::events`): numbered as
//! they happen, and the last few thousand kept, each as the line that
//! carries it to a connection.
//!
//! Telling of one never waits on who reads them. A connection reads from
//! what's kept at its own pace, and one that falls further behind than
//! what's kept is told it missed some.

use std::collections::VecDeque;
use std::sync::{Arc, Mutex};

use insulr_core::api::Reply;
use insulr_core::events::{self, Event};
use insulr_core::terminals;
use serde_json::{Map, Value};
use tokio::sync::watch;

use crate::state::Locked;

/// How many events are kept for connections to read, and to come back for.
const KEPT: usize = 4096;
/// The longest a line of text in an event is, in bytes: a title, a
/// directory or what a notification says.
pub const LONGEST_TEXT: usize = 4096;

pub struct Log {
    boot: String,
    kept: Mutex<Kept>,
    /// The number of the last event, for those waiting for the next.
    last: watch::Sender<u64>,
}

struct Kept {
    /// The number of the last event.
    seq: u64,
    events: VecDeque<Entry>,
}

/// An event as it's kept.
#[derive(Clone)]
pub struct Entry {
    pub seq: u64,
    pub kind: &'static str,
    /// The line that carries it to a connection.
    pub line: Arc<[u8]>,
}

impl Log {
    pub fn new() -> Arc<Log> {
        let (last, _) = watch::channel(0);
        Arc::new(Log { boot: terminals::new_id(), kept: Mutex::new(Kept { seq: 0, events: VecDeque::new() }), last })
    }

    /// What tells this run of insulrd's events from another's.
    pub fn boot(&self) -> &str {
        &self.boot
    }

    /// Numbers and keeps an event of `kind`, about `terminal` and
    /// `workspace` when it's about one, with the `fields` of a JSON object.
    pub fn tell(&self, kind: &'static str, terminal: Option<&str>, workspace: Option<&str>, fields: Value) {
        let mut fields = match fields {
            Value::Object(fields) => fields,
            _ => Map::new(),
        };
        // An event says each of these once.
        for name in events::ENVELOPE {
            fields.remove(name);
        }
        let mut kept = self.kept.locked();
        let seq = kept.seq + 1;
        let Some(line) = self.line(kind, seq, terminal, workspace, fields) else { return };
        kept.seq = seq;
        if kept.events.len() >= KEPT {
            kept.events.pop_front();
        }
        kept.events.push_back(Entry { seq, kind, line });
        drop(kept);
        self.last.send_replace(seq);
    }

    /// The line that carries an event to a connection. One about the
    /// stream (a heartbeat, or what was missed) has the number of the last
    /// event the connection had.
    pub fn line(
        &self,
        kind: &str,
        seq: u64,
        terminal: Option<&str>,
        workspace: Option<&str>,
        fields: Map<String, Value>,
    ) -> Option<Arc<[u8]>> {
        let event = Event {
            v: events::VERSION,
            boot: self.boot.clone(),
            seq,
            time: events::time(now()),
            kind: kind.to_string(),
            terminal: terminal.map(str::to_string),
            workspace: workspace.map(str::to_string),
            fields,
        };
        let mut line = serde_json::to_vec(&Reply::Event { event }).ok()?;
        line.push(b'\n');
        Some(line.into())
    }

    /// The number of the last event.
    pub fn last(&self) -> u64 {
        self.kept.locked().seq
    }

    /// The number of the event before the oldest one kept.
    pub fn before_kept(&self) -> u64 {
        let kept = self.kept.locked();
        kept.events.front().map_or(kept.seq, |oldest| oldest.seq - 1)
    }

    /// The events after number `seq`, oldest first, or `None` when some of
    /// them are no longer kept, or never were.
    pub fn since(&self, seq: u64) -> Option<Vec<Entry>> {
        let kept = self.kept.locked();
        let before = kept.events.front().map_or(kept.seq, |oldest| oldest.seq - 1);
        if seq < before || seq > kept.seq {
            return None;
        }
        Some(kept.events.iter().skip((seq - before) as usize).cloned().collect())
    }

    /// Whether every event after number `seq` is kept, for `since` to give.
    pub fn keeps_since(&self, seq: u64) -> bool {
        let kept = self.kept.locked();
        seq <= kept.seq && seq >= kept.events.front().map_or(kept.seq, |oldest| oldest.seq - 1)
    }

    /// Changes when there's an event to read.
    pub fn watch(&self) -> watch::Receiver<u64> {
        self.last.subscribe()
    }
}

/// `text` as an event carries it: on one line, and no longer than
/// `LONGEST_TEXT`.
pub fn text(text: &str) -> String {
    let mut end = text.len().min(LONGEST_TEXT);
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    text[..end].chars().filter(|c| !c.is_control()).collect()
}

/// Seconds since 1970.
fn now() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_secs()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn event(entry: &Entry) -> Event {
        match serde_json::from_slice(&entry.line).unwrap() {
            Reply::Event { event } => event,
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn events_are_numbered_from_one() {
        let log = Log::new();
        assert_eq!((log.last(), log.before_kept()), (0, 0));
        assert!(log.since(0).unwrap().is_empty());
        log.tell(events::TERMINAL_EXITED, Some("9a3f"), Some("app1"), json!({"status": 0}));
        log.tell(events::WORKSPACE_CREATED, None, Some("app2"), Value::Null);
        let kept = log.since(0).unwrap();
        assert_eq!(
            kept.iter().map(|e| (e.seq, e.kind)).collect::<Vec<_>>(),
            [(1, events::TERMINAL_EXITED), (2, events::WORKSPACE_CREATED)]
        );
        let first = event(&kept[0]);
        assert_eq!((first.v, first.seq, first.boot.as_str()), (1, 1, log.boot()));
        assert_eq!((first.terminal.as_deref(), first.workspace.as_deref()), (Some("9a3f"), Some("app1")));
        assert_eq!(first.fields.get("status"), Some(&json!(0)));
        assert!(kept[0].line.ends_with(b"\n") && !kept[0].line[..kept[0].line.len() - 1].contains(&b'\n'));
        assert_eq!(log.since(1).unwrap().len(), 1);
        // a field can't say again what every event says
        log.tell(events::PANE_OPENED, None, None, json!({"seq": 9, "kind": "x", "pane": 4}));
        let third = event(&log.since(2).unwrap()[0]);
        assert_eq!((third.seq, third.kind.as_str()), (3, events::PANE_OPENED));
        assert_eq!(third.fields, json!({"pane": 4}).as_object().unwrap().clone());
        assert!(log.since(3).unwrap().is_empty());
        // one that hasn't happened
        assert!(log.since(4).is_none());
        assert_ne!(Log::new().boot(), log.boot());
    }

    #[test]
    fn only_the_last_are_kept() {
        let log = Log::new();
        for _ in 0..KEPT + 10 {
            log.tell(events::TERMINAL_BELL, Some("a1"), None, Value::Null);
        }
        assert_eq!(log.last(), KEPT as u64 + 10);
        assert_eq!(log.before_kept(), 10);
        assert!(log.since(9).is_none());
        assert!(!log.keeps_since(9) && log.keeps_since(10) && !log.keeps_since(KEPT as u64 + 11));
        let kept = log.since(10).unwrap();
        assert_eq!((kept.len(), kept[0].seq), (KEPT, 11));
        assert_eq!(log.since(KEPT as u64 + 8).unwrap().len(), 2);
    }

    #[test]
    fn readers_are_woken() {
        let log = Log::new();
        let mut watch = log.watch();
        assert!(!watch.has_changed().unwrap());
        log.tell(events::TERMINAL_BELL, Some("a1"), None, Value::Null);
        assert!(watch.has_changed().unwrap());
        assert_eq!(*watch.borrow_and_update(), 1);
    }

    #[test]
    fn text_is_a_line_of_no_great_length() {
        assert_eq!(text("a\x1b[1mb\nc"), "a[1mbc");
        let long = "é".repeat(LONGEST_TEXT);
        let cut = text(&long);
        assert_eq!(cut.len(), LONGEST_TEXT);
        assert!(long.starts_with(&cut));
    }
}
