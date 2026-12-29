//! What the fuzz targets share: insulrd's screen, the lines it follows and
//! what it makes of the keys typed, which live in a binary crate and are
//! compiled here from its sources, and the checks a screen gets as it's fed.

#[path = "../../crates/insulrd/src/draft.rs"]
pub mod draft;
#[path = "../../crates/insulrd/src/screen.rs"]
pub mod screen;
#[path = "../../crates/insulrd/src/tail.rs"]
pub mod tail;

use insulr_core::agents::{LONGEST_MESSAGE, LONGEST_TITLE};
use insulr_core::terminals::Size;
use screen::{Aside, ColorAnswers, Heard, MOST_COLS, MOST_ROWS, Screen};
use tail::Tail;

/// The most lines of history a screen keeps here, to keep each run quick.
const HISTORY: usize = 300;

/// The most notifications and agents' reports from one lot of output, and
/// the longest text a notification has, as screen.rs keeps them.
const NOTIFICATIONS: usize = 4;
const REPORTS: usize = 8;
const NOTIFICATION_TEXT: usize = 4096;
const TITLE_TEXT: usize = 4096;

/// Two screens given the same output, one each lot of it at once and the
/// other in two parts, which must end up the same, and the lines followed
/// from it. Each step checks what a screen says of itself.
pub struct Twins {
    whole: Screen,
    split: Screen,
    tail: Option<Tail>,
    size: Size,
    history: usize,
    replies: [Vec<u8>; 2],
    asides: [Vec<Aside>; 2],
    /// Whether the asides leave a window on the alternate screen.
    alternate: [bool; 2],
    answers: ColorAnswers,
    /// Every color the window's terminal answered with, which are all a
    /// reply may carry of what came in.
    colors: Vec<String>,
    draft: draft::Draft,
}

impl Twins {
    pub fn new(size: Size, history: usize) -> Twins {
        let history = history % (HISTORY + 1);
        Twins {
            whole: Screen::new(size, history),
            split: Screen::new(size, history),
            tail: None,
            size,
            history,
            replies: Default::default(),
            asides: Default::default(),
            alternate: Default::default(),
            answers: ColorAnswers::default(),
            colors: Vec::new(),
            draft: draft::Draft::default(),
        }
    }

    /// The program writes `bytes`, which the second screen gets in two
    /// parts, split at `at`.
    pub fn feed(&mut self, bytes: &[u8], at: usize) {
        let at = at % (bytes.len() + 1);
        let replies = self.whole.feed(bytes);
        check_replies(&replies, &self.colors, self.shown());
        self.replies[0].extend(replies);
        let asides = self.whole.asides();
        self.told(0, asides, bytes.len());
        for part in [&bytes[..at], &bytes[at..]] {
            let replies = self.split.feed(part);
            self.replies[1].extend(replies);
            let asides = self.split.asides();
            self.told(1, asides, part.len());
        }
        if let Some(tail) = &mut self.tail {
            tail.feed(bytes);
        }
        self.check();
    }

    /// Keeps what screen `of` said with its asides after `len` bytes, which
    /// the two must agree on.
    fn told(&mut self, of: usize, asides: Vec<(usize, Aside)>, len: usize) {
        for (end, aside) in asides {
            assert!(end <= len);
            match aside {
                // There and back in one lot of output isn't said.
                Aside::Alternate(on) => self.alternate[of] = on,
                // Not said of one that comes in two parts.
                Aside::Answered(start) => assert!(start < end),
                aside => self.asides[of].push(aside),
            }
        }
    }

    /// The terminal gets another size, which insulrd passes on only when
    /// it's a change and neither is 0.
    pub fn resize(&mut self, size: Size) {
        if size.rows == 0 || size.cols == 0 || size == self.whole.size() {
            return;
        }
        self.whole.resize(size);
        self.split.resize(size);
        if let Some(tail) = &mut self.tail {
            tail.resize(size);
        }
        self.size = size;
        self.check();
    }

    /// Something starts following the lines, from where the cursor is.
    pub fn follow(&mut self) {
        self.tail = Some(Tail::new(self.whole.size(), self.whole.cursor_line()));
    }

    /// The program ends, which ends the lines followed.
    pub fn end(&mut self, status: i32) {
        if let Some(mut tail) = self.tail.take() {
            tail.end(status);
        }
    }

    /// A window's terminal sends `typed`: answers to the program, or keys.
    pub fn typed(&mut self, typed: &[u8]) {
        for (index, color) in self.answers.find(typed) {
            assert!(index < 2 && color.bytes().all(|b| b.is_ascii_graphic()));
            self.colors.push(color.clone());
            self.whole.remember_color(index, color.clone());
            self.split.remember_color(index, color);
        }
        if !screen::only_answers(typed) {
            self.draft.take(typed);
        }
        let _ = self.draft.is_empty();
    }

    /// What's read of each, as `insulr terminal read` reads it.
    pub fn read(&mut self, history: usize) {
        let history = history % (2 * HISTORY);
        assert_eq!(self.whole.as_text(history), self.split.as_text(history));
        let _ = self.whole.last_command();
        let _ = self.whole.last_command_line();
        let _ = self.whole.prompting();
    }

    /// A window attaches: one that showed nothing, given what draws the
    /// screen with its history, must show what the screen does, and so must
    /// one that showed it before, given what redraws it.
    pub fn attach(&mut self) {
        let shown = self.whole.colored();
        let (rows, _) = self.shown();
        assert_eq!(shown.split('\n').count(), usize::from(rows), "colored has a line for each row");
        assert_eq!(shown, self.split.colored(), "output split in two shows something else");
        let text = self.whole.as_text(0);
        let replayed = self.whole.replay(true);
        assert_eq!(shown, self.whole.colored(), "replaying changed the screen");
        assert_eq!(text, self.whole.as_text(0), "replaying changed the screen");
        let mut copy = Screen::load(self.size, self.history, &replayed);
        assert_eq!(copy.size(), self.size);
        assert_eq!(copy.as_text(0), text, "a window attached later shows something else");
        let redraw = self.whole.replay(false);
        copy.feed(&redraw);
        assert_eq!(copy.as_text(0), text, "a window redrawn shows something else");
        let _ = self.split.replay(true);
        let _ = self.split.replay(false);
        self.check();
    }

    /// The rows and columns the screens show of their size.
    fn shown(&self) -> (u16, u16) {
        (self.size.rows.clamp(1, MOST_ROWS), self.size.cols.clamp(1, MOST_COLS))
    }

    /// What each says of itself makes sense, and the two say the same.
    pub fn check(&mut self) {
        let (rows, cols) = self.shown();
        let (whole, split) = (&mut self.whole, &mut self.split);
        assert_eq!(whole.size(), self.size);
        assert_eq!(split.size(), self.size);
        if let Some((_, _, col)) = whole.cursor_line() {
            // Past the last column once a character fills it.
            assert!(col <= cols, "the cursor is at column {col} of {cols}");
        }
        let text = whole.as_text(0);
        assert!(text.lines().count() <= usize::from(rows));
        assert_eq!(text, split.as_text(0), "output split in two shows something else");
        assert_eq!(whole.cursor_line(), split.cursor_line());
        assert_eq!(whole.title(), split.title());
        assert!(whole.title().len() <= TITLE_TEXT);
        assert_eq!(whole.directory(), split.directory());
        assert_eq!(whole.progress(), split.progress());
        assert_eq!(whole.marks(), split.marks());
        assert_eq!(whole.prompting(), split.prompting());
        assert_eq!(whole.last_command(), split.last_command());
        assert_eq!(whole.last_command_line(), split.last_command_line());
        assert_eq!(whole.key_modes(), split.key_modes());
        assert_eq!(whole.bracketed_paste(), split.bracketed_paste());
        let happened = whole.happened();
        assert_eq!(happened, split.happened());
        assert!(happened.notifications.len() <= NOTIFICATIONS && happened.reports.len() <= REPORTS);
        for notification in &happened.notifications {
            assert!(notification.title.len() <= NOTIFICATION_TEXT && notification.body.len() <= NOTIFICATION_TEXT);
            assert!(!format!("{}{}", notification.title, notification.body).contains(char::is_control));
        }
        for heard in &happened.reports {
            if let Heard::Report(report) = heard {
                assert!(report.title.as_ref().is_none_or(|title| title.len() <= LONGEST_TITLE), "{report:?}");
                assert!(report.message.as_ref().is_none_or(|message| message.len() <= LONGEST_MESSAGE), "{report:?}");
            }
        }
        assert_eq!(whole.answers(), split.answers());
        assert_eq!(self.replies[0], self.replies[1]);
        assert_eq!(self.asides[0], self.asides[1]);
        assert_eq!(self.alternate[0], self.alternate[1]);
        if let Some(progress) = whole.progress() {
            assert!(progress.state <= 4 && progress.value.is_none_or(|value| value <= 100));
            let _ = progress.termprops();
        }
        let marks = whole.marks();
        assert!(marks.ended <= marks.started, "{marks:?}");
    }
}

/// Replies are only those a terminal gives, with nothing of the output in
/// them but numbers: where the cursor is, within the screen, the modes
/// and keyboard flags asked about, and the colors the window answered
/// with.
fn check_replies(replies: &[u8], colors: &[String], (rows, cols): (u16, u16)) {
    let mut rest = replies;
    while !rest.is_empty() {
        let fixed = [&b"\x1b[0n"[..], b"\x1b[?62;22c", b"\x1b[>1;10;0c"].into_iter().find(|f| rest.starts_with(f));
        if let Some(fixed) = fixed {
            rest = &rest[fixed.len()..];
        } else if let Some(after) = rest.strip_prefix(b"\x1bP>|insulr ") {
            let end = after.windows(2).position(|w| w == b"\x1b\\").expect("the version is ended");
            assert!(after[..end].iter().all(u8::is_ascii_graphic), "{replies:?}");
            rest = &after[end + 2..];
        } else if let Some(after) = rest.strip_prefix(b"\x1b]1") {
            let (index, after) = after.split_first().expect("a color's number");
            assert!(matches!(index, b'0' | b'1') && after.first() == Some(&b';'), "{replies:?}");
            let end = after.iter().position(|b| matches!(b, 0x07 | 0x1b)).expect("the color is ended");
            assert!(colors.iter().any(|c| c.as_bytes() == &after[1..end]), "{replies:?}");
            let after = &after[end..];
            rest = after.strip_prefix(b"\x07").or(after.strip_prefix(b"\x1b\\")).expect("the color is ended");
        } else if let Some(after) = rest.strip_prefix(b"\x1b[?") {
            let (mode, after) = number(after);
            rest = if let Some(after) = after.strip_prefix(b"u") {
                after
            } else {
                let after = after.strip_prefix(b";").expect("a mode's state");
                assert!(mode.is_some() && matches!(after.first(), Some(b'1' | b'2')), "{replies:?}");
                after[1..].strip_prefix(b"$y").expect("a mode reply")
            };
        } else if let Some(after) = rest.strip_prefix(b"\x1b[") {
            let (row, after) = number(after);
            let (col, after) = number(after.strip_prefix(b";").expect("a column"));
            let (row, col) = (row.expect("a row"), col.expect("a column"));
            // One past the last column while the next character wraps.
            assert!((1..=u32::from(rows)).contains(&row) && (1..=u32::from(cols) + 1).contains(&col), "{replies:?}");
            rest = after.strip_prefix(b"R").expect("a cursor position");
        } else {
            panic!("an unknown reply in {replies:?}");
        }
    }
}

/// The number `bytes` starts with, and what follows it.
fn number(bytes: &[u8]) -> (Option<u32>, &[u8]) {
    let digits = bytes.iter().take_while(|b| b.is_ascii_digit()).count();
    let n = std::str::from_utf8(&bytes[..digits]).ok().and_then(|d| d.parse().ok());
    (n, &bytes[digits..])
}
