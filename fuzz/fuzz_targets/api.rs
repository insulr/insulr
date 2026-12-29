#![no_main]

//! The lines of JSON that cross insulrd's control socket, each way, read
//! as what they might be. What's read must be written as something that
//! reads back the same. Then what the lines carry that's parsed again: the
//! versions compared, agents' reports, the keys a request names, event
//! cursors and times.

use std::fmt::Debug;
use std::str::FromStr;

use insulr_core::agents::{self, Report};
use insulr_core::api::{self, Answered, Reply, Request, Said, Status};
use insulr_core::asked::{self, Asked, Caller};
use insulr_core::events::{self, Cursor, Event, Follow, Told};
use insulr_core::{keys, terminals};
use libfuzzer_sys::fuzz_target;
use serde::Serialize;
use serde::de::DeserializeOwned;

/// `line` read as a `T`, when it is one, written again and read back.
fn again<T: Serialize + DeserializeOwned + Debug>(line: &str) -> Option<T> {
    let read: T = serde_json::from_str(line).ok()?;
    let Ok(written) = serde_json::to_string(&read) else { return Some(read) };
    assert!(!written.contains('\n'), "{written}");
    let back: T = serde_json::from_str(&written).unwrap_or_else(|e| panic!("{written} doesn't read back: {e}"));
    assert_eq!(serde_json::to_string(&back).unwrap(), written, "{read:?} and {back:?}");
    Some(read)
}

fn versions(a: &str, b: &str) {
    let (ab, ba) = (api::compare_versions(a, b), api::compare_versions(b, a));
    assert_eq!(ab, ba.reverse(), "{a:?} against {b:?}");
    assert!(api::compare_versions(a, a).is_eq(), "{a:?}");
    let _ = api::too_old(a, b);
}

fn report(data: &[u8]) {
    let Some(report) = Report::parse(data) else { return };
    let written = report.to_data();
    let back = Report::parse(written.as_bytes()).unwrap_or_else(|| panic!("{written:?} doesn't read back"));
    assert_eq!(back, report);
}

fn key(written: &str) {
    if let Ok(key) = keys::parse(written) {
        for kitty in [0, 1, 31] {
            for cursor in [false, true] {
                let _ = keys::encode(key, keys::Modes { cursor, kitty });
            }
        }
    }
}

fn time(text: &str) {
    if let Some(seconds) = events::seconds(text) {
        let time = events::time(seconds);
        assert_eq!(events::seconds(&time), Some(seconds), "{text:?} and {time:?}");
    }
    let mut first = [0u8; 8];
    let n = text.len().min(8);
    first[..n].copy_from_slice(&text.as_bytes()[..n]);
    let seconds = u64::from_le_bytes(first);
    let time = events::time(seconds);
    if time.len() == 20 {
        assert_eq!(events::seconds(&time), Some(seconds), "{time:?}");
    }
}

fuzz_target!(|data: &[u8]| {
    report(data);
    let text = String::from_utf8_lossy(data);
    for line in text.lines() {
        if let Some(request) = again::<Request>(line) {
            match request {
                Request::Report { data, .. } => report(data.as_bytes()),
                Request::Keys { keys, .. } => keys.iter().for_each(|written| key(written)),
                _ => {}
            }
        }
        if let Some(reply) = again::<Reply>(line) {
            match reply {
                Reply::Hello { version, requests, .. } => {
                    versions(&version, env!("CARGO_PKG_VERSION"));
                    let _ = api::unknown_to(&requests);
                }
                Reply::Error { message, code } => {
                    let refused = api::Refused::read(code, message);
                    let _ = refused.to_string();
                }
                Reply::Status(status) => {
                    for workspace in &status.unreadable {
                        assert!(status.unreadable_said(workspace).is_some());
                    }
                    for profile in &status.profiles {
                        let _ = status.profile_name(&profile.id);
                    }
                }
                Reply::Terminals { terminals } => {
                    for info in terminals {
                        let _ = terminals::valid_id(&info.id);
                    }
                }
                Reply::Process(process) => {
                    let _ = (process.busy_with(), process.name());
                }
                _ => {}
            }
        }
        again::<Event>(line);
        again::<Told>(line);
        again::<Follow>(line);
        again::<Said>(line);
        again::<Answered>(line);
        again::<Status>(line);
        again::<terminals::Info>(line);
        again::<terminals::Sizing>(line);
        again::<Asked>(line);
        again::<Caller>(line);
        let _ = asked::labels_of_line(line);
        let _ = asked::app_id_is_valid(line);
        if let Ok(cursor) = Cursor::from_str(line) {
            assert_eq!(Cursor::from_str(&cursor.to_string()), Ok(cursor));
        }
        if let Some((a, b)) = line.split_once(' ') {
            versions(a, b);
        }
        key(line);
        time(line);
        let _ = agents::one_line(line, 200);
        let _ = terminals::command_name(line);
    }
});
