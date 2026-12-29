//! What a terminal's program writes, a line at a time, for `insulr terminal
//! read --follow`: each line once the program goes on to the next, as it
//! was then, after the carriage returns and erasing that redrew it. Only
//! the main screen's: what a program draws on the alternate screen, as a
//! full-screen one does, is no line of output.
//!
//! The lines come from a parser of their own, two rows high and as wide as
//! the terminal, whose top row is a line the program finished once the
//! cursor has gone below it without wrapping onto the next row. Rows pushed
//! off the top were finished then, or wrapped onto the next. It's kept only
//! while something follows the lines.

use std::num::NonZeroU16;

use insulr_core::terminals::Size;
use tokio::sync::mpsc;
use vt100::capture::{BasicFormattedCaptureState, RowContents};

use crate::screen::{COMMAND_OUTPUT, First, MOST_COLS, Scanner, plain};

/// How many lots of lines wait for a follower to take them, at most. Past
/// that its lines are left out until it catches up, and it's told how many.
pub const QUEUED: usize = 256;

/// The longest line kept until it's finished, in bytes: as much as is kept
/// of what a command prints. A longer one is sent in pieces.
const LONGEST: usize = COMMAND_OUTPUT;

/// The rows of the parser: the one a line is finished on, and the next.
const ROWS: NonZeroU16 = NonZeroU16::new(2).unwrap();

/// Lines written, for one follower (see `insulr_core::api::Reply::Lines`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Written {
    pub first: u64,
    pub lines: Vec<String>,
    pub missed: u64,
    pub ended: Option<i32>,
}

/// Something that follows the lines.
struct Follower {
    to: mpsc::Sender<Written>,
    /// The number of the next line it's sent.
    next: u64,
    /// The lines left out since it was last sent some.
    missed: u64,
}

pub struct Tail {
    parser: vt100::Parser<Rows>,
    followers: Vec<Follower>,
    /// The start of a character the output last ended in, which waits for
    /// the rest of it: the parser drops what follows a character that
    /// reaches it in two (vte 0.15.0).
    cut: Vec<u8>,
    scanner: Scanner,
    /// How wide the terminal is, which the parser is once it's between
    /// sequences.
    cols: NonZeroU16,
}

/// What the parser's rows make of lines.
#[derive(Default)]
struct Rows {
    /// The rows pushed off the top that the line being written wrapped from.
    wrapped: String,
    /// What the top row was when it was taken as a finished line, while
    /// it's still there.
    taken: Option<String>,
    /// The lines finished since they were last sent.
    done: Vec<String>,
}

impl vt100::Callbacks for Rows {
    fn on_scroll(&mut self, row: RowContents<'_>, alternate_screen: bool) {
        if alternate_screen {
            return;
        }
        let mut state = BasicFormattedCaptureState::new();
        let mut text = String::new();
        let _ = row.write_formatted_basic(&mut text, &mut state);
        // Written again with the state the first writing left, a row starts
        // with a newline unless it wraps onto the next.
        let mut first = First(None);
        let _ = row.write_formatted_basic(&mut first, &mut state);
        let wraps = first.0 != Some('\n');
        let text = plain(&text);
        // Unless the program wrote over it after it was taken.
        if self.taken.take().is_some_and(|taken| taken == text.trim_end()) && !wraps {
            return;
        }
        self.wrapped.push_str(&text);
        if !wraps {
            self.finish("");
        } else if self.wrapped.len() >= LONGEST {
            self.done.push(std::mem::take(&mut self.wrapped));
        }
    }
}

impl Rows {
    /// The line being written ends with `last`.
    fn finish(&mut self, last: &str) {
        let mut line = std::mem::take(&mut self.wrapped);
        line.push_str(last);
        line.truncate(line.trim_end().len());
        self.done.push(line);
    }
}

impl Tail {
    /// Follows lines from now on, on a terminal `size` wide, whose cursor
    /// is on `line` (see `Screen::cursor_line`), which is the first line
    /// it finishes; `None` while the alternate screen is in use.
    pub fn new(size: Size, line: Option<(String, String, u16)>) -> Tail {
        let mut parser = vt100::Parser::new_with_callbacks(ROWS, width(size), 0, Rows::default());
        match line {
            Some((wrapped, row, col)) => {
                parser.callbacks_mut().wrapped = wrapped;
                parser.process(row.as_bytes());
                // Past a row that's full, it's there already.
                if col < width(size).get() {
                    parser.process(format!("\x1b[{}G", col + 1).as_bytes());
                }
            }
            None => parser.process(b"\x1b[?1049h"),
        }
        let (cut, scanner) = (Vec::new(), Scanner::default());
        Tail { parser, followers: Vec::new(), cut, scanner, cols: width(size) }
    }

    /// Sends what's written from now on to `to`.
    pub fn follow(&mut self, to: mpsc::Sender<Written>) {
        self.followers.push(Follower { to, next: 1, missed: 0 });
    }

    /// Whether anything follows the lines still.
    pub fn followed(&mut self) -> bool {
        self.followers.retain(|follower| !follower.to.is_closed());
        !self.followers.is_empty()
    }

    /// Takes what the program wrote, and sends on the lines it finished.
    pub fn feed(&mut self, bytes: &[u8]) {
        let joined;
        let bytes = if self.cut.is_empty() {
            bytes
        } else {
            joined = [std::mem::take(&mut self.cut).as_slice(), bytes].concat();
            &joined
        };
        let (bytes, cut) = bytes.split_at(whole_chars(bytes));
        self.cut = cut.to_vec();
        for byte in bytes {
            self.scanner.advance(*byte);
        }
        let bytes = &bytes[..bytes.len() - self.scanner.past(bytes.len())];
        // At each line feed, before what comes after can draw over the
        // line it finished.
        for part in bytes.split_inclusive(|b| *b == b'\n') {
            self.parser.process(part);
            self.take_top();
        }
        self.rewrap();
        let done = std::mem::take(&mut self.parser.callbacks_mut().done);
        self.send(done);
    }

    /// The terminal has another size.
    pub fn resize(&mut self, size: Size) {
        self.cols = width(size);
        self.rewrap();
    }

    /// Makes the parser again when the terminal has another width, with
    /// the line being written wrapped where it now must: the parser would
    /// cut it off, or take its rows for lines of their own. In the middle
    /// of a sequence that waits for its end.
    fn rewrap(&mut self) {
        if self.parser.screen().size().1 == self.cols || !self.scanner.between() {
            return;
        }
        let alternate = self.parser.screen().alternate_screen();
        if alternate {
            self.parser.process(b"\x1b[?47l");
        }
        let old = std::mem::take(self.parser.callbacks_mut());
        let screen = self.parser.screen();
        let ((row, col), (_, cols)) = (screen.cursor_position(), screen.size());
        let written = |row: u16| {
            let shows = |col: &u16| {
                screen.cell(row, *col).is_some_and(|cell| cell.has_contents() || cell.is_wide_continuation())
            };
            (0..cols.get()).rev().find(shows).map_or(0, |col| col + 1)
        };
        // The rows of the line, and how much of it is after the cursor.
        let wraps = screen.row_wrapped(0);
        let (rows, after) = match row {
            0 if wraps => (0..2, cols.get() - col + written(1)),
            _ if wraps => (0..2, written(row).saturating_sub(col)),
            _ => (row..row + 1, written(row).saturating_sub(col)),
        };
        let mut line = old.wrapped;
        line.extend(screen.rows(0, cols.get()).skip(rows.start.into()).take(rows.len()));
        if after == 0 {
            line.extend((written(row)..col).map(|_| ' '));
        }
        // A line that was taken is so still, while its row is there.
        let rows = Rows { wrapped: String::new(), taken: old.taken.filter(|_| row == 0), done: old.done };
        let mut parser = vt100::Parser::new_with_callbacks(ROWS, self.cols, 0, rows);
        parser.process(line.as_bytes());
        if after > 0 {
            let (row, col) = parser.screen().cursor_position();
            let cols = u32::from(self.cols.get());
            let at = (u32::from(row) * cols + u32::from(col)).saturating_sub(after.into());
            parser.process(format!("\x1b[{};{}H", at / cols + 1, at % cols + 1).as_bytes());
        }
        if alternate {
            parser.process(b"\x1b[?1049h");
        }
        self.parser = parser;
    }

    /// The program has ended with wait status `status`: sends the line it
    /// hadn't finished, if it wrote one, and then that it ended.
    pub fn end(&mut self, status: i32) {
        self.take_top();
        let screen = self.parser.screen();
        let (row, _) = screen.cursor_position();
        let (_, cols) = screen.size();
        let (top, next) = {
            let mut rows = screen.rows(0, cols.get());
            (rows.next().unwrap_or_default(), rows.next().unwrap_or_default())
        };
        let unfinished = match row {
            _ if screen.alternate_screen() => String::new(),
            0 if self.parser.callbacks().taken.as_deref() == Some(top.trim_end()) => String::new(),
            0 => top,
            _ if screen.row_wrapped(0) => top + &next,
            _ => next,
        };
        let rows = self.parser.callbacks_mut();
        let mut last = std::mem::take(&mut rows.wrapped);
        last.push_str(&unfinished);
        last.truncate(last.trim_end().len());
        let mut done = std::mem::take(&mut rows.done);
        if !last.is_empty() {
            done.push(last);
        }
        self.send(done);
        for follower in self.followers.drain(..) {
            let ended =
                Written { first: follower.next, lines: Vec::new(), missed: follower.missed, ended: Some(status) };
            let _ = follower.to.try_send(ended);
        }
    }

    /// Takes the top row as a finished line once the cursor is below it
    /// and it doesn't wrap onto the cursor's row, unless it was taken
    /// already.
    fn take_top(&mut self) {
        let screen = self.parser.screen();
        if screen.alternate_screen() || screen.cursor_position().0 == 0 || screen.row_wrapped(0) {
            return;
        }
        let (_, cols) = screen.size();
        let mut top = screen.rows(0, cols.get()).next().unwrap_or_default();
        top.truncate(top.trim_end().len());
        let rows = self.parser.callbacks_mut();
        if rows.taken.as_ref() != Some(&top) {
            rows.finish(&top);
            rows.taken = Some(top);
        }
    }

    /// Sends `lines` to each follower with room for them, keeping room for
    /// the end, and counts them left out for the rest.
    fn send(&mut self, lines: Vec<String>) {
        if lines.is_empty() {
            return;
        }
        let count = lines.len() as u64;
        for follower in &mut self.followers {
            let written = Written { first: follower.next, lines: lines.clone(), missed: follower.missed, ended: None };
            if follower.to.capacity() > 1 && follower.to.try_send(written).is_ok() {
                follower.missed = 0;
            } else {
                follower.missed += count;
            }
            follower.next += count;
        }
    }
}

/// How much of `bytes` is whole characters: all of it but the start of
/// one it ends in.
fn whole_chars(bytes: &[u8]) -> usize {
    for back in 1..=bytes.len().min(4) {
        let at = bytes.len() - back;
        let len = match bytes[at] {
            0x80..=0xbf => continue,
            0xc2..=0xdf => 2,
            0xe0..=0xef => 3,
            0xf0..=0xf4 => 4,
            _ => 1,
        };
        return if back < len { at } else { bytes.len() };
    }
    bytes.len()
}

/// How wide the parser is for a terminal of `size`: as wide as its
/// screen.
fn width(size: Size) -> NonZeroU16 {
    NonZeroU16::new(size.cols.min(MOST_COLS)).unwrap_or(NonZeroU16::MIN)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn followed(line: Option<(String, String, u16)>) -> (Tail, mpsc::Receiver<Written>) {
        let mut tail = Tail::new(SIZE, line);
        let (to, from) = mpsc::channel(QUEUED);
        tail.follow(to);
        (tail, from)
    }

    fn fresh() -> (Tail, mpsc::Receiver<Written>) {
        followed(Some(Default::default()))
    }

    fn lines(from: &mut mpsc::Receiver<Written>) -> Vec<String> {
        let mut out = Vec::new();
        while let Ok(written) = from.try_recv() {
            out.extend(written.lines);
        }
        out
    }

    const SIZE: Size = Size { rows: 24, cols: 20, xpixel: 0, ypixel: 0 };

    #[test]
    fn a_line_is_sent_once_its_finished() {
        let (mut tail, mut from) = fresh();
        tail.feed(b"one\r\ntw");
        assert_eq!(lines(&mut from), ["one"]);
        tail.feed(b"o\r\n\x1b[1mthree\x1b[m\r\n\r\n");
        assert_eq!(lines(&mut from), ["two", "three", ""]);
        tail.feed(b"\r\nfour\r\n");
        assert_eq!(lines(&mut from), ["", "four"]);
    }

    #[test]
    fn a_line_is_sent_as_it_was_last_drawn() {
        let (mut tail, mut from) = fresh();
        tail.feed(b"10%\r50%\r100%\r\n");
        tail.feed(b"Downloading\x1b[2K\rDone\r\n");
        tail.feed(b"abcdef\x08\x08\x1b[K!\r\n");
        assert_eq!(lines(&mut from), ["100%", "Done", "abcd!"]);
    }

    #[test]
    fn a_long_line_is_one_line() {
        let (mut tail, mut from) = fresh();
        let long = "x".repeat(50);
        tail.feed(format!("{long}\r\nshort\r\n").as_bytes());
        tail.feed(format!("{long}\r\n").as_bytes());
        let full = "y".repeat(20);
        tail.feed(format!("{full}\r\n{full}\r\n").as_bytes());
        assert_eq!(lines(&mut from), [long.as_str(), "short", &long, &full, &full]);
    }

    #[test]
    fn a_character_that_comes_in_two_parts_leaves_what_follows_it() {
        let line = "été\r\n".as_bytes();
        for at in 0..=line.len() {
            let (mut tail, mut from) = fresh();
            tail.feed(&line[..at]);
            tail.feed(&line[at..]);
            assert_eq!(lines(&mut from), ["été"], "split at {at}");
        }
    }

    #[test]
    fn a_line_drawn_again_comes_again() {
        let (mut tail, mut from) = fresh();
        tail.feed(b"one\r\n\x1b[H\x1b[2Jtwo\r\n");
        tail.feed(b"50%\r\n");
        tail.feed(b"\x1b[A\r75%\r\n");
        tail.feed(b"\x1b[A\r75%\r\n");
        assert_eq!(lines(&mut from), ["one", "two", "50%", "75%"]);
    }

    #[test]
    fn the_alternate_screen_writes_no_lines() {
        let (mut tail, mut from) = fresh();
        tail.feed(b"before\r\nhalf");
        tail.feed(b"\x1b[?1049h\x1b[2J\x1b[Hdrawn\r\nmore\r\n\x1b[?1049l");
        tail.feed(b" a line\r\n");
        assert_eq!(lines(&mut from), ["before", "half a line"]);
        // Nor when it's in use already.
        let (mut tail, mut from) = followed(None);
        tail.feed(b"drawn\r\nmore\r\n\x1b[?1049lback\r\n");
        assert_eq!(lines(&mut from), ["back"]);
    }

    #[test]
    fn the_line_under_the_cursor_is_where_it_starts() {
        let line = Some(("$ a long command that w".to_string(), "raps $".to_string(), 7));
        let (mut tail, mut from) = followed(line);
        tail.feed(b"x\r\nout\r\n");
        assert_eq!(lines(&mut from), ["$ a long command that wraps $ x", "out"]);
    }

    #[test]
    fn a_line_being_written_wraps_again_at_another_width() {
        let written = |parts: [&str; 2], width: u16| {
            let (mut tail, mut from) = fresh();
            tail.feed(parts[0].as_bytes());
            tail.resize(Size { cols: width, ..SIZE });
            tail.feed(parts[1].as_bytes());
            tail.feed(b"\r\nnext\r\n");
            lines(&mut from)
        };
        let long = "a line that is longer than the terminal is wide, as it is and as it will be, before and after";
        for width in [1, 7, 10, 19, 20, 21, 30, 50, 200] {
            for at in 0..=long.len() {
                let (before, after) = long.split_at(at);
                assert_eq!(written([before, after], width), [long, "next"], "{width} wide, split at {at}");
            }
            if width > 1 {
                // The cursor is back at the start of its row.
                assert_eq!(written(["one\r\ntwo\r", ""], width), ["one", "two", "next"], "{width} wide");
                // The line there was sent before.
                assert_eq!(written(["two\r\n\x1b[A", ""], width), ["two", "next"], "{width} wide");
            }
            // Behind the alternate screen.
            assert_eq!(written([&format!("{long}\x1b[?1049hdrawn"), "\x1b[?1049l"], width), [long, "next"]);
            // Between the bytes of a sequence.
            assert_eq!(written(["some \x1b[3", "1mred\x1b[m text"], width), ["some red text", "next"]);
        }
    }

    #[test]
    fn a_row_that_is_full_goes_on_after_its_end() {
        let full = "y".repeat(20);
        let (mut tail, mut from) = followed(Some((full.clone(), full.clone(), 20)));
        tail.feed(b"z\r\n");
        assert_eq!(lines(&mut from), [format!("{full}{full}z")]);
    }

    #[test]
    fn a_line_without_end_is_sent_in_pieces() {
        let (mut tail, mut from) = fresh();
        let long = "a line ".repeat(LONGEST / 7);
        tail.parser.callbacks_mut().wrapped = long.clone();
        tail.feed(b"that goes on past the most that's kept of one\r\nshort\r\n");
        let pieces = lines(&mut from);
        assert_eq!(pieces.len(), 3);
        assert!(pieces[0].len() < LONGEST + 20);
        assert_eq!(pieces[..2].concat(), long + "that goes on past the most that's kept of one");
        assert_eq!(pieces[2], "short");
    }

    #[test]
    fn the_end_sends_the_unfinished_line_and_the_status() {
        let (mut tail, mut from) = fresh();
        tail.feed(b"done\r\nno newline");
        tail.end(256);
        let first = from.try_recv().unwrap();
        assert_eq!((first.first, first.lines), (1, vec!["done".to_string()]));
        let last = from.try_recv().unwrap();
        assert_eq!((last.first, last.lines), (2, vec!["no newline".to_string()]));
        assert_eq!(from.try_recv().unwrap(), Written { first: 3, lines: vec![], missed: 0, ended: Some(256) });
        let (mut tail, mut from) = fresh();
        tail.feed(b"last\r\n");
        tail.end(0);
        assert_eq!(lines(&mut from), ["last"]);
        let (mut tail, mut from) = fresh();
        tail.end(9);
        assert_eq!(from.try_recv().unwrap(), Written { first: 1, lines: vec![], missed: 0, ended: Some(9) });
    }

    #[test]
    fn a_follower_that_falls_behind_is_told_what_it_missed() {
        let mut tail = Tail::new(SIZE, None);
        tail.feed(b"\x1b[?1049l");
        let (to, mut from) = mpsc::channel(3);
        tail.follow(to);
        for i in 0..5 {
            tail.feed(format!("{i}\r\n").as_bytes());
        }
        // Room for two, and one more for the end.
        assert_eq!(lines(&mut from), ["0", "1"]);
        tail.feed(b"5\r\n");
        let caught_up = from.try_recv().unwrap();
        assert_eq!(caught_up, Written { first: 6, lines: vec!["5".into()], missed: 3, ended: None });
        tail.end(0);
        assert_eq!(from.try_recv().unwrap().ended, Some(0));
        drop(from);
        assert!(!tail.followed());
    }
}
