//! What an AI agent running in a terminal says it's doing: working,
//! waiting on a person, or done. It says so with OSC 7501, which other
//! terminals read too:
//!
//! ```text
//! ESC ] 7501 ; state=working|blocked|done|idle|error|clear
//!            : kind=permission|question|auth : app=claude-code
//!            : id=… : progress=N : title=<base64> : msg=<base64> ESC \
//! ```
//!
//! or through `insulr agent state`, which an agent's hooks run. A program asks
//! with `ESC ] 7501 ; ?` whether its terminal reads them, and insulrd
//! answers ([`ANSWER`]). Claude Code reports only once it's answered.

use serde::{Deserialize, Serialize};

/// What insulrd answers `ESC ] 7501 ; ?` with, after `7501;`: a program
/// takes an answer that starts with `?` to mean its reports are read, and
/// the states and kinds after it to be those read.
pub const ANSWER: &str = "?:states=idle,working,done,blocked,error:kinds=permission,question,auth";

/// The longest a report is, in bytes, from `ESC ] 7501 ;` to its end, and
/// its title and message once decoded. A report past any of them is
/// dropped whole.
pub const LONGEST_REPORT: usize = 4096;
pub const LONGEST_TITLE: usize = 192;
pub const LONGEST_MESSAGE: usize = 2048;
/// What a report's title and message can be in base64, which is checked
/// before they're decoded.
const LONGEST_TITLE_SENT: usize = 256;
const LONGEST_MESSAGE_SENT: usize = 2732;
/// The longest a key and a program's name are.
const LONGEST_KEY: usize = 16;
const LONGEST_APP: usize = 32;
/// The longest an id is, and each of its parts, and how many parts.
const LONGEST_ID: usize = 128;
const LONGEST_ID_PART: usize = 32;
const ID_PARTS: usize = 8;

/// The states a pane can show, the one that most needs a person first.
pub const BLOCKED: &str = "blocked";
pub const ERROR: &str = "error";
pub const DONE: &str = "done";
pub const WORKING: &str = "working";
pub const IDLE: &str = "idle";
pub const STATES: [&str; 5] = [BLOCKED, ERROR, DONE, WORKING, IDLE];

/// What a blocked agent waits for.
pub const KINDS: [&str; 3] = ["permission", "question", "auth"];

/// How much `state` needs a person, 0 the most: its place in [`STATES`].
/// One that isn't a state comes last.
pub fn rank(state: &str) -> usize {
    STATES.iter().position(|s| *s == state).unwrap_or(STATES.len())
}

/// What an agent last said, as insulrd keeps it for its terminal and
/// `insulr terminal list` and events show it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentState {
    /// One of [`STATES`]. An agent that said it's done is `done` until its
    /// pane is looked at, and `idle` after.
    pub state: String,
    /// What a blocked agent waits for: permission, question or auth. A
    /// report calls it `kind`, which events call what they are.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub waiting_for: Option<String>,
    /// The program, as it names itself, such as `claude-code`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub app: Option<String>,
    /// What it calls what it's doing.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    /// What it said last: what it's doing, what it asks, or its answer.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
    /// How far through it is, from 0 to 100.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub progress: Option<u8>,
    /// When it came to this state, in seconds since 1970.
    #[serde(default)]
    pub since: u64,
}

/// What a report says to do.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Said {
    /// It's in this state, one of `working`, `blocked`, `done`, `idle` and
    /// `error`.
    State(String),
    /// It has stopped saying: forget what it said.
    Clear,
}

/// One report, as OSC 7501 or `insulr agent state` gives it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Report {
    pub said: Said,
    pub kind: Option<String>,
    pub app: Option<String>,
    /// A sub-agent's, which has an id of its own. The pane shows the main
    /// agent's.
    pub id: Option<String>,
    pub progress: Option<u8>,
    pub title: Option<String>,
    pub message: Option<String>,
}

impl Report {
    /// Reads a report: what follows `7501;`, `key=value` pairs between
    /// colons. A pair that isn't one is passed over, and so is a key this
    /// doesn't know. `None` for a report with no state this knows, one
    /// with an id that isn't one, or a title or message that isn't one
    /// line of base64 text, and for one longer than its limits allow.
    pub fn parse(data: &[u8]) -> Option<Report> {
        // `ESC ] 7501 ;` before it and `ESC \` after.
        if data.len() + 9 > LONGEST_REPORT {
            return None;
        }
        let data = std::str::from_utf8(data).ok()?;
        let mut report =
            Report { said: Said::Clear, kind: None, app: None, id: None, progress: None, title: None, message: None };
        let mut state = None;
        let mut id = None;
        for pair in data.split(':') {
            let Some((key, value)) = pair.split_once('=') else { continue };
            let (key, value) = (key.trim(), value.trim());
            let valid_value = value.bytes().all(|b| b.is_ascii_alphanumeric() || b"_.,+/=-".contains(&b));
            if key.is_empty() || key.len() > LONGEST_KEY || !valid_value {
                continue;
            }
            match key {
                "state" => state = Some(value),
                "kind" => report.kind = KINDS.contains(&value).then(|| value.to_string()),
                "app" if value.len() > LONGEST_APP => return None,
                "app" => report.app = Some(value.to_string()).filter(|app| !app.is_empty() && is_name(app)),
                "id" => id = Some(value),
                "progress" => report.progress = value.parse::<u8>().ok().filter(|p| *p <= 100),
                "title" => report.title = Some(decoded(value, LONGEST_TITLE_SENT, LONGEST_TITLE)?),
                "msg" => report.message = Some(decoded(value, LONGEST_MESSAGE_SENT, LONGEST_MESSAGE)?),
                _ => {}
            }
        }
        report.said = match state? {
            "clear" => Said::Clear,
            state @ ("working" | "blocked" | "done" | "idle" | "error") => Said::State(state.to_string()),
            _ => return None,
        };
        // Taken as the main agent's, one that isn't an id would take its
        // place.
        if let Some(id) = id {
            if !valid_id(id) {
                return None;
            }
            report.id = Some(id.to_string());
        }
        report.title = report.title.filter(|title| !title.is_empty());
        report.message = report.message.filter(|message| !message.is_empty());
        Some(report)
    }

    /// The report as OSC 7501 carries it, after `7501;`.
    pub fn to_data(&self) -> String {
        let state = match &self.said {
            Said::State(state) => state.as_str(),
            Said::Clear => "clear",
        };
        let mut data = format!("state={state}");
        let mut add = |key: &str, value: &str| data.push_str(&format!(":{key}={value}"));
        if let Some(kind) = &self.kind {
            add("kind", kind);
        }
        if let Some(app) = &self.app {
            add("app", app);
        }
        if let Some(id) = &self.id {
            add("id", id);
        }
        if let Some(progress) = self.progress {
            add("progress", &progress.to_string());
        }
        if let Some(title) = &self.title {
            add("title", &encode(title.as_bytes()));
        }
        if let Some(message) = &self.message {
            add("msg", &encode(message.as_bytes()));
        }
        data
    }
}

/// Whether `value` is made of letters, digits and `-_.+`, as a program's
/// name and each part of an id are.
fn is_name(value: &str) -> bool {
    value.bytes().all(|b| b.is_ascii_alphanumeric() || b"-_.+".contains(&b))
}

/// Whether `id` is a sub-agent's id: up to 8 parts between slashes, each 1
/// to 32 letters, digits and `-_.+`, 128 bytes in all.
fn valid_id(id: &str) -> bool {
    id.len() <= LONGEST_ID
        && id.split('/').count() <= ID_PARTS
        && id.split('/').all(|part| (1..=LONGEST_ID_PART).contains(&part.len()) && is_name(part))
}

/// The text `value` stands for in base64: at most `sent` bytes of it, which
/// decode to at most `longest` bytes of UTF-8 on one line. `None` when it
/// isn't that, or holds a control character. Characters that would change
/// how the text around it shows go (see [`one_line`]).
fn decoded(value: &str, sent: usize, longest: usize) -> Option<String> {
    if value.len() > sent {
        return None;
    }
    let text = String::from_utf8(decode_all(value.as_bytes())?).ok()?;
    if text.len() > longest || text.chars().any(char::is_control) {
        return None;
    }
    Some(disarmed(&text).trim().to_string())
}

/// `text` as a report can carry it, for `insulr agent state`: on one line,
/// line breaks and tabs as spaces, without control characters or those
/// that change how the text around it shows, trimmed and cut to `longest`
/// bytes.
pub fn one_line(text: &str, longest: usize) -> Option<String> {
    let spaced: String =
        text.chars().map(|c| if c.is_whitespace() { ' ' } else { c }).filter(|c| !c.is_control()).collect();
    let mut out = String::new();
    for c in disarmed(&spaced).trim().chars() {
        if out.len() + c.len_utf8() > longest {
            break;
        }
        out.push(c);
    }
    let out = out.trim_end().to_string();
    Some(out).filter(|out| !out.is_empty())
}

/// `text` without the characters that would change the direction of the
/// text around it, hide in it or break its line (see `misleads`). What a
/// terminal's program says goes through it wherever Insulr shows it outside
/// the terminal.
pub fn disarmed(text: &str) -> String {
    text.chars().filter(|c| !misleads(*c)).collect()
}

/// Whether `c` changes the direction of the text around it, hides in it or
/// breaks its line: bidirectional embeddings, overrides, isolates and marks,
/// zero-width spaces, soft hyphens, line separators, and tags, which spell
/// out text that doesn't show. Joiners don't count, as emoji and some
/// scripts need them.
pub fn misleads(c: char) -> bool {
    matches!(
        c,
        '\u{00AD}'
            | '\u{061C}'
            | '\u{180E}'
            | '\u{200B}'
            | '\u{200E}'
            | '\u{200F}'
            | '\u{2028}'..='\u{202E}'
            | '\u{2060}'..='\u{206F}'
            | '\u{FEFF}'
            | '\u{FFF9}'..='\u{FFFB}'
            | '\u{E0000}'..='\u{E007F}'
    )
}

const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

/// `bytes` in base64, with padding.
pub fn encode(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let n = chunk.iter().enumerate().fold(0u32, |n, (i, b)| n | u32::from(*b) << (16 - 8 * i));
        for i in 0..4 {
            if i <= chunk.len() {
                out.push(ALPHABET[(n >> (18 - 6 * i) & 63) as usize] as char);
            } else {
                out.push('=');
            }
        }
    }
    out
}

/// The bytes `encoded` stands for in base64, standard or URL-safe, with
/// its padding or without. `None` when it isn't base64.
fn decode_all(encoded: &[u8]) -> Option<Vec<u8>> {
    let body = encoded.strip_suffix(b"==").or_else(|| encoded.strip_suffix(b"=")).unwrap_or(encoded);
    let sound = body.len() % 4 != 1
        && body.iter().all(|b| b.is_ascii_alphanumeric() || b"+/-_".contains(b))
        && (body.len() == encoded.len() || encoded.len().is_multiple_of(4));
    sound.then(|| decode(body))
}

/// The bytes `encoded` stands for in base64, standard or URL-safe, as far
/// as it's that.
pub fn decode(encoded: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(encoded.len() / 4 * 3);
    let (mut bits, mut count) = (0u32, 0);
    for byte in encoded {
        let value = match byte {
            b'A'..=b'Z' => byte - b'A',
            b'a'..=b'z' => byte - b'a' + 26,
            b'0'..=b'9' => byte - b'0' + 52,
            b'+' | b'-' => 62,
            b'/' | b'_' => 63,
            _ => break,
        };
        bits = bits << 6 | u32::from(value);
        count += 6;
        if count >= 8 {
            count -= 8;
            out.push((bits >> count) as u8);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_what_claude_code_sends() {
        let msg = encode("Reading src/main.rs".as_bytes());
        let data = format!("state=working:app=claude-code:progress=40:msg={msg}");
        let report = Report::parse(data.as_bytes()).unwrap();
        assert_eq!(report.said, Said::State("working".into()));
        assert_eq!((report.app.as_deref(), report.progress), (Some("claude-code"), Some(40)));
        assert_eq!(report.message.as_deref(), Some("Reading src/main.rs"));
        let blocked = Report::parse(b"state=blocked:app=claude-code:kind=permission").unwrap();
        assert_eq!((blocked.said, blocked.kind.as_deref()), (Said::State("blocked".into()), Some("permission")));
        assert_eq!(Report::parse(b"state=clear").unwrap().said, Said::Clear);
        assert_eq!(Report::parse(b"state=clear:id=a1").unwrap().id.as_deref(), Some("a1"));
    }

    #[test]
    fn what_it_doesnt_know_is_left_out() {
        for bad in [&b""[..], b"?", b"state=sleeping", b"kind=permission", b"\xff"] {
            assert_eq!(Report::parse(bad), None, "{bad:?}");
        }
        let odd = Report::parse(b"state=done:kind=coffee:app=a b:progress=400:extra=1:nonsense:=x").unwrap();
        assert_eq!((odd.said, odd.kind, odd.app, odd.progress), (Said::State("done".into()), None, None, None));
        assert_eq!(Report::parse(b"state=working:app=a/b:progress=-1").unwrap().app, None);
        assert_eq!(Report::parse(b" state = blocked : kind = auth ").unwrap().kind.as_deref(), Some("auth"));
        assert_eq!(Report::parse(b"state=done:progress=50").unwrap().progress, Some(50));
    }

    #[test]
    fn a_report_past_its_limits_or_with_control_characters_is_dropped() {
        assert_eq!(Report::parse(format!("state=done:x={}", "y".repeat(LONGEST_REPORT)).as_bytes()), None);
        assert_eq!(Report::parse(format!("state=done:app={}", "a".repeat(33)).as_bytes()), None);
        let title = |text: &str| format!("state=working:title={}", encode(text.as_bytes()));
        assert!(Report::parse(title(&"t".repeat(LONGEST_TITLE)).as_bytes()).is_some());
        assert_eq!(Report::parse(title(&"t".repeat(LONGEST_TITLE + 1)).as_bytes()), None);
        let message = |text: &[u8]| format!("state=error:msg={}", encode(text));
        for bad in [&b"line one\nline two"[..], b"tab\there", b"\x1b[31mred", b"\xc2\x9bC1", b"\xff not UTF-8"] {
            assert_eq!(Report::parse(message(bad).as_bytes()), None, "{bad:?}");
        }
        for bad in ["state=done:msg=Zm9v=", "state=done:msg=Z"] {
            assert_eq!(Report::parse(bad.as_bytes()), None, "{bad}");
        }
        // a pair that isn't one is passed over
        assert_eq!(Report::parse(b"state=done:msg=abc$").unwrap().message, None);
        assert_eq!(Report::parse(b"state=done:msg=Zm8").unwrap().message.as_deref(), Some("fo"));
        // what would turn the text around it about is taken out
        let turned = Report::parse(message("evil\u{202E}txt.exe\u{2066}".as_bytes()).as_bytes()).unwrap();
        assert_eq!(turned.message.as_deref(), Some("eviltxt.exe"));
    }

    #[test]
    fn ids_are_checked() {
        assert_eq!(Report::parse(b"state=working:id=build/test").unwrap().id.as_deref(), Some("build/test"));
        // and one that isn't changes nothing, not even the main agent's
        for bad in ["state=working:id=", "state=working:id=a//b", "state=working:id=/a", "state=done:id=a,b"] {
            assert_eq!(Report::parse(bad.as_bytes()), None, "{bad}");
        }
        assert_eq!(Report::parse(format!("state=done:id={}", "a".repeat(33)).as_bytes()), None);
        assert_eq!(Report::parse(format!("state=done:id={}", ["a"; 9].join("/")).as_bytes()), None);
    }

    #[test]
    fn what_hides_or_turns_text_goes() {
        assert_eq!(disarmed("a\u{202E}b\u{2066}c\u{200F}d\u{061C}e"), "abcde");
        assert_eq!(disarmed("pay\u{00AD}\u{200B}\u{2060}pal\u{FEFF}\u{2028}\u{180E}\u{FFF9}"), "paypal");
        // text spelled out in tags, which shows nowhere
        assert_eq!(disarmed("ok\u{E0072}\u{E006D}\u{E007F}"), "ok");
        // what a script or an emoji needs stays
        for whole in
            ["naïve שלום مرحبا", "\u{1F468}\u{200D}\u{1F469}\u{200D}\u{1F467}", "نمی\u{200C}خواهم", "❤\u{FE0F}"]
        {
            assert_eq!(disarmed(whole), whole);
        }
    }

    #[test]
    fn hooks_text_fits_on_one_line() {
        assert_eq!(one_line("  Done.\n\nAll\ttests\u{202E} pass\x07  ", 100).as_deref(), Some("Done.  All tests pass"));
        assert_eq!(one_line("ééé", 5).as_deref(), Some("éé"));
        assert_eq!(one_line(" \n ", 10), None);
    }

    #[test]
    fn reports_round_trip() {
        let report = Report {
            said: Said::State("blocked".into()),
            kind: Some("question".into()),
            app: Some("codex".into()),
            id: None,
            progress: Some(5),
            title: Some("Fix the build".into()),
            message: Some("Which branch? é".into()),
        };
        assert_eq!(Report::parse(report.to_data().as_bytes()), Some(report));
    }

    #[test]
    fn base64_both_ways() {
        for text in ["", "f", "fo", "foo", "foob", "fooba", "foobar"] {
            assert_eq!(decode(encode(text.as_bytes()).as_bytes()), text.as_bytes());
        }
        assert_eq!(encode(b"foobar"), "Zm9vYmFy");
        assert_eq!(encode(b"fo"), "Zm8=");
    }

    #[test]
    fn states_are_ranked() {
        assert!(rank("blocked") < rank("error") && rank("error") < rank("done") && rank("done") < rank("working"));
        assert!(rank("working") < rank("idle") && rank("idle") < rank("nonsense"));
    }
}
