//! Copy mode: moving through a built-in terminal's output and scrollback
//! from the keyboard, as vi moves through a file, to select text and copy
//! it. VTE has no call that sets a selection, so the mode draws its own
//! cursor and selection over the terminal and reads the rows' text itself;
//! the terminal's own selection is left alone. While the mode is on, keys
//! go to it and not to the program, and output doesn't scroll the view.
//! Leaving it scrolls back to where the terminal was.
//!
//! What the keys do is worked out apart from GTK (`State::key`, on
//! `Rows`), so it's tested without a terminal.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;

use adw::prelude::*;
use gtk::{gdk, glib};
use unicode_width::UnicodeWidthChar;
use vte::prelude::*;

use crate::i18n::{Text, gettext, gettext_noop, ngettext, pgettext};
use crate::{a11y, data};

/// On a terminal: its copy mode, while it's on, and what the mode keeps
/// there once it has been on.
const MODE_KEY: data::Key<Rc<Mode>> = data::Key::new("insulr-copy-mode");
const FIXTURES_KEY: data::Key<Fixtures> = data::Key::new("insulr-copy-mode-fixtures");

/// What a screen reader says as the mode ends with nothing copied.
const LEFT: Text = gettext_noop("Copy mode off");

/// A place in the terminal's text: a row, as the terminal's scrolling
/// counts them, and a character of it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct Pos {
    pub row: i64,
    pub col: usize,
}

/// A row's text, and whether it goes on in the next row, wrapped there.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Line {
    pub chars: Vec<char>,
    pub wraps: bool,
}

/// What the keys move through: the rows there are and each one's text.
pub trait Rows {
    fn first(&self) -> i64;
    fn last(&self) -> i64;
    fn line(&mut self, row: i64) -> Rc<Line>;
}

/// How a selection runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Select {
    /// From one character to another, as text flows.
    Chars,
    /// Whole rows.
    Rows,
    /// A rectangle: the same columns of each row.
    Block,
}

/// A key, as the mode reads it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Key {
    Char(char),
    Ctrl(char),
    Escape,
    Enter,
    Backspace,
    Up,
    Down,
    Left,
    Right,
    PageUp,
    PageDown,
    Home,
    End,
}

/// What a key comes to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    Stay,
    Leave,
    /// Copy this, then leave.
    Copy(String),
}

/// A key waiting for the one after it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum Pending {
    #[default]
    None,
    /// `g`, for `gg`.
    G,
    /// `f`, `F`, `t` or `T`, for the character to find.
    Find(char),
}

/// The mode's state: where its cursor is, what's selected, and what's been
/// typed of a count, a search or a key that takes another.
#[derive(Debug, Clone)]
pub struct State {
    pub cursor: Pos,
    /// The column the cursor goes back to on rows long enough, as it moves
    /// up and down.
    want: usize,
    /// Where the selection started, while there's one, and how it runs.
    pub anchor: Option<(Pos, Select)>,
    /// The first row shown, and how many show: the view, which the mode
    /// scrolls to keep the cursor in it.
    pub top: i64,
    pub page: i64,
    count: String,
    pending: Pending,
    /// The last f, F, t or T, and what it found, for `;` and `,`.
    found: Option<(char, char)>,
    /// The last search, and whether it went forward.
    searched: Option<(String, bool)>,
    /// A search being typed after `/` or `?`.
    pub typing: Option<(String, bool)>,
}

impl State {
    pub fn new(cursor: Pos, top: i64, page: i64) -> State {
        State {
            cursor,
            want: cursor.col,
            anchor: None,
            top,
            page: page.max(1),
            count: String::new(),
            pending: Pending::None,
            found: None,
            searched: None,
            typing: None,
        }
    }

    /// What the mode shows it's waiting for: a search being typed, a count
    /// or a key that takes another.
    pub fn prompt(&self) -> Option<String> {
        if let Some((query, forward)) = &self.typing {
            return Some(format!("{}{query}", if *forward { '/' } else { '?' }));
        }
        let pending = match self.pending {
            Pending::None => String::new(),
            Pending::G => "g".into(),
            Pending::Find(c) => c.to_string(),
        };
        let said = format!("{}{pending}", self.count);
        (!said.is_empty()).then_some(said)
    }

    /// The keys worth knowing now, as the badge lists them.
    pub fn hint(&self) -> String {
        match (&self.typing, self.anchor) {
            // Translators: Enter and Esc are keys.
            (Some(_), _) => gettext("Enter finds · Esc stops"),
            // Translators: y, o, and Esc are keys.
            (None, Some(_)) => gettext("y copies the selection · o goes to its other end · Esc stops selecting"),
            // Translators: v, V, y, /, and q are keys.
            (None, None) => gettext("v selects · V selects rows · y copies the row · / finds · q leaves"),
        }
    }

    /// What a screen reader says once `key` has come to this from `was`:
    /// the row the cursor went to, or the word or character on the same
    /// one, or that a selection or a search started or came to nothing.
    pub fn heard(&self, was: &State, key: Key, rows: &mut impl Rows) -> Option<String> {
        if self.typing.is_some() {
            return was.typing.is_none().then(|| gettext("Type what to find"));
        }
        let how = |state: &State| state.anchor.map(|(_, how)| how);
        if how(self) != how(was) {
            let said = match how(self) {
                Some(Select::Chars) => gettext("Selecting characters"),
                Some(Select::Rows) => gettext("Selecting rows"),
                Some(Select::Block) => gettext("Selecting a block"),
                None => gettext("Nothing selected"),
            };
            return Some(said);
        }
        if self.cursor.row != was.cursor.row {
            return Some(row_said(rows, self.cursor.row));
        }
        if self.cursor.col == was.cursor.col {
            let searched = was.typing.is_some() && key == Key::Enter || matches!(key, Key::Char('n' | 'N'));
            return searched.then(|| gettext("No other match"));
        }
        let line = rows.line(self.cursor.row);
        let rest = line.chars.get(self.cursor.col..).unwrap_or_default();
        let first = rest.first().copied()?;
        if first.is_whitespace() {
            return Some(pgettext("a character", "Space"));
        }
        if self.cursor.col.abs_diff(was.cursor.col) == 1 {
            return Some(first.into());
        }
        Some(rest.iter().take_while(|c| class(**c, false) == class(first, false)).collect())
    }

    /// Does what `key` does.
    pub fn key(&mut self, rows: &mut impl Rows, key: Key) -> Outcome {
        if let Some((query, forward)) = &mut self.typing {
            match key {
                Key::Escape => self.typing = None,
                Key::Enter => {
                    let (query, forward) = (query.clone(), *forward);
                    self.typing = None;
                    if !query.is_empty() {
                        self.searched = Some((query, forward));
                    }
                    self.search_again(rows, false);
                }
                Key::Backspace if query.is_empty() => self.typing = None,
                Key::Backspace => {
                    query.pop();
                }
                Key::Char(c) => query.push(c),
                _ => {}
            }
            return Outcome::Stay;
        }
        if let Pending::Find(how) = self.pending {
            self.pending = Pending::None;
            if let Key::Char(c) = key {
                let n = self.take_count().max(1);
                self.found = Some((how, c));
                self.find_in_row(rows, how, c, n, false);
            }
            self.count.clear();
            self.keep_in_view();
            return Outcome::Stay;
        }
        if self.pending == Pending::G {
            self.pending = Pending::None;
            if key == Key::Char('g') {
                let row = match self.take_count() {
                    0 => rows.first(),
                    n => (rows.first() + n as i64 - 1).min(rows.last()),
                };
                self.go_to_first_char(rows, row);
            }
            self.count.clear();
            self.keep_in_view();
            return Outcome::Stay;
        }
        match key {
            Key::Char(c @ '1'..='9') => {
                self.count.push(c);
                return Outcome::Stay;
            }
            Key::Char('0') if !self.count.is_empty() => {
                self.count.push('0');
                return Outcome::Stay;
            }
            _ => {}
        }
        let counted = !self.count.is_empty();
        let n = self.take_count().max(1);
        let half = (self.page / 2).max(1);
        match key {
            Key::Escape if self.anchor.is_some() => self.anchor = None,
            Key::Escape | Key::Char('q') | Key::Ctrl('c') => return Outcome::Leave,
            Key::Char('y') | Key::Enter => return Outcome::Copy(self.copied(rows)),
            Key::Char('Y') => {
                let row = self.cursor.row;
                return Outcome::Copy(selected(rows, Pos { row, col: 0 }, Pos { row, col: 0 }, Select::Rows));
            }
            Key::Char('v') => self.toggle(Select::Chars),
            Key::Char('V') => self.toggle(Select::Rows),
            Key::Ctrl('v') => self.toggle(Select::Block),
            Key::Char('o') => {
                if let Some((anchor, how)) = self.anchor {
                    self.anchor = Some((self.cursor, how));
                    self.cursor = anchor;
                    self.want = anchor.col;
                }
            }
            Key::Char('h') | Key::Left | Key::Backspace => {
                self.cursor.col = self.cursor.col.saturating_sub(n);
                self.want = self.cursor.col;
            }
            Key::Char('l') | Key::Right | Key::Char(' ') => {
                let len = rows.line(self.cursor.row).chars.len();
                self.cursor.col = (self.cursor.col + n).min(len.saturating_sub(1));
                self.want = self.cursor.col;
            }
            Key::Char('j') | Key::Down => self.go_to_row(rows, self.cursor.row + n as i64),
            Key::Char('k') | Key::Up => self.go_to_row(rows, self.cursor.row - n as i64),
            Key::Char('0') | Key::Home => self.set_col(0),
            Key::Char('^') => {
                let line = rows.line(self.cursor.row);
                self.set_col(line.chars.iter().position(|c| !c.is_whitespace()).unwrap_or(0));
            }
            Key::Char('$') | Key::End => {
                let len = rows.line(self.cursor.row).chars.len();
                self.set_col(len.saturating_sub(1));
            }
            Key::Char(c @ ('w' | 'W' | 'b' | 'B' | 'e' | 'E')) => {
                let big = c.is_uppercase();
                for _ in 0..n {
                    let moved = match c.to_ascii_lowercase() {
                        'w' => word_forward(rows, self.cursor, big),
                        'b' => word_back(rows, self.cursor, big),
                        _ => word_end(rows, self.cursor, big),
                    };
                    match moved {
                        Some(pos) => self.cursor = pos,
                        None => break,
                    }
                }
                self.want = self.cursor.col;
            }
            Key::Char('g') => {
                // A count before g stays for the next g.
                if counted {
                    self.count = n.to_string();
                }
                self.pending = Pending::G;
            }
            Key::Char('G') => {
                let row = if counted { (rows.first() + n as i64 - 1).min(rows.last()) } else { rows.last() };
                self.go_to_first_char(rows, row);
            }
            Key::Char('H') => self.go_to_row(rows, self.top),
            Key::Char('M') => self.go_to_row(rows, self.top + (self.page - 1) / 2),
            Key::Char('L') => self.go_to_row(rows, self.top + self.page - 1),
            Key::Ctrl('d') => self.scroll(rows, half * n as i64, true),
            Key::Ctrl('u') => self.scroll(rows, -half * n as i64, true),
            Key::Ctrl('f') | Key::PageDown => self.scroll(rows, self.page * n as i64, true),
            Key::Ctrl('b') | Key::PageUp => self.scroll(rows, -self.page * n as i64, true),
            Key::Ctrl('e') => self.scroll(rows, n as i64, false),
            Key::Ctrl('y') => self.scroll(rows, -(n as i64), false),
            Key::Char(c @ ('f' | 'F' | 't' | 'T')) => {
                if counted {
                    self.count = n.to_string();
                }
                self.pending = Pending::Find(c);
            }
            Key::Char(c @ (';' | ',')) => {
                if let Some((how, target)) = self.found {
                    let how = if c == ';' { how } else { reversed(how) };
                    self.find_in_row(rows, how, target, n, true);
                }
            }
            Key::Char(c @ ('/' | '?')) => self.typing = Some((String::new(), c == '/')),
            Key::Char('n') => self.search_again(rows, false),
            Key::Char('N') => self.search_again(rows, true),
            _ => {}
        }
        self.keep_in_view();
        Outcome::Stay
    }

    fn take_count(&mut self) -> usize {
        let n = self.count.parse().unwrap_or(0);
        self.count.clear();
        n
    }

    fn toggle(&mut self, how: Select) {
        self.anchor = match self.anchor {
            Some((_, was)) if was == how => None,
            Some((anchor, _)) => Some((anchor, how)),
            None => Some((self.cursor, how)),
        };
    }

    fn set_col(&mut self, col: usize) {
        self.cursor.col = col;
        self.want = col;
    }

    /// To row `row`, or the first or last there is, at the column it goes
    /// back to as far as the row is long.
    fn go_to_row(&mut self, rows: &mut impl Rows, row: i64) {
        let row = row.clamp(rows.first(), rows.last());
        let len = rows.line(row).chars.len();
        self.cursor = Pos { row, col: self.want.min(len.saturating_sub(1)) };
    }

    /// To the first character of row `row` that isn't a space, as `gg` and
    /// `G` go.
    fn go_to_first_char(&mut self, rows: &mut impl Rows, row: i64) {
        let row = row.clamp(rows.first(), rows.last());
        let col = rows.line(row).chars.iter().position(|c| !c.is_whitespace()).unwrap_or(0);
        self.cursor = Pos { row, col };
        self.want = col;
    }

    /// Scrolls the view `by` rows, and with `cursor` the cursor with it;
    /// without, the cursor moves only to stay in the view.
    fn scroll(&mut self, rows: &mut impl Rows, by: i64, cursor: bool) {
        let highest = (rows.last() - self.page + 1).max(rows.first());
        self.top = (self.top + by).clamp(rows.first(), highest);
        let row = if cursor { self.cursor.row + by } else { self.cursor.row.clamp(self.top, self.top + self.page - 1) };
        self.go_to_row(rows, row);
    }

    fn keep_in_view(&mut self) {
        if self.cursor.row < self.top {
            self.top = self.cursor.row;
        } else if self.cursor.row >= self.top + self.page {
            self.top = self.cursor.row - self.page + 1;
        }
    }

    /// The `n`th `target` of the row, as `how` (f, F, t or T) looks, or
    /// looks `again`, as with `;`.
    fn find_in_row(&mut self, rows: &mut impl Rows, how: char, target: char, n: usize, again: bool) {
        let line = rows.line(self.cursor.row);
        let at = self.cursor.col;
        // As in vi, t again from where it stopped finds the next, not the
        // same, unless it's given a count.
        let past = usize::from(again && n == 1 && matches!(how, 't' | 'T'));
        let found = match how {
            'f' | 't' => {
                let from = at + 1 + past;
                line.chars.iter().enumerate().skip(from).filter(|(_, c)| **c == target).nth(n - 1).map(|(i, _)| i)
            }
            _ => {
                let to = at.saturating_sub(past);
                line.chars[..to.min(line.chars.len())]
                    .iter()
                    .enumerate()
                    .rev()
                    .filter(|(_, c)| **c == target)
                    .nth(n - 1)
                    .map(|(i, _)| i)
            }
        };
        if let Some(i) = found {
            let col = match how {
                't' => i - 1,
                'T' => i + 1,
                _ => i,
            };
            self.set_col(col);
        }
    }

    /// Goes to the next match of the last search, the way it went or with
    /// `back` the other, from the rows' end round to their start.
    fn search_again(&mut self, rows: &mut impl Rows, back: bool) {
        let Some((query, forward)) = self.searched.clone() else { return };
        if let Some(pos) = search(rows, self.cursor, &query, forward != back) {
            self.cursor = pos;
            self.want = pos.col;
        }
        self.keep_in_view();
    }

    /// What's selected, or with nothing selected the cursor's row.
    fn copied(&self, rows: &mut impl Rows) -> String {
        match self.anchor {
            Some((anchor, how)) => selected(rows, anchor, self.cursor, how),
            None => selected(rows, self.cursor, self.cursor, Select::Rows),
        }
    }

    /// The columns selected in row `row`, from and to, as characters, when
    /// any are: for drawing.
    pub fn selected_in(&self, rows: &mut impl Rows, row: i64) -> Option<(usize, usize)> {
        let (anchor, how) = self.anchor?;
        let (start, end) = (anchor.min(self.cursor), anchor.max(self.cursor));
        if row < start.row || row > end.row {
            return None;
        }
        let len = rows.line(row).chars.len();
        Some(match how {
            Select::Rows => (0, len.max(1) - 1),
            Select::Block => (anchor.col.min(self.cursor.col), anchor.col.max(self.cursor.col)),
            Select::Chars => {
                let from = if row == start.row { start.col } else { 0 };
                let to = if row == end.row { end.col } else { len.max(1) - 1 };
                (from, to)
            }
        })
    }
}

/// f and t looking the other way, and the other way about.
fn reversed(how: char) -> char {
    match how {
        'f' => 'F',
        'F' => 'f',
        't' => 'T',
        _ => 't',
    }
}

/// Spaces, then the characters of words, then the rest; with `big`, all
/// but spaces are one.
fn class(c: char, big: bool) -> u8 {
    if c.is_whitespace() {
        0
    } else if big || c.is_alphanumeric() || c == '_' {
        1
    } else {
        2
    }
}

/// Row `row`, as a screen reader says it.
fn row_said(rows: &mut impl Rows, row: i64) -> String {
    let text: String = rows.line(row).chars.iter().collect();
    match text.trim() {
        // Translators: A screen reader says it of a row with nothing on it.
        "" => gettext("Blank"),
        text => text.into(),
    }
}

/// The class of what's at `pos`, a space past its row's end.
fn class_at(rows: &mut impl Rows, pos: Pos, big: bool) -> u8 {
    rows.line(pos.row).chars.get(pos.col).map_or(0, |c| class(*c, big))
}

/// The place after `pos`, on to the next row from a row's end.
fn next(rows: &mut impl Rows, pos: Pos) -> Option<Pos> {
    let len = rows.line(pos.row).chars.len();
    if pos.col + 1 < len {
        Some(Pos { row: pos.row, col: pos.col + 1 })
    } else if pos.row < rows.last() {
        Some(Pos { row: pos.row + 1, col: 0 })
    } else {
        None
    }
}

/// The place before `pos`, back to the end of the row before from a row's
/// start.
fn prev(rows: &mut impl Rows, pos: Pos) -> Option<Pos> {
    if pos.col > 0 {
        let len = rows.line(pos.row).chars.len();
        return Some(Pos { row: pos.row, col: (pos.col - 1).min(len.saturating_sub(1)) });
    }
    if pos.row <= rows.first() {
        return None;
    }
    let len = rows.line(pos.row - 1).chars.len();
    Some(Pos { row: pos.row - 1, col: len.saturating_sub(1) })
}

/// Whether going from `a` to the next place, `b`, crosses the end of a
/// line, which counts as a space.
fn breaks(rows: &mut impl Rows, a: Pos, b: Pos) -> bool {
    a.row != b.row && !rows.line(a.row).wraps
}

/// The start of the next word: `w`, or `W` with `big`.
fn word_forward(rows: &mut impl Rows, pos: Pos, big: bool) -> Option<Pos> {
    let start = class_at(rows, pos, big);
    let mut p = pos;
    if start != 0 {
        loop {
            let n = next(rows, p)?;
            let crossed = breaks(rows, p, n);
            p = n;
            if crossed || class_at(rows, p, big) != start {
                break;
            }
        }
    }
    while class_at(rows, p, big) == 0 {
        p = next(rows, p)?;
    }
    Some(p)
}

/// The end of this word, or of the next when at an end already: `e`.
fn word_end(rows: &mut impl Rows, pos: Pos, big: bool) -> Option<Pos> {
    let mut p = next(rows, pos)?;
    while class_at(rows, p, big) == 0 {
        p = next(rows, p)?;
    }
    let class = class_at(rows, p, big);
    loop {
        let Some(n) = next(rows, p) else { return Some(p) };
        if breaks(rows, p, n) || class_at(rows, n, big) != class {
            return Some(p);
        }
        p = n;
    }
}

/// The start of this word, or of the one before when at a start already:
/// `b`.
fn word_back(rows: &mut impl Rows, pos: Pos, big: bool) -> Option<Pos> {
    let mut p = prev(rows, pos)?;
    while class_at(rows, p, big) == 0 {
        p = prev(rows, p)?;
    }
    let class = class_at(rows, p, big);
    loop {
        let Some(q) = prev(rows, p) else { return Some(p) };
        if breaks(rows, q, p) || class_at(rows, q, big) != class {
            return Some(p);
        }
        p = q;
    }
}

/// Where `query` is next found from `pos`, forward or back, round from one
/// end of the rows to the other. A capital in it makes it match case.
fn search(rows: &mut impl Rows, pos: Pos, query: &str, forward: bool) -> Option<Pos> {
    let exact = query.chars().any(char::is_uppercase);
    // One character for each, so that a match is found where it is in the
    // row: a few have two in lower case. Sigma has another at a word's end.
    let fold = |c: char| match c.to_lowercase().next() {
        _ if exact => c,
        Some('ς') => 'σ',
        lower => lower.unwrap_or(c),
    };
    let needle: Vec<char> = query.chars().map(fold).collect();
    if needle.is_empty() {
        return None;
    }
    let (first, last) = (rows.first(), rows.last());
    let count = last - first + 1;
    let matches = |rows: &mut dyn FnMut(i64) -> Rc<Line>, row: i64| -> Vec<usize> {
        let hay: Vec<char> = rows(row).chars.iter().map(|c| fold(*c)).collect();
        if hay.len() < needle.len() {
            return Vec::new();
        }
        (0..=hay.len() - needle.len()).filter(|i| hay[*i..*i + needle.len()] == needle[..]).collect()
    };
    let mut line = |row: i64| rows.line(row);
    for step in 0..=count {
        let row = if forward {
            first + (pos.row - first + step).rem_euclid(count)
        } else {
            first + (pos.row - first - step).rem_euclid(count)
        };
        let found = matches(&mut line, row);
        let hit = match (forward, step) {
            (true, 0) => found.into_iter().find(|c| *c > pos.col),
            (false, 0) => found.into_iter().rev().find(|c| *c < pos.col),
            (true, s) if s == count => found.into_iter().find(|c| *c <= pos.col),
            (false, s) if s == count => found.into_iter().rev().find(|c| *c >= pos.col),
            (true, _) => found.into_iter().next(),
            (false, _) => found.into_iter().next_back(),
        };
        if let Some(col) = hit {
            return Some(Pos { row, col });
        }
    }
    None
}

/// The text from `a` to `b`, either first, as `how` selects it: rows that
/// wrap join the next without a line break, and each line goes without
/// the spaces at its end.
pub fn selected(rows: &mut impl Rows, a: Pos, b: Pos, how: Select) -> String {
    let (start, end) = (a.min(b), a.max(b));
    let mut text = String::new();
    let mut line_text = String::new();
    for row in start.row..=end.row {
        let line = rows.line(row);
        let len = line.chars.len();
        let (from, to) = match how {
            Select::Rows => (0, len),
            Select::Block => (a.col.min(b.col).min(len), (a.col.max(b.col) + 1).min(len)),
            Select::Chars => (
                if row == start.row { start.col.min(len) } else { 0 },
                if row == end.row { (end.col + 1).min(len) } else { len },
            ),
        };
        line_text.extend(&line.chars[from..to.max(from)]);
        let joined = how != Select::Block && line.wraps && row < end.row;
        if !joined {
            text.push_str(line_text.trim_end());
            line_text.clear();
            if row < end.row {
                text.push('\n');
            }
        }
    }
    text.push_str(line_text.trim_end());
    text
}

/// The cells before character `col` of `line`, which wide characters take
/// two of.
fn cells_before(line: &Line, col: usize) -> usize {
    line.chars.iter().take(col).map(|c| c.width().unwrap_or(0).max(1)).sum()
}

/// The character of `line` that cell `cell` shows.
fn char_at_cell(line: &Line, cell: usize) -> usize {
    let mut cells = 0;
    for (i, c) in line.chars.iter().enumerate() {
        cells += c.width().unwrap_or(0).max(1);
        if cells > cell {
            return i;
        }
    }
    line.chars.len().saturating_sub(1)
}

/// A terminal's rows, as the mode reads them: by its scrolling's rows,
/// which `start` turns into those `text_range_format` counts.
struct TermRows {
    term: vte::Terminal,
    start: i64,
    first: i64,
    last: i64,
    read: HashMap<i64, Rc<Line>>,
}

impl TermRows {
    fn new(mode: &Mode, term: &vte::Terminal) -> Option<TermRows> {
        let adjustment = term.vadjustment()?;
        // Found while the text in sight can be matched, which it can't
        // always be once scrolled far up, and kept till found again: it
        // moves only as the scrollback drops its oldest rows.
        let start = match crate::terminal::first_row(term, &mode.known) {
            Some(start) => {
                mode.start.set(Some(start));
                start
            }
            None => mode.start.get()?,
        };
        let first = adjustment.lower().ceil() as i64;
        let last = (adjustment.upper().ceil() as i64 - 1).max(first);
        Some(TermRows { term: term.clone(), start, first, last, read: HashMap::new() })
    }
}

impl Rows for TermRows {
    fn first(&self) -> i64 {
        self.first
    }

    fn last(&self) -> i64 {
        self.last
    }

    fn line(&mut self, row: i64) -> Rc<Line> {
        if let Some(line) = self.read.get(&row) {
            return line.clone();
        }
        let at = row + self.start;
        let columns = self.term.column_count();
        let range = |to_row: i64, to_col: i64| match at >= 0 {
            true => self.term.text_range_format(vte::Format::Text, at, 0, to_row, to_col).0.map(|t| t.to_string()),
            false => None,
        };
        let text = range(at, columns).unwrap_or_default();
        let text = text.trim_end_matches('\n');
        // Read on into the next row, a row that ends with a line break has
        // one after its text; one that wraps goes straight on.
        let wraps = row < self.last
            && range(at + 1, 0).is_some_and(|on| on.strip_prefix(text).is_some_and(|rest| !rest.starts_with('\n')));
        let line = Rc::new(Line { chars: text.chars().collect(), wraps });
        self.read.insert(row, line.clone());
        line
    }
}

/// What copy mode adds to a terminal the first time it's turned on there,
/// and keeps: what it draws over the terminal, and its key and click
/// controllers, which do nothing while it's off. A widget's controllers
/// added or taken away while GTK passes it an event can leave GTK reading
/// one that has gone, so these stay, and the drawing is hidden.
#[derive(Clone)]
struct Fixtures {
    area: gtk::DrawingArea,
    badge: gtk::Label,
}

/// A terminal's copy mode while it's on: its state, and how the terminal
/// was before.
struct Mode {
    state: RefCell<State>,
    /// The view as it was, and whether it followed the output.
    was: (f64, bool),
    scrolled_on_output: bool,
    /// Where `terminal::first_row` last found the rows start, and what it
    /// found.
    known: Cell<Option<(i64, i64)>>,
    start: Cell<Option<i64>>,
    /// Told whether the mode is on, as it starts and ends.
    told: Box<dyn Fn(bool)>,
}

fn mode_of(term: &vte::Terminal) -> Option<Rc<Mode>> {
    MODE_KEY.get(term)
}

/// Whether `term` is in copy mode.
pub fn is_on(term: &vte::Terminal) -> bool {
    mode_of(term).is_some()
}

/// Turns copy mode on in `term`, or off. `told` hears whether it's on, as
/// it turns on and whenever it turns off, by a key or a click too.
pub fn toggle(term: &vte::Terminal, told: impl Fn(bool) + 'static) {
    if leave(term) {
        a11y::say(term, &LEFT.get());
    } else {
        enter(term, Box::new(told));
    }
}

/// `term`'s fixtures, added the first time they're wanted.
fn fixtures(term: &vte::Terminal) -> Option<Fixtures> {
    if let Some(fixtures) = FIXTURES_KEY.get(term) {
        return Some(fixtures);
    }
    let backdrop = term.ancestor(gtk::Overlay::static_type()).and_downcast::<gtk::Overlay>()?;
    let adjustment = term.vadjustment()?;
    let area = gtk::DrawingArea::builder().can_target(false).hexpand(true).vexpand(true).visible(false).build();
    let badge = gtk::Label::builder()
        .label(gettext("Copy mode"))
        .halign(gtk::Align::End)
        .valign(gtk::Align::Start)
        .margin_top(6)
        .margin_bottom(6)
        .margin_start(12)
        .margin_end(12)
        .ellipsize(gtk::pango::EllipsizeMode::End)
        .can_target(false)
        .visible(false)
        .css_classes(["copy-mode-badge", "caption", "numeric"])
        .build();
    backdrop.add_overlay(&area);
    backdrop.add_overlay(&badge);
    let keys = gtk::EventControllerKey::new();
    keys.set_propagation_phase(gtk::PropagationPhase::Capture);
    let weak = term.downgrade();
    keys.connect_key_pressed(move |_, key, _, state| {
        let Some(term) = weak.upgrade() else { return glib::Propagation::Proceed };
        match mode_of(&term) {
            Some(mode) => mode.key(&term, key, state),
            None => glib::Propagation::Proceed,
        }
    });
    term.add_controller(keys);
    let click = gtk::GestureClick::builder().button(0).propagation_phase(gtk::PropagationPhase::Capture).build();
    let weak = term.downgrade();
    click.connect_pressed(move |_, _, _, _| {
        if let Some(term) = weak.upgrade() {
            leave(&term);
        }
    });
    term.add_controller(click);
    let weak = term.downgrade();
    area.set_draw_func(move |area, cr, _, _| {
        if let Some(term) = weak.upgrade()
            && let Some(mode) = mode_of(&term)
        {
            mode.draw(&term, area, cr);
        }
    });
    adjustment.connect_value_changed(glib::clone!(
        #[weak]
        area,
        move |_| {
            if area.is_visible() {
                area.queue_draw();
            }
        }
    ));
    let fixtures = Fixtures { area, badge };
    FIXTURES_KEY.set(term, fixtures.clone());
    Some(fixtures)
}

fn enter(term: &vte::Terminal, told: Box<dyn Fn(bool)>) {
    let (Some(fixtures), Some(adjustment)) = (fixtures(term), term.vadjustment()) else { return };
    let top = adjustment.value().floor() as i64;
    let page = term.row_count();
    let at_bottom = adjustment.value() + adjustment.page_size() >= adjustment.upper() - 0.5;
    let mode = Rc::new(Mode {
        state: RefCell::new(State::new(Pos { row: top, col: 0 }, top, page)),
        was: (adjustment.value(), at_bottom),
        scrolled_on_output: term.is_scroll_on_output(),
        known: Cell::new(None),
        start: Cell::new(None),
        told,
    });
    // Starting at the terminal's cursor while it shows, else at the foot of
    // the view.
    if let Some(mut rows) = TermRows::new(&mode, term) {
        let (column, row) = term.cursor_position();
        let row = row - rows.start;
        let cursor = match (top..top + page).contains(&row) {
            true => Pos { row, col: char_at_cell(&rows.line(row), column.max(0) as usize) },
            false => Pos { row: (top + page - 1).min(rows.last), col: 0 },
        };
        *mode.state.borrow_mut() = State::new(cursor, top, page);
    }
    term.set_scroll_on_output(false);
    MODE_KEY.set(term, mode.clone());
    fixtures.area.set_visible(true);
    fixtures.badge.set_visible(true);
    term.grab_focus();
    (mode.told)(true);
    mode.show(term);
    let state = mode.state.borrow();
    let row = TermRows::new(&mode, term).map(|mut rows| row_said(&mut rows, state.cursor.row));
    a11y::say(term, &[gettext("Copy mode"), row.unwrap_or_default(), state.hint()].join("\n"));
}

/// Turns `term`'s copy mode off, scrolling back to where it was. False
/// when it wasn't on.
pub fn leave(term: &vte::Terminal) -> bool {
    let Some(mode) = MODE_KEY.take(term) else { return false };
    if let Some(fixtures) = FIXTURES_KEY.get(term) {
        fixtures.area.set_visible(false);
        fixtures.badge.set_visible(false);
    }
    term.set_scroll_on_output(mode.scrolled_on_output);
    if let Some(adjustment) = term.vadjustment() {
        let (value, at_bottom) = mode.was;
        let value = if at_bottom { adjustment.upper() - adjustment.page_size() } else { value };
        adjustment.set_value(value.max(adjustment.lower()));
    }
    (mode.told)(false);
    true
}

impl Mode {
    fn key(&self, term: &vte::Terminal, key: gdk::Key, state: gdk::ModifierType) -> glib::Propagation {
        use gdk::ModifierType as M;
        // Insulr's shortcuts have had their keys already: the window takes
        // them first. None of the rest reaches the program.
        if state.intersects(M::ALT_MASK | M::SUPER_MASK) {
            return glib::Propagation::Stop;
        }
        let ctrl = state.contains(M::CONTROL_MASK);
        let read = match key {
            gdk::Key::Escape => Some(Key::Escape),
            gdk::Key::Return | gdk::Key::KP_Enter | gdk::Key::ISO_Enter => Some(Key::Enter),
            gdk::Key::BackSpace => Some(Key::Backspace),
            gdk::Key::Up | gdk::Key::KP_Up => Some(Key::Up),
            gdk::Key::Down | gdk::Key::KP_Down => Some(Key::Down),
            gdk::Key::Left | gdk::Key::KP_Left => Some(Key::Left),
            gdk::Key::Right | gdk::Key::KP_Right => Some(Key::Right),
            gdk::Key::Page_Up | gdk::Key::KP_Page_Up => Some(Key::PageUp),
            gdk::Key::Page_Down | gdk::Key::KP_Page_Down => Some(Key::PageDown),
            gdk::Key::Home | gdk::Key::KP_Home => Some(Key::Home),
            gdk::Key::End | gdk::Key::KP_End => Some(Key::End),
            _ if ctrl && state.contains(M::SHIFT_MASK) => None,
            _ => key.to_unicode().filter(|c| !c.is_control()).map(|c| match ctrl {
                true => Key::Ctrl(c.to_ascii_lowercase()),
                false => Key::Char(c),
            }),
        };
        let Some(read) = read else { return glib::Propagation::Stop };
        let Some(mut rows) = TermRows::new(self, term) else {
            // With no rows to move through, it can still be left.
            if matches!(read, Key::Escape | Key::Char('q') | Key::Ctrl('c')) {
                leave(term);
                a11y::say(term, &LEFT.get());
            }
            return glib::Propagation::Stop;
        };
        if let Some(adjustment) = term.vadjustment() {
            let mut state = self.state.borrow_mut();
            state.top = adjustment.value().floor() as i64;
            state.page = term.row_count().max(1);
        }
        let was = self.state.borrow().clone();
        let outcome = self.state.borrow_mut().key(&mut rows, read);
        match outcome {
            Outcome::Stay => {
                self.show(term);
                if let Some(heard) = self.state.borrow().heard(&was, read, &mut rows) {
                    a11y::say(term, &heard);
                }
            }
            Outcome::Leave => {
                leave(term);
                a11y::say(term, &LEFT.get());
            }
            Outcome::Copy(text) => {
                if !text.is_empty() {
                    term.clipboard().set_text(&text);
                }
                leave(term);
                copied(term, &text);
            }
        }
        glib::Propagation::Stop
    }

    /// Scrolls `term` to the mode's view, and draws its cursor, selection
    /// and badge again.
    fn show(&self, term: &vte::Terminal) {
        let (top, prompt) = {
            let state = self.state.borrow();
            (state.top, state.prompt())
        };
        if let Some(adjustment) = term.vadjustment()
            && (adjustment.value() - top as f64).abs() >= 1.0
        {
            adjustment.set_value(top as f64);
        }
        if let Some(fixtures) = FIXTURES_KEY.get(term) {
            let state = self.state.borrow();
            let mode = glib::markup_escape_text(&gettext("Copy mode"));
            let hint = glib::markup_escape_text(&state.hint());
            let said = match prompt {
                Some(said) => format!("<b>{mode}</b>  {}   {hint}", glib::markup_escape_text(&said)),
                None => format!("<b>{mode}</b>   {hint}"),
            };
            fixtures.badge.set_markup(&said);
            // Out of the way of the cursor: at the foot while it's near the top.
            let near_top = state.cursor.row - state.top < 2;
            fixtures.badge.set_valign(if near_top { gtk::Align::End } else { gtk::Align::Start });
            fixtures.area.queue_draw();
        }
    }

    fn draw(&self, term: &vte::Terminal, area: &gtk::DrawingArea, cr: &gtk::cairo::Context) {
        let (Some(adjustment), Some(origin)) =
            (term.vadjustment(), term.compute_point(area, &gtk::graphene::Point::new(0.0, 0.0)))
        else {
            return;
        };
        let (cell_width, cell_height) = (term.char_width() as f64, term.char_height() as f64);
        if cell_width <= 0.0 || cell_height <= 0.0 {
            return;
        }
        // A widget's own coordinates start inside its padding, where VTE
        // draws the text.
        let (left, top_y) = (f64::from(origin.x()), f64::from(origin.y()));
        let top = adjustment.value();
        let Some(mut rows) = TermRows::new(self, term) else { return };
        let accent = adw::StyleManager::default().accent_color_rgba();
        let state = self.state.borrow();
        let y_of = |row: i64| top_y + (row as f64 - top) * cell_height;
        let tint =
            |alpha: f64| cr.set_source_rgba(accent.red().into(), accent.green().into(), accent.blue().into(), alpha);
        // The cursor's row, faintly, to find it by.
        tint(0.12);
        cr.rectangle(left, y_of(state.cursor.row), f64::from(area.width()) - left, cell_height);
        let _ = cr.fill();
        // The selection, row by row, in sight.
        let first = top.floor() as i64;
        tint(0.45);
        for row in first..first + term.row_count() + 1 {
            let Some((from, to)) = state.selected_in(&mut rows, row) else { continue };
            let line = rows.line(row);
            let x = left + cells_before(&line, from) as f64 * cell_width;
            let end_cells = match line.chars.get(to) {
                Some(c) => cells_before(&line, to) + c.width().unwrap_or(0).max(1),
                None => cells_before(&line, to) + (to + 1).saturating_sub(line.chars.len()),
            };
            let width = (end_cells as f64 * cell_width + left - x).max(cell_width);
            cr.rectangle(x, y_of(row), width, cell_height);
        }
        let _ = cr.fill();
        // The cursor, a block outlined over the character.
        let cursor = state.cursor;
        let line = rows.line(cursor.row);
        let x = left + cells_before(&line, cursor.col) as f64 * cell_width;
        let cells = line.chars.get(cursor.col).map_or(1, |c| c.width().unwrap_or(0).max(1));
        tint(0.6);
        cr.rectangle(x, y_of(cursor.row), cells as f64 * cell_width, cell_height);
        let _ = cr.fill_preserve();
        tint(1.0);
        cr.set_line_width(2.0);
        let _ = cr.stroke();
    }
}

/// Says over `term` for a moment that `text` was copied, as copy mode
/// leaves.
fn copied(term: &vte::Terminal, text: &str) {
    let Some(Fixtures { badge, .. }) = FIXTURES_KEY.get(term) else { return };
    let said = match (text.lines().count(), text.chars().count()) {
        (_, 0) => gettext("Nothing to copy"),
        (0 | 1, n) => ngettext!("Copied {n} character", "Copied {n} characters", n),
        (n, _) => ngettext!("Copied {n} line", "Copied {n} lines", n),
    };
    badge.set_label(&said);
    badge.set_visible(true);
    a11y::say(term, &said);
    let weak = term.downgrade();
    glib::timeout_add_local_once(std::time::Duration::from_millis(1500), move || {
        if let Some(term) = weak.upgrade()
            && !is_on(&term)
        {
            badge.set_visible(false);
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Rows from lines of text; one ending in `\` wraps into the next.
    struct Text(Vec<Rc<Line>>);

    fn text(lines: &[&str]) -> Text {
        Text(
            lines
                .iter()
                .map(|l| {
                    let wraps = l.ends_with('\\');
                    Rc::new(Line { chars: l.trim_end_matches('\\').chars().collect(), wraps })
                })
                .collect(),
        )
    }

    impl Rows for Text {
        fn first(&self) -> i64 {
            0
        }
        fn last(&self) -> i64 {
            self.0.len() as i64 - 1
        }
        fn line(&mut self, row: i64) -> Rc<Line> {
            self.0.get(row as usize).cloned().unwrap_or_default()
        }
    }

    fn keys(state: &mut State, rows: &mut Text, typed: &str) -> Outcome {
        let mut last = Outcome::Stay;
        for c in typed.chars() {
            last = state.key(rows, Key::Char(c));
        }
        last
    }

    fn at(row: i64, col: usize) -> Pos {
        Pos { row, col }
    }

    #[test]
    fn words_move_as_in_vi() {
        let mut rows = text(&["let answer = compute(42);", "", "  next_line here"]);
        let mut state = State::new(at(0, 0), 0, 3);
        keys(&mut state, &mut rows, "w");
        assert_eq!(state.cursor, at(0, 4));
        keys(&mut state, &mut rows, "w");
        assert_eq!(state.cursor, at(0, 11));
        keys(&mut state, &mut rows, "e");
        assert_eq!(state.cursor, at(0, 19));
        keys(&mut state, &mut rows, "w");
        assert_eq!(state.cursor, at(0, 20));
        keys(&mut state, &mut rows, "W");
        assert_eq!(state.cursor, at(2, 2));
        keys(&mut state, &mut rows, "b");
        assert_eq!(state.cursor, at(0, 23));
        keys(&mut state, &mut rows, "B");
        assert_eq!(state.cursor, at(0, 13));
        keys(&mut state, &mut rows, "$");
        assert_eq!(state.cursor, at(0, 24));
        keys(&mut state, &mut rows, "0");
        assert_eq!(state.cursor, at(0, 0));
        keys(&mut state, &mut rows, "jj^");
        assert_eq!(state.cursor, at(2, 2));
    }

    #[test]
    fn counts_repeat_and_go_to_rows() {
        let mut rows = text(&["a b c d e f", "x", "y", "z"]);
        let mut state = State::new(at(0, 0), 0, 4);
        keys(&mut state, &mut rows, "3w");
        assert_eq!(state.cursor, at(0, 6));
        keys(&mut state, &mut rows, "G");
        assert_eq!(state.cursor, at(3, 0));
        keys(&mut state, &mut rows, "2gg");
        assert_eq!(state.cursor, at(1, 0));
        keys(&mut state, &mut rows, "gg");
        assert_eq!(state.cursor, at(0, 0));
        keys(&mut state, &mut rows, "10l");
        assert_eq!(state.cursor, at(0, 10));
    }

    #[test]
    fn rows_keep_the_column_wanted() {
        let mut rows = text(&["long line here", "ab", "another long one"]);
        let mut state = State::new(at(0, 10), 0, 3);
        keys(&mut state, &mut rows, "j");
        assert_eq!(state.cursor, at(1, 1));
        keys(&mut state, &mut rows, "j");
        assert_eq!(state.cursor, at(2, 10));
    }

    #[test]
    fn finds_in_the_row() {
        let mut rows = text(&["a(b, c(d), e)"]);
        let mut state = State::new(at(0, 0), 0, 1);
        keys(&mut state, &mut rows, "f(");
        assert_eq!(state.cursor, at(0, 1));
        keys(&mut state, &mut rows, ";");
        assert_eq!(state.cursor, at(0, 6));
        keys(&mut state, &mut rows, ",");
        assert_eq!(state.cursor, at(0, 1));
        keys(&mut state, &mut rows, "t)");
        assert_eq!(state.cursor, at(0, 7));
        keys(&mut state, &mut rows, ";");
        assert_eq!(state.cursor, at(0, 11));
        keys(&mut state, &mut rows, "F,");
        assert_eq!(state.cursor, at(0, 9));
    }

    #[test]
    fn t_stops_before_as_in_vi() {
        // where vim leaves the cursor
        for (row, col, typed, to) in [
            (0, 0, "t(", 0),
            (0, 0, "t(;", 5),
            (0, 0, "2t(", 5),
            (0, 1, "t);", 11),
            (1, 0, "ta", 0),
            (1, 0, "ta;", 1),
            (1, 0, "ta;;", 3),
            (1, 0, "2ta", 1),
            (1, 0, "ta2;", 1),
            (1, 0, "ta3;", 3),
            (1, 6, "Ta", 6),
            (1, 6, "Ta;", 5),
            (1, 6, "2Ta", 5),
            (1, 6, "Ta2;", 5),
            (1, 3, "ta,", 2),
            (2, 0, "ta", 2),
            (2, 2, "ta", 2),
            (2, 2, "ta;", 4),
            (2, 2, "ta;,", 4),
        ] {
            let mut rows = text(&["a(b, c(d), e)", "xaaxaax", "xx a a a a"]);
            let mut state = State::new(at(row, col), 0, 3);
            keys(&mut state, &mut rows, typed);
            assert_eq!(state.cursor, at(row, to), "{typed} from {row}, {col}");
        }
    }

    #[test]
    fn matches_are_where_they_show_whatever_their_case() {
        let mut rows = text(&["İİ İzmir ends here", "ΟΔΟΣ"]);
        let mut found = |query: &str| {
            let mut state = State::new(at(1, 0), 0, 2);
            keys(&mut state, &mut rows, "/");
            keys(&mut state, &mut rows, query);
            state.key(&mut rows, Key::Enter);
            state.cursor
        };
        assert_eq!(found("ends"), at(0, 9));
        assert_eq!(found("izmir"), at(0, 3));
        assert_eq!(found("İz"), at(0, 3));
        assert_eq!(found("δος"), at(1, 1));
        assert_eq!(found("δοσ"), at(1, 1));
    }

    #[test]
    fn searches_round_and_back() {
        let mut rows = text(&["error one", "fine", "Error two", "fine"]);
        let mut state = State::new(at(1, 0), 0, 4);
        keys(&mut state, &mut rows, "/error");
        assert_eq!(state.prompt().as_deref(), Some("/error"));
        state.key(&mut rows, Key::Enter);
        assert_eq!(state.cursor, at(2, 0));
        keys(&mut state, &mut rows, "n");
        assert_eq!(state.cursor, at(0, 0));
        keys(&mut state, &mut rows, "N");
        assert_eq!(state.cursor, at(2, 0));
        // a capital matches case
        keys(&mut state, &mut rows, "?Error");
        state.key(&mut rows, Key::Enter);
        assert_eq!(state.cursor, at(2, 0));
        keys(&mut state, &mut rows, "n");
        assert_eq!(state.cursor, at(2, 0));
        // Escape drops a search being typed
        keys(&mut state, &mut rows, "/fi");
        state.key(&mut rows, Key::Escape);
        assert_eq!(state.prompt(), None);
    }

    #[test]
    fn selections_copy_as_they_run() {
        let mut rows = text(&["first row  ", "a wrapped \\", "row goes on", "last"]);
        let mut state = State::new(at(0, 6), 0, 4);
        keys(&mut state, &mut rows, "vjj");
        assert_eq!(state.key(&mut rows, Key::Enter), Outcome::Copy("row\na wrapped row goe".into()));
        let mut state = State::new(at(1, 2), 0, 4);
        keys(&mut state, &mut rows, "Vj");
        assert_eq!(keys(&mut state, &mut rows, "y"), Outcome::Copy("a wrapped row goes on".into()));
        let mut state = State::new(at(0, 0), 0, 4);
        state.key(&mut rows, Key::Ctrl('v'));
        keys(&mut state, &mut rows, "jjl");
        assert_eq!(keys(&mut state, &mut rows, "y"), Outcome::Copy("fi\na\nro".into()));
        // o swaps the ends; Escape drops the selection, then leaves
        let mut state = State::new(at(3, 0), 0, 4);
        keys(&mut state, &mut rows, "vlo");
        assert_eq!(state.cursor, at(3, 0));
        assert_eq!(state.key(&mut rows, Key::Escape), Outcome::Stay);
        assert_eq!(state.anchor, None);
        assert_eq!(state.key(&mut rows, Key::Escape), Outcome::Leave);
        // y with nothing selected copies the row
        let mut state = State::new(at(3, 2), 0, 4);
        assert_eq!(keys(&mut state, &mut rows, "y"), Outcome::Copy("last".into()));
    }

    #[test]
    fn the_view_follows_the_cursor() {
        let lines: Vec<String> = (0..100).map(|i| format!("row {i}")).collect();
        let lines: Vec<&str> = lines.iter().map(String::as_str).collect();
        let mut rows = text(&lines);
        let mut state = State::new(at(90, 0), 80, 20);
        keys(&mut state, &mut rows, "gg");
        assert_eq!(state.top, 0);
        state.key(&mut rows, Key::Ctrl('d'));
        assert_eq!((state.top, state.cursor.row), (10, 10));
        keys(&mut state, &mut rows, "L");
        assert_eq!(state.cursor.row, 29);
        state.key(&mut rows, Key::Ctrl('e'));
        assert_eq!((state.top, state.cursor.row), (11, 29));
        keys(&mut state, &mut rows, "G");
        assert_eq!((state.top, state.cursor.row), (80, 99));
    }

    #[test]
    fn a_screen_reader_says_what_the_cursor_comes_to() {
        let mut rows = text(&["let sum = a", "", "  done"]);
        let mut state = State::new(at(0, 0), 0, 3);
        let mut heard = |keys: &[Key]| {
            let mut said = None;
            for key in keys {
                let was = state.clone();
                state.key(&mut rows, *key);
                said = state.heard(&was, *key, &mut rows);
            }
            said.unwrap_or_default()
        };
        assert_eq!(heard(&[Key::Right]), "e");
        assert_eq!(heard(&[Key::Char('w')]), "sum");
        assert_eq!(heard(&[Key::Char('e'), Key::Right]), "Space");
        assert_eq!(heard(&[Key::Down]), "Blank");
        assert_eq!(heard(&[Key::Down]), "done");
        assert_eq!(heard(&[Key::Down]), "");
        assert_eq!(heard(&[Key::Char('v')]), "Selecting characters");
        assert_eq!(heard(&[Key::Char('V')]), "Selecting rows");
        assert_eq!(heard(&[Key::Escape]), "Nothing selected");
        assert_eq!(heard(&[Key::Char('/')]), "Type what to find");
        assert_eq!(heard(&[Key::Char('s'), Key::Enter]), "let sum = a");
        assert_eq!(heard(&[Key::Char('n')]), "No other match");
    }

    #[test]
    fn wide_characters_take_two_cells() {
        let line = Line { chars: "a漢b".chars().collect(), wraps: false };
        assert_eq!(cells_before(&line, 2), 3);
        assert_eq!(char_at_cell(&line, 2), 1);
        assert_eq!(char_at_cell(&line, 3), 2);
    }
}
