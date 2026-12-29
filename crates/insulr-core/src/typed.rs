//! What of a terminal's input someone typed or pasted, and what the
//! terminal sent by itself: mouse and focus reports, and its answers to
//! what its program asked. Those are for that program alone, while what's
//! typed can go to the programs of other terminals too.

use std::collections::VecDeque;
use std::time::{Duration, Instant};

use crate::agents;
use crate::keys;

/// Starts and ends a bracketed paste.
const PASTE: &[u8] = b"\x1b[200~";
pub const PASTE_END: &[u8] = b"\x1b[201~";
/// No report is longer than this, but for the answers that are strings.
const LONGEST: usize = 64;

/// What starts and ends a file that Kitty sends its `ssh` and
/// `edit-in-kitty` as lines of text, and what the line between them starts
/// that is only a reason it can't.
const DATA: &[u8] = b"KITTY_DATA_START\n";
const DATA_END: &[u8] = b"KITTY_DATA_END";
/// The lines after `DATA` that a file follows, up to `DATA_END`.
const FILES: [&[u8]; 3] = [b"OK", b"UPDATE", b"DONE"];
/// What asks Kitty to type digits, which are in base64 up to the string's
/// end, as its `ssh` does to know that it has read all that was sent.
const ECHO: &[u8] = b"\x1bP@kitty-echo|";
/// Kitty takes no longer string.
const LONGEST_ECHO: usize = 256 * 1024;
/// The most digits that are waited for at once.
const MOST_ECHOES: usize = 4 * LONGEST_ECHO;
/// How long Kitty may take to type them.
const ECHO_WITHIN: Duration = Duration::from_secs(2);

/// Tells them apart in what one terminal sends, however it's cut up.
#[derive(Debug, Clone, Default)]
pub struct Typed {
    at: At,
    /// What it takes to know Kitty's answers that look like typing, when
    /// the terminal is Kitty.
    kitty: Option<Kitty>,
}

#[derive(Debug, Clone, Default)]
struct Kitty {
    /// What the program asks it for, as far as that came.
    asked: Vec<u8>,
    /// The digits it was asked to type and hasn't yet, and until when it
    /// may.
    echo: VecDeque<u8>,
    until: Option<Instant>,
}

#[derive(Debug, Clone, Default)]
enum At {
    #[default]
    Start,
    /// In an escape sequence, with what came of it.
    Sequence(Vec<u8>),
    /// In a bracketed paste, with how much of its end came last.
    Paste(usize),
    /// In an answer that's a string, up to BEL or ST, and whether an ESC
    /// came last.
    Answer(bool),
    /// In what may be the start of a file from Kitty.
    Data(Vec<u8>),
    /// In that file, with the line it's in, and whether that's one of the
    /// file's own.
    File(Vec<u8>, bool),
}

/// What an escape sequence is, as far as it came.
enum Is {
    /// Not known before more of it comes.
    Unsaid,
    Key,
    Paste,
    Report,
    /// The start of an answer that's a string.
    Answer,
}

impl Typed {
    /// For what Kitty sends, which answers some of what it's asked as if it
    /// were typed. That takes `shown` too.
    pub fn in_kitty() -> Typed {
        Typed { at: At::Start, kitty: Some(Kitty::default()) }
    }

    /// What was typed of `bytes`, which the terminal sent after what this
    /// was given before. A sequence that a part ends in the middle of
    /// comes with the next one. Keys come as a terminal sends them to a
    /// program that asked for no other way (see [`keys::plain`]).
    pub fn take(&mut self, bytes: &[u8]) -> Vec<u8> {
        let mut typed = Vec::with_capacity(bytes.len());
        for byte in bytes {
            self.next(*byte, &mut typed);
        }
        // Escape, and Alt with a key that also begins sequences; and typing
        // that begins as a file from Kitty does, which sends more at once.
        if let At::Sequence(held) | At::Data(held) = &mut self.at
            && held.len() <= if held[0] == 0x1b { 2 } else { 5 }
        {
            typed.append(held);
            self.at = At::Start;
        }
        typed
    }

    /// Whether what's typed so far ends inside a bracketed paste.
    pub fn in_paste(&self) -> bool {
        matches!(self.at, At::Paste(_))
    }

    /// Reads what the program writes to the terminal for what it asks Kitty
    /// to type.
    pub fn shown(&mut self, output: &[u8]) {
        if let Some(kitty) = &mut self.kitty {
            kitty.shown(output);
        }
    }

    fn next(&mut self, byte: u8, typed: &mut Vec<u8>) {
        match &mut self.at {
            At::Start if self.kitty.as_mut().is_some_and(|kitty| kitty.types(byte)) => {}
            At::Start if self.kitty.is_some() && matches!(byte, b'\n' | b'K') => self.at = At::Data(vec![byte]),
            At::Start if byte == 0x1b => self.at = At::Sequence(vec![byte]),
            At::Start => typed.push(byte),
            At::Sequence(sequence) if byte == 0x1b => {
                typed.append(sequence);
                sequence.push(byte);
            }
            At::Sequence(sequence) => {
                sequence.push(byte);
                match kind(sequence) {
                    Is::Unsaid => {}
                    Is::Key => {
                        typed.append(&mut keys::plain(sequence).unwrap_or_else(|| std::mem::take(sequence)));
                        self.at = At::Start;
                    }
                    Is::Paste => {
                        typed.append(sequence);
                        self.at = At::Paste(0);
                    }
                    Is::Report => self.at = At::Start,
                    Is::Answer => self.at = At::Answer(false),
                }
            }
            At::Paste(ended) => {
                typed.push(byte);
                *ended = match PASTE_END.get(*ended) == Some(&byte) {
                    true => *ended + 1,
                    false => (byte == PASTE_END[0]).into(),
                };
                if *ended == PASTE_END.len() {
                    self.at = At::Start;
                }
            }
            At::Answer(escape) => match (*escape, byte) {
                (true, b'\\') | (false, 0x07) => self.at = At::Start,
                (_, 0x1b) => *escape = true,
                // Not an answer after all, or one that was cut short.
                (true, _) => {
                    self.at = At::Sequence(vec![0x1b]);
                    self.next(byte, typed);
                }
                (false, ..0x20) => {
                    self.at = At::Start;
                    typed.push(byte);
                }
                (false, _) => {}
            },
            At::Data(held) => {
                held.push(byte);
                let line = held.strip_prefix(b"\n").unwrap_or(held);
                if line == DATA {
                    self.at = At::File(Vec::new(), false);
                } else if !DATA.starts_with(line) {
                    held.pop();
                    typed.append(held);
                    self.at = At::Start;
                    self.next(byte, typed);
                }
            }
            At::File(line, true) if byte == b'\n' && line == DATA_END => self.at = At::Start,
            At::File(line, own) if byte == b'\n' => match *own || FILES.contains(&line.as_slice()) {
                true => self.at = At::File(Vec::new(), true),
                false => self.at = At::Start,
            },
            At::File(line, _) if byte.is_ascii_alphanumeric() || b"+/=_ ".contains(&byte) => {
                if line.len() <= DATA_END.len() {
                    line.push(byte);
                }
            }
            // Its end never came.
            At::File(..) => {
                self.at = At::Start;
                self.next(byte, typed);
            }
        }
    }
}

impl Kitty {
    fn shown(&mut self, output: &[u8]) {
        let mut rest = output;
        while let Some(byte) = rest.first() {
            if self.asked.is_empty() {
                let Some(start) = rest.iter().position(|byte| *byte == ECHO[0]) else { return };
                rest = &rest[start + 1..];
                self.asked.push(ECHO[0]);
                continue;
            }
            rest = &rest[1..];
            let whole = self.asked.len() >= ECHO.len();
            if (!whole && *byte == ECHO[self.asked.len()]) || (whole && !byte.is_ascii_control()) {
                self.asked.push(*byte);
                if self.asked.len() <= LONGEST_ECHO {
                    continue;
                }
            } else if whole {
                let digits = agents::decode(&self.asked[ECHO.len()..]);
                if digits.iter().all(u8::is_ascii_digit) {
                    self.give_up_late();
                    if self.echo.len() + digits.len() <= MOST_ECHOES {
                        self.echo.extend(digits);
                    }
                    self.until = Some(Instant::now() + ECHO_WITHIN);
                }
            }
            self.asked.clear();
            if *byte == ECHO[0] {
                self.asked.push(ECHO[0]);
            }
        }
    }

    /// Whether `byte` is the next digit it was asked to type.
    fn types(&mut self, byte: u8) -> bool {
        self.give_up_late();
        self.echo.pop_front_if(|digit| *digit == byte).is_some()
    }

    /// Gives up the digits it didn't type in time.
    fn give_up_late(&mut self) {
        if !self.echo.is_empty() && self.until.is_none_or(|until| Instant::now() > until) {
            self.echo = VecDeque::new();
        }
    }
}

/// What `sequence` is, which begins with ESC and has at least one byte
/// more.
fn kind(sequence: &[u8]) -> Is {
    let (said, rest) = (sequence[1], &sequence[2..]);
    let Some(last) = rest.last() else {
        return if matches!(said, b'[' | b']' | b'P' | b'_') { Is::Unsaid } else { Is::Key };
    };
    match said {
        b'[' => match last {
            // A mouse report in X10's form: three bytes follow.
            _ if rest[0] == b'M' => {
                if rest.len() < 4 {
                    Is::Unsaid
                } else {
                    Is::Report
                }
            }
            0x20..=0x3f if sequence.len() < LONGEST => Is::Unsaid,
            0x40..=0x7e if sequence == PASTE => Is::Paste,
            0x40..=0x7e if is_report(&rest[..rest.len() - 1], *last) => Is::Report,
            _ => Is::Key,
        },
        // A string: a color, what's on the clipboard, the terminal's name, or
        // an answer to what a newer terminal can be asked. Alt with one of
        // these keys comes by itself.
        b']' | b'P' | b'_' if matches!(last, 0x20..=0x7e) => Is::Answer,
        _ => Is::Key,
    }
}

/// Whether a terminal sends CSI `params` `last` by itself: of the mouse and
/// focus, and answers of its kind, the cursor's position, modes, its
/// window, and the Kitty keyboard flags. F3 with modifiers is written as a
/// cursor near the start of the first line is, and taken for one.
fn is_report(params: &[u8], last: u8) -> bool {
    if params.iter().any(|b| matches!(b, b'<' | b'=' | b'>' | b'?' | 0x20..=0x2f)) {
        return true;
    }
    match last {
        b'I' | b'O' => params.is_empty(),
        b'M' | b'm' | b'R' | b'c' | b'n' | b't' | b'x' | b'y' => true,
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const KEYS: [&[u8]; 16] = [
        b"ls\r",
        b"\x03",
        b"\0",
        b"\x1b",
        b"\x1bx",
        b"\x1b\x1b[A",
        b"\x1b[",
        b"\x1b]",
        b"\x1bP",
        b"\x1bO",
        b"\x1b[A",
        b"\x1bOA",
        b"\x1b[1;5C",
        b"\x1b[3~",
        b"\x1b[Z",
        "h\u{e9}\u{1f600}".as_bytes(),
    ];

    const REPORTS: [&[u8]; 23] = [
        b"\x1b[I",
        b"\x1b[O",
        b"\x1b[<0;12;5M",
        b"\x1b[<0;12;5m",
        b"\x1b[M #!",
        b"\x1b[32;10;10M",
        b"\x1b[?62;22c",
        b"\x1b[>1;10;0c",
        b"\x1b[0n",
        b"\x1b[24;80R",
        b"\x1b[1;1R",
        b"\x1b[1;5R",
        b"\x1b[?1u",
        b"\x1b[?2004;1$y",
        b"\x1b[8;40;120t",
        b"\x1b]11;rgb:1e1e/1e1e/2e2e\x1b\\",
        b"\x1b]10;rgb:ffff/ffff/ffff\x07",
        b"\x1b]52;c;bHM=\x1b\\",
        b"\x1bP>|kitty(0.50.0)\x1b\\",
        b"\x1b_Gi=1;OK\x1b\\",
        b"\x1bP@kitty-cmd{\"ok\": false}\x1b\\",
        b"\x1b_25a1;r;cp=41;status=1;reason=malformed_payload\x1b\\",
        b"\x1b]unheard-of;ls\x07",
    ];

    fn typed(bytes: &[u8]) -> Vec<u8> {
        Typed::default().take(bytes)
    }

    #[test]
    fn keys_are_typed_and_reports_are_not() {
        for keys in KEYS {
            assert_eq!(typed(keys), keys, "{keys:?}");
        }
        for report in REPORTS {
            assert_eq!(typed(report), b"", "{report:?}");
            assert_eq!(typed(&[b"a", report, b"\x1b[A"].concat()), b"a\x1b[A", "{report:?}");
        }
        assert_eq!(typed(&REPORTS.concat()), b"");
    }

    #[test]
    fn what_is_pasted_is_typed_as_it_is() {
        let paste = [PASTE, b"\x1b[I one\r\x1b[24;80R\x1b[201\x1b[?1u", PASTE_END].concat();
        assert_eq!(typed(&[&paste, &b"\x1b[I"[..], b"x"].concat()), [&paste, &b"x"[..]].concat());
        // however it's cut up
        for size in 1..paste.len() {
            let mut all = Typed::default();
            let first = all.take(PASTE);
            let rest: Vec<u8> =
                paste[PASTE.len()..].chunks(size).chain([&b"\x1b[I"[..]]).flat_map(|part| all.take(part)).collect();
            assert_eq!([first, rest].concat(), paste, "{size}");
        }
    }

    #[test]
    fn a_report_can_come_in_parts() {
        for report in REPORTS {
            for cut in 3..report.len() {
                let mut all = Typed::default();
                assert_eq!(all.take(&report[..cut]), b"", "{report:?} at {cut}");
                assert_eq!(all.take(&report[cut..]), b"", "{report:?} at {cut}");
                assert_eq!(all.take(b"x"), b"x", "{report:?} at {cut}");
            }
        }
    }

    // What comes after an answer that never ends is still typed.
    #[test]
    fn an_answer_cut_short_ends_at_the_next_key() {
        let mut all = Typed::default();
        assert_eq!(all.take(b"\x1b]11;rgb:1e1e"), b"");
        assert_eq!(all.take(b"\rls\r"), b"\rls\r");
        assert_eq!(all.take(b"\x1bP>|kitty"), b"");
        assert_eq!(all.take(b"\x1b[A"), b"\x1b[A");
        assert_eq!(typed(&[0x1b, b'[', b'1', 0xff]), [0x1b, b'[', b'1', 0xff]);
        let long = [&b"\x1b["[..], &[b'1'; 200]].concat();
        assert_eq!(typed(&long), long);
    }

    // As Ghostty, Kitty and Alacritty send them to fish 4.
    #[test]
    fn keys_come_as_programs_that_asked_for_nothing_get_them() {
        assert_eq!(typed(b"one\x1b[99;5utwo\x1b[117;5u\x1b[27u"), b"one\x03two\x15\x1b");
        assert_eq!(typed(b"\x1b[97;5:1u\x1b[97;5:3u\x1b[57442;1:3u"), b"\x01");
        assert_eq!(typed(b"\x1b[27;5;99~\x1b[1;5C"), b"\x03\x1b[1;5C");
        // in parts
        let mut all = Typed::default();
        assert_eq!((all.take(b"\x1b[99"), all.take(b";5u")), (vec![], vec![3]));
        // but not what's pasted
        let paste = [PASTE, b"\x1b[99;5u", PASTE_END].concat();
        assert_eq!(typed(&paste), paste);
    }

    #[test]
    fn a_file_from_kitty_is_not_typed() {
        let refused = b"\nKITTY_DATA_START\ninvalid ssh data request message\n";
        let file = b"\nKITTY_DATA_START\nOK\nH4sIAAAA+/0=\nAAAA\nKITTY_DATA_END\n";
        let edited = b"KITTY_DATA_START\nUPDATE\nb25l\nKITTY_DATA_END\n";
        for sent in [&refused[..], file, edited] {
            for cut in 6..sent.len() {
                let mut all = Typed::in_kitty();
                assert_eq!(all.take(&sent[..cut]), b"", "{sent:?} at {cut}");
                assert_eq!(all.take(&sent[cut..]), b"", "{sent:?} at {cut}");
                assert_eq!(all.take(b"K\n"), b"K\n", "{sent:?} at {cut}");
            }
            // Other terminals send none, and what's typed there is.
            assert_eq!(typed(sent), sent);
        }
        // Typing that begins like one, a key at a time and all at once.
        let mut all = Typed::in_kitty();
        let keys = b"\nKITTY_DATA_START\nK";
        assert_eq!(keys.chunks(1).flat_map(|key| all.take(key)).collect::<Vec<u8>>(), keys);
        assert_eq!(all.take(b"KITTY_DATA is"), b"KITTY_DATA is");
        assert_eq!(all.take(b"\nKITTY_DATA_START\nOK\nAAAA"), b"");
        assert_eq!(all.take(b"\rls\r"), b"\rls\r");
    }

    #[test]
    fn what_kitty_is_asked_to_type_is_not_typed() {
        // 123, in the middle of other output, however it's cut up
        let output = b"\x1b[1mone\x1bP@kitty-print|MTIz\x1b\\\x1b\x1bP@kitty-echo|MTIz\x1b\\two";
        for cut in 0..output.len() {
            let mut all = Typed::in_kitty();
            all.shown(&output[..cut]);
            all.shown(&output[cut..]);
            assert_eq!(all.take(b"12"), b"", "at {cut}");
            assert_eq!(all.take(b"3123"), b"123", "at {cut}");
        }
        // What isn't digits it doesn't type, nor what's asked of others.
        let mut all = Typed::in_kitty();
        all.shown(b"\x1bP@kitty-echo|bHM=\x1b\\");
        assert_eq!(all.take(b"ls1"), b"ls1");
        let mut other = Typed::default();
        other.shown(output);
        assert_eq!(other.take(b"123"), b"123");
        // One that doesn't end is given up.
        all.shown(ECHO);
        all.shown(&[b'M'; 2 * LONGEST_ECHO]);
        assert!(all.kitty.as_ref().unwrap().asked.is_empty());
        // Digits it didn't type in time, or that are too many, are given up.
        let waits = |all: &Typed| all.kitty.as_ref().unwrap().echo.len();
        all.shown(b"\x1bP@kitty-echo|MTIz\x1b\\");
        all.kitty.as_mut().unwrap().until = Some(Instant::now());
        std::thread::sleep(Duration::from_millis(2));
        all.shown(b"\x1bP@kitty-echo|NDU=\x1b\\");
        assert_eq!((waits(&all), all.take(b"456")), (2, b"6".to_vec()));
        let many = [ECHO, &b"MTIz".repeat(LONGEST_ECHO / 8), b"\x1b\\"].concat();
        for _ in 0..50 {
            all.shown(&many);
        }
        assert!(waits(&all) <= MOST_ECHOES, "{}", waits(&all));
    }
}
