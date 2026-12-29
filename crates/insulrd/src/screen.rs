//! What a terminal shows, followed as its program writes it, so that a
//! window attaching later can be sent what redraws it: the lines that
//! scrolled out of view, the screen, and the modes the program set.
//!
//! The screen and the last rows to leave it are a `vt100` parser's. Older
//! rows are kept as text with their colors, a fraction of the size.

use std::collections::{BTreeSet, VecDeque};
use std::num::NonZeroU16;

use insulr_core::agents::{self, Report, Said};
use insulr_core::keys;
use insulr_core::terminals::{self, Size};
use vt100::capture::{BasicFormattedCaptureRange, BasicFormattedCaptureState, RowContents};

/// Lines kept of what has scrolled out of view, unless whoever opens the
/// terminal says otherwise, and the most it can ask for.
pub const DEFAULT_HISTORY: usize = 10_000;
pub const MAX_HISTORY: usize = 100_000;

/// Rows the parser keeps above the screen, which come back onto it when
/// the terminal gets taller. More than a terminal grows by at once.
const RECENT: usize = 256;

/// The most rows and columns a screen has, whatever size its terminal is
/// given: more than a window shows, and few enough that a size given by
/// mistake, or to do harm, can't take all of memory at 32 bytes a cell.
pub const MOST_ROWS: u16 = 500;
pub const MOST_COLS: u16 = 1000;

/// Private modes the parser doesn't follow that a program expects to stay
/// set: focus reports, the wheel as arrow keys, grapheme clusters, color
/// scheme reports and resize reports.
const KEPT_MODES: [u16; 5] = [1004, 1007, 2027, 2031, 2048];

/// The longest unfinished sequence held back from the parser. Past that
/// the parser gets it as it comes, as it does a long image.
const HELD: usize = 1 << 20;

/// What insulrd says it does of Kitty's notifications (OSC 99), when a
/// program asks: a click on one goes to the pane, one is taken at any time
/// (`o=always` is what's said without the key that names others), and it has
/// a title and a text.
const NOTIFICATIONS_READ: &str = "a=focus:o=always:p=title,body,?";
/// The longest id given back with that, in bytes.
const NOTIFICATION_ID: usize = 512;

/// The most notifications kept from one lot of output, and the longest
/// one's title and text are, in bytes. What's past either is dropped.
const NOTIFICATIONS_AT_ONCE: usize = 4;
const NOTIFICATION_TEXT: usize = 4096;
/// The most agent reports and prompts kept from one lot of output: the
/// last ones.
const REPORTS_AT_ONCE: usize = 8;

/// The longest title a program can set, in bytes. What's past it is
/// dropped.
const TITLE_TEXT: usize = 4096;

/// The longest text a program can copy with OSC 52, in bytes, once
/// decoded. A longer copy is dropped.
const COPY_TEXT: usize = 4 << 20;

/// The longest OSC the parser is given, in bytes: a little more than the
/// longest copy, which takes four bytes for every three.
const OSC_TEXT: usize = COPY_TEXT / 3 * 4 + 4096;

/// The longest place a shell can say it's in with OSC 7, in bytes: the
/// longest path there is, 4,096 bytes, with each of them percent-encoded,
/// and a machine's name. A longer one is dropped.
const DIRECTORY_TEXT: usize = 16 << 10;

/// What a command at a shell's prompt prints is followed for `insulr
/// read --last-command`: up to this much of it, in bytes, and this many
/// lines of what it scrolled.
pub(crate) const COMMAND_OUTPUT: usize = 8 << 20;
const COMMAND_LINES: usize = 10_000;
/// What's typed at the prompt is followed up to this much, in bytes, and
/// this many lines of it that scrolled.
const TYPED: usize = 1 << 20;
const TYPED_LINES: usize = 1000;

pub struct Screen {
    parser: vt100::Parser<Events>,
    scanner: Scanner,
    size: Size,
    /// What the program wrote since the scanner was last between
    /// characters and escape sequences. The parser gets it once the
    /// sequence is over, so that it's always between them, where it can be
    /// read, replayed and given another width.
    held: Vec<u8>,
    /// The parser is in the middle of a sequence, one too long to hold.
    unsettled: bool,
    /// A width to take once the parser is between sequences again.
    wanted: Option<Size>,
    /// What the command running at the shell's prompt has printed so far,
    /// on a screen of its own.
    command: Option<Command>,
    /// What the last command to end printed.
    last_command: Option<String>,
    /// What's typed at the shell's prompt, followed from where the shell
    /// said the prompt ends (OSC 133;B) until it says a command's output
    /// starts, on a screen of its own.
    typing: Option<Command>,
    /// The command line of the command running at the prompt, as it was
    /// typed there, else of the last to run.
    command_line: Option<String>,
    /// The shell has marked a prompt and no command has started since: it
    /// waits at its prompt.
    prompting: bool,
    /// What the shell's marks have said of the commands at its prompt.
    marks: Marks,
    /// The last command ended without saying its exit status, and no
    /// command has started since: a D mark that comes now says it, as
    /// vte.sh's comes in the prompt after its signal that the shell
    /// prompts.
    status_owed: bool,
    /// The exit status vte.sh's hook said the running command had, which
    /// it says before the shell prompts.
    postexec: Option<i32>,
    /// What the program said to its terminal in what was last fed that's
    /// for insulrd to pass on its own way, each with where in it the
    /// sequence ended.
    asides: Vec<(usize, Aside)>,
    /// The program was on the alternate screen after what was last fed.
    alternate: bool,
}

/// What a shell's marks (OSC 133, and vte.sh's signals) have said of the
/// commands run at its prompt, as counts, for a command typed there to be
/// followed to its end.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Marks {
    /// It has marked a prompt or a command.
    pub any: bool,
    /// How many commands have started at its prompt, and how many of those
    /// have ended.
    pub started: u64,
    pub ended: u64,
    /// The exit status the last command to end had, when its D mark said.
    pub status: Option<i32>,
    /// How many times it has said a command ended or that it prompts, as
    /// D and A marks and vte.sh's signal do.
    pub prompts: u64,
    /// How many D marks it has sent, and the exit status the last said.
    pub statuses: u64,
    pub said: Option<i32>,
    /// The exit status the last command to end had, as vte.sh's hook said
    /// it (`vte.shell.postexec`). Insulr's integration makes that right
    /// where vte.sh gets it wrong, and it's the only one from a shell whose
    /// prompt has no D mark, as with powerlevel10k's or fish's.
    pub postexec: Option<i32>,
}

/// What a program said to its terminal that insulrd passes on its own way,
/// right after the sequence that said it, or soon after.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Aside {
    /// Text it copied with OSC 52.
    Copied(Copied),
    /// How far it is, as it said with OSC 9;4, which VTE takes only as
    /// the termprops `OSC 666` sets (see `Progress::termprops`).
    Progress(Progress),
    /// It went to the alternate screen, or left it.
    Alternate(bool),
    /// It asked something insulrd answers and a window's terminal may too,
    /// in a sequence that starts at this offset. The window isn't sent it,
    /// so that the program gets one answer.
    Answered(usize),
}

/// Text a program copied with OSC 52.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Copied {
    pub text: String,
    /// For the primary selection rather than the clipboard.
    pub primary: bool,
}

/// How far a program says it is with OSC 9;4, as ConEmu reads it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Progress {
    /// 0 when it's done, 1 while it goes, 2 once it failed, 3 while it
    /// doesn't say how far it is, 4 while it's paused: as VTE's
    /// `VteProgressHint` numbers them.
    pub state: u8,
    /// In percent, when it says.
    pub value: Option<u8>,
}

impl Progress {
    /// What `OSC 9;4;<state>;<value>` says, when it's that.
    fn parse(said: &[&[u8]]) -> Option<Progress> {
        let number = |part: Option<&&[u8]>| std::str::from_utf8(part?).ok()?.trim().parse::<u32>().ok();
        let state = number(said.first()).filter(|state| *state <= 4)? as u8;
        let value = number(said.get(1)).map(|value| value.min(100) as u8).filter(|_| matches!(state, 1 | 2 | 4));
        Some(Progress { state, value })
    }

    /// The `OSC 666` that sets VTE's progress termprops to this, leaving
    /// out each that it doesn't say, which resets it.
    pub fn termprops(&self) -> String {
        let hint = match self.state {
            0 => "vte.progress.hint".to_string(),
            state => format!("vte.progress.hint={state}"),
        };
        let value = match self.value {
            Some(value) => format!("vte.progress.value={value}"),
            None => "vte.progress.value".to_string(),
        };
        format!("\x1b]666;{hint};{value}\x1b\\")
    }
}

/// A command's output, followed from where the shell said it starts, or
/// its command line, followed from where the prompt ends.
struct Command {
    parser: vt100::Parser,
    /// How much of it has been followed, in bytes, up to `most`.
    taken: usize,
    most: usize,
}

impl Command {
    fn new(size: Size) -> Command {
        let (rows, cols) = dimensions(size);
        Command { parser: vt100::Parser::new(rows, cols, COMMAND_LINES), taken: 0, most: COMMAND_OUTPUT }
    }

    /// A command line, typed from column `col` of a screen of `size`, as
    /// the line editor draws it there, so that it wraps where the
    /// terminal's screen does.
    fn typed_from(size: Size, col: u16) -> Command {
        let (rows, cols) = dimensions(size);
        let mut parser = vt100::Parser::new(rows, cols, TYPED_LINES);
        parser.process(format!("\x1b[1;{}H", col + 1).as_bytes());
        Command { parser, taken: 0, most: TYPED }
    }

    /// It has shown nothing yet.
    fn is_blank(&self) -> bool {
        self.taken < 256 && self.text().trim().is_empty()
    }

    fn take(&mut self, bytes: &[u8]) {
        let room = self.most.saturating_sub(self.taken);
        let bytes = &bytes[..bytes.len().min(room)];
        self.taken += bytes.len();
        self.parser.process(bytes);
    }

    fn text(&self) -> String {
        let mut text = String::new();
        let range = BasicFormattedCaptureRange::Full(&mut BasicFormattedCaptureState::new());
        let _ = self.parser.screen().write_contents_formatted_basic(&mut text, range);
        let mut text = plain(&text);
        text.truncate(text.trim_end().len());
        text
    }
}

/// The rows that left the parser, oldest first, as the text and color
/// sequences that draw them. Their text is kept in large blocks, one row
/// after another. An allocation for each would be scattered among the
/// parser's rows, which are far larger and come and go all the time, and
/// keep the memory between them from being used again.
#[derive(Default)]
struct Lines {
    blocks: VecDeque<String>,
    /// Each row's length in bytes, and whether the next row continues it.
    rows: VecDeque<(u32, bool)>,
    /// Where the oldest row starts in the first block.
    start: usize,
}

impl Lines {
    /// The size of a block, unless a row needs more.
    const BLOCK: usize = 64 * 1024;

    fn len(&self) -> usize {
        self.rows.len()
    }

    fn push(&mut self, text: &str, wrapped: bool) {
        match self.blocks.back_mut() {
            Some(block) if block.len() + text.len() <= block.capacity() => block.push_str(text),
            _ => {
                let mut block = String::with_capacity(Self::BLOCK.max(text.len()));
                block.push_str(text);
                self.blocks.push_back(block);
            }
        }
        self.rows.push_back((text.len() as u32, wrapped));
    }

    fn pop(&mut self) {
        let Some((len, _)) = self.rows.pop_front() else { return };
        self.start += len as usize;
        // A row is never split between blocks, so the first block's rows
        // have all gone once the start is at its end.
        if self.blocks.front().is_some_and(|block| self.start >= block.len()) {
            if self.blocks.len() > 1 {
                self.blocks.pop_front();
            } else {
                self.blocks[0].clear();
            }
            self.start = 0;
        }
    }

    fn clear(&mut self) {
        *self = Lines::default();
    }

    /// Each row's text, and whether the next row continues it.
    fn iter(&self) -> impl Iterator<Item = (&str, bool)> {
        let (mut block, mut at) = (0, self.start);
        self.rows.iter().map(move |&(len, wrapped)| {
            let len = len as usize;
            if at + len > self.blocks[block].len() {
                block += 1;
                at = 0;
            }
            let text = &self.blocks[block][at..at + len];
            at += len;
            (text, wrapped)
        })
    }
}

#[derive(Default)]
struct Events {
    lines: Lines,
    limit: usize,
    title: String,
    /// Where the shell last said it is (OSC 7), as it said it.
    directory: String,
    /// Where it said so first.
    first_directory: String,
    modes: BTreeSet<u16>,
    /// The Kitty keyboard flags the program pushed, on the main screen and
    /// on the alternate one.
    keys: [Vec<u16>; 2],
    /// The foreground and background colors a window's terminal last gave
    /// when the program asked (OSC 10 and 11), to give again while nothing
    /// is attached.
    colors: [Option<String>; 2],
    /// The OSC being handled ended with BEL, which its answer ends with too.
    bel: bool,
    /// Answers to what the program asked its terminal.
    replies: Vec<u8>,
    /// Where a row that leaves is written before it's kept.
    row: String,
    /// What the program did that insulrd tells of, since it was last asked.
    happened: Happened,
    /// A notification whose parts are still coming (OSC 99), and what its
    /// program calls it.
    coming: Option<(Vec<u8>, Notification)>,
    /// Answers insulrd gives whether or not a window is attached, to what
    /// a window's terminal doesn't know to answer.
    answers: Vec<u8>,
    /// The shell said a command's output starts (OSC 133;C), or that it
    /// ended (D), that it's prompting (A) or that its prompt ends and
    /// what's typed follows (B), since `Screen` last looked.
    command_started: bool,
    command_ended: bool,
    prompted: bool,
    prompt_ended: bool,
    /// The command line the C mark gave, if it gave one.
    command_said: Option<String>,
    /// A D mark came, with the exit status it said, if it said one.
    status_said: Option<Option<i32>>,
    /// vte.sh's hook said the exit status of the command that ran
    /// (`vte.shell.postexec`).
    postexec_said: Option<i32>,
    /// vte.sh's hook said a command starts (`vte.shell.preexec`), which
    /// counts only while no C mark has.
    command_signaled: bool,
    /// What the OSC just handled said for insulrd to pass on, if anything.
    aside: Option<Aside>,
    /// The OSC just handled asked what `Aside::Answered` is for.
    answered: bool,
    /// How far the program last said it is, while it says.
    progress: Option<Progress>,
}

/// What a terminal's program did that insulrd tells of as events.
#[derive(Debug, Default, PartialEq)]
pub struct Happened {
    /// It rang the bell.
    pub bell: bool,
    /// Its shell said where it is (OSC 7), which may be where it was.
    pub directory: bool,
    /// What it asked to have said (OSC 9, 99 and 777), the first few.
    pub notifications: Vec<Notification>,
    /// What an agent in it said it's doing (OSC 7501), and the shell's
    /// prompts between, the last few.
    pub reports: Vec<Heard>,
}

/// What tells of an agent in a terminal.
#[derive(Debug, Clone, PartialEq)]
pub enum Heard {
    /// What it said it's doing, or a full reset (`ESC c`), which clears
    /// that as `state=clear` does.
    Report(Report),
    /// The shell marked a prompt (OSC 133;A).
    Prompt,
}

/// What a program asked its terminal to say on the desktop.
#[derive(Debug, Default, Clone, PartialEq)]
pub struct Notification {
    pub title: String,
    pub body: String,
}

impl Events {
    /// The shell is prompting: the command before has ended.
    fn prompt_marked(&mut self) {
        self.command_ended = true;
        self.prompted = true;
        self.report(Heard::Prompt);
    }

    fn report(&mut self, heard: Heard) {
        if self.happened.reports.len() >= REPORTS_AT_ONCE {
            self.happened.reports.remove(0);
        }
        self.happened.reports.push(heard);
    }

    fn notify(&mut self, notification: Notification) {
        let said = !notification.title.is_empty() || !notification.body.is_empty();
        if said && self.happened.notifications.len() < NOTIFICATIONS_AT_ONCE {
            self.happened.notifications.push(notification);
        }
    }

    /// Takes a part of a notification as Kitty's protocol sends them (OSC
    /// 99): `about` is `key=value` pairs between colons, and `payload` the
    /// title or the text, or a piece of either. It's whole once a part
    /// comes without `d=0`.
    fn notification_part(&mut self, about: &[u8], payload: &[u8]) {
        let (mut id, mut kind, mut done, mut encoded) = (&b""[..], &b"title"[..], true, false);
        for pair in about.split(|b| *b == b':') {
            match pair {
                [b'i', b'=', value @ ..] => id = value,
                [b'p', b'=', value @ ..] => kind = value,
                [b'd', b'=', value @ ..] => done = value != b"0",
                [b'e', b'=', value @ ..] => encoded = value == b"1",
                _ => {}
            }
        }
        // Asking what's supported, closing one, or asking which are still
        // shown: no part of a notification.
        if matches!(kind, b"?" | b"close" | b"alive") {
            if kind == b"?" {
                let id = notification_id(id);
                let end = if self.bel { "\x07" } else { "\x1b\\" };
                self.answers.extend_from_slice(format!("\x1b]99;i={id}:p=?;{NOTIFICATIONS_READ}{end}").as_bytes());
                self.answered = true;
            }
            return;
        }
        // One at a time: a part of another starts afresh.
        if self.coming.as_ref().is_some_and(|(coming, _)| coming != id) {
            self.coming = None;
        }
        let (_, notification) = self.coming.get_or_insert_with(|| (id.to_vec(), Notification::default()));
        let into = match kind {
            b"title" => Some(&mut notification.title),
            b"body" => Some(&mut notification.body),
            // An icon, or buttons.
            _ => None,
        };
        if let Some(into) = into {
            let payload = if encoded { base64(payload) } else { payload.to_vec() };
            push_text(into, &String::from_utf8_lossy(&payload), NOTIFICATION_TEXT);
        }
        if done && let Some((_, notification)) = self.coming.take() {
            self.notify(notification);
        }
    }
}

/// `id` as an answer gives it back: only the characters Kitty's protocol
/// has in one, so that a program's output can't have others typed. 0 when
/// that leaves none, as Kitty says it.
fn notification_id(id: &[u8]) -> String {
    let allowed = id.iter().filter(|b| b.is_ascii_alphanumeric() || b"_-+.".contains(b));
    let id: String = allowed.take(NOTIFICATION_ID).map(|b| char::from(*b)).collect();
    if id.is_empty() { "0".into() } else { id }
}

/// Adds `more` to `text` on one line, without its control characters and
/// those `disarmed` takes out, up to `longest` bytes.
fn push_text(text: &mut String, more: &str, longest: usize) {
    let spaced: String = more.chars().map(|c| if matches!(c, '\n' | '\t') { ' ' } else { c }).collect();
    for c in agents::disarmed(&spaced).chars().filter(|c| !c.is_control()) {
        if text.len() + c.len_utf8() > longest {
            break;
        }
        text.push(c);
    }
}

/// `text` as a notification has it.
fn notification_text(text: &[u8]) -> String {
    let mut out = String::new();
    push_text(&mut out, &String::from_utf8_lossy(text), NOTIFICATION_TEXT);
    out
}

/// The bytes `encoded` stands for in base64, as far as it's that.
fn base64(encoded: &[u8]) -> Vec<u8> {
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

/// Whether OSC 9 with `first` after it is one of ConEmu's, which number
/// what they do (4 is progress), and not iTerm2's, whose text is to be
/// said.
fn conemu(first: &[u8]) -> bool {
    std::str::from_utf8(first).ok().and_then(|n| n.parse::<u8>().ok()).is_some_and(|n| (1..=12).contains(&n))
}

impl vt100::Callbacks for Events {
    fn set_window_title(&mut self, _: &mut vt100::Screen, title: &[u8]) {
        self.title.clear();
        push_text(&mut self.title, &String::from_utf8_lossy(title), TITLE_TEXT);
    }

    fn audible_bell(&mut self, _: &mut vt100::Screen) {
        self.happened.bell = true;
    }

    /// OSC 52, copying, which is all insulrd takes of it: a program asking
    /// what the clipboard holds gets no answer. `p` alone is the primary
    /// selection; `c`, `s` or nothing, as most programs send, the
    /// clipboard.
    fn copy_to_clipboard(&mut self, _: &mut vt100::Screen, targets: &[u8], data: &[u8]) {
        let text = base64(data);
        if !text.is_empty() && text.len() <= COPY_TEXT {
            let primary = !targets.is_empty() && targets.iter().all(|t| *t == b'p');
            self.aside = Some(Aside::Copied(Copied { text: String::from_utf8_lossy(&text).into_owned(), primary }));
        }
    }

    fn unhandled_osc(&mut self, _: &mut vt100::Screen, params: &[&[u8]]) {
        match params {
            [b"7", uri @ ..] => {
                let uri = uri.join(&b';');
                if uri.len() > DIRECTORY_TEXT {
                    return;
                }
                self.directory = String::from_utf8_lossy(&uri).into_owned();
                if self.first_directory.is_empty() {
                    self.first_directory = self.directory.clone();
                }
                self.happened.directory = true;
            }
            // ConEmu's progress, which VTE takes only as termprops.
            [b"9", b"4", said @ ..] => {
                if let Some(progress) = Progress::parse(said) {
                    self.progress = Some(progress).filter(|p| p.state != 0);
                    self.aside = Some(Aside::Progress(progress));
                }
            }
            // The termprops themselves, as a program or a replay can set
            // them: how far it is, for a replay to give again, and vte.sh's
            // signals. Those come from the shell's hooks, so they're there
            // when the marks in its prompt aren't, as with a prompt made
            // afresh at each prompt (powerlevel10k's, starship's): a prompt,
            // as A is, and a command starting, as C is.
            [b"666", props @ ..] => {
                for prop in props.iter() {
                    match *prop {
                        b"vte.shell.precmd!" => self.prompt_marked(),
                        b"vte.shell.preexec!" => self.command_signaled = true,
                        _ => {}
                    }
                    if let Some(status) = prop.strip_prefix(b"vte.shell.postexec=") {
                        self.postexec_said = std::str::from_utf8(status).ok().and_then(|s| s.parse().ok());
                    }
                }
                for prop in props.iter().filter_map(|prop| prop.strip_prefix(b"vte.progress.")) {
                    match prop {
                        b"hint" | b"hint=0" => self.progress = None,
                        [b'h', b'i', b'n', b't', b'=', state @ ..] => {
                            let value = self.progress.and_then(|p| p.value);
                            if let Some(progress) = Progress::parse(&[state]) {
                                self.progress = Some(Progress { value, ..progress });
                            }
                        }
                        [b'v', b'a', b'l', b'u', b'e', b'=', value @ ..] => {
                            let value = std::str::from_utf8(value).ok().and_then(|v| v.parse::<u32>().ok());
                            if let (Some(progress), Some(value)) = (self.progress.as_mut(), value) {
                                progress.value = Some(value.min(100) as u8);
                            }
                        }
                        b"value" => {
                            if let Some(progress) = self.progress.as_mut() {
                                progress.value = None;
                            }
                        }
                        _ => {}
                    }
                }
            }
            // iTerm2's, which Codex sends too: all of it is the text.
            [b"9", first, rest @ ..] if !conemu(first) => {
                let body = notification_text(&[&[*first], rest].concat().join(&b';'));
                self.notify(Notification { title: String::new(), body });
            }
            // rxvt-unicode's, which Ghostty reads.
            [b"777", b"notify", title, body @ ..] => {
                let (title, body) = (notification_text(title), notification_text(&body.join(&b';')));
                self.notify(Notification { title, body });
            }
            [b"99", about, payload @ ..] => self.notification_part(about, &payload.join(&b';')),
            // An agent saying what it's doing, or asking whether that's
            // read, which a window's terminal doesn't answer.
            [b"7501", data @ ..] => {
                let data = data.join(&b';');
                if data == b"?" {
                    let end = if self.bel { "\x07" } else { "\x1b\\" };
                    self.answers.extend_from_slice(format!("\x1b]7501;{}{end}", agents::ANSWER).as_bytes());
                } else if let Some(report) = Report::parse(&data) {
                    self.report(Heard::Report(report));
                }
            }
            // A shell's marks: where a command's output starts, with its
            // command line if the shell says it, and where it ends or the
            // next prompt does.
            [b"133", mark, rest @ ..] => match mark.first() {
                Some(b'B') => self.prompt_ended = true,
                Some(b'C') => {
                    self.command_started = true;
                    self.command_said = said_command_line(rest);
                }
                Some(b'D') => {
                    self.command_ended = true;
                    let status = rest.first().and_then(|status| std::str::from_utf8(status).ok()?.parse().ok());
                    self.status_said = Some(status);
                }
                Some(b'A') => self.prompt_marked(),
                _ => {}
            },
            // Each color after the first is the next one's.
            [first @ (b"10" | b"11"), colors @ ..] => {
                let first = usize::from(first[1] - b'0');
                for (i, color) in colors.iter().enumerate() {
                    let Some(known) = self.colors.get_mut(first + i) else { break };
                    if *color != b"?" {
                        // Set by the program: what the window said no longer
                        // holds.
                        *known = None;
                    } else if let Some(value) = known {
                        let end = if self.bel { "\x07" } else { "\x1b\\" };
                        self.replies.extend_from_slice(format!("\x1b]{};{value}{end}", 10 + first + i).as_bytes());
                    }
                }
            }
            [b"110"] => self.colors[0] = None,
            [b"111"] => self.colors[1] = None,
            _ => {}
        }
    }

    fn unhandled_csi(
        &mut self,
        screen: &mut vt100::Screen,
        i1: Option<u8>,
        i2: Option<u8>,
        params: &[&[u16]],
        c: char,
    ) {
        let param = |i: usize| params.get(i).and_then(|p| p.first()).copied().unwrap_or(0);
        let keys = &mut self.keys[usize::from(screen.alternate_screen())];
        match (i1, i2, c) {
            (None, None, 'n') if param(0) == 5 => self.replies.extend_from_slice(b"\x1b[0n"),
            (None, None, 'n') if param(0) == 6 => {
                let (row, col) = screen.cursor_position();
                self.replies.extend_from_slice(format!("\x1b[{};{}R", row + 1, col + 1).as_bytes());
            }
            (None, None, 'c') if param(0) == 0 => self.replies.extend_from_slice(b"\x1b[?62;22c"),
            (Some(b'>'), None, 'c') if param(0) == 0 => self.replies.extend_from_slice(b"\x1b[>1;10;0c"),
            (Some(b'>'), None, 'q') if param(0) == 0 => {
                let version = format!("\x1bP>|insulr {}\x1b\\", env!("CARGO_PKG_VERSION"));
                self.replies.extend_from_slice(version.as_bytes());
            }
            // Only flags a program pushed say the window's terminal has the
            // protocol: one that hasn't any doesn't answer.
            (Some(b'?'), None, 'u') => {
                if let Some(flags) = keys.last() {
                    self.replies.extend_from_slice(format!("\x1b[?{flags}u").as_bytes());
                }
            }
            (Some(b'?'), Some(b'$'), 'p') => {
                let mode = param(0);
                if let Some(set) = mode_set(screen, &self.modes, mode) {
                    let state = if set { 1 } else { 2 };
                    self.replies.extend_from_slice(format!("\x1b[?{mode};{state}$y").as_bytes());
                }
            }
            (Some(b'?'), None, 'h' | 'l') => {
                for mode in params.iter().filter_map(|p| p.first()).filter(|m| KEPT_MODES.contains(m)) {
                    if c == 'h' {
                        self.modes.insert(*mode);
                    } else {
                        self.modes.remove(mode);
                    }
                }
            }
            (Some(b'>'), None, 'u') => {
                // Terminals keep a few and drop the oldest.
                if keys.len() >= 16 {
                    keys.remove(0);
                }
                keys.push(param(0));
            }
            (Some(b'<'), None, 'u') => {
                let left = keys.len().saturating_sub(usize::from(param(0).max(1)));
                keys.truncate(left);
            }
            (Some(b'='), None, 'u') => {
                let now = keys.pop().unwrap_or(0);
                keys.push(match param(1) {
                    2 => now | param(0),
                    3 => now & !param(0),
                    _ => param(0),
                });
            }
            _ => {}
        }
    }

    fn on_scroll(&mut self, row: RowContents<'_>, alternate_screen: bool) {
        if alternate_screen || self.limit == 0 {
            return;
        }
        let mut state = BasicFormattedCaptureState::new();
        self.row.clear();
        let _ = row.write_formatted_basic(&mut self.row, &mut state);
        // Written again with the state the first writing left, a row starts
        // with a newline unless it wraps onto the next: the first character
        // says which.
        let mut first = First(None);
        let _ = row.write_formatted_basic(&mut first, &mut state);
        self.lines.push(&self.row, first.0 != Some('\n'));
        if self.lines.len() > self.limit {
            self.lines.pop();
        }
    }
}

/// Takes the first character written to it and stops the writing there.
pub(crate) struct First(pub(crate) Option<char>);

impl std::fmt::Write for First {
    fn write_str(&mut self, s: &str) -> std::fmt::Result {
        match s.chars().next() {
            Some(c) => {
                self.0 = Some(c);
                Err(std::fmt::Error)
            }
            None => Ok(()),
        }
    }
}

/// Whether private mode `mode` is set, for a mode this knows about, which
/// is one any terminal has or one the program set: a mode it hasn't set
/// the window's terminal may not have.
fn mode_set(screen: &vt100::Screen, kept: &BTreeSet<u16>, mode: u16) -> Option<bool> {
    use vt100::{MouseProtocolEncoding as Encoding, MouseProtocolMode as Mouse};
    let mouse = |m: Mouse| Some(screen.mouse_protocol_mode() == m);
    match mode {
        1 => Some(screen.application_cursor()),
        25 => Some(!screen.hide_cursor()),
        47 | 1049 => Some(screen.alternate_screen()),
        9 => mouse(Mouse::Press),
        1000 => mouse(Mouse::PressRelease),
        1002 => mouse(Mouse::ButtonMotion),
        1003 => mouse(Mouse::AnyMotion),
        1005 => Some(screen.mouse_protocol_encoding() == Encoding::Utf8),
        1006 => Some(screen.mouse_protocol_encoding() == Encoding::Sgr),
        2004 => Some(screen.bracketed_paste()),
        _ => kept.contains(&mode).then_some(true),
    }
}

impl Screen {
    /// An empty screen that keeps `history` lines of what scrolls out of
    /// it.
    pub fn new(size: Size, history: usize) -> Screen {
        let events = Events { limit: history.min(MAX_HISTORY), ..Events::default() };
        let (rows, cols) = dimensions(size);
        Screen {
            parser: vt100::Parser::new_with_callbacks(rows, cols, RECENT, events),
            scanner: Scanner::default(),
            size,
            held: Vec::new(),
            unsettled: false,
            wanted: None,
            command: None,
            last_command: None,
            typing: None,
            command_line: None,
            prompting: false,
            marks: Marks::default(),
            status_owed: false,
            postexec: None,
            asides: Vec::new(),
            alternate: false,
        }
    }

    /// A screen as `saved` (from `replay`) draws it.
    pub fn load(size: Size, history: usize, saved: &[u8]) -> Screen {
        let mut screen = Screen::new(size, history);
        screen.feed(saved);
        // What draws it again isn't the program's doing.
        screen.happened();
        screen.answers();
        screen.asides();
        screen
    }

    /// The size it was last given.
    pub fn size(&self) -> Size {
        self.wanted.unwrap_or(self.size)
    }

    pub fn title(&self) -> &str {
        &self.parser.callbacks().title
    }

    /// How far the program last said it is (OSC 9;4), while it says.
    pub fn progress(&self) -> Option<Progress> {
        self.parser.callbacks().progress
    }

    /// Where the shell last said it is (OSC 7), as it said it: a `file:`
    /// URI. Empty until it says.
    pub fn directory(&self) -> &str {
        &self.parser.callbacks().directory
    }

    /// Where the shell first said it is, as `directory`.
    pub fn first_directory(&self) -> &str {
        &self.parser.callbacks().first_directory
    }

    /// What the program did since this was last asked that insulrd tells
    /// of.
    pub fn happened(&mut self) -> Happened {
        std::mem::take(&mut self.parser.callbacks_mut().happened)
    }

    /// What the program said in what was last fed for insulrd to pass on
    /// its own way, each with the offset in it where its sequence ended.
    pub fn asides(&mut self) -> Vec<(usize, Aside)> {
        std::mem::take(&mut self.asides)
    }

    /// The answers to what the program asked that insulrd gives whether or
    /// not a window is attached, since this was last asked.
    pub fn answers(&mut self) -> Vec<u8> {
        std::mem::take(&mut self.parser.callbacks_mut().answers)
    }

    /// Whether the program asked for pastes to come bracketed.
    pub fn bracketed_paste(&self) -> bool {
        self.parser.screen().bracketed_paste()
    }

    /// The modes the program set that change what keys send: the
    /// application cursor mode, and the Kitty keyboard flags it pushed on
    /// the screen in use.
    pub fn key_modes(&self) -> keys::Modes {
        let screen = self.parser.screen();
        let pushed = &self.parser.callbacks().keys[usize::from(screen.alternate_screen())];
        keys::Modes { cursor: screen.application_cursor(), kitty: pushed.last().copied().unwrap_or(0) }
    }

    /// The line the cursor is on, as far as it's written: the text of the
    /// rows it wrapped from, that of the cursor's row, and the cursor's
    /// column there. `None` on the alternate screen.
    pub fn cursor_line(&self) -> Option<(String, String, u16)> {
        let screen = self.parser.screen();
        if screen.alternate_screen() {
            return None;
        }
        let (row, col) = screen.cursor_position();
        let (_, cols) = screen.size();
        let rows: Vec<String> = screen.rows(0, cols.get()).take(usize::from(row) + 1).collect();
        let mut start = row;
        while start > 0 && screen.row_wrapped(start - 1) {
            start -= 1;
        }
        let at = usize::from(row);
        Some((rows.get(usize::from(start)..at)?.concat(), rows.get(at)?.clone(), col))
    }

    /// The last `lines` of what the terminal shows, down to the one the
    /// cursor is on, each with the rows it wrapped to.
    pub fn last_lines(&self, lines: usize) -> String {
        let screen = self.parser.screen();
        let (row, _) = screen.cursor_position();
        let (_, cols) = screen.size();
        let mut text = String::new();
        for (at, shown) in (0..=row).zip(screen.rows(0, cols.get())) {
            text.push_str(&shown);
            if !screen.row_wrapped(at) {
                text.push('\n');
            }
        }
        let shown: Vec<&str> = text.lines().map(str::trim_end).collect();
        shown[shown.len().saturating_sub(lines)..].join("\n")
    }

    /// What the terminal shows, as text, after at most `history` lines from
    /// above it. On the alternate screen those are the main screen's.
    pub fn as_text(&mut self, history: usize) -> String {
        let contents = self.parser.screen().contents();
        let shown = contents.lines().map(str::trim_end).collect::<Vec<_>>().join("\n");
        if history == 0 {
            return shown;
        }
        let alternate = self.parser.screen().alternate_screen();
        let mut main = String::new();
        for (text, wrapped) in self.parser.callbacks().lines.iter() {
            main.push_str(&plain(text));
            if !wrapped {
                main.push('\n');
            }
        }
        // The parser only shows the screen in use, which mode 47 switches
        // without changing either, between sequences.
        let behind = alternate && self.at_rest();
        if behind {
            self.parser.process(b"\x1b[?47l");
        }
        if !alternate || behind {
            let mut recent = String::new();
            let range = BasicFormattedCaptureRange::Full(&mut BasicFormattedCaptureState::new());
            let _ = self.parser.screen().write_contents_formatted_basic(&mut recent, range);
            main.push_str(&plain(&recent));
        }
        if behind {
            self.parser.process(b"\x1b[?47h");
        }
        let lines: Vec<&str> = main.trim_end().lines().map(str::trim_end).collect();
        // On the main screen, what's shown is the end of its lines.
        let wanted = if alternate { history } else { history.saturating_add(shown.lines().count()) };
        let mut text = lines[lines.len().saturating_sub(wanted)..].join("\n");
        if alternate {
            if !text.is_empty() {
                text.push('\n');
            }
            text.push_str(&shown);
        }
        text
    }

    /// What the screen shows, a line to a row, with what colors each run
    /// of it as an SGR sequence that sets all of that afresh: `ESC [ 0`,
    /// then bold, faint, italic, underline and inverse as 1, 2, 3, 4 and
    /// 7, and the colors as `38;5;n` or `38;2;r;g;b`, and `48` likewise,
    /// then `m`. A wide character's second cell is left out, and so is
    /// what's blank at the end of a row.
    pub fn colored(&self) -> String {
        let screen = self.parser.screen();
        let (rows, cols) = screen.size();
        let mut out = String::new();
        for row in 0..rows.get() {
            if row > 0 {
                out.push('\n');
            }
            let cells: Vec<&vt100::Cell> = (0..cols.get()).filter_map(|col| screen.cell(row, col)).collect();
            // Up to the last cell that shows something: text, or a
            // color behind it.
            let end = cells
                .iter()
                .rposition(|cell| cell.has_contents() || cell.bgcolor() != vt100::Color::Default || cell.inverse())
                .map_or(0, |at| at + 1);
            let mut last = String::from("\x1b[0m");
            for cell in cells[..end].iter().filter(|cell| !cell.is_wide_continuation()) {
                let sgr = sgr_of(cell);
                if sgr != last {
                    out.push_str(&sgr);
                    last = sgr;
                }
                match cell.contents() {
                    "" => out.push(' '),
                    text => out.extend(text.chars().filter(|c| !c.is_control())),
                }
            }
        }
        out
    }

    /// Whether the shell waits at its prompt, as its OSC 133 marks say: it
    /// marked a prompt, and no command's output has started since. Without
    /// the marks, it's never said to.
    pub fn prompting(&self) -> bool {
        self.prompting
    }

    /// What the command at the shell's prompt printed, as the shell's OSC
    /// 133 marks say: the one running now, else the last to end.
    pub fn last_command(&self) -> Option<String> {
        self.command.as_ref().map(Command::text).or_else(|| self.last_command.clone())
    }

    /// The command line of that command, as it was typed at the prompt,
    /// when the shell's marks said where the prompt ended.
    pub fn last_command_line(&self) -> Option<String> {
        self.command_line.clone()
    }

    /// What the shell's marks have said of the commands at its prompt.
    pub fn marks(&self) -> Marks {
        self.marks
    }

    /// Takes what the terminal's program wrote. Returns the answers to what
    /// it asked its terminal, for when no window is attached to answer.
    pub fn feed(&mut self, bytes: &[u8]) -> Vec<u8> {
        self.asides.clear();
        // Up to `done` the parser has had; up to `rest` ends between
        // sequences.
        let (mut done, mut rest) = (0, 0);
        let between = self.held.is_empty() && !self.unsettled;
        for (i, byte) in bytes.iter().enumerate() {
            let ended = self.scanner.advance(*byte);
            let from = rest;
            if self.scanner.state == State::Ground {
                rest = i + 1;
            }
            let Some(ended) = ended else {
                // The end of a sequence too long to hold goes by itself.
                if self.unsettled && rest > from {
                    self.process(&bytes[done..rest]);
                    done = rest;
                }
                continue;
            };
            if let Ended::Osc { bel } = ended {
                self.parser.callbacks_mut().bel = bel;
            }
            self.process(&bytes[done..rest]);
            done = rest;
            let events = self.parser.callbacks_mut();
            if let Some(aside) = events.aside.take() {
                self.asides.push((rest, aside));
            }
            let events = self.parser.callbacks_mut();
            // The windows have the start of one that began in what was fed
            // before, so they get the rest of it too.
            if std::mem::take(&mut events.answered) && (between || from > 0) && is_an_osc(&bytes[from..rest]) {
                self.asides.push((rest, Aside::Answered(from)));
            }
            let events = self.parser.callbacks_mut();
            match ended {
                // Clearing the scrollback clears the lines kept here too.
                Ended::ClearScrollback => events.lines.clear(),
                // The parser forgets the rest itself.
                Ended::Reset => {
                    events.lines.clear();
                    events.modes.clear();
                    events.keys = Default::default();
                    let clear = Report {
                        said: Said::Clear,
                        kind: None,
                        app: None,
                        id: None,
                        progress: None,
                        title: None,
                        message: None,
                    };
                    events.report(Heard::Report(clear));
                }
                Ended::Osc { .. } => {}
            }
        }
        self.process(&bytes[done..rest]);
        let alternate = self.parser.screen().alternate_screen();
        if std::mem::replace(&mut self.alternate, alternate) != alternate {
            self.asides.push((rest, Aside::Alternate(alternate)));
        }
        let unfinished = &bytes[rest..bytes.len() - self.scanner.past(bytes.len())];
        if !unfinished.is_empty() {
            if self.unsettled || self.held.len() + unfinished.len() > HELD {
                self.parser.process(&std::mem::take(&mut self.held));
                self.parser.process(unfinished);
                self.unsettled = true;
            } else {
                self.held.extend_from_slice(unfinished);
            }
        }
        if let Some(size) = self.wanted.filter(|_| self.at_rest()) {
            self.resize(size);
        }
        std::mem::take(&mut self.parser.callbacks_mut().replies)
    }

    /// Gives the parser what's held and `bytes`, which end between
    /// sequences, and the command running at the prompt its output.
    fn process(&mut self, bytes: &[u8]) {
        if bytes.is_empty() {
            return;
        }
        // In one piece: the parser drops what follows a character that
        // reaches it in two (vte 0.15.0), and what's held can be the start
        // of one.
        let joined;
        let bytes = if self.held.is_empty() {
            bytes
        } else {
            joined = [std::mem::take(&mut self.held).as_slice(), bytes].concat();
            &joined
        };
        self.parser.process(bytes);
        // A mark ends `bytes`, so what came before it is the command's, or
        // was typed at the prompt. The end of a sequence whose start they
        // weren't given would be text to them.
        if !std::mem::take(&mut self.unsettled) {
            for followed in [&mut self.command, &mut self.typing].into_iter().flatten() {
                followed.take(bytes);
            }
        }
        let events = self.parser.callbacks_mut();
        let (started, ended) = (std::mem::take(&mut events.command_started), std::mem::take(&mut events.command_ended));
        let (said, signaled) = (events.command_said.take(), std::mem::take(&mut events.command_signaled));
        let typing = std::mem::take(&mut events.prompt_ended);
        let status = events.status_said.take();
        if let Some(status) = events.postexec_said.take() {
            self.postexec = Some(status);
        }
        let prompted = std::mem::take(&mut events.prompted);
        self.marks.any |= started || ended || signaled || typing || prompted;
        if prompted {
            self.prompting = true;
            self.typing = None;
        }
        if ended {
            self.marks.prompts += 1;
        }
        if let Some(status) = status {
            self.marks.statuses += 1;
            self.marks.said = status;
        }
        if ended && let Some(command) = self.command.take() {
            self.last_command = Some(command.text());
            self.marks.ended += 1;
            self.marks.status = status.flatten();
            self.marks.postexec = self.postexec.take();
            self.status_owed = status.is_none();
        } else if let Some(status) = status.filter(|_| std::mem::take(&mut self.status_owed)) {
            self.marks.status = status;
        }
        // A prompt drawn again, as the line editor does, starts it again.
        if typing {
            let (_, col) = self.parser.screen().cursor_position();
            self.typing = Some(Command::typed_from(self.size(), col));
        }
        if started || (signaled && self.command.is_none()) {
            self.start_command(said);
        }
    }

    /// A command's output starts, with the command line the shell gave,
    /// else as it was typed after the prompt. A mark again before the
    /// command has shown anything, as when more than one of a shell's hooks
    /// sends one, is the same command, which keeps the line it has unless
    /// this one gives one.
    fn start_command(&mut self, said: Option<String>) {
        let typed = self.typing.take().map(|typed| typed.text().trim_start().to_string());
        let again = self.command.as_ref().is_some_and(Command::is_blank);
        let kept = if again { self.command_line.take() } else { None };
        self.command_line = said.or(typed).or(kept);
        if !again {
            self.command = Some(Command::new(self.size()));
            self.marks.started += 1;
            self.status_owed = false;
            self.postexec = None;
        }
        self.prompting = false;
    }

    /// Gives the screen another size. A taller one gets back the rows that
    /// last left it, as terminals do. At another width, lines are wrapped
    /// again to fit, as VTE wraps them: the parser would cut them off, and
    /// what was cut wouldn't come back with the width. In the middle of a
    /// sequence too long to hold, a width waits for its end.
    pub fn resize(&mut self, size: Size) {
        if size.cols != self.size.cols && !self.at_rest() {
            self.wanted = Some(size);
            return;
        }
        self.wanted = None;
        let (rows, cols) = dimensions(size);
        if size.cols == self.size.cols {
            self.parser.set_size(rows, cols);
        } else {
            self.rewrap(rows, cols);
        }
        self.size = size;
    }

    /// Remembers what a window's terminal answered when the program asked
    /// for color `index` (0 for the foreground, 1 for the background).
    pub fn remember_color(&mut self, index: usize, color: String) {
        if let Some(known) = self.parser.callbacks_mut().colors.get_mut(index) {
            *known = Some(color);
        }
    }

    /// Makes the parser again at another width, with the main screen's
    /// lines written to it afresh so that they wrap where they now must.
    fn rewrap(&mut self, rows: NonZeroU16, cols: NonZeroU16) {
        let alternate = self.parser.screen().alternate_screen();
        if alternate {
            self.parser.process(b"\x1b[?47l");
        }
        let main = self.main_lines();
        if alternate {
            self.parser.process(b"\x1b[?47h");
        }
        // What the old parser's change of size scrolls out is in `main`
        // already, so it isn't to be kept twice.
        let events = std::mem::take(self.parser.callbacks_mut());
        self.parser.set_size(rows, cols);
        let screen = self.parser.screen();
        let mut rest = String::new();
        if alternate {
            // Cut or padded to fit: what draws on the alternate screen
            // draws it again when the size changes.
            rest.push_str("\x1b[?1049h");
            rest.push_str(&screen.contents_formatted());
        } else if screen.hide_cursor() {
            rest.push_str("\x1b[?25l");
        }
        rest.push_str(&screen.input_mode_formatted());
        let mut parser = vt100::Parser::new_with_callbacks(rows, cols, RECENT, events);
        parser.process(main.as_bytes());
        // The sequences in `rest` that the parser doesn't follow are in
        // `events` as they were; they aren't the program's to count again.
        let events = std::mem::take(parser.callbacks_mut());
        parser.process(rest.as_bytes());
        *parser.callbacks_mut() = events;
        self.parser = parser;
    }

    /// What writes the main screen's lines, and those that last scrolled
    /// out of it, on a screen of any width, leaving the cursor where it
    /// was when that's at the end of them, as at a shell's prompt.
    fn main_lines(&self) -> String {
        let screen = self.parser.screen();
        let (rows, cols) = screen.size();
        let (row, col) = screen.cursor_position();
        let mut lines = String::new();
        let range = BasicFormattedCaptureRange::Full(&mut BasicFormattedCaptureState::new());
        let _ = screen.write_contents_formatted_basic(&mut lines, range);
        // Without the empty rows under the cursor, which would scroll the
        // rest up.
        let mut kept = lines.as_str();
        let mut under = rows.get().saturating_sub(row + 1);
        while let Some(rest) = kept.strip_suffix('\n').filter(|_| under > 0) {
            kept = rest;
            under -= 1;
        }
        let mut out = kept.replace('\n', "\r\n");
        out.push_str("\x1b[m");
        out.push_str(&screen.attributes_formatted());
        if under == 0 {
            // The cursor past what's written on its row.
            let written = (0..cols.get()).rev().find(|c| screen.cell(row, *c).is_some_and(vt100::Cell::has_contents));
            let end = written.map_or(0, |c| c + 1);
            if col > end {
                out.push_str(&format!("\x1b[{}C", col - end));
            }
        }
        out
    }

    /// Whether the parser is between characters and escape sequences,
    /// where `replay` can read the main screen from behind the alternate
    /// one. It is unless the program is writing a sequence too long to
    /// hold back from it.
    fn at_rest(&self) -> bool {
        !self.unsettled
    }

    /// What draws this on a terminal of the same size: with `history`, an
    /// empty one, which gets the lines that scrolled out of view first;
    /// without, one that showed this terminal before, whose screen is
    /// redrawn. It ends with the start of the sequence the program is in
    /// the middle of, whose end comes next.
    pub fn replay(&mut self, history: bool) -> Vec<u8> {
        let alternate = self.parser.screen().alternate_screen();
        let at_rest = self.at_rest();
        let mut out = String::new();
        if history {
            for (text, wrapped) in self.parser.callbacks().lines.iter() {
                out.push_str(text);
                out.push_str("\x1b[m");
                if !wrapped {
                    out.push_str("\r\n");
                }
            }
        } else {
            // Ends a sequence it was in the middle of when it stopped
            // showing this.
            out.push_str("\x18\x1b[?1049l");
        }
        // The parser only shows the screen in use. Mode 47 switches between
        // them and changes neither, but in the middle of the program's own
        // escape sequence it would break that one, so the main screen is
        // then left empty.
        let main = !alternate || at_rest;
        if alternate && at_rest {
            self.parser.process(b"\x1b[?47l");
        }
        if main {
            if history {
                let mut recent = String::new();
                let range = BasicFormattedCaptureRange::Full(&mut BasicFormattedCaptureState::new());
                let _ = self.parser.screen().write_contents_formatted_basic(&mut recent, range);
                out.push_str(&recent.replace('\n', "\r\n"));
            }
            out.push_str(&self.parser.screen().contents_formatted());
            self.push_keys(&mut out, false);
        }
        if alternate {
            if at_rest {
                self.parser.process(b"\x1b[?47h");
            }
            out.push_str("\x1b[?1049h");
            out.push_str(&self.parser.screen().contents_formatted());
            self.push_keys(&mut out, true);
        }
        out.push_str(&self.parser.screen().input_mode_formatted());
        let events = self.parser.callbacks();
        for mode in &events.modes {
            out.push_str(&format!("\x1b[?{mode}h"));
        }
        if !events.title.is_empty() {
            out.push_str(&format!("\x1b]2;{}\x1b\\", printable(&events.title)));
        }
        if !events.directory.is_empty() {
            out.push_str(&format!("\x1b]7;{}\x1b\\", printable(&events.directory)));
        }
        if let Some(progress) = &events.progress {
            out.push_str(&progress.termprops());
        }
        // One that showed this before may have it from then.
        if alternate || !history {
            out.push_str(&terminals::alternate_termprop(alternate));
        }
        if !at_rest {
            // The start of a string too long to hold is gone: the rest of it
            // goes into one that's ignored, ended where it ends.
            match self.scanner.state {
                State::Text => out.push_str("\x1b]"),
                State::TextEscape => out.push_str("\x1b]\x1b"),
                _ => {}
            }
        }
        let mut out = out.into_bytes();
        out.extend_from_slice(&self.held);
        out
    }

    fn push_keys(&self, out: &mut String, alternate: bool) {
        for flags in &self.parser.callbacks().keys[usize::from(alternate)] {
            out.push_str(&format!("\x1b[>{flags}u"));
        }
    }

    #[cfg(test)]
    fn text(&self) -> String {
        self.parser.screen().contents()
    }

    #[cfg(test)]
    fn lines(&self) -> Vec<String> {
        self.parser.callbacks().lines.iter().map(|(text, _)| text.to_string()).collect()
    }
}

/// The rows and columns of `size`, at least one of each and at most
/// `MOST_ROWS` and `MOST_COLS`.
fn dimensions(size: Size) -> (NonZeroU16, NonZeroU16) {
    let fit = |n: u16, most: u16| NonZeroU16::new(n.min(most)).unwrap_or(NonZeroU16::MIN);
    (fit(size.rows, MOST_ROWS), fit(size.cols, MOST_COLS))
}

/// The SGR sequence that `Screen::colored` gives `cell`'s look.
fn sgr_of(cell: &vt100::Cell) -> String {
    let mut sgr = String::from("\x1b[0");
    for (on, code) in
        [(cell.bold(), "1"), (cell.dim(), "2"), (cell.italic(), "3"), (cell.underline(), "4"), (cell.inverse(), "7")]
    {
        if on {
            sgr.push(';');
            sgr.push_str(code);
        }
    }
    for (color, layer) in [(cell.fgcolor(), 38), (cell.bgcolor(), 48)] {
        match color {
            vt100::Color::Default => {}
            vt100::Color::Idx(i) => sgr.push_str(&format!(";{layer};5;{i}")),
            vt100::Color::Rgb(r, g, b) => sgr.push_str(&format!(";{layer};2;{r};{g};{b}")),
        }
    }
    sgr.push('m');
    sgr
}

/// `text` without the control characters that would end the sequence it's
/// sent in.
fn printable(text: &str) -> String {
    text.chars().filter(|c| !c.is_control()).collect()
}

/// `formatted` without its escape sequences and control characters, but
/// for its line breaks: the text a person reads.
pub(crate) fn plain(formatted: &str) -> String {
    let mut out = String::with_capacity(formatted.len());
    let mut chars = formatted.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '\x1b' => match chars.next() {
                Some('[') => while chars.next().is_some_and(|c| !('\x40'..='\x7e').contains(&c)) {},
                Some(']' | 'P' | '_' | '^' | 'X') => {
                    while let Some(c) = chars.next() {
                        if c == '\x07' || (c == '\x1b' && chars.next_if_eq(&'\\').is_some()) {
                            break;
                        }
                    }
                }
                _ => {}
            },
            '\n' | '\t' => out.push(c),
            c if c.is_control() => {}
            c => out.push(c),
        }
    }
    out
}

/// The command line a shell's C mark gives after the mark, as `cmdline_url=`
/// with what isn't a letter or digit percent-encoded, or as `cmdline=`, in
/// which a `;` splits it among the params.
fn said_command_line(params: &[&[u8]]) -> Option<String> {
    params.iter().enumerate().find_map(|(i, param)| {
        if let Some(url) = param.strip_prefix(b"cmdline_url=") {
            return Some(String::from_utf8_lossy(&percent_decoded(url)).into_owned());
        }
        let first = param.strip_prefix(b"cmdline=")?;
        let line = [first].into_iter().chain(params[i + 1..].iter().copied()).collect::<Vec<_>>().join(&b';');
        Some(String::from_utf8_lossy(&line).into_owned())
    })
}

/// `bytes` with each `%` and two hex digits as the byte they say.
fn percent_decoded(bytes: &[u8]) -> Vec<u8> {
    let hex = |b: u8| char::from(b).to_digit(16);
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        let escaped =
            (bytes[i] == b'%').then(|| Some(hex(*bytes.get(i + 1)?)? * 16 + hex(*bytes.get(i + 2)?)?)).flatten();
        match escaped {
            Some(byte) => {
                out.push(byte as u8);
                i += 3;
            }
            None => {
                out.push(bytes[i]);
                i += 1;
            }
        }
    }
    out
}

/// Whether `typed` is nothing but a terminal's answers to what its program
/// asked, or its saying it lost focus: what a window's terminal sends of
/// itself, not what someone typed there.
pub fn only_answers(typed: &[u8]) -> bool {
    let mut rest = typed;
    while !rest.is_empty() {
        let [0x1b, kind, body @ ..] = rest else { return false };
        rest = match kind {
            b'[' => {
                let Some(end) = body.iter().position(|b| !(0x20..=0x3f).contains(b)) else { return false };
                let answer = match body[end] {
                    b'R' | b'c' | b'n' | b'y' | b't' => true,
                    b'u' => body.first() == Some(&b'?'),
                    b'O' => end == 0,
                    _ => false,
                };
                if !answer {
                    return false;
                }
                &body[end + 1..]
            }
            b']' | b'P' | b'_' | b'^' => match body.iter().position(|b| matches!(b, 0x07 | 0x1b)) {
                Some(end) if body[end] == 0x07 => &body[end + 1..],
                Some(end) if body.get(end + 1) == Some(&b'\\') => &body[end + 2..],
                _ => return false,
            },
            _ => return false,
        };
    }
    true
}

/// Whether `bytes` are one OSC and no more, rather than one that the next
/// sequence ended.
fn is_an_osc(bytes: &[u8]) -> bool {
    let body = bytes.strip_prefix(b"\x1b]").unwrap_or_default();
    body.strip_suffix(b"\x07").or_else(|| body.strip_suffix(b"\x1b\\")).is_some_and(|body| !body.contains(&0x1b))
}

/// Finds a window's terminal's answers to the program's color queries
/// (OSC 10 and 11) in what it sends, which may come in more than one part.
#[derive(Default)]
pub struct ColorAnswers {
    /// The start of an answer the last part ended in.
    partial: Vec<u8>,
}

impl ColorAnswers {
    /// The longest answer looked for.
    const LONGEST: usize = 64;

    /// The colors answered in `typed`: 0 for the foreground, 1 for the
    /// background.
    pub fn find(&mut self, typed: &[u8]) -> Vec<(usize, String)> {
        let joined;
        let bytes = if self.partial.is_empty() {
            typed
        } else {
            joined = [std::mem::take(&mut self.partial).as_slice(), typed].concat();
            &joined
        };
        let mut found = Vec::new();
        let mut at = 0;
        while let Some(start) = bytes[at..].iter().position(|b| *b == 0x1b) {
            let answer = &bytes[at + start..];
            at += start + 1;
            let Some(body) = answer.strip_prefix(b"\x1b]1") else {
                if answer.len() < 3 && b"\x1b]1".starts_with(answer) {
                    self.partial = answer.to_vec();
                }
                continue;
            };
            let (index, value) = match body {
                [n @ (b'0' | b'1'), b';', value @ ..] => (usize::from(n - b'0'), value),
                [] | [b'0' | b'1'] => {
                    self.partial = answer.to_vec();
                    continue;
                }
                _ => continue,
            };
            match value.iter().position(|b| matches!(b, 0x07 | 0x1b)) {
                Some(end) if end > Self::LONGEST => {}
                Some(end) if value[end] == 0x07 || value.get(end + 1) == Some(&b'\\') => {
                    let color = &value[..end];
                    if color.iter().all(u8::is_ascii_graphic) {
                        found.push((index, String::from_utf8_lossy(color).into_owned()));
                    }
                }
                Some(end) if end + 1 == value.len() => self.partial = answer.to_vec(),
                None if value.len() <= Self::LONGEST => self.partial = answer.to_vec(),
                _ => {}
            }
        }
        found
    }
}

/// Where the program's output is among characters and escape sequences,
/// near enough to tell when it's between them.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
enum State {
    #[default]
    Ground,
    /// In a character, this many bytes from its end.
    Character(u8),
    Escape,
    EscapeIntermediate,
    Csi,
    /// In an OSC, DCS or other string.
    Text,
    TextEscape,
}

/// Sequences `Screen` does something about itself, which the scanner
/// reports as they end.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Ended {
    /// `CSI 3 J`, which clears the scrollback.
    ClearScrollback,
    /// `ESC c`, which resets the terminal.
    Reset,
    /// An OSC, ended with BEL or not.
    Osc { bel: bool },
}

#[derive(Default)]
pub(crate) struct Scanner {
    state: State,
    /// The parameter bytes of the CSI sequence it's in, the first few.
    params: [u8; 2],
    count: usize,
    /// The string it's in is an OSC.
    osc: bool,
    /// How much of the string it's in has come, in bytes.
    length: usize,
    /// An OSC ended at an ESC that started another sequence, as the parser
    /// ends one at any ESC: it's told of once that sequence is over too.
    osc_ended: bool,
}

impl Scanner {
    /// Whether it's between characters and escape sequences.
    pub(crate) fn between(&self) -> bool {
        self.state == State::Ground
    }

    /// How many of the last `len` bytes are past `OSC_TEXT` in the OSC it's
    /// in. The parser keeps all it's given of one until it ends (vte
    /// 0.15.0), so it isn't given these.
    pub(crate) fn past(&self, len: usize) -> usize {
        match self.state {
            State::Text if self.osc => self.length.saturating_sub(OSC_TEXT).min(len),
            _ => 0,
        }
    }

    /// Takes the next byte. Says when it ended a sequence `Ended` names.
    pub(crate) fn advance(&mut self, byte: u8) -> Option<Ended> {
        let ended = self.step(byte);
        if self.state == State::Ground && std::mem::take(&mut self.osc_ended) {
            return ended.or(Some(Ended::Osc { bel: false }));
        }
        ended
    }

    fn step(&mut self, byte: u8) -> Option<Ended> {
        // CAN and SUB end any sequence, an OSC as ESC \ does.
        if matches!(byte, 0x18 | 0x1a) {
            let osc = matches!(self.state, State::Text | State::TextEscape) && self.osc;
            self.state = State::Ground;
            return osc.then_some(Ended::Osc { bel: false });
        }
        match self.state {
            State::Ground | State::Character(_) if byte == 0x1b => self.state = State::Escape,
            State::Ground => {
                self.state = match byte {
                    0xc2..=0xdf => State::Character(1),
                    0xe0..=0xef => State::Character(2),
                    0xf0..=0xf4 => State::Character(3),
                    _ => State::Ground,
                }
            }
            State::Character(left) if (0x80..=0xbf).contains(&byte) => {
                self.state = if left > 1 { State::Character(left - 1) } else { State::Ground };
            }
            State::Character(_) => {
                self.state = State::Ground;
                return self.step(byte);
            }
            State::Escape => {
                self.state = match byte {
                    b'[' => {
                        self.count = 0;
                        State::Csi
                    }
                    b']' | b'P' | b'^' | b'_' | b'X' => {
                        self.osc = byte == b']';
                        self.length = 0;
                        State::Text
                    }
                    0x20..=0x2f => State::EscapeIntermediate,
                    0x30..=0x7e => State::Ground,
                    // The parser carries out a control character here, and
                    // passes over the rest, still in the sequence.
                    _ => State::Escape,
                };
                if byte == b'c' {
                    return Some(Ended::Reset);
                }
            }
            State::EscapeIntermediate => match byte {
                0x1b => self.state = State::Escape,
                0x30..=0x7e => self.state = State::Ground,
                _ => {}
            },
            State::Csi => match byte {
                0x1b => self.state = State::Escape,
                0x40..=0x7e => {
                    self.state = State::Ground;
                    let clear = byte == b'J' && self.count == 1 && self.params[0] == b'3';
                    return clear.then_some(Ended::ClearScrollback);
                }
                0x20..=0x3f => {
                    if let Some(slot) = self.params.get_mut(self.count) {
                        *slot = byte;
                    }
                    self.count += 1;
                }
                _ => {}
            },
            State::Text => match byte {
                0x07 => {
                    self.state = State::Ground;
                    return self.osc.then_some(Ended::Osc { bel: true });
                }
                0x1b => self.state = State::TextEscape,
                _ => self.length += 1,
            },
            State::TextEscape => {
                self.state = State::Escape;
                if byte == b'\\' {
                    self.state = State::Ground;
                    return self.osc.then_some(Ended::Osc { bel: false });
                }
                self.osc_ended |= self.osc;
                return self.step(byte);
            }
        }
        None
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use insulr_core::agents::Said;

    fn size(rows: u16, cols: u16) -> Size {
        Size { rows, cols, ..Size::default() }
    }

    /// A terminal that showed nothing, sent what `screen` replays.
    fn attached(screen: &mut Screen) -> Screen {
        Screen::load(screen.size(), DEFAULT_HISTORY, &screen.replay(true))
    }

    #[test]
    fn keys_go_in_the_modes_the_program_set() {
        let mut screen = Screen::new(size(5, 20), DEFAULT_HISTORY);
        assert_eq!(screen.key_modes(), keys::Modes { cursor: false, kitty: 0 });
        screen.feed(b"\x1b[?1h\x1b[>1u\x1b[>5u");
        assert_eq!(screen.key_modes(), keys::Modes { cursor: true, kitty: 5 });
        // The alternate screen has flags of its own.
        screen.feed(b"\x1b[?1049h");
        assert_eq!(screen.key_modes(), keys::Modes { cursor: true, kitty: 0 });
        screen.feed(b"\x1b[?1049l\x1b[<u\x1b[?1l");
        assert_eq!(screen.key_modes(), keys::Modes { cursor: false, kitty: 1 });
    }

    #[test]
    fn the_cursors_line_is_the_rows_it_wrapped_from_and_its_own() {
        let mut screen = Screen::new(size(5, 10), DEFAULT_HISTORY);
        screen.feed(b"done\r\n$ a long command");
        assert_eq!(screen.cursor_line(), Some(("$ a long c".into(), "ommand".into(), 6)));
        screen.feed(b"\x1b[?1049h");
        assert_eq!(screen.cursor_line(), None);
    }

    #[test]
    fn the_last_lines_are_those_down_to_the_cursor() {
        let mut screen = Screen::new(size(6, 12), DEFAULT_HISTORY);
        screen.feed(b"one\r\ntwo\r\na line that wraps\r\nend\r\n");
        assert_eq!(screen.last_lines(3), "a line that wraps\nend\n");
        // over what a full-screen program has drawn
        screen.feed(b"\x1b[?1049h\x1b[2J\x1b[1;1Hfirst\x1b[2;1Hsecond\x1b[5;1Hstatus\x1b[2;1Hgone\r\n");
        assert_eq!(screen.last_lines(3), "first\ngonend\n");
    }

    #[test]
    fn a_window_attached_later_shows_the_same() {
        let mut screen = Screen::new(size(5, 20), DEFAULT_HISTORY);
        for i in 0..400 {
            screen.feed(format!("\x1b[3{}mline {i}\x1b[m\r\n", i % 8).as_bytes());
        }
        screen.feed(b"a line that is longer than the terminal is wide and wraps twice\r\n$ \x1b]2;zsh\x07");
        let copy = attached(&mut screen);
        assert_eq!(copy.text(), screen.text());
        assert_eq!(copy.parser.screen().cursor_position(), screen.parser.screen().cursor_position());
        assert_eq!(copy.title(), "zsh");
        // every line is somewhere: above the screen, or kept as text
        let kept = copy.lines();
        assert_eq!(kept.first().map(String::as_str), Some("\x1b[30mline 0"));
        assert_eq!(kept, screen.lines());
        assert!(kept.len() > 100 && kept.len() < 400, "{}", kept.len());
    }

    #[test]
    fn kept_lines_that_wrap_come_back_as_one() {
        let mut screen = Screen::new(size(3, 10), DEFAULT_HISTORY);
        screen.feed(b"0123456789abcdefghij\r\nshort\r\n");
        for i in 0..300 {
            screen.feed(format!("{i}\r\n").as_bytes());
        }
        let wrapped: Vec<bool> = screen.parser.callbacks().lines.iter().take(3).map(|(_, wrapped)| wrapped).collect();
        assert_eq!(wrapped, [true, false, false]);
        // twice as wide, the two rows are one
        let wide = Screen::load(size(3, 20), DEFAULT_HISTORY, &screen.replay(true));
        assert_eq!(wide.lines()[..2], ["0123456789abcdefghij", "short"]);
    }

    #[test]
    fn rows_are_kept_in_blocks() {
        let mut lines = Lines::default();
        let row = "x".repeat(1000);
        for i in 0..200 {
            lines.push(&format!("{i:03}{row}"), i % 2 == 0);
        }
        lines.push("", false);
        assert!(lines.blocks.len() > 2);
        for _ in 0..150 {
            lines.pop();
        }
        let kept: Vec<(String, bool)> = lines.iter().map(|(text, wrapped)| (text.to_string(), wrapped)).collect();
        assert_eq!(kept.len(), 51);
        assert_eq!(kept[0], (format!("150{row}"), true));
        assert_eq!(kept[49], (format!("199{row}"), false));
        assert_eq!(kept[50], (String::new(), false));
        // a block goes once its rows have
        assert_eq!(lines.blocks.len(), 2);
        for _ in 0..51 {
            lines.pop();
        }
        assert_eq!(lines.iter().count(), 0);
        assert_eq!(lines.blocks.len(), 1);
    }

    #[test]
    fn the_main_screen_comes_back_from_behind_the_alternate_one() {
        let mut screen = Screen::new(size(4, 20), DEFAULT_HISTORY);
        screen.feed(b"one\r\ntwo\r\n$ vim\r\n\x1b[?1049h\x1b[2;3Hediting\x1b[?1h\x1b[?2004h\x1b[?1004h\x1b[>1u");
        let mut copy = attached(&mut screen);
        assert_eq!(copy.text(), "\n  editing");
        assert!(copy.parser.screen().alternate_screen() && copy.parser.screen().application_cursor());
        assert!(copy.parser.screen().bracketed_paste());
        assert_eq!(copy.parser.callbacks().modes.iter().copied().collect::<Vec<_>>(), [1004]);
        assert_eq!(copy.parser.callbacks().keys, [vec![], vec![1]]);
        // the original is unchanged by being replayed
        assert_eq!(screen.text(), "\n  editing");
        copy.feed(b"\x1b[?1049l");
        screen.feed(b"\x1b[?1049l");
        assert_eq!(copy.text(), "one\ntwo\n$ vim");
        assert_eq!(copy.text(), screen.text());
        assert_eq!(copy.parser.screen().cursor_position(), screen.parser.screen().cursor_position());
    }

    #[test]
    fn a_program_stopped_mid_sequence_keeps_its_sequence() {
        let mut screen = Screen::new(size(4, 20), DEFAULT_HISTORY);
        screen.feed(b"main\x1b[?1049hother\x1b[3");
        // held back from the parser, which can still read the main screen
        assert!(screen.at_rest());
        let mut copy = attached(&mut screen);
        assert_eq!(copy.text(), "other");
        // the rest of the sequence still makes it one: red text, in both
        for screen in [&mut screen, &mut copy] {
            screen.feed(b"1mred");
            assert_eq!(screen.text(), "otherred");
            assert_eq!(screen.parser.screen().cell(0, 5).map(|c| c.fgcolor()), Some(vt100::Color::Idx(1)));
        }
        copy.feed(b"\x1b[?1049l");
        assert_eq!(copy.text(), "main");
    }

    #[test]
    fn a_window_attached_inside_a_string_gets_its_start() {
        let mut screen = Screen::new(size(4, 30), DEFAULT_HISTORY);
        screen.feed(b"ready\r\n\x1b]52;c;");
        let replay = screen.replay(true);
        assert!(replay.ends_with(b"\x1b]52;c;"));
        let mut copy = Screen::load(screen.size(), DEFAULT_HISTORY, &replay);
        for screen in [&mut screen, &mut copy] {
            screen.feed(b"aGVsbG8=\x07after");
            assert_eq!(screen.text(), "ready\nafter");
        }
        // too long to hold: what follows goes into a string that's ignored
        screen.feed(b"\r\n\x1b]1337;File=:");
        screen.feed(&vec![b'A'; HELD + 1]);
        assert!(!screen.at_rest());
        let mut copy = attached(&mut screen);
        for screen in [&mut screen, &mut copy] {
            screen.feed(b"AAAA\x1b\\done");
            assert_eq!(screen.text(), "ready\nafter\ndone");
        }
    }

    #[test]
    fn a_window_that_showed_it_before_is_only_redrawn() {
        let mut screen = Screen::new(size(3, 10), DEFAULT_HISTORY);
        screen.feed(b"Y\r\nZ\r\n3\r\n4\r\n5");
        let replay = String::from_utf8(screen.replay(false)).unwrap();
        assert!(!replay.contains('Y') && !replay.contains('Z'), "{replay:?}");
        let mut before = Screen::new(size(3, 10), DEFAULT_HISTORY);
        // stopped in the middle of a sequence
        before.feed(b"stale\r\nstale\r\nstale\x1b]0;tit");
        before.feed(replay.as_bytes());
        assert_eq!(before.text(), "3\n4\n5");
    }

    #[test]
    fn rows_come_back_when_it_gets_taller() {
        let mut screen = Screen::new(size(6, 10), DEFAULT_HISTORY);
        screen.feed(b"1\r\n2\r\n3\r\n4\r\n5\r\n6");
        screen.resize(size(3, 10));
        assert_eq!(screen.text(), "4\n5\n6");
        screen.resize(size(6, 10));
        assert_eq!(screen.text(), "1\n2\n3\n4\n5\n6");
        assert!(screen.lines().is_empty());
    }

    #[test]
    fn a_size_past_any_window_is_cut_to_fit() {
        // Found by fuzzing: 58880 rows of 59110 cells would be 111 GB.
        let mut screen = Screen::new(size(58880, 59110), DEFAULT_HISTORY);
        let shown = |screen: &Screen| {
            let (rows, cols) = screen.parser.screen().size();
            (rows.get(), cols.get())
        };
        assert_eq!(shown(&screen), (MOST_ROWS, MOST_COLS));
        screen.resize(size(u16::MAX, 80));
        assert_eq!((screen.size(), shown(&screen)), (size(u16::MAX, 80), (MOST_ROWS, 80)));
        screen.resize(size(u16::MAX, u16::MAX));
        let replies = screen.feed(b"\x1b[65535;65535H.\x1b[6n");
        assert_eq!(replies, format!("\x1b[{MOST_ROWS};{}R", MOST_COLS + 1).as_bytes());
    }

    #[test]
    fn lines_wrap_again_at_another_width() {
        let mut screen = Screen::new(size(6, 40), DEFAULT_HISTORY);
        screen.feed(b"\x1b]2;sh\x07\x1b[?2004h$ echo a line that is thirty-six wide\r\n\x1b[32mgreen\x1b[m\r\n$ ");
        screen.resize(size(6, 16));
        // rows that wrap read as one line: three rows of it, then two more
        assert_eq!(screen.text(), "$ echo a line that is thirty-six wide\ngreen\n$ ");
        assert_eq!(screen.parser.screen().cell(1, 0).map(|c| c.contents().to_string()), Some("a".into()));
        assert_eq!(screen.parser.screen().cell(2, 4).map(|c| c.contents().to_string()), Some("e".into()));
        assert_eq!(screen.parser.screen().cursor_position(), (4, 2));
        assert_eq!(screen.parser.screen().cell(3, 0).map(|c| c.fgcolor()), Some(vt100::Color::Idx(2)));
        assert!(screen.parser.screen().bracketed_paste());
        assert_eq!(screen.title(), "sh");
        // what's typed next goes where the cursor is
        screen.feed(b"ls");
        assert!(screen.text().ends_with("green\n$ ls"));
        // nothing was cut: the width back, the lines are whole again
        screen.resize(size(6, 40));
        assert_eq!(screen.text(), "$ echo a line that is thirty-six wide\ngreen\n$ ls");
        // narrow enough to scroll, the rows that leave are kept
        screen.resize(size(3, 8));
        assert!(screen.text().ends_with("green\n$ ls"), "{:?}", screen.text());
        screen.resize(size(6, 40));
        assert_eq!(screen.text(), "$ echo a line that is thirty-six wide\ngreen\n$ ls");
    }

    #[test]
    fn a_width_waits_for_a_sequence_too_long_to_hold() {
        let whole = |screen: &Screen| screen.text().lines().filter(|l| l.ends_with("END")).count();
        let mut screen = Screen::new(size(10, 60), DEFAULT_HISTORY);
        for i in 0..3 {
            screen.feed(format!("{i} {}END\r\n", "w".repeat(50)).as_bytes());
        }
        // held back, so the parser takes the width at once
        screen.feed(b"\x1b[3");
        screen.resize(size(10, 20));
        screen.feed(b"2m$ ");
        screen.resize(size(10, 60));
        assert_eq!(whole(&screen), 3);
        screen.feed(b"\x1b]1337;File=:");
        screen.feed(&vec![b'A'; HELD + 1]);
        screen.resize(size(10, 20));
        assert_eq!(screen.size(), size(10, 20));
        assert_eq!(screen.parser.screen().size().1.get(), 60);
        screen.feed(b"AA\x07");
        assert_eq!(screen.parser.screen().size().1.get(), 20);
        screen.resize(size(10, 60));
        assert_eq!(whole(&screen), 3);
    }

    #[test]
    fn the_alternate_screen_stays_through_another_width() {
        let mut screen = Screen::new(size(5, 30), DEFAULT_HISTORY);
        screen.feed(b"a main line twenty-two wide\r\n$ vim\r\n\x1b[?1049h\x1b[2;3Hediting\x1b[?1004h\x1b[>1u");
        screen.resize(size(5, 12));
        assert!(screen.parser.screen().alternate_screen());
        assert_eq!(screen.text(), "\n  editing");
        assert_eq!(screen.parser.callbacks().modes.iter().copied().collect::<Vec<_>>(), [1004]);
        assert_eq!(screen.parser.callbacks().keys, [vec![], vec![1]]);
        screen.resize(size(5, 30));
        screen.feed(b"\x1b[?1049l");
        assert_eq!(screen.text(), "a main line twenty-two wide\n$ vim");
    }

    #[test]
    fn answers_what_programs_ask_their_terminal() {
        let mut screen = Screen::new(size(5, 20), DEFAULT_HISTORY);
        assert_eq!(screen.feed(b"ab\r\ncd\x1b[6n"), b"\x1b[2;3R");
        assert_eq!(screen.feed(b"\x1b[c"), b"\x1b[?62;22c");
        assert_eq!(screen.feed(b"plain"), b"");
        assert!(screen.feed(b"\x1b[>q").starts_with(b"\x1bP>|insulr "));
        // the Kitty keyboard flags, once there are some
        assert_eq!(screen.feed(b"\x1b[?u"), b"");
        assert_eq!(screen.feed(b"\x1b[>5u\x1b[?u"), b"\x1b[?5u");
        // the modes it follows, and the others once the program set them
        assert_eq!(screen.feed(b"\x1b[?2004h\x1b[?2004$p\x1b[?1$p"), b"\x1b[?2004;1$y\x1b[?1;2$y");
        assert_eq!(screen.feed(b"\x1b[?1004$p\x1b[?2026$p"), b"");
        assert_eq!(screen.feed(b"\x1b[?1004h\x1b[?1004$p"), b"\x1b[?1004;1$y");
        // colors as a window's terminal last gave them, ended as asked
        assert_eq!(screen.feed(b"\x1b]11;?\x07"), b"");
        screen.remember_color(1, "rgb:1e1e/1e1e/2e2e".into());
        assert_eq!(screen.feed(b"\x1b]11;?\x07"), b"\x1b]11;rgb:1e1e/1e1e/2e2e\x07");
        assert_eq!(screen.feed(b"\x1b]11;?\x1b\\"), b"\x1b]11;rgb:1e1e/1e1e/2e2e\x1b\\");
        assert_eq!(screen.feed(b"\x1b]10;?;?\x07"), b"\x1b]11;rgb:1e1e/1e1e/2e2e\x07");
        // and not once the program has set it
        assert_eq!(screen.feed(b"\x1b]11;#000000\x07\x1b]11;?\x07"), b"");
    }

    #[test]
    fn tells_what_a_program_did() {
        let mut screen = Screen::new(size(5, 40), DEFAULT_HISTORY);
        screen.feed(b"plain \x1b[1mtext\x1b[m\r\n");
        assert_eq!(screen.happened(), Happened::default());
        // the bell rings, and what ends a title isn't one
        screen.feed(b"\x1b]2;zsh\x07");
        assert!(!screen.happened().bell);
        screen.feed(b"\x07\x07");
        assert!(screen.happened().bell);
        assert!(!screen.happened().bell);
        screen.feed(b"\x1b]7;file://box/home/me/src%20x\x1b\\");
        assert!(screen.happened().directory);
        assert_eq!(screen.directory(), "file://box/home/me/src%20x");
        // what draws a screen again isn't its program's doing
        let mut copy = attached(&mut screen);
        assert_eq!(copy.directory(), screen.directory());
        assert_eq!(copy.happened(), Happened::default());
    }

    #[test]
    fn a_title_is_cut_to_its_longest() {
        let mut screen = Screen::new(size(4, 20), DEFAULT_HISTORY);
        screen.feed(format!("\x1b]2;{}\x07", "é".repeat(TITLE_TEXT)).as_bytes());
        assert_eq!(screen.title(), "é".repeat(TITLE_TEXT / 2));
        // and not inside a character
        screen.feed(format!("\x1b]2;x{}\x07", "é".repeat(TITLE_TEXT)).as_bytes());
        assert_eq!(screen.title(), format!("x{}", "é".repeat(TITLE_TEXT / 2 - 1)));
        // without what would hide or turn it around, in either sequence
        for asked in ["\x1b]0;", "\x1b]2;"] {
            screen.feed(format!("{asked}\u{202E}gpj.\u{2066}exe\u{200B}\u{009B}\x07").as_bytes());
            assert_eq!(screen.title(), "gpj.exe");
            screen.feed(b"\x1b]2;\x07");
        }
    }

    #[test]
    fn reads_the_notifications_programs_ask_for() {
        let said = |output: &[u8]| {
            let mut screen = Screen::new(size(5, 40), DEFAULT_HISTORY);
            screen.feed(output);
            screen.happened().notifications
        };
        let notification = |title: &str, body: &str| Notification { title: title.into(), body: body.into() };
        // iTerm2's, with a semicolon in it
        assert_eq!(said(b"\x1b]9;Build done; 3 warnings\x07"), [notification("", "Build done; 3 warnings")]);
        // ConEmu's progress and the like aren't one
        assert!(said(b"\x1b]9;4;1;50\x07\x1b]9;4;0\x07\x1b]9;9;/tmp\x07").is_empty());
        assert_eq!(said(b"\x1b]9;42 tests passed\x07"), [notification("", "42 tests passed")]);
        assert_eq!(
            said(b"\x1b]777;notify;Claude Code;Needs your permission\x1b\\"),
            [notification("Claude Code", "Needs your permission")]
        );
        assert!(said(b"\x1b]777;precmd\x07").is_empty());
        // Kitty's: a title alone, a title and text in parts, and base64
        assert_eq!(said(b"\x1b]99;;Hello\x1b\\"), [notification("Hello", "")]);
        assert_eq!(
            said(b"\x1b]99;i=1:d=0;Title\x1b\\\x1b]99;i=1:d=0:p=body;Half, \x1b\\\x1b]99;i=1:p=body;and half\x1b\\"),
            [notification("Title", "Half, and half")]
        );
        assert_eq!(said(b"\x1b]99;i=2:e=1;SGVsbG8gd29ybGQ=\x1b\\"), [notification("Hello world", "")]);
        assert!(said(b"\x1b]99;i=1:p=?;\x1b\\\x1b]99;i=1:p=close;\x1b\\").is_empty());
        // one whose end never comes gives way to the next
        assert_eq!(said(b"\x1b]99;i=1:d=0;Lost\x1b\\\x1b]99;i=2;Found\x1b\\"), [notification("Found", "")]);
        // without what would hide or turn it around
        let armed = "\u{202E}gpj.\u{2066}exe\u{200B}".as_bytes();
        for asked in [&b"\x1b]9;"[..], b"\x1b]99;;", b"\x1b]777;notify;"] {
            let said = said(&[asked, armed, b"\x1b\\"].concat());
            let said = said[0].title.clone() + &said[0].body;
            assert_eq!(said, "gpj.exe");
        }
        // on one line, of no great length, and only the first few at once
        assert_eq!(said(b"\x1b]99;e=1;bGluZSAxCmxpbmUJMg==\x07"), [notification("line 1 line 2", "")]);
        let long = said(format!("\x1b]9;{}\x07", "x".repeat(3 * NOTIFICATION_TEXT)).as_bytes());
        assert_eq!(long[0].body.len(), NOTIFICATION_TEXT);
        assert_eq!(said(&b"\x1b]9;again\x07".repeat(50)).len(), NOTIFICATIONS_AT_ONCE);
    }

    #[test]
    fn passes_on_progress_as_termprops() {
        let progress = |state, value| Aside::Progress(Progress { state, value });
        let mut screen = Screen::new(size(5, 40), DEFAULT_HISTORY);
        screen.feed(b"a\x1b]9;4;1;40\x07b\x1b]9;4;3;80\x1b\\\x1b]9;4;9\x07");
        assert_eq!(screen.asides(), [(12, progress(1, Some(40))), (25, progress(3, None))]);
        assert_eq!(progress(3, None), Aside::Progress(Progress::parse(&[b"3"]).unwrap()));
        assert_eq!(
            Progress { state: 2, value: Some(70) }.termprops(),
            "\x1b]666;vte.progress.hint=2;vte.progress.value=70\x1b\\"
        );
        assert_eq!(
            Progress { state: 0, value: None }.termprops(),
            "\x1b]666;vte.progress.hint;vte.progress.value\x1b\\"
        );
        // A window attaching later is told how far it is, and a screen
        // made from that knows.
        screen.feed(b"\x1b]9;4;4;55\x07");
        let replay = screen.replay(true);
        let said = "\x1b]666;vte.progress.hint=4;vte.progress.value=55\x1b\\";
        assert!(String::from_utf8_lossy(&replay).contains(said));
        let mut again = Screen::load(size(5, 40), DEFAULT_HISTORY, &replay);
        assert!(String::from_utf8_lossy(&again.replay(true)).contains(said));
        // Once it's done, nothing is.
        screen.feed(b"\x1b]9;4;0\x07");
        assert!(!String::from_utf8_lossy(&screen.replay(true)).contains("vte.progress"));
    }

    #[test]
    fn says_when_a_program_goes_to_the_alternate_screen() {
        let on = |on| Aside::Alternate(on);
        let mut screen = Screen::new(size(5, 40), DEFAULT_HISTORY);
        // Where nothing else is under way: before a sequence yet to end.
        screen.feed(b"$ htop\r\n\x1b[?1049h\x1b[Hcpu\x1b[1");
        assert_eq!(screen.asides(), [(22, on(true))]);
        screen.feed(b"m 5%");
        assert!(screen.asides().is_empty());
        // One that comes in two is known at its end.
        screen.feed(b"\x1b[?10");
        assert!(screen.asides().is_empty());
        screen.feed(b"49l$ ");
        assert_eq!(screen.asides(), [(5, on(false))]);
        // There and back at once is nowhere.
        screen.feed(b"\x1b[?1049h\x1b[?1049l");
        assert!(screen.asides().is_empty());
        // A window attaching is told, and so is one that's redrawn.
        let said = |screen: &mut Screen, history| String::from_utf8(screen.replay(history)).unwrap();
        let (set, reset) = (terminals::alternate_termprop(true), terminals::alternate_termprop(false));
        assert!(!said(&mut screen, true).contains(terminals::ALTERNATE_TERMPROP));
        assert!(said(&mut screen, false).contains(&reset));
        screen.feed(b"\x1b[?47h");
        assert_eq!(screen.asides(), [(6, on(true))]);
        assert!(said(&mut screen, true).contains(&set) && said(&mut screen, false).contains(&set));
        // A full reset leaves it.
        screen.feed(b"\x1bc");
        assert_eq!(screen.asides(), [(2, on(false))]);
    }

    #[test]
    fn reads_what_programs_copy() {
        let copied = |text: &str, primary| Aside::Copied(Copied { text: text.into(), primary });
        let mut screen = Screen::new(size(5, 40), DEFAULT_HISTORY);
        // Where each ends, so what comes after it can go after it.
        let output = b"ab\x1b]52;c;aGVsbG8=\x07cd\x1b]52;p;d29ybGQ=\x1b\\\x1b[1";
        screen.feed(output);
        assert_eq!(screen.asides(), [(18, copied("hello", false)), (37, copied("world", true))]);
        assert_eq!(&output[..18], b"ab\x1b]52;c;aGVsbG8=\x07");
        assert!(screen.asides().is_empty());
        // Asking what the clipboard holds is no copy, nor is nothing.
        screen.feed(b"m\x1b]52;c;?\x07\x1b]52;c;\x07");
        assert!(screen.asides().is_empty());
        // One split between reads ends in the second.
        screen.feed(b"\x1b]52;;aGVs");
        assert!(screen.asides().is_empty());
        screen.feed(b"bG8=\x1b\\after");
        assert_eq!(screen.asides(), [(6, copied("hello", false))]);
        assert!(screen.happened().notifications.is_empty());
    }

    /// Feeds `bytes` in lots as large as insulrd reads.
    fn feed_in_lots(screen: &mut Screen, bytes: &[u8]) -> Vec<Aside> {
        let lots = bytes.chunks(64 * 1024);
        lots.flat_map(|lot| {
            screen.feed(lot);
            screen.asides().into_iter().map(|(_, aside)| aside)
        })
        .collect()
    }

    #[test]
    fn the_longest_copy_comes_whole_and_a_longer_one_not_at_all() {
        let mut screen = Screen::new(size(5, 40), DEFAULT_HISTORY);
        // Three bytes of text are four in base64.
        let copy = |text: usize| format!("\x1b]52;c;{}\x07", "YWFh".repeat(text.div_ceil(3)));
        let longest = COPY_TEXT / 3 * 3;
        let text = "a".repeat(longest);
        assert_eq!(
            feed_in_lots(&mut screen, copy(longest).as_bytes()),
            [Aside::Copied(Copied { text, primary: false })]
        );
        for longer in [COPY_TEXT + 1, COPY_TEXT * 2, COPY_TEXT * 5] {
            assert!(feed_in_lots(&mut screen, copy(longer).as_bytes()).is_empty());
        }
        screen.feed(b"after");
        assert_eq!(screen.text(), "after");
    }

    #[test]
    fn no_more_is_kept_of_a_string_than_one_can_be_long() {
        let mut screen = Screen::new(size(5, 40), DEFAULT_HISTORY);
        let long = "x".repeat(OSC_TEXT * 3);
        // The parser gives what it kept of one once it ends, here as the
        // command line.
        for end in ["\x07", "\x1b\\", "\x1b]0;title\x07"] {
            feed_in_lots(&mut screen, format!("\x1b]133;C;cmdline={long}{end}{end}").as_bytes());
            let kept = screen.last_command_line().unwrap().len();
            assert!((OSC_TEXT / 2..OSC_TEXT + 128 * 1024).contains(&kept), "{kept} kept");
            assert_eq!(screen.text(), "");
        }
        assert_eq!(screen.title(), "title");
        screen.feed(b"after");
        assert_eq!(screen.text(), "after");
    }

    #[test]
    fn a_directory_longer_than_any_is_none() {
        let mut screen = Screen::new(size(5, 40), DEFAULT_HISTORY);
        // The longest path, with each byte of it percent-encoded.
        let longest = format!("file://{}/{}", "h".repeat(64), "%C3".repeat(4095));
        screen.feed(format!("\x1b]7;{longest}\x07").as_bytes());
        assert_eq!(screen.directory(), longest);
        screen.happened();
        screen.feed(format!("\x1b]7;file:///{}\x07", "x".repeat(DIRECTORY_TEXT)).as_bytes());
        assert_eq!(screen.directory(), longest);
        assert!(!screen.happened().directory);
    }

    #[test]
    fn answers_whether_notifications_are_read() {
        let mut screen = Screen::new(size(5, 40), DEFAULT_HISTORY);
        let mut answer = |asked: &[u8]| {
            // whether or not a window is attached, so not among those replies
            assert!(screen.feed(asked).is_empty());
            (String::from_utf8(screen.answers()).unwrap(), screen.asides())
        };
        let read = "a=focus:o=always:p=title,body,?";
        let asked = b"ab\x1b]99;i=1f-2_b+c.d:p=?;\x1b\\cd";
        assert_eq!(answer(asked), (format!("\x1b]99;i=1f-2_b+c.d:p=?;{read}\x1b\\"), vec![(26, Aside::Answered(2))]));
        assert_eq!((&asked[..2], &asked[26..]), (&b"ab"[..], &b"cd"[..]));
        // ended as it was asked, with or without a payload or an id
        assert_eq!(answer(b"\x1b]99;p=?\x07").0, format!("\x1b]99;i=0:p=?;{read}\x07"));
        // the id is only what the protocol has in one, of no great length
        let mut id = |asked: &[u8]| {
            let said = answer(asked).0;
            said.strip_prefix("\x1b]99;i=").and_then(|said| said.split_once(':')).unwrap().0.to_string()
        };
        assert_eq!(id("\x1b]99;i=a b\n$(c)/`d`é|e\u{9b}:p=?;\x1b\\".as_bytes()), "abcde");
        assert_eq!(id(b"\x1b]99;i=$(`:p=?;\x1b\\"), "0");
        assert_eq!(id(format!("\x1b]99;i={}:p=?;\x1b\\", "x".repeat(9000)).as_bytes()).len(), NOTIFICATION_ID);
        // A window that has the start of one gets the rest, and what ended
        // one that wasn't ended.
        screen.feed(b"\x1b]99;i=1");
        screen.feed(b":p=?;\x1b\\");
        assert!(!screen.answers().is_empty() && screen.asides().is_empty());
        screen.feed(b"\x1b]99;i=1:p=?;\x1b[c");
        assert!(!screen.answers().is_empty() && screen.asides().is_empty());
        // Closing one, or asking which show, gets none.
        screen.feed(b"\x1b]99;i=1:p=close;\x1b\\\x1b]99;i=1:p=alive;\x1b\\");
        assert!(screen.answers().is_empty() && screen.asides().is_empty());
    }

    #[test]
    fn answers_whether_agents_reports_are_read() {
        let mut screen = Screen::new(size(5, 40), DEFAULT_HISTORY);
        // whether or not a window is attached, so not among those replies
        assert!(screen.feed(b"\x1b]7501;?\x1b\\").is_empty());
        let answer = String::from_utf8(screen.answers()).unwrap();
        assert!(answer.starts_with("\x1b]7501;?") && answer.ends_with("\x1b\\"), "{answer:?}");
        assert!(screen.answers().is_empty());
        screen.feed(b"\x1b]7501;?\x07");
        assert!(screen.answers().ends_with(b"\x07"));
        // and what a window's terminal is sent to redraw isn't asking
        let copy = Screen::load(size(5, 40), DEFAULT_HISTORY, b"\x1b]7501;?\x07");
        assert!(copy.parser.callbacks().answers.is_empty());
    }

    #[test]
    fn reads_what_agents_say_theyre_doing() {
        let mut screen = Screen::new(size(5, 40), DEFAULT_HISTORY);
        screen.feed(b"\x1b]7501;state=working:app=claude-code:progress=10\x1b\\");
        screen.feed(b"\x1b]7501;state=blocked:kind=permission:app=claude-code\x07\x1b]7501;state=nonsense\x07");
        let said = |screen: &mut Screen| -> Vec<_> {
            let heard = screen.happened().reports;
            heard
                .into_iter()
                .map(|heard| match heard {
                    Heard::Report(r) => Some((r.said, r.kind)),
                    Heard::Prompt => None,
                })
                .collect()
        };
        assert_eq!(
            said(&mut screen),
            [
                Some((Said::State("working".into()), None)),
                Some((Said::State("blocked".into()), Some("permission".into())))
            ]
        );
        // a full reset clears what was said, and a prompt is told of in its place among the reports
        screen.feed(b"\x1b]7501;state=done\x07\x1b]133;A\x07\x1bc\x1b]7501;state=working\x07");
        assert_eq!(
            said(&mut screen),
            [
                Some((Said::State("done".into()), None)),
                None,
                Some((Said::Clear, None)),
                Some((Said::State("working".into()), None))
            ]
        );
        // only the last few at once
        screen.feed(&b"\x1b]7501;state=working\x07".repeat(20));
        assert_eq!(screen.happened().reports.len(), REPORTS_AT_ONCE);
        // nothing of them shows
        assert_eq!(screen.as_text(0), "");
    }

    #[test]
    fn reads_what_it_shows_as_text() {
        let mut screen = Screen::new(size(3, 20), 100);
        for i in 0..400 {
            screen.feed(format!("\x1b[3{}mline {i}\x1b[m\r\n", i % 8).as_bytes());
        }
        screen.feed(b"a line that is longer than the terminal\r\n$ ");
        assert_eq!(screen.as_text(0), "a line that is longer than the terminal\n$");
        assert_eq!(screen.as_text(2), "line 398\nline 399\na line that is longer than the terminal\n$");
        // as far back as it keeps
        let all = screen.as_text(usize::MAX);
        // the 100 kept as text, and those the parser keeps above the screen
        assert!(all.starts_with(&format!("line {}\n", 400 - 100 - RECENT)), "{all:?}");
        assert!(!all.contains('\x1b'));
        // on the alternate screen, those above are the main screen's
        screen.feed(b"\x1b[?1049h\x1b[Hfull screen");
        assert_eq!(screen.as_text(0), "full screen");
        assert_eq!(screen.as_text(2), "a line that is longer than the terminal\n$\nfull screen");
    }

    #[test]
    fn says_what_colors_what_it_shows() {
        let mut screen = Screen::new(size(3, 20), 100);
        screen.feed("plain \x1b[1;31mred\x1b[m \x1b[38;2;1;2;3;44mrgb\x1b[m\r\n".as_bytes());
        screen.feed("界x\x1b[7m \x1b[m\r\n".as_bytes());
        let colored = screen.colored();
        let rows: Vec<&str> = colored.split('\n').collect();
        assert_eq!(rows.len(), 3);
        assert_eq!(rows[0], "plain \x1b[0;1;38;5;1mred\x1b[0m \x1b[0;38;2;1;2;3;48;5;4mrgb");
        // a wide character once, and a blank that shows by its color
        assert_eq!(rows[1], "界x\x1b[0;7m ");
        assert_eq!(rows[2], "");
        assert_eq!(plain(&colored), "plain red rgb\n界x \n");
    }

    #[test]
    fn keeps_what_the_last_command_printed() {
        let mut screen = Screen::new(size(3, 20), DEFAULT_HISTORY);
        assert_eq!(screen.last_command(), None);
        screen.feed(b"\x1b]133;A\x07$ \x1b]133;B\x07make\r\n\x1b]133;C\x07");
        screen.feed(b"compiling\r\n");
        // while it runs, what it printed so far
        assert_eq!(screen.last_command().as_deref(), Some("compiling"));
        for i in 0..50 {
            screen.feed(format!("step {i}\r\n").as_bytes());
        }
        screen.feed(b"\x1b[31mfailed\x1b[m\r\n\x1b]133;D;2\x07\x1b]133;A\x07$ ");
        let printed = screen.last_command().unwrap();
        assert!(printed.starts_with("compiling\nstep 0\n") && printed.ends_with("step 49\nfailed"), "{printed:?}");
        // the prompt after it isn't the command's, nor the next one's
        screen.feed(b"ls\r\n\x1b]133;C\x07a b\r\n\x1b]133;D;0\x07");
        assert_eq!(screen.last_command().as_deref(), Some("a b"));
        // nor is a picture it showed, however long
        screen.feed(b"\x1b]133;C\x07before\r\n\x1bPq");
        for _ in 0..HELD / 1000 + 1 {
            screen.feed(&[b'~'; 1000]);
        }
        screen.feed(b"~~\x1b\\after\r\n\x1b]133;D;0\x07");
        assert_eq!(screen.last_command().as_deref(), Some("before\nafter"));
    }

    #[test]
    fn keeps_the_command_line_as_it_was_typed() {
        let mut screen = Screen::new(size(4, 20), DEFAULT_HISTORY);
        screen.feed(b"\x1b]133;A\x07$ \x1b]133;B\x07mkae");
        assert_eq!(screen.last_command_line(), None);
        // put right with the line editor's keys before Enter
        screen.feed(b"\x08\x08\x08ake\r\n\x1b]133;C\x07");
        assert_eq!(screen.last_command_line().as_deref(), Some("make"));
        screen.feed(b"built\r\n\x1b]133;D;0\x07");
        assert_eq!(screen.last_command_line().as_deref(), Some("make"));
        // a line longer than the screen is wide, wrapped where the screen
        // wraps it, after a prompt drawn again
        screen.feed(b"\x1b]133;A\x07$ \x1b]133;B\x07ec\r\x1b]133;A\x07$ \x1b]133;B\x07echo one two three four");
        screen.feed(b"\r\n\x1b]133;C\x07");
        assert_eq!(screen.last_command_line().as_deref(), Some("echo one two three four"));
        // given up at the prompt, it isn't the next command's
        screen.feed(b"\x1b]133;D;0\x07\x1b]133;A\x07$ \x1b]133;B\x07oops^C\r\n\x1b]133;A\x07$ ");
        screen.feed(b"\r\n\x1b]133;C\x07");
        assert_eq!(screen.last_command_line(), None);
    }

    #[test]
    fn a_prompt_made_afresh_each_time_still_ends_the_command() {
        // As zsh with powerlevel10k and vte.sh sends it: the prompt is
        // made anew at each prompt, without the marks vte.sh put in it, so
        // only its hooks' C and signals are left.
        const PRECMD: &str = "\x1b]666;vte.shell.postexec=0\x1b\\\x1b]666;vte.shell.precmd!\x1b\\";
        let prompt = format!("{PRECMD}\r\n ~/d  12:00\r\n\u{276f} ");
        let mut screen = Screen::new(size(6, 40), DEFAULT_HISTORY);
        screen.feed(prompt.as_bytes());
        assert!(screen.prompting());
        screen.feed(b"ls");
        screen.feed(b"\r\n\x1b]133;C\x1b\\\r\x1b]133;C;cmdline_url=ls%20-a%3B%20%C3%A9\x1b\\");
        screen.feed(b"\x1b]666;vte.shell.preexec!\x1b\\alpha  beta\r\n");
        assert!(!screen.prompting());
        screen.feed(prompt.as_bytes());
        assert_eq!(screen.last_command().as_deref(), Some("alpha  beta"));
        assert_eq!(screen.last_command_line().as_deref(), Some("ls -a; é"));
        assert!(screen.prompting());
        // a hook's signal alone starts one, without a line
        screen.feed(b"true\r\n\x1b]666;vte.shell.preexec!\x1b\\done\r\n");
        screen.feed(prompt.as_bytes());
        assert_eq!(screen.last_command().as_deref(), Some("done"));
        assert_eq!(screen.last_command_line(), None);
    }

    #[test]
    fn counts_commands_and_keeps_the_status_their_end_says() {
        let mut screen = Screen::new(size(4, 30), DEFAULT_HISTORY);
        assert_eq!(screen.marks(), Marks::default());
        screen.feed(b"\x1b]133;A\x07$ \x1b]133;B\x07");
        let at_first = screen.marks();
        assert!(at_first.any && at_first.started == 0 && at_first.ended == 0);
        screen.feed(b"false\r\n\x1b]133;C\x07\x1b]133;D;1\x07\x1b]133;A\x07$ \x1b]133;B\x07");
        let marks = screen.marks();
        assert_eq!((marks.started, marks.ended, marks.status), (1, 1, Some(1)));
        // a prompt drawn again isn't a command
        screen.feed(b"\x1b]133;A\x07$ \x1b]133;B\x07");
        assert_eq!((screen.marks().started, screen.marks().ended), (1, 1));
        // ended by the prompt, as vte.sh's signal ends it, then said by the
        // D mark that comes after
        const PRECMD: &str = "\x1b]666;vte.shell.precmd!\x1b\\";
        screen.feed(b"sh -c 'exit 7'\r\n\x1b]133;C\x07");
        screen.feed(PRECMD.as_bytes());
        assert_eq!((screen.marks().ended, screen.marks().status), (2, None));
        screen.feed(b"\x1b]133;D;7\x07\x1b]133;A\x07$ ");
        assert_eq!((screen.marks().ended, screen.marks().status), (2, Some(7)));
        // a D mark that says nothing
        screen.feed(b"\x1b]133;C\x07\x1b]133;D\x07");
        assert_eq!((screen.marks().started, screen.marks().ended, screen.marks().status), (3, 3, None));
        // nor does a D mark for no command change the last one's
        screen.feed(b"\x1b]133;A\x07$ \x1b]133;D;5\x07");
        assert_eq!(screen.marks().status, None);
        assert_eq!((screen.marks().statuses, screen.marks().said), (4, Some(5)));
        // a shell that marks nothing
        let mut unmarked = Screen::new(size(4, 30), DEFAULT_HISTORY);
        unmarked.feed(b"$ ls\r\na b\r\n$ ");
        assert!(!unmarked.marks().any);
    }

    #[test]
    fn a_command_line_the_mark_gives() {
        let line = |params: &[&[u8]]| said_command_line(params);
        assert_eq!(line(&[b"cmdline_url=git%20log%20-1"]).as_deref(), Some("git log -1"));
        assert_eq!(line(&[b"aid=3", b"cmdline=echo a", b"b"]).as_deref(), Some("echo a;b"));
        assert_eq!(line(&[b"cmdline_url=100%"]).as_deref(), Some("100%"));
        assert_eq!(line(&[]), None);
    }

    #[test]
    fn knows_when_the_shell_waits_at_its_prompt() {
        let mut screen = Screen::new(size(5, 40), DEFAULT_HISTORY);
        // without marks it can't say
        screen.feed(b"$ ");
        assert!(!screen.prompting());
        screen.feed(b"\x1b]133;A\x07$ \x1b]133;B\x07");
        assert!(screen.prompting());
        // typing at the prompt is still at it
        screen.feed(b"claude");
        assert!(screen.prompting());
        screen.feed(b"\r\n\x1b]133;C\x07");
        assert!(!screen.prompting());
        screen.feed(b"bye\r\n\x1b]133;D;0\x07");
        assert!(!screen.prompting());
        screen.feed(b"\x1b]133;A\x07$ ");
        assert!(screen.prompting());
    }

    #[test]
    fn finds_the_colors_a_terminal_answered_with() {
        let mut answers = ColorAnswers::default();
        let found = |index: usize, color: &str| vec![(index, color.to_string())];
        assert_eq!(answers.find(b"ls\r\x1b]11;rgb:0000/0000/0000\x1b\\x"), found(1, "rgb:0000/0000/0000"));
        // in parts
        assert!(answers.find(b"\x1b]10;rgb:ffff/").is_empty());
        assert_eq!(answers.find(b"ffff/ffff\x07"), found(0, "rgb:ffff/ffff/ffff"));
        assert!(answers.find(b"\x1b").is_empty());
        assert_eq!(answers.find(b"]11;rgb:1/2/3\x07"), found(1, "rgb:1/2/3"));
        assert!(answers.find(b"\x1b]12;rgb:1/2/3\x07\x1b[A").is_empty());
        assert!(answers.find(b"hello").is_empty());
    }

    #[test]
    fn tells_answers_from_typing() {
        let answers = [
            &b"\x1b[12;40R"[..],
            b"\x1b[?62;22c\x1b[0n",
            b"\x1b]11;rgb:0/0/0\x1b\\",
            b"\x1bP>|VTE(7600)\x1b\\",
            b"\x1b[?2026;2$y\x1b[?1u",
            b"\x1b[O",
        ];
        for answer in answers {
            assert!(only_answers(answer), "{answer:?}");
        }
        for typed in [&b"a"[..], b"\r", b"\x1b[A", b"\x1b[97;5u", b"\x1b[<0;3;4M", b"\x1b[I", b"\x1b[12;40Rx", b"\x1b"]
        {
            assert!(!only_answers(typed), "{typed:?}");
        }
    }

    #[test]
    fn clearing_the_scrollback_clears_the_lines_kept() {
        let mut screen = Screen::new(size(2, 10), 50);
        for i in 0..600 {
            screen.feed(format!("{i}\r\n").as_bytes());
        }
        assert_eq!(screen.lines().len(), 50);
        // split across two reads
        screen.feed(b"\x1b[H\x1b[2J\x1b[3");
        assert_eq!(screen.lines().len(), 50);
        screen.feed(b"Jnext");
        assert!(screen.lines().is_empty());
        let copy = attached(&mut screen);
        assert_eq!(copy.text(), "next");
        assert!(copy.lines().is_empty());
    }

    #[test]
    fn a_reset_forgets_what_was_kept() {
        let mut screen = Screen::new(size(5, 20), DEFAULT_HISTORY);
        for i in 0..400 {
            screen.feed(format!("line {i}\r\n").as_bytes());
        }
        screen.feed(b"\x1b[?1004h\x1b[>1u\x1b]2;vim\x07");
        assert!(!screen.lines().is_empty());
        screen.feed(b"\x1bcafter\r\n$ ");
        assert!(screen.lines().is_empty());
        let replay = String::from_utf8(screen.replay(true)).unwrap();
        assert!(
            !replay.contains("line") && !replay.contains("\x1b[?1004h") && !replay.contains("\x1b[>1u"),
            "{replay:?}"
        );
        let copy = attached(&mut screen);
        assert_eq!(copy.text(), "after\n$ ");
        assert!(copy.lines().is_empty());
    }

    #[test]
    fn knows_when_output_is_between_sequences() {
        let rest = |bytes: &[u8]| {
            let mut scanner = Scanner::default();
            for byte in bytes {
                scanner.advance(*byte);
            }
            scanner.state == State::Ground
        };
        for whole in
            [&b"text"[..], b"\x1b[1;31m", b"\x1b]0;title\x07", b"\x1b]8;;http://x\x1b\\", "é".as_bytes(), b"\x1b(B"]
        {
            assert!(rest(whole), "{whole:?}");
        }
        for part in [&b"\x1b"[..], b"\x1b[1;3", b"\x1b]0;tit", b"\x1b]0;title\x1b", &"é".as_bytes()[..1], b"\x1b("] {
            assert!(!rest(part), "{part:?}");
        }
        let ended = |bytes: &[u8]| {
            let mut scanner = Scanner::default();
            bytes.iter().filter_map(|byte| scanner.advance(*byte)).collect::<Vec<_>>()
        };
        assert_eq!(ended(b"\x1b[3J\x1b[2J\x1bc\x1b(c"), [Ended::ClearScrollback, Ended::Reset]);
        let osc = |bel| Ended::Osc { bel };
        assert_eq!(ended(b"\x1b]11;?\x07\x1b]10;?\x1b\\\x1bPq#0\x1b\\"), [osc(true), osc(false)]);
        // As the parser ends them: at CAN, and at an ESC, once what it
        // starts is over.
        let ends = ended(b"\x1b]0;a\x18\x1b]0;b\x1bM\x1b]0;c\x1b[1m\x1b]0;d\x1b]0;e\x07");
        assert_eq!(ends, [osc(false), osc(false), osc(false), osc(true)]);
        // A control character in an escape sequence leaves it unfinished.
        assert_eq!(ended(b"\x1b\r]0;a\x07\x1b\x00c"), [osc(true), Ended::Reset]);
        assert!(!rest(b"\x1b\n") && !rest("\x1bé".as_bytes()) && rest(b"\x1b\x7f7"));
    }

    #[test]
    fn what_follows_a_character_that_comes_in_two_parts_stays() {
        // Found by fuzzing: given the start of a character on its own, vte
        // 0.15.0 drops a character or two after the rest of it.
        for (output, shown) in [("été".as_bytes(), "été"), (b"\xcc\x81q\x80", "q")] {
            for at in 0..=output.len() {
                let mut screen = Screen::new(size(2, 10), 0);
                screen.feed(&output[..at]);
                screen.feed(&output[at..]);
                assert_eq!(screen.text().trim_end(), shown, "{output:?} split at {at}");
            }
        }
    }

    #[test]
    fn a_mark_ends_where_the_parser_ends_it_however_the_output_comes() {
        // Found by fuzzing: a C mark ended by ESC M, and one after an ESC
        // with a control character after it, which the parser carries out
        // and goes on with the sequence.
        for output in [
            &b"\x1b]133;C;;cm\x1bM]"[..],
            b"\x1b]133;C\x18]",
            b"\x1b]133;C\x1b[m]",
            b"\x1b]133;C\x1b]0;t\x07]",
            b"\x1b\x00]133;C\x07]",
            b"\x1b\n]133;C\x1b\\]",
        ] {
            for at in 0..=output.len() {
                let mut screen = Screen::new(size(8, 59), 0);
                screen.feed(&output[..at]);
                screen.feed(&output[at..]);
                assert_eq!(screen.last_command().as_deref(), Some("]"), "{output:?} split at {at}");
            }
        }
    }
}
