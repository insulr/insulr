//! Terminal panes. In a workspace, a terminal runs `insulr workspace shell
//! <workspace>`, which stages the pane's variables and opens a shell in the
//! workspace's folder. In the host view it runs your shell (`$SHELL`) on this
//! computer. An editor pane's terminal runs its editor the same way, in
//! place of the shell (see `editor`), and a connection pane's runs its
//! connection (see `connection`).
//!
//! While its profile keeps panes, the program runs under insulrd, and VTE
//! runs `insulr terminal attach`, which shows it here. Closing the pane hangs up
//! on it; Insulr closing or crashing doesn't, and the next Insulr shows it
//! again (`restore`). Another terminal in an application pane runs the
//! same command to the same end (`kept_command`).

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, VecDeque};
use std::ffi::{CStr, c_char, c_uint};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::{Duration, Instant};

use adw::prelude::*;
use glib::translate::from_glib_borrow;
use gtk::{gdk, gio, glib, pango};
use insulr_core::EnvSource;
use insulr_core::agents::disarmed;
use insulr_core::api::{Reply, Request, Status};
use insulr_core::connections::{self as model, FileLinks, Launch};
use insulr_core::report;
use insulr_core::typed::Typed;
use insulr_core::{sharing, terminals, wrapped};
use serde::{Deserialize, Serialize};
use vte::prelude::*;

use crate::data::Key;
use crate::dropped::Dropped;
use crate::i18n::{self, Said, gettext, ngettext, pgettext, pgettext_noop, said};
use crate::panes::{self, Command, Host, Kind};
use crate::settings::{
    Bell, CursorBlink, CursorShape, ImageFit, OutputMark, ProgramBackground, SearchEngine, Settings, Trigger,
    TriggerAction,
};
use crate::window::asking;
use crate::{daemon, dropped, far, history, notify, paste, schemes, shortcuts, triggers, typing, viewer};

/// PCRE2_MULTILINE, which VTE requires for match and search regexes, and
/// PCRE2_CASELESS.
const PCRE2_MULTILINE: u32 = 0x0000_0400;
const PCRE2_CASELESS: u32 = 0x0000_0008;
const SEARCH_KEY: Key<Rc<Search>> = Key::new("insulr-terminal-search");
const XTERM_TITLE: &str = "xterm.title";

/// Lets terminals take the termprops of Insulr's own, which has to be done
/// before the first one is made. VTE 0.80 numbers its own as it makes the
/// class of terminals, and takes any that came before that for them, so the
/// class comes first.
pub fn install_termprops() {
    let _class = glib::Class::<vte::Terminal>::from_type(vte::Terminal::static_type());
    for (name, kind) in [
        (report::TERMPROP, vte::ffi::VTE_PROPERTY_STRING),
        (terminals::COPIED_TERMPROP, vte::ffi::VTE_PROPERTY_UINT),
        (terminals::SIZED_TERMPROP, vte::ffi::VTE_PROPERTY_STRING),
        (terminals::ALTERNATE_TERMPROP, vte::ffi::VTE_PROPERTY_BOOL),
    ] {
        let name = std::ffi::CString::new(name).expect("no NUL in it");
        // SAFETY: the name is a string, which VTE copies.
        unsafe { vte::ffi::vte_install_termprop(name.as_ptr(), kind, vte::ffi::VTE_PROPERTY_FLAG_NONE) };
    }
}
/// Signals from shells with VTE's shell integration (vte.sh): a command
/// starts, or the prompt comes back.
const SHELL_PREEXEC: &str = "vte.shell.preexec";
/// What a program reports of its progress with OSC 9;4, as ConEmu reads
/// it: how far it is, in percent, and whether it's indeterminate, paused
/// or failed. Neither is set while it reports none.
const PROGRESS_VALUE: &str = "vte.progress.value";
const PROGRESS_HINT: &str = "vte.progress.hint";
/// On a pane whose program reports progress.
pub const IN_PROGRESS: &str = "in-progress";
/// What VTE's progress hint is while a program reports progress that has
/// failed, doesn't say how far it is, or is paused (`VteProgressHint`).
const PROGRESS_FAILED: i64 = 2;
const PROGRESS_UNKNOWN: i64 = 3;
const PROGRESS_PAUSED: i64 = 4;
/// The most rows a terminal remembers when it was written to, while its
/// pane shows that.
const STAMPS_KEPT: usize = 200_000;
const SHELL_PRECMD: &str = "vte.shell.precmd";
/// The exit status of the command that ended, just before the prompt.
const SHELL_POSTEXEC: &str = "vte.shell.postexec";
/// What a terminal's own actions need (see `Parts`).
const PARTS_KEY: Key<Rc<Parts>> = Key::new("insulr-terminal-parts");
/// Set on a pane once the terminal parts of its header and menu are there,
/// which the terminals a connection pane starts one after another share.
const FURNISHED: Key<bool> = Key::new("insulr-terminal-furnished");
/// On a terminal pane: the label of its header's mark that says who else
/// has the terminal's size.
/// On a pane while it shows a built-in terminal, which lets the desktop
/// show through it when its background does (see `Shared::see_through`).
pub(crate) const HAS_TERMINAL: &str = "has-terminal";
/// How many prompts' rows a terminal remembers, for going back to them.
const PROMPTS_KEPT: usize = 2000;
/// The most trigger actions one look at the output runs.
const ACTIONS_AT_ONCE: usize = 16;
/// On a terminal: the foreground and background it was painted with.
const PAINTED: Key<(gdk::RGBA, gdk::RGBA)> = Key::new("insulr-terminal-painted");
/// On a terminal: which fade of its selection is the latest.
const COPIED_FADE: Key<u64> = Key::new("insulr-terminal-copied-fade");
/// How a selection that was copied fades: so far towards the background
/// at most, over this long, in steps this far apart.
const COPIED_DIMS: f32 = 0.4;
const COPIED_FADES: Duration = Duration::from_millis(220);
const COPIED_STEP: Duration = Duration::from_millis(20);
/// Where the shell says it is (OSC 7), as a file: URI.
const CURRENT_DIRECTORY: &str = "vte.cwd";
const SHELL_KEY: Key<Rc<Shell>> = Key::new("insulr-shell");
const URL_PATTERN: &str = r#"https?://[^\s"'<>()\[\]{}]*[^\s"'<>()\[\]{}.,;:!?]"#;
/// A path to a file viewers show (see `viewer::is_viewable`), as `ls`,
/// `git status` and `grep` print them.
const VIEWABLE_PATTERN: &str = r"(?:~/|\.{0,2}/)?(?:[\w.@+%-]+/)*[\w.@+%-]+\.(?i:md|markdown|png|jpe?g|gif|webp|avif|jxl|svg|bmp|ico|mp4|m4v|webm|mkv|mov|ogv|mp3|m4a|aac|oga|ogg|opus|flac|wav|pdf)\b";
/// A path to a file and a line of it, as compilers, `grep -n` and test
/// runners print them: `src/main.rs:42`, `src/main.rs:42:7`.
const LINE_PATTERN: &str = r"(?:~/|\.{0,2}/)?(?:[\w.@+%-]+/)*[\w.@+%-]+\.\w+:\d+(?::\d+)?\b";
/// Any other path a viewer may show, a directory or a file of text (see
/// `viewer::shows`): a full one, one from the home directory, `./` or
/// `../`, or one with a directory in it, such as `src/main.rs`. One that
/// names nothing there goes nowhere.
const PATH_PATTERN: &str =
    r"(?:~|\.{1,2})?/(?:[\w.@+%~=#-]+/)*[\w.@+%~=#-]*[\w@+%~=#/-]|[\w.@+%-]+/(?:[\w.@+%-]+/)*[\w.@+%-]*[\w@+%/-]";

/// The font, colors and scrollback a profile's terminals share, so
/// preference changes and the app's style apply to them live, and their
/// background image and triggers.
pub struct Shared {
    pub settings: Rc<RefCell<Settings>>,
    terminals: RefCell<Vec<glib::WeakRef<vte::Terminal>>>,
    /// Draws the background image behind the terminals with `look_class`.
    look: gtk::CssProvider,
    look_class: String,
    /// The triggers, compiled, until the settings change.
    triggers: RefCell<Option<Rc<triggers::Triggers>>>,
}

impl Shared {
    pub fn new(settings: Rc<RefCell<Settings>>) -> Rc<Shared> {
        thread_local! {
            static NEXT: Cell<u32> = const { Cell::new(1) };
        }
        let look_class = format!("terminal-look-{}", NEXT.with(|n| n.replace(n.get() + 1)));
        let look = gtk::CssProvider::new();
        if let Some(display) = gdk::Display::default() {
            gtk::style_context_add_provider_for_display(&display, &look, gtk::STYLE_PROVIDER_PRIORITY_APPLICATION);
        }
        let shared =
            Rc::new(Shared { settings, terminals: RefCell::default(), look, look_class, triggers: RefCell::default() });
        shared.restyle_look();
        let weak = Rc::downgrade(&shared);
        adw::StyleManager::default().connect_dark_notify(move |_| {
            if let Some(shared) = weak.upgrade() {
                shared.apply_all();
            }
        });
        let weak = Rc::downgrade(&shared);
        adw::StyleManager::default().connect_monospace_font_name_notify(move |_| {
            if let Some(shared) = weak.upgrade()
                && shared.settings.borrow().terminal_font.is_empty()
            {
                shared.apply_all();
            }
        });
        shared
    }

    fn register(&self, term: &vte::Terminal) {
        self.terminals.borrow_mut().push(term.downgrade());
        self.style(term);
    }

    pub fn apply_all(self: &Rc<Self>) {
        self.triggers.borrow_mut().take();
        self.restyle_look();
        self.terminals.borrow_mut().retain(|t| t.upgrade().is_some());
        for term in self.terminals.borrow().iter().filter_map(|t| t.upgrade()) {
            self.style(&term);
        }
    }

    /// The triggers the settings give, compiled.
    fn triggers(&self) -> Rc<triggers::Triggers> {
        let mut triggers = self.triggers.borrow_mut();
        triggers.get_or_insert_with(|| Rc::new(triggers::Triggers::new(&self.settings.borrow().triggers))).clone()
    }

    /// The background image's CSS, as the settings are now: again once a
    /// blurred copy of it has been made.
    fn restyle_look(self: &Rc<Self>) {
        let settings = self.settings.borrow();
        let dark = adw::StyleManager::default().is_dark();
        let background = settings.terminal_colors(dark).background;
        let weak = Rc::downgrade(self);
        let image = match settings.terminal_background_image.trim() {
            "" => PathBuf::new(),
            path => crate::backdrop::shown(path, settings.terminal_image_blur, move || {
                if let Some(shared) = weak.upgrade() {
                    shared.restyle_look();
                }
            }),
        };
        self.look.load_from_string(&look_css(
            &self.look_class,
            &image,
            settings.terminal_image_fit,
            settings.terminal_image_opacity,
            &background,
        ));
    }

    /// Gives `term` the profile's font, the scheme's colors for the app's
    /// style, its scrollback, cursor and bell, and what's in `Parts`: its
    /// links, title and dimming.
    fn style(&self, term: &vte::Terminal) {
        let settings = self.settings.borrow();
        dress(term, &settings, adw::StyleManager::default().is_dark());
        if let Some(parts) = parts_of(term) {
            parts.links(term, &settings.custom_links);
            drop(settings);
            parts.paint_program(term);
            parts.look_at_program_soon(term);
            parts.retitle();
            parts.redim();
            parts.show_copies();
            parts.gutter.queue_draw();
        }
    }
}

/// Gives `term` the font, cursor, bell and scrollback `settings` say, and
/// their scheme's colors in the dark or light style.
pub(crate) fn dress(term: &vte::Terminal, settings: &Settings, dark: bool) {
    term.set_font(Some(&pango::FontDescription::from_string(&settings.terminal_font())));
    term.set_cursor_shape(match settings.terminal_cursor {
        CursorShape::Block => vte::CursorShape::Block,
        CursorShape::Ibeam => vte::CursorShape::Ibeam,
        CursorShape::Underline => vte::CursorShape::Underline,
    });
    term.set_cursor_blink_mode(match settings.terminal_cursor_blink {
        CursorBlink::System => vte::CursorBlinkMode::System,
        CursorBlink::On => vte::CursorBlinkMode::On,
        CursorBlink::Off => vte::CursorBlinkMode::Off,
    });
    term.set_audible_bell(settings.terminal_bell == Bell::Sound);
    term.set_enable_sixel(settings.terminal_sixel);
    paint_with(term, &settings.terminal_colors(dark), background_opacity(settings));
    // VTE rebuilds its scrollback whenever this is set, even unchanged.
    let lines = settings.terminal_scrollback as libc::c_long;
    if term.scrollback_lines() != lines {
        term.set_scrollback_lines(lines);
    }
}

/// Whether this VTE was built to draw SIXEL images, which Arch's isn't.
pub fn draws_sixel() -> bool {
    // SAFETY: takes nothing, and only reads how VTE was built.
    unsafe { vte::ffi::vte_get_feature_flags() & vte::ffi::VTE_FEATURE_FLAG_SIXEL != 0 }
}

/// The least opacity windows have, so they can still be seen.
pub const MIN_OPACITY: u32 = 20;

/// How much of their background color terminals draw. With an image,
/// what's behind the text draws the color over it; without, the windows'
/// opacity lets the desktop through.
fn background_opacity(settings: &Settings) -> f64 {
    match settings.terminal_background_image.trim().is_empty() {
        true => window_opacity(settings),
        false => 0.0,
    }
}

fn window_opacity(settings: &Settings) -> f64 {
    f64::from(settings.layout.opacity.clamp(MIN_OPACITY, 100)) / 100.0
}

/// CSS that draws the image at `path` behind the terminals with `class`,
/// fitted as `fit` says, with `opacity` percent of it showing through their
/// background color. None without one. An image that spans the window is
/// the window's to draw (see `window::look_css`), and the terminals draw
/// only their color over it.
fn look_css(class: &str, path: &Path, fit: ImageFit, opacity: u32, background: &str) -> String {
    if path.as_os_str().is_empty() {
        return String::new();
    }
    let color = gdk::RGBA::parse(background).unwrap_or(gdk::RGBA::BLACK);
    let mut veil = color;
    veil.set_alpha(1.0 - opacity.min(100) as f32 / 100.0);
    let (size, repeat, position) = match fit {
        ImageFit::Span => return format!(".{class} {{ background-color: {veil}; }}\n"),
        ImageFit::Fill => ("cover", "no-repeat", "center"),
        ImageFit::Fit => ("contain", "no-repeat", "center"),
        ImageFit::Stretch => ("100% 100%", "no-repeat", "center"),
        ImageFit::Tile => ("auto", "repeat", "left top"),
        ImageFit::Center => ("auto", "no-repeat", "center"),
    };
    // A file: URI has its quotes and backslashes escaped.
    let url = gio::File::for_path(path).uri();
    format!(
        ".{class} {{ background-color: {color}; background-image: linear-gradient({veil}, {veil}), url(\"{url}\"); \
         background-size: auto, {size}; background-repeat: no-repeat, {repeat}; \
         background-position: center, {position}; }}\n"
    )
}

/// Gives `term` a scheme's colors in one style.
pub fn paint(term: &vte::Terminal, colors: &schemes::Variant) {
    paint_with(term, colors, 1.0);
}

/// Gives `term` a scheme's colors in one style, drawing `opacity` of its
/// background.
fn paint_with(term: &vte::Terminal, colors: &schemes::Variant, opacity: f64) {
    let rgba = |s: &str| gdk::RGBA::parse(s).unwrap_or(gdk::RGBA::BLACK);
    let palette: Vec<gdk::RGBA> = colors.palette.iter().map(|c| rgba(c)).collect();
    let palette: Vec<&gdk::RGBA> = palette.iter().collect();
    let mut background = rgba(&colors.background);
    background.set_alpha(opacity as f32);
    let foreground = rgba(&colors.foreground);
    term.set_colors(Some(&foreground), Some(&background), &palette);
    PAINTED.set(term, (foreground, rgba(&colors.background)));
}

/// Copies what's selected in `term` as `format`, and has the selection dim
/// for a moment and come back, to show it was copied.
fn copy_selection(term: &vte::Terminal, format: vte::Format) {
    term.copy_clipboard_format(format);
    if term.has_selection() {
        fade_selection(term);
    }
}

/// Draws the selection, which VTE shows in its colors reversed, dimmed
/// towards the background and back, unless the desktop turns animations
/// off.
fn fade_selection(term: &vte::Terminal) {
    if !gtk::Settings::default().is_some_and(|s| s.is_gtk_enable_animations()) {
        return;
    }
    let Some((foreground, background)) = PAINTED.get(term) else {
        return;
    };
    let fade = COPIED_FADE.get(term).unwrap_or(0) + 1;
    COPIED_FADE.set(term, fade);
    let mix = move |by: f32| {
        let part = |a: f32, b: f32| a + (b - a) * by;
        gdk::RGBA::new(
            part(foreground.red(), background.red()),
            part(foreground.green(), background.green()),
            part(foreground.blue(), background.blue()),
            1.0,
        )
    };
    let started = Instant::now();
    let weak = term.downgrade();
    glib::timeout_add_local(COPIED_STEP, move || {
        let Some(term) = weak.upgrade() else { return glib::ControlFlow::Break };
        // A later copy fades it from then.
        if COPIED_FADE.get(&term) != Some(fade) {
            return glib::ControlFlow::Break;
        }
        let through = started.elapsed().as_secs_f32() / COPIED_FADES.as_secs_f32();
        if through >= 1.0 || !term.has_selection() {
            term.set_color_highlight(None);
            term.set_color_highlight_foreground(None);
            return glib::ControlFlow::Break;
        }
        term.set_color_highlight(Some(&mix(COPIED_DIMS * (std::f32::consts::PI * through).sin())));
        term.set_color_highlight_foreground(Some(&background));
        glib::ControlFlow::Continue
    });
}

/// What a pane's shell is doing, for asking before it's closed, and where
/// it is, for starting panes split from it there.
#[derive(Default)]
struct Shell {
    /// It's an editor, which counts as running something for as long as it
    /// runs, and says nothing of where it is. A connection is a shell
    /// somewhere else.
    editor: bool,
    /// What it runs in place of a shell.
    program: Option<Rc<Program>>,
    /// The process the terminal started, while it runs: the one insulrd
    /// started, once insulrd has said which that is (`held`).
    pid: Cell<Option<i32>>,
    /// The id of the terminal insulrd is asked to keep it running in.
    kept: RefCell<Option<String>>,
    /// The id its connection is known by, or its link, which may be one
    /// that's made again by itself (see `reconnecting`).
    link: RefCell<Option<String>>,
    /// Does what Enter does once its program has ended, and only then.
    restart: RefCell<Option<Rc<dyn Fn() -> bool>>>,
    /// When insulrd was known to have it, once it is: from then on it
    /// outlives this pane's window.
    held: Cell<Option<Instant>>,
    /// The shell said it started a command and hasn't prompted since.
    running: Cell<bool>,
    /// The directory it last said it was in on its own machine.
    dir: RefCell<Option<String>>,
    /// The directory it was started in here, for where it is until it says.
    opened_in: RefCell<Option<String>>,
    /// Something has been typed in it. A shell that exits after that, as
    /// with Ctrl+D or `exit`, was told to, whatever its status: it's the
    /// status of the last command.
    typed: Cell<bool>,
    /// The title its program last set, or until then what the pane is
    /// called.
    title: RefCell<Said>,
    /// The machine and directory its shell last said it was in, on this
    /// computer or another.
    seen: RefCell<Option<(String, String)>>,
    /// The machine its shell first said it was on.
    first_host: RefCell<Option<String>>,
    /// The HEAD file of the repository its directory on this computer is
    /// in, what watches that for a change, and the branch it says.
    head: RefCell<Option<PathBuf>>,
    head_watch: RefCell<Option<gio::FileMonitor>>,
    branch: RefCell<Option<String>>,
    /// The shell has prompted, so its integration says when commands end.
    prompted: Cell<bool>,
    /// When the command running now started, what it is, and the status the
    /// shell said the last one ended with.
    started: Cell<Option<Instant>>,
    command: RefCell<Option<String>>,
    exit: Cell<Option<u64>>,
    /// The shell said a command started, or that it's prompting, in what VTE
    /// last told, which `Parts::settle` takes in once VTE has told it all.
    said_preexec: Cell<bool>,
    said_precmd: Cell<bool>,
    /// The rows its prompts started on, oldest first.
    prompts: RefCell<VecDeque<i64>>,
    /// The row its triggers look at next, once that's known, and whether a
    /// look is due.
    scanned: Cell<Option<i64>>,
    scan_due: Cell<bool>,
    /// When it was last written to, and whether its going quiet since has
    /// been told.
    last_output: Cell<Option<Instant>>,
    quiet_told: Cell<bool>,
    /// What it showed when it was last in sight, or since then when it was
    /// last looked at for something new. `None` while insulrd is yet to
    /// have drawn again what a terminal it kept showed.
    written: RefCell<Option<Written>>,
    /// A look for something new is due, and output out of sight is what
    /// it's for.
    look_due: Cell<bool>,
    look_counts: Cell<bool>,
    /// When it was last looked at.
    looked: Cell<Option<Instant>>,
    /// When something new was last found, unless it has been seen since.
    last_new: Cell<Option<Instant>>,
    /// Something new shown out of sight is waiting to settle before it
    /// marks the pane.
    settling: Cell<bool>,
    /// Its program reports progress (OSC 9;4).
    progress: Cell<bool>,
    /// Whether its programs can copy to the clipboard, when its pane says
    /// otherwise than the profile.
    copies: Cell<Option<bool>>,
    /// The file insulrd appends its output to, while it's logged.
    logged: RefCell<Option<PathBuf>>,
    /// When its rows were written to, while its pane shows that.
    stamps: RefCell<Option<Stamps>>,
    /// The row the cursor was on after the last output in sight, and the
    /// row and time output began while out of sight since, for the line
    /// that marks where it began once shown again (see `last_read`).
    last_row: Cell<i64>,
    resumed: Cell<Option<(i64, i64)>>,
    /// Where `first_row` last found the first row kept, with the cursor's
    /// row then.
    first_row: Cell<Option<(i64, i64)>>,
    /// The number insulrd knows the pane's connection to its terminal by,
    /// as it last said who has the terminal's size (see `show_sized`).
    connection: Cell<u64>,
    /// The insulrd of another machine keeps its terminal (`kept`), and
    /// says what runs in it (see `far`).
    far: RefCell<Option<Rc<far::Far>>>,
}

/// What a terminal's screen says, for telling something new from the same
/// drawn again: its text without the spaces, which move as a line is drawn
/// for another width, and the size it was drawn at.
#[derive(Debug, Default, PartialEq)]
struct Written {
    text: String,
    size: (i64, i64),
}

impl Written {
    fn new(text: &str, size: (i64, i64)) -> Written {
        Written { text: text.split_whitespace().collect(), size }
    }

    /// What `term`'s screen says, wherever it's scrolled to, as far down as
    /// it's written. VTE gives the text in view, and none of a terminal
    /// that has yet to be shown, so it's found from the cursor, which can be
    /// anywhere on the screen.
    fn on(term: &vte::Terminal) -> Written {
        let (_, cursor) = term.cursor_position();
        let (rows, columns) = (term.row_count(), term.column_count());
        let read = |from: i64, to: i64| {
            let (text, _) = term.text_range_format(vte::Format::Text, from.max(0), 0, to, columns);
            text.unwrap_or_default()
        };
        let foot = cursor + rows - 1;
        let around = read(cursor - rows + 1, foot);
        let blank = around[around.trim_end().len()..].matches('\n').count() as i64;
        let last = foot - blank;
        Written::new(&read(last - rows + 1, last), (rows, columns))
    }

    /// Whether it says what `before` did. At another size there's more of
    /// the same above, or less.
    fn is_still(&self, before: &Written) -> bool {
        let (now, then) = (self.text.as_str(), before.text.as_str());
        let resized = self.size != before.size && !now.is_empty() && !then.is_empty();
        now == then || resized && (now.ends_with(then) || then.ends_with(now))
    }
}

/// When each row of a terminal was first written to, from the first one
/// written after its pane began to show that.
struct Stamps {
    /// The row the first of `times` is for.
    first: i64,
    /// Seconds since 1970, a row after another.
    times: VecDeque<i64>,
}

impl Stamps {
    /// The time row `row` was written at, if it's known.
    fn at(&self, row: i64) -> Option<i64> {
        let at = usize::try_from(row - self.first).ok()?;
        self.times.get(at).copied()
    }

    /// Notes that the cursor is on row `row` now, and the rows down to it
    /// that are new are written to now. A row above those known, as on
    /// the alternate screen, isn't.
    fn reach(&mut self, row: i64, now: i64) {
        let next = self.first + self.times.len() as i64;
        if row < next {
            return;
        }
        // A jump of more than is kept starts afresh there.
        if (row - next) as usize >= STAMPS_KEPT {
            self.first = row;
            self.times.clear();
        }
        let next = self.first + self.times.len() as i64;
        self.times.extend(std::iter::repeat_n(now, (row - next + 1) as usize));
        while self.times.len() > STAMPS_KEPT {
            self.times.pop_front();
            self.first += 1;
        }
    }
}

impl Shell {
    /// Hangs up on what insulrd runs for the pane, which is closing: what
    /// a terminal's closing does to what runs in it. Not while Insulr is
    /// (see `leave_running`).
    fn hang_up(&self) {
        let Some(id) = self.kept.take() else { return };
        match self.far.borrow().as_ref() {
            Some(far) if !LEAVING.get() => far.close(),
            Some(_) => {}
            None => hang_up(id),
        }
    }

    /// Whether insulrd has it (see `held`).
    fn is_held(&self) -> bool {
        self.held.get().is_some()
    }

    /// Says that insulrd has it, from now on.
    fn hold(&self) {
        self.held.set(Some(Instant::now()));
    }

    /// Whether another machine keeps its terminal, which isn't one of the
    /// terminals this Insulr's own insulrd keeps: an Insulr that shows a
    /// host has that host's insulrd for its own.
    fn far_off(&self) -> bool {
        self.far.borrow().is_some() && far::shown().is_none()
    }
}

/// Hangs up on terminal `id`, which insulrd keeps for a pane that's
/// closing, unless it's Insulr that is.
pub fn hang_up(id: String) {
    if LEAVING.get() {
        return;
    }
    glib::spawn_future_local(async move {
        let _ = daemon::call(Request::CloseTerminal { id }).await;
    });
}

/// Hangs up on the terminal insulrd keeps for the pane `leaf`, if it keeps
/// one, as the pane closing does.
pub fn hang_up_of(leaf: &gtk::Widget) {
    if let Some(shell) = shell_of(leaf) {
        shell.hang_up();
    }
}

/// What runs a program under insulrd as terminal `id`, and shows it in the
/// terminal this is run in: the program's command follows it. `env` is
/// the pane's, `program` what it runs when that's not a shell, and
/// `vars` the variables chosen for it.
pub fn kept_command(env: &Env, id: &str, program: Option<&Program>, vars: &Vars) -> Vec<String> {
    let mut command = kept_options(env, id, program, vars);
    command.push("--".into());
    command
}

/// What runs the connection `program` as terminal `id` in a terminal
/// other than the built-in one, and shows it there: under insulrd while
/// the profile keeps its panes, else in that terminal itself. With `kept`,
/// it shows terminal `id`, which insulrd kept running, and starts nothing.
/// A connection that fails says so there and waits for Enter or Escape,
/// which it writes down for the pane (see `terminals::take_choice`), as the
/// terminal doesn't pass on how its program ended.
pub fn connection_command(env: &Env, id: &str, program: &Program, kept: bool) -> Vec<String> {
    let keeps = env.shared.settings.borrow().keep_panes;
    let mut command = match (kept, keeps) {
        (true, _) => attach_command(id),
        (false, true) => kept_options(env, id, Some(program), &Vars::default()),
        (false, false) => {
            vec![insulr_path(), "terminal".into(), "attach".into(), id.into(), "--in-pane".into(), "--here".into()]
        }
    };
    command.extend(["--connection".into(), program.label.clone()]);
    if !kept {
        // In that terminal itself, one process does both.
        let alone = program.reconnects.as_ref().filter(|_| !keeps);
        command.extend(alone.map(|reconnects| reconnects.options(&program.label)).unwrap_or_default());
        command.push("--".into());
        match alone {
            Some(reconnects) => {
                command.extend(program.words.iter().take(program.words.len() - 1).cloned());
                command.push(reconnects.command.clone());
            }
            None => command.extend(program.made_again(id, program.words.clone())),
        }
    }
    command
}

/// What shows terminal `id` of the insulrd of `host`, which keeps the
/// shell of the connection `program` there, in a terminal other than the
/// built-in one, and starts it in `dir` there when there's none, as the
/// built-in terminal does (see `spawn_far`). A connection that fails, or
/// a machine without Insulr, says so there and waits for Enter or Escape,
/// as for `connection_command`. With `again`, that machine kept it before.
pub fn far_connection_command(
    env: &Env,
    id: &str,
    program: &Program,
    host: &str,
    dir: Option<&str>,
    again: bool,
) -> Vec<String> {
    let mut command = far_options(env, id, Some(program), &Vars::default(), host, again);
    let in_workspace = far::shown().is_some() && env.workspace.is_some();
    if let Some(dir) = dir.filter(|_| !in_workspace) {
        command.extend(["--directory".into(), dir.into()]);
    }
    command
}

/// `kept_command` without the `--` that its program's command follows.
fn kept_options(env: &Env, id: &str, program: Option<&Program>, vars: &Vars) -> Vec<String> {
    let saved = Saved {
        app: crate::APP_ID.into(),
        view: env.view.clone(),
        program: program.cloned(),
        env: vars.chosen.borrow().clone(),
        dotenv: vars.dotenv.borrow().trim().to_string(),
    };
    let history = env.shared.settings.borrow().terminal_scrollback.to_string();
    let mut command = vec![
        insulr_path(),
        "terminal".into(),
        "attach".into(),
        id.into(),
        "--in-pane".into(),
        "--scrollback".into(),
        history,
    ];
    if !env.shared.settings.borrow().end_leftovers {
        command.push("--leave-running".into());
    }
    command.extend(["--meta".into(), serde_json::to_string(&saved).unwrap_or_default()]);
    // The events insulrd tells of the terminal name its workspace.
    if let Some(workspace) = &env.workspace {
        command.extend(["--workspace".into(), workspace.clone()]);
    }
    command
}

/// What shows terminal `id` of the insulrd of `host` in the terminal this
/// is run in, there as `kept_options` has it here, and starts it when
/// there's none: what runs there follows `--`, and with nothing, a login
/// shell does. This Insulr and that machine's own make again only the
/// panes of their own, which these aren't, unless this Insulr shows that
/// host. With `again`, that machine kept it before.
fn far_options(env: &Env, id: &str, program: Option<&Program>, vars: &Vars, host: &str, again: bool) -> Vec<String> {
    let own = far::shown().is_some();
    let saved = Saved {
        app: match own {
            true => crate::APP_ID.into(),
            false => format!("{}@{}", crate::APP_ID, insulr_core::paths::host_name()),
        },
        view: env.view.clone(),
        program: program.cloned(),
        env: vars.chosen.borrow().clone(),
        dotenv: vars.dotenv.borrow().trim().to_string(),
    };
    let history = env.shared.settings.borrow().terminal_scrollback.to_string();
    let mut command = vec![
        insulr_path(),
        "terminal".into(),
        "attach".into(),
        id.into(),
        "--host".into(),
        host.into(),
        "--in-pane".into(),
        "--scrollback".into(),
        history,
    ];
    if !env.shared.settings.borrow().end_leftovers {
        command.push("--leave-running".into());
    }
    command.extend(["--meta".into(), serde_json::to_string(&saved).unwrap_or_default()]);
    // A workspace of this machine is nothing there.
    if let Some(workspace) = env.workspace.as_ref().filter(|_| own) {
        command.extend(["--workspace".into(), workspace.clone()]);
    }
    if env.shared.settings.borrow().reconnect_dropped {
        command.push(format!("--reconnect={}", program.map_or(host, |program| &program.label)));
        if again {
            command.push("--again".into());
        }
    }
    // A connection holds once its link fails, and says what was chosen.
    if let Some(program) = program.filter(|program| program.kind == Kind::Connection) {
        command.extend(["--connection".into(), program.label.clone()]);
    }
    command
}

/// What runs there in a far terminal for `program`, or with none, for a
/// shell: nothing for a connection's, whose shell that machine starts,
/// and in a workspace of a host this Insulr shows, what starts a shell of
/// that workspace there, in `dir`, as `spawn` does here.
fn far_words(env: &Env, vars: &Vars, program: Option<&Program>, dir: Option<&str>) -> Vec<String> {
    if program.is_some_and(|program| program.kind == Kind::Connection) {
        return Vec::new();
    }
    let Some(workspace) = env.workspace.as_ref().filter(|_| far::shown().is_some()) else {
        return program.map(|program| program.words.clone()).unwrap_or_default();
    };
    let (login, integration) = {
        let settings = env.shared.settings.borrow();
        (settings.login_shells, settings.shell_integration)
    };
    let mut argv = vec!["insulr".into(), "workspace".into(), "shell".into(), workspace.clone()];
    if let Some(dir) = dir {
        argv.extend(["--directory".into(), dir.into()]);
    }
    if login && program.is_none() {
        argv.push("--login".into());
    }
    if integration && program.is_none() {
        argv.push("--integration".into());
    }
    if let Some(chosen) = vars.chosen.borrow().as_ref() {
        if chosen.is_empty() {
            argv.push("--no-env".into());
        }
        for name in chosen {
            argv.extend(["--env".into(), name.clone()]);
        }
    }
    let dotenv = vars.dotenv.borrow().trim().to_string();
    if !dotenv.is_empty() {
        argv.extend(["--dotenv".into(), dotenv]);
    }
    if let Some(program) = program {
        argv.push("--".into());
        argv.extend(program.words.iter().cloned());
    }
    argv
}

/// A terminal the insulrd of another machine keeps for a pane (see
/// `far`): of `host`, and with `id`, the one it showed before, else a new
/// one.
#[derive(Clone, Debug, Default)]
pub struct There {
    pub host: String,
    pub id: Option<String>,
}

thread_local! {
    /// The host, and the directory there, of the next shell or program
    /// a pane runs in the built-in terminal (see `beside_far`).
    static BESIDE: RefCell<Option<(String, Option<String>)>> = const { RefCell::new(None) };
}

/// Calls `make`, which opens a terminal pane, having its shell, or the
/// program it runs, start on `host` in `dir` there, kept by the insulrd of
/// that machine: what's opened from or beside a pane that shows a terminal
/// there goes there too.
pub fn beside_far<T>(host: &str, dir: Option<String>, make: impl FnOnce() -> T) -> T {
    let before = BESIDE.replace(Some((host.to_string(), dir)));
    let made = make();
    BESIDE.set(before);
    made
}

/// Calls `make`, which opens a view with panes of its own on the way to
/// the one `beside_far` is for: those start where they would without it,
/// and that one is still to come.
pub fn beside_nothing<T>(make: impl FnOnce() -> T) -> T {
    let before = BESIDE.take();
    let made = make();
    BESIDE.set(before);
    made
}

/// Whether what opens now opens on another machine (see `beside_far`),
/// which only the built-in terminal does.
pub fn opening_far() -> bool {
    BESIDE.with_borrow(Option::is_some)
}

/// Calls `make`, which opens a terminal pane beside the pane `leaf`, as
/// `beside_far` does when `leaf` shows a terminal another machine keeps,
/// in whichever terminal: in the directory its shell is in there. The
/// rule for a terminal split from a pane, which `window` keeps to.
pub fn beside<T>(leaf: &gtk::Widget, make: impl FnOnce() -> T) -> T {
    if let Some(far) = shell_of(leaf).and_then(|shell| shell.far.borrow().clone()) {
        return beside_far(&far.host, far_dir(leaf), make);
    }
    match crate::app::far(leaf) {
        Some(far) => beside_far(&far.host, far.directory(false), make),
        None => make(),
    }
}

/// What shows terminal `id`, which insulrd kept running, in the terminal
/// this is run in.
pub fn attach_command(id: &str) -> Vec<String> {
    vec![insulr_path(), "terminal".into(), "attach".into(), id.into(), "--in-pane".into()]
}

/// A second view of terminal `id`, which insulrd keeps, as a preview shows
/// it beside its pane, or without one: of `size`, the size the terminal
/// has, so that its program has nothing to draw again, in `shared`'s look
/// with the font scaled by `scale`. Dropping it leaves the terminal be.
/// `ended` runs once it stops showing the terminal, as when its program
/// ends.
pub fn second_view(
    shared: &Rc<Shared>,
    id: &str,
    size: terminals::Size,
    scale: f64,
    ended: impl Fn() + 'static,
) -> gtk::Widget {
    let term = vte::Terminal::builder().build();
    term.set_mouse_autohide(true);
    term.set_allow_hyperlink(true);
    shared.register(&term);
    term.set_font_scale(scale);
    term.set_size(size.cols.max(1).into(), size.rows.max(1).into());
    checked_pastes(&term, &shared.settings);
    term.connect_child_exited(move |_, _| ended());
    let argv: Vec<String> = wrapped::words().into_iter().chain(attach_command(id)).collect();
    let argv: Vec<&str> = argv.iter().map(String::as_str).collect();
    term.spawn_async(
        vte::PtyFlags::DEFAULT,
        None,
        &argv,
        &[],
        glib::SpawnFlags::SEARCH_PATH,
        insulr_core::child::lower_file_limit,
        -1,
        None::<&gio::Cancellable>,
        glib::clone!(
            #[weak]
            term,
            move |result| {
                if let Err(e) = result {
                    // Translators: Printed in the terminal itself, in red.
                    let said = gettext!("couldn't show the terminal: {error}", error = e);
                    term.feed(format!("\x1b[31m{said}\x1b[0m\r\n").as_bytes());
                }
            }
        ),
    );
    // At its natural size, which is the terminal's, whatever room the preview
    // has: more would give it more rows or columns. Its scrollbar draws
    // over it.
    let scrolled = gtk::ScrolledWindow::builder()
        .child(&term)
        .hscrollbar_policy(gtk::PolicyType::Never)
        .propagate_natural_width(true)
        .propagate_natural_height(true)
        .halign(gtk::Align::Center)
        .valign(gtk::Align::Center)
        .build();
    crate::a11y::leave_out_titles(&term, &scrolled);
    scrolled.upcast()
}

/// The look terminals have in the profile of the pane `leaf`, if it's a
/// terminal of Insulr's own.
pub fn shared_of(leaf: &gtk::Widget) -> Option<Rc<Shared>> {
    let term = panes::find::<vte::Terminal>(leaf)?;
    Some(parts_of(&term)?.env.shared.clone())
}

/// The process insulrd started for terminal `id`, once it says. `None`
/// when it has no such terminal, because `insulr terminal attach` ran the program
/// itself, or doesn't say.
pub async fn held_pid(id: String) -> Option<i32> {
    for _ in 0..5 {
        match daemon::call(Request::Terminal { id: id.clone(), wait_ms: 4000 }).await {
            Ok(Reply::Terminals { terminals }) => return terminals.first().map(|held| held.pid),
            Err(e) if e.contains("no terminal") => return None,
            // insulrd isn't there yet.
            _ => glib::timeout_future(Duration::from_secs(1)).await,
        }
    }
    None
}

/// `held_pid`, asked again for as long as process `pid` is what has insulrd
/// start terminal `id`, which can take long: a variable's command may wait
/// for a person. Without insulrd, it becomes the program.
async fn held_pid_from(pid: i32, id: String) -> Option<i32> {
    loop {
        let held = held_pid(id.clone()).await;
        if held.is_some() || !attaches(pid, &id) {
            return held;
        }
    }
}

/// Whether process `pid` is an `insulr terminal attach` that has insulrd
/// start terminal `id`, or shows it.
pub fn attaches(pid: i32, id: &str) -> bool {
    let cmdline = std::fs::read(format!("/proc/{pid}/cmdline")).unwrap_or_default();
    cmdline.split(|b| *b == 0).any(|word| word == id.as_bytes())
}

thread_local! {
    /// Insulr is closing: the panes going with it leave their terminals
    /// running.
    static LEAVING: Cell<bool> = const { Cell::new(false) };
}

/// Insulr is closing. The terminals insulrd keeps stay running as their
/// panes go, for the next Insulr to show.
pub fn leave_running() {
    LEAVING.set(true);
}

/// Whether Insulr is closing (see `leave_running`).
pub fn leaving() -> bool {
    LEAVING.get()
}

/// What insulrd is told of a pane's terminal it keeps running, which is
/// what it takes to make the pane again.
#[derive(Clone, Serialize, Deserialize)]
pub struct Saved {
    /// The app the pane is in. A debug build's panes aren't the installed
    /// app's to bring back.
    pub app: String,
    /// The view it's in: a workspace's name, or a profile's Host view.
    pub view: String,
    #[serde(default)]
    pub program: Option<Program>,
    /// The variables chosen for it, and the `.env` file they're written
    /// to.
    #[serde(default)]
    pub env: Option<Vec<String>>,
    #[serde(default)]
    pub dotenv: String,
}

impl Saved {
    /// What `info` says of its pane, if it's one of this app's. In an
    /// Insulr that shows a host, that's the host's insulrd, whose
    /// connections run nothing of theirs here (see `far::ours`).
    pub fn of(info: &terminals::Info) -> Option<Saved> {
        let mut saved = serde_json::from_str::<Saved>(&info.meta).ok().filter(|saved| saved.app == crate::APP_ID)?;
        if crate::far::shown().is_some()
            && let Some(launch) = saved.program.as_mut().and_then(|program| program.launch.as_mut())
        {
            crate::far::ours(launch);
        }
        Some(saved)
    }
}

/// Which of its workspace's variables a terminal pane sets. Kept across
/// reconnects.
#[derive(Default)]
pub struct Vars {
    /// `None` follows the workspace's defaults.
    pub chosen: RefCell<Option<Vec<String>>>,
    /// Also write them to this `.env` file.
    pub dotenv: RefCell<String>,
}

#[derive(Clone)]
pub struct Env {
    /// The view its panes are in: the workspace's name, or the key of a
    /// profile's Host view.
    pub view: String,
    /// `None` for a shell on this computer (the host view).
    pub workspace: Option<String>,
    pub host: Host,
    pub shared: Rc<Shared>,
    pub status: Rc<RefCell<Status>>,
    /// Called with the pane whenever the terminal shows something new.
    pub on_output: Rc<dyn Fn(&gtk::Widget)>,
    /// Whether that would mark nothing more of the pane, which is out of
    /// sight.
    pub is_marked: Rc<dyn Fn(&gtk::Widget) -> bool>,
    /// Shows a file a link in the pane names in a viewer.
    pub view_file: Rc<ViewFile>,
    /// Shows a web page a link in the pane goes to in its workspace's
    /// browser, given the pane.
    pub open_url: Rc<OpenUrl>,
    /// Shows a line of a file a link in the pane names, given the pane.
    pub open_line: Rc<OpenLine>,
    /// Says something went wrong, in the window.
    pub toast: Rc<dyn Fn(&str)>,
}

/// Shows the file at a path in a viewer, given the pane that linked to it.
pub type ViewFile = dyn Fn(&gtk::Widget, &Path);

/// Shows a web page, given the pane that linked to it and its address.
pub type OpenUrl = dyn Fn(&gtk::Widget, &str);

/// Shows a line of a file, given the pane that linked to it.
pub type OpenLine = dyn Fn(&gtk::Widget, &Path, u32);

/// What a terminal pane runs in place of a shell: an editor, or a program
/// that shows a file, in an editor pane, or a connection in a connection
/// pane.
#[derive(Clone, Serialize, Deserialize)]
pub struct Program {
    /// `Kind::Editor` or `Kind::Connection`.
    pub kind: Kind,
    /// What the pane is called until the program sets a title.
    pub label: String,
    pub words: Vec<String>,
    /// The pane stays open once it ends, as for a viewer that shows a file
    /// and exits.
    pub hold: bool,
    /// For a connection pane's: the connection it is.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub launch: Option<Launch>,
    /// For an editor pane's: the file it was opened on.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub file: Option<PathBuf>,
    /// The name of the pane type it's the command of, if it is.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pane_type: Option<String>,
    /// For a connection that's made again by itself once it drops.
    #[serde(skip)]
    pub reconnects: Option<Reconnects>,
}

/// How a connection is made again by itself (see `reconnecting`).
#[derive(Clone)]
pub struct Reconnects {
    /// Its command, still without the directory its shell starts in.
    pub command: String,
    /// That directory, at the other end, when it isn't the one a login
    /// starts in.
    pub directory: Option<String>,
}

impl Program {
    fn is_editor(&self) -> bool {
        self.kind == Kind::Editor
    }

    /// `argv`, which runs it as terminal `id`, or for a connection that's
    /// made again by itself, what stays there to do so: `argv` ends with the
    /// command, for sh, as `words` does.
    fn made_again(&self, id: &str, mut argv: Vec<String>) -> Vec<String> {
        let Some(reconnects) = &self.reconnects else { return argv };
        argv.pop();
        let mut command: Vec<String> =
            [&insulr_path(), "terminal", "attach", id, "--in-pane", "--here"].map(String::from).to_vec();
        command.extend(reconnects.options(&self.label));
        command.push("--".into());
        command.extend(argv);
        command.push(reconnects.command.clone());
        command
    }
}

impl Reconnects {
    /// What has `insulr terminal attach --here` make the connection called
    /// `name` again.
    fn options(&self, name: &str) -> Vec<String> {
        let mut options = vec![format!("--reconnect={name}")];
        options.extend(self.directory.as_ref().map(|directory| format!("--there={directory}")));
        options
    }
}

/// What Enter does once a terminal's program has ended, and Escape when
/// it does anything, given the pane; and for a connection whose shell
/// could be kept on the machine it reaches, that machine and what K does
/// once its connection has dropped.
pub struct Again {
    pub restart: Rc<WithPane>,
    pub back: Option<Rc<WithPane>>,
    pub keep: Option<(String, Rc<WithPane>)>,
}

/// Does something with a pane, given it.
pub type WithPane = dyn Fn(&gtk::Widget);

impl Env {
    /// The variables a pane that hasn't chosen its own sets: the
    /// workspace's defaults.
    pub fn default_env(&self) -> Vec<String> {
        self.active_vars(&Vars::default())
    }

    /// The variables a pane sets: its own choice, else the workspace's
    /// defaults.
    fn active_vars(&self, vars: &Vars) -> Vec<String> {
        if let Some(chosen) = vars.chosen.borrow().as_ref() {
            return chosen.clone();
        }
        let Some(workspace) = &self.workspace else { return Vec::new() };
        let status = self.status.borrow();
        let Some(p) = status.workspaces.iter().find(|p| &p.name == workspace) else { return Vec::new() };
        p.environment.iter().filter(|s| s.def.default).map(|s| s.def.name.clone()).collect()
    }

    /// The directory the workspace works on, if it has one.
    fn source(&self) -> Option<PathBuf> {
        let workspace = self.workspace.as_ref()?;
        let status = self.status.borrow();
        status.workspaces.iter().find(|p| &p.name == workspace)?.directory.clone()
    }

    /// Where a relative `.env` path points: the source folder, or your home
    /// folder.
    fn dotenv_base(&self) -> String {
        let Some(workspace) = &self.workspace else { return String::new() };
        let status = self.status.borrow();
        status
            .workspaces
            .iter()
            .find(|p| &p.name == workspace)
            .and_then(|p| p.directory.as_ref())
            // Translators: In place of a directory in "A relative path is
            // inside {directory}". If it would need another form there, use a
            // colon there.
            .map_or_else(|| pgettext("inside {directory}", "your home directory"), |s| s.display().to_string())
    }

    /// The workspace's variables, each with whether new terminals get it,
    /// and whether it's a secret.
    fn workspace_vars(&self) -> Vec<(String, bool, bool)> {
        let Some(workspace) = &self.workspace else { return Vec::new() };
        let status = self.status.borrow();
        let Some(p) = status.workspaces.iter().find(|p| &p.name == workspace) else { return Vec::new() };
        p.environment.iter().map(|s| (s.def.name.clone(), s.def.default, s.def.source == EnvSource::Secret)).collect()
    }
}

/// A clean exit, or a shell's exit after something was typed in it,
/// closes the pane; failures keep it open and Enter replaces it with a
/// fresh terminal. The shell starts in `dir` when it exists there.
pub fn new(env: &Env, vars: Rc<Vars>, dir: Option<String>) -> gtk::Widget {
    build(env, vars, dir, None, None, None)
}

/// The pane of a terminal insulrd kept running, as `saved` says it was:
/// a shell's, or a program's that `new_program` made.
pub fn restore(env: &Env, kept: &terminals::Info, saved: &Saved) -> gtk::Widget {
    let vars = Vars { chosen: RefCell::new(saved.env.clone()), dotenv: RefCell::new(saved.dotenv.clone()) };
    build(env, Rc::new(vars), None, saved.program.clone().map(Rc::new), Some(kept), None)
}

/// The pane of the terminal `there`, which another machine keeps, as
/// `saved` says it was: shown again, or started again there with its id
/// when it has ended. Its link comes up in the pane when it's down.
pub fn restore_far(env: &Env, there: There, saved: &Saved) -> gtk::Widget {
    let vars = Vars { chosen: RefCell::new(saved.env.clone()), dotenv: RefCell::new(saved.dotenv.clone()) };
    build(env, Rc::new(vars), None, saved.program.clone().map(Rc::new), None, Some(there))
}

/// A pane whose terminal runs `program` in `dir`. The pane closes when the
/// program quits, and Enter starts it again after it fails. The
/// workspace's default variables apply.
pub fn new_program(env: &Env, program: Program, dir: Option<String>) -> gtk::Widget {
    build(env, Rc::default(), dir, Some(Rc::new(program)), None, None)
}

fn build(
    env: &Env,
    vars: Rc<Vars>,
    dir: Option<String>,
    program: Option<Rc<Program>>,
    kept: Option<&terminals::Info>,
    there: Option<There>,
) -> gtk::Widget {
    let kind = program.as_ref().map_or(Kind::Terminal, |p| p.kind);
    let slot = gtk::Box::new(gtk::Orientation::Vertical, 0);
    let leaf = panes::new_leaf(kind, &slot, &env.host);
    if env.workspace.is_some() && program.is_none() {
        panes::add_tool(leaf.upcast_ref(), &env_button(env, &vars, &leaf));
    }
    // VTE doesn't reliably redraw a terminal respawned in place, so Enter
    // swaps in a fresh pane.
    let (restart_env, restart_vars, restart_program) = (env.clone(), vars.clone(), program.clone());
    let kept_dir = || kept?.cwd.as_ref()?.to_str().map(String::from);
    let restart_dir = dir.clone().or_else(kept_dir);
    let again = Again {
        restart: Rc::new(move |leaf| {
            restart(leaf, &restart_env, restart_vars.clone(), restart_program.clone(), restart_dir.clone(), true);
        }),
        back: None,
        keep: None,
    };
    slot.append(&start(&leaf, env, &vars, dir, program, again, kept, there));
    leaf.upcast()
}

/// Starts `program`, else a shell, in a new terminal for the pane `leaf`,
/// which then reports on it, and returns the terminal with its search bar
/// for the pane to show. `again` says what Enter and Escape do once it has
/// ended without closing the pane. With `kept`, the terminal shows that
/// one, which insulrd kept running, and starts nothing. With `there`, the
/// insulrd of another machine keeps it, and `dir` is a directory there;
/// so it does in an Insulr that shows a host, and for a shell or program
/// that `beside_far` opens.
#[allow(clippy::too_many_arguments)]
pub fn start(
    leaf: &gtk::Box,
    env: &Env,
    vars: &Rc<Vars>,
    dir: Option<String>,
    program: Option<Rc<Program>>,
    again: Again,
    kept: Option<&terminals::Info>,
    there: Option<There>,
) -> gtk::Widget {
    let mut dir = dir;
    let beside = program.as_ref().is_none_or(|program| program.kind != Kind::Connection);
    let there = match there {
        Some(there) => Some(there),
        None => match BESIDE.take().filter(|_| beside) {
            Some((host, there)) => {
                dir = there;
                Some(There { host, id: None })
            }
            None => far::shown().map(|host| There { host: host.name.clone(), id: None }),
        },
    };
    let editor = program.clone().filter(|p| p.is_editor());
    let term = vte::Terminal::builder().hexpand(true).vexpand(true).build();
    term.set_mouse_autohide(true);
    term.set_allow_hyperlink(true);

    let scrolled = gtk::ScrolledWindow::builder()
        .child(&term)
        .hscrollbar_policy(gtk::PolicyType::Never)
        .hexpand(true)
        .vexpand(true)
        .build();
    crate::a11y::leave_out_titles(&term, &scrolled);
    let gutter = gtk::DrawingArea::builder().visible(false).has_tooltip(true).css_classes(["terminal-gutter"]).build();
    let beside = gtk::Box::new(gtk::Orientation::Horizontal, 0);
    beside.append(&gutter);
    beside.append(&scrolled);
    // The background image is drawn behind the terminal, and the dimming
    // over it while another pane of the tab has the focus.
    let backdrop = gtk::Overlay::builder().child(&beside).hexpand(true).vexpand(true).build();
    backdrop.add_css_class("terminal-backdrop");
    backdrop.add_css_class(&env.shared.look_class);
    let dim = crate::tint::Tint::default();
    dim.set_visible(false);
    dim.add_css_class("terminal-dim");
    backdrop.add_overlay(&dim);
    backdrop.set_overflow(gtk::Overflow::Hidden);
    let search = Search::new(&term);
    let content = gtk::Box::new(gtk::Orientation::Vertical, 0);
    content.append(&search.revealer);
    content.append(&backdrop);
    SEARCH_KEY.set(leaf, search);
    let title = match &program {
        Some(program) => program.label.clone().into(),
        None => env
            .workspace
            .clone()
            .or_else(|| there.as_ref().map(|there| there.host.clone()))
            .map_or_else(|| said!("this computer"), Said::from),
    };
    let shell = Rc::new(Shell {
        editor: editor.is_some(),
        program: program.clone(),
        title: RefCell::new(title),
        ..Shell::default()
    });
    SHELL_KEY.set(leaf, shell.clone());
    let parts = Rc::new(Parts {
        env: env.clone(),
        leaf: leaf.downgrade(),
        shell: shell.clone(),
        dim: dim.clone(),
        gutter: gutter.clone(),
        links: RefCell::default(),
        actions: glib::WeakRef::new(),
        program_bg: RefCell::default(),
        program_due: Cell::new(false),
    });
    PARTS_KEY.set(&term, parts.clone());
    let weak = Rc::downgrade(&shell);
    let workspace = env.workspace.clone();
    panes::set_variables(
        leaf.upcast_ref(),
        Rc::new(move |var| weak.upgrade().and_then(|shell| variable(&shell, workspace.as_deref(), var))),
    );
    let weak = Rc::downgrade(&parts);
    panes::set_running(
        leaf.upcast_ref(),
        Rc::new(move || {
            let parts = weak.upgrade()?;
            let leaf = parts.leaf()?;
            let titled = !parts.env.shared.settings.borrow().terminal_title.trim().is_empty();
            if titled || panes::kind_of(leaf.upcast_ref()) != Some(panes::Kind::Terminal) {
                return None;
            }
            Some(running(&parts.shell, parts.env.workspace.as_deref()))
        }),
    );
    furnish(leaf);
    leaf.add_css_class(HAS_TERMINAL);
    set_read_only(&term, false);
    env.shared.register(&term);
    parts.color_dim();

    draw_gutter(&gutter, &term, &shell, &env.shared.settings);

    let pane_env = panes::program_env(leaf.upcast_ref());
    if let Some(kept) = kept {
        *shell.logged.borrow_mut() = kept.log.clone();
    }
    // What a new one shows first is new.
    if kept.is_none() && there.as_ref().is_none_or(|there| there.id.is_none()) {
        *shell.written.borrow_mut() = Some(Written::default());
    }
    match &there {
        Some(there) => {
            spawn_far(&term, env, vars, &shell, leaf, dir.as_deref(), program.as_deref(), &pane_env, kept, there);
        }
        None => spawn(&term, env, vars, &shell, dir.as_deref(), program.as_deref(), &pane_env, kept),
    }
    if let Some(id) = shell.kept.borrow().as_deref() {
        crate::events::shows(leaf.upcast_ref(), id);
    }
    let link = shell.link.borrow().clone();
    if let Some(link) = link.filter(|_| there.is_some() || program.as_ref().is_some_and(|p| p.launch.is_some())) {
        crate::reconnecting::follow(leaf.upcast_ref(), &link);
    }
    // The pane closing ends what runs in it, under insulrd too.
    term.connect_destroy(glib::clone!(
        #[strong]
        shell,
        move |_| shell.hang_up()
    ));
    // When commands start and end, for saying when a long one ends out of
    // sight, and where each prompt is, for going back to them. VTE tells of
    // what it read at once in the order of its termprops, not as the shell
    // said them, so they're taken in together once it has.
    term.connect_termprop_changed(
        Some(SHELL_PREEXEC),
        glib::clone!(
            #[strong]
            parts,
            move |term, _| {
                parts.shell.said_preexec.set(true);
                parts.settle_soon(term);
            }
        ),
    );
    // What runs inside a connection, as a script there reports it (see
    // `insulr_core::report`).
    term.connect_termprop_changed(Some(report::TERMPROP), |term, _| {
        let (value, _) = term.termprop_string(report::TERMPROP);
        if let (Some(reading), Some(leaf)) =
            (value.as_deref().and_then(report::Reading::parse), panes::leaf_of(term.upcast_ref()))
        {
            panes::set_reported(&leaf, reading);
        }
    });
    // Who has the terminal's size, when another than this pane does, as
    // insulr terminal attach says.
    // It says so first right after what draws a terminal it kept again.
    term.connect_termprop_changed(
        Some(terminals::SIZED_TERMPROP),
        glib::clone!(
            #[strong(rename_to = parts)]
            parts,
            #[strong]
            shell,
            move |term, _| {
                if shell.written.borrow().is_none() {
                    parts.see(term);
                }
                let (value, _) = term.termprop_string(terminals::SIZED_TERMPROP);
                let value = value.map(|v| v.to_string()).unwrap_or_default();
                let (connection, by) = value.split_once(' ').unwrap_or((&value, ""));
                shell.connection.set(connection.parse().unwrap_or(0));
                if let Some(leaf) = panes::leaf_of(term.upcast_ref()) {
                    show_sized(leaf.upcast_ref(), Some(by).filter(|by| !by.is_empty()));
                }
            }
        ),
    );
    // What a program copied with OSC 52, as insulrd says.
    term.connect_termprop_changed(
        Some(terminals::COPIED_TERMPROP),
        glib::clone!(
            #[strong]
            parts,
            move |term, _| parts.copied(term)
        ),
    );
    term.connect_termprop_changed(
        Some(SHELL_POSTEXEC),
        glib::clone!(
            #[strong]
            shell,
            move |term, _| shell.exit.set(term.termprop_uint(SHELL_POSTEXEC))
        ),
    );
    term.connect_termprop_changed(
        Some(SHELL_PRECMD),
        glib::clone!(
            #[strong]
            parts,
            move |term, _| {
                parts.shell.said_precmd.set(true);
                parts.remember_prompt(term);
                parts.settle_soon(term);
            }
        ),
    );
    // Progress a program reports, as Claude Code does in some terminals.
    for prop in [PROGRESS_VALUE, PROGRESS_HINT] {
        term.connect_termprop_changed(
            Some(prop),
            glib::clone!(
                #[strong]
                parts,
                move |term, _| parts.progress_changed(term)
            ),
        );
    }
    // Like Tilix, only follow the shell around its own machine: after it
    // has ssh'd somewhere, keep where it was before.
    let own_host: String = glib::host_name().into();
    term.connect_termprop_changed(
        Some(CURRENT_DIRECTORY),
        glib::clone!(
            #[strong]
            parts,
            move |term, _| {
                if let Some((host, dir)) = reported_directory(term) {
                    let here = host.is_empty() || host.eq_ignore_ascii_case(&own_host);
                    if here {
                        *parts.shell.dir.borrow_mut() = Some(dir.clone());
                    }
                    parts.follow_branch(here.then_some(dir.as_str()));
                    parts.shell.first_host.borrow_mut().get_or_insert_with(|| host.clone());
                    *parts.shell.seen.borrow_mut() = Some((host, dir));
                    parts.retitle();
                }
            }
        ),
    );

    // While its tab synchronizes input, what's typed here goes to the
    // other terminals taking part.
    let typed = RefCell::new(Typed::default());
    let sent = glib::clone!(
        #[weak]
        leaf,
        #[strong]
        parts,
        move |term: &vte::Terminal, bytes: &[u8]| {
            let bytes = typed.borrow_mut().take(bytes);
            if bytes.is_empty() {
                return;
            }
            let shell = &parts.shell;
            shell.typed.set(true);
            // Enter at a prompt starts a command, for shells whose
            // integration doesn't say so itself, as zsh's doesn't.
            if bytes.contains(&b'\r') && shell.prompted.get() && !shell.running.get() {
                parts.command_started(term);
            }
            // Typed in another, which sends it to all of them itself.
            if !typing::forwarding() {
                typing::typed(leaf.upcast_ref(), &bytes);
            }
        }
    );
    connect_sent(&term, sent);

    // A bell marks the pane as new output would, editors' too, or flashes
    // it in sight; out of sight, it can say so on the desktop. A screen
    // reader says it when only the mark does.
    let (on_output, shown, settings) = (env.on_output.clone(), leaf.downgrade(), env.shared.settings.clone());
    term.connect_bell(move |_| {
        let Some(leaf) = shown.upgrade() else { return };
        let (bell, tell) = {
            let settings = settings.borrow();
            (settings.terminal_bell, settings.notify_bell)
        };
        let told = tell && notify::out_of_sight(leaf.upcast_ref());
        if told {
            notify::send(
                leaf.upcast_ref(),
                history::Kind::Bell,
                &pgettext("a terminal", "Bell"),
                &notify::pane_label(leaf.upcast_ref()),
            );
        }
        if bell == Bell::Off {
            return;
        }
        if panes::in_sight(leaf.upcast_ref()) {
            panes::flash(leaf.upcast_ref());
        } else {
            on_output(leaf.upcast_ref());
        }
        if !told {
            notify::say_marked(leaf.upcast_ref(), &pgettext("a terminal", "Bell"));
        }
    });

    // When each row was written, while the pane shows that.
    term.connect_contents_changed(glib::clone!(
        #[strong]
        parts,
        move |term| parts.stamp(term)
    ));
    // What a full-screen program paints, for what's around its text.
    term.connect_contents_changed(glib::clone!(
        #[strong]
        parts,
        move |term| parts.look_at_program_soon(term)
    ));
    term.connect_map(glib::clone!(
        #[strong]
        parts,
        move |term| parts.look_at_program_soon(term)
    ));
    // Editors redraw all the time, not just for new output.
    if editor.is_none() {
        // What redraws a terminal that was kept running isn't new.
        let redrawn_by = kept.map(|_| Instant::now() + Duration::from_secs(2));
        term.connect_contents_changed(glib::clone!(
            #[strong]
            parts,
            move |term| {
                if redrawn_by.is_some_and(|by| Instant::now() < by) {
                    return;
                }
                parts.shell.last_output.set(Some(Instant::now()));
                parts.shell.quiet_told.set(false);
                parts.scan_soon(term);
                parts.look_soon(term);
            }
        ));
        // What it shows as it goes out of sight has been seen, and what's
        // new is new since.
        leaf.connect_unmap(glib::clone!(
            #[weak]
            term,
            #[strong]
            parts,
            move |_| parts.see(&term)
        ));
        panes::on_seen(
            leaf.upcast_ref(),
            glib::clone!(
                #[weak]
                term,
                #[strong]
                parts,
                move || parts.see(&term)
            ),
        );
        // Once shown again after output out of sight, a line where that
        // began.
        last_read(&backdrop, &term, &parts);
    }

    // Shells set the title to user@host:cwd.
    term.connect_termprop_changed(
        Some(XTERM_TITLE),
        glib::clone!(
            #[strong]
            parts,
            move |term, _| {
                if let (Some(title), _) = term.termprop_string(XTERM_TITLE)
                    && !title.is_empty()
                {
                    // Without the spinner an agent turns at its start, which
                    // would have every row showing it flicker, while its
                    // state shows instead.
                    let clean = parts.env.shared.settings.borrow().agents.enabled
                        && parts.leaf().is_some_and(|leaf| crate::agents::of_pane(&leaf).is_some());
                    let title = if clean { crate::agents::clean_title(&title) } else { title.as_str() }.to_string();
                    if parts.shell.title.borrow().shown != title {
                        *parts.shell.title.borrow_mut() = title.into();
                        parts.retitle();
                    }
                }
            }
        ),
    );
    checked_pastes(&term, &env.shared.settings);
    // Set once its program has ended and Enter starts it again.
    let dead = Rc::new(Cell::new(false));
    // What's dropped on it is pasted: text as it is, files and pictures as
    // their paths. Once its program has ended nothing would get them, so
    // it takes none.
    let drop = gtk::DropTargetAsync::new(Some(dropped::formats()), gdk::DragAction::COPY);
    drop.connect_accept(glib::clone!(
        #[strong]
        dead,
        move |_, drop| !dead.get() && drop.formats().match_(&dropped::formats())
    ));
    drop.connect_drop(glib::clone!(
        #[strong(rename_to = settings)]
        env.shared.settings,
        #[strong(rename_to = toast)]
        env.toast,
        move |target, drop, _, _| {
            let Some(term) = target.widget().and_downcast::<vte::Terminal>() else { return false };
            let (drop, settings, toast) = (drop.clone(), settings.clone(), toast.clone());
            glib::spawn_future_local(async move {
                let read = dropped::read_drop(&drop).await;
                drop.finish(if read.is_some() { gdk::DragAction::COPY } else { gdk::DragAction::empty() });
                match read {
                    Some(Dropped::Text(text)) => paste::paste_text(&term, &settings, &text, false),
                    Some(Dropped::Items(items)) => {
                        if let Some((place, toast)) = place_of(&term) {
                            dropped::paste(&term, place, items, toast);
                        }
                    }
                    None => return toast(&gettext("Couldn't read what was dropped")),
                }
                term.grab_focus();
            });
            true
        }
    ));
    term.add_controller(drop);

    // K keeps the shell there, once a connection that could have it has
    // dropped after it was typed in.
    let keeps = Rc::new(Cell::new(false));
    let exit_env = env.clone();
    let exit_program = program.clone();
    let (chose_again, chose_back) = (again.restart.clone(), again.back.clone());
    let keep_on = again.keep.as_ref().map(|(host, _)| host.clone());
    term.connect_child_exited(glib::clone!(
        #[weak]
        leaf,
        #[strong]
        dead,
        #[strong]
        keeps,
        move |term, status| {
            shell.pid.set(None);
            shell.running.set(false);
            crate::reconnecting::ended(leaf.upcast_ref());
            let far = shell.far.borrow().clone();
            // A connection kept there holds once its link fails, and says
            // what was chosen there (see `far_options`).
            let chose = far.as_ref().filter(|_| status == 0).and_then(|far| terminals::take_choice(&far.id));
            if let Some(chose) = chose {
                let chosen = match (chose, &chose_back) {
                    (terminals::Choice::Back, Some(back)) => back.clone(),
                    _ => chose_again.clone(),
                };
                glib::idle_add_local_once(move || chosen(leaf.upcast_ref()));
                return;
            }
            let editor = exit_program.as_ref().is_some_and(|p| p.is_editor());
            // ssh, among others, ends with 255 when the connection fails, as
            // `insulr terminal attach --host` does when the link does.
            let linked = far.is_some() || exit_program.as_ref().is_some_and(|p| p.kind == Kind::Connection);
            let failed = linked && status >> 8 == 255;
            // A shell that prompted was there to be used, by another program
            // too, as `insulr terminal send` types without this one knowing.
            let used = shell.typed.get() || (exit_program.is_none() && shell.prompted.get());
            let told = used && !editor && !failed && status & 0x7f == 0;
            let hold = exit_program.as_ref().is_some_and(|p| p.hold);
            if (status == 0 || told) && !hold {
                (exit_env.host)(leaf.upcast_ref(), Command::Ended);
                return;
            }
            dead.set(true);
            // Nothing is left to be drawn again before what's said of that.
            shell.written.borrow_mut().get_or_insert_default();
            let (weak, dead, keeps_too, restart) = (leaf.downgrade(), dead.clone(), keeps.clone(), chose_again.clone());
            *shell.restart.borrow_mut() = Some(Rc::new(move || {
                let Some(leaf) = weak.upgrade().filter(|_| dead.replace(false)) else { return false };
                keeps_too.set(false);
                restart(leaf.upcast_ref());
                true
            }));
            let mut again = match &exit_program {
                Some(p) if p.kind == Kind::Connection => {
                    // Translators: Enter and Escape are keys.
                    gettext("Press Enter to connect again, or Escape to pick another.")
                }
                // Translators: Enter is a key.
                _ if failed => gettext("Press Enter to try again."),
                // Translators: Enter is a key.
                None => gettext("Press Enter to open a new one."),
                // Translators: Enter is a key.
                _ => gettext("Press Enter to start it again."),
            };
            // Only once it had run, as what was typed in it says: one that
            // never connected has nothing to keep.
            if let Some(host) = keep_on.as_ref().filter(|_| failed && far.is_none() && shell.typed.get()) {
                keeps.set(true);
                again = i18n::sentences(&[
                    again,
                    // Translators: K is a key.
                    gettext!("Press K to connect again with its shell kept on {host}, where it outlasts a drop.", host),
                ]);
            }
            let ended = match &exit_program {
                _ if failed && let Some(far) = &far => gettext!("No link to {host}", host = far.host),
                None if status & 0x7f == 0 => gettext!("The shell ended (exit status {status})", status = status >> 8),
                None => gettext!("The shell was killed (signal {signal})", signal = status & 0x7f),
                Some(program) if status == 0 => gettext!("{program} ended", program = program.label),
                Some(program) if status & 0x7f == 0 => {
                    gettext!("{program} ended (exit status {status})", program = program.label, status = status >> 8)
                }
                Some(program) => {
                    gettext!("{program} was killed (signal {signal})", program = program.label, signal = status & 0x7f,)
                }
            };
            // A failure stays in the history, with the last of what it
            // printed.
            if status != 0 {
                crate::window::program_failed(leaf.upcast_ref(), &ended, &last_printed(term));
            }
            term.feed(format!("\r\n\x1b[2m[{}]\x1b[0m\r\n", i18n::notes(&[&ended, &again])).as_bytes());
        }
    ));

    let keys = gtk::EventControllerKey::new();
    keys.set_propagation_phase(gtk::PropagationPhase::Capture);
    keys.connect_key_pressed(glib::clone!(
        #[weak]
        leaf,
        #[upgrade_or]
        glib::Propagation::Proceed,
        move |_, key, _, _| {
            if !dead.get() {
                return glib::Propagation::Proceed;
            }
            let f = match (key, &again.keep) {
                (gdk::Key::Return | gdk::Key::KP_Enter, _) => &again.restart,
                (gdk::Key::Escape, _) if let Some(back) = &again.back => back,
                (gdk::Key::k | gdk::Key::K, Some((_, keep))) if keeps.get() => keep,
                _ => return glib::Propagation::Proceed,
            };
            dead.set(false);
            keeps.set(false);
            f(leaf.upcast_ref());
            glib::Propagation::Stop
        }
    ));
    term.add_controller(keys);

    context_menu(&term, &beside, leaf, &parts, editor.is_none());
    content.upcast()
}

/// The last `lines` the built-in terminal of the pane `leaf` shows, down to
/// the one its cursor is on.
pub fn last_shown(leaf: &gtk::Widget, lines: usize) -> Option<String> {
    let term = panes::find::<vte::Terminal>(leaf)?;
    let (_, row) = term.cursor_position();
    let from = (row + 1 - lines as i64).max(0);
    let (text, _) = term.text_range_format(vte::Format::Text, from, 0, row, term.column_count());
    text.map(|text| text.to_string())
}

/// The connection of the pane `leaf` dropped, and is made again: what the
/// shell there was running went with it, and isn't told of as finished.
pub fn connection_dropped(leaf: &gtk::Widget) {
    let Some(shell) = shell_of(leaf) else { return };
    if shell.far.borrow().is_none() {
        shell.running.set(false);
        shell.started.take();
        shell.command.take();
    }
}

/// Does what Enter does in the pane `leaf` once its terminal's program has
/// ended. False when it hasn't, and `None` for another terminal than the
/// built-in one, where only a key can.
pub fn start_again(leaf: &gtk::Widget) -> Option<bool> {
    let restart = shell_of(leaf)?.restart.borrow().clone();
    Some(restart.is_some_and(|restart| restart()))
}

/// The last lines with something on them that `term` shows above its
/// cursor, as what a program that ended printed last. What Insulr said there
/// of a connection it was making again isn't the program's.
fn last_printed(term: &vte::Terminal) -> String {
    const LOOKED_AT: i64 = 40;
    let (_, row) = term.cursor_position();
    let from = (row - LOOKED_AT).max(0);
    let (text, _) = term.text_range_format(vte::Format::Text, from, 0, row, term.column_count());
    let text = text.unwrap_or_default();
    let printed: Vec<&str> = text.lines().filter(|line| !line.contains(insulr_core::reconnect::BY_ITSELF)).collect();
    history::last_lines(&printed.join("\n"), 2)
}

/// Calls `then` with how the program in the built-in terminal of the
/// pane `leaf` ended (its wait status), once it has, or with `None` when
/// the pane closed while it ran: the terminal then stops it, which isn't
/// how it ended. False when there's no such terminal.
pub fn when_ended(leaf: &gtk::Widget, then: impl FnOnce(Option<i32>) + 'static) -> bool {
    let Some(term) = panes::find::<vte::Terminal>(leaf) else { return false };
    let then = RefCell::new(Some(then));
    let alive = term.downgrade();
    term.connect_child_exited(move |_, status| {
        let once = then.borrow_mut().take();
        if let Some(then) = once {
            // Told of as the terminal goes, which is what stopped it.
            then(alive.upgrade().map(|_| status));
        }
    });
    true
}

/// Whether the click at `x`, `y` of the pane `leaf` that makes it active
/// goes no further: it's on the pane's built-in terminal, where a program
/// that reads the mouse would act on it as on any other click, and the
/// profile's preferences don't pass it on.
pub fn takes_focus_click(leaf: &gtk::Widget, x: f64, y: f64) -> bool {
    let Some(term) = panes::find::<vte::Terminal>(leaf) else { return false };
    if parts_of(&term).is_none_or(|parts| parts.env.shared.settings.borrow().terminal_focus_click) {
        return false;
    }
    let on = leaf.pick(x, y, gtk::PickFlags::DEFAULT);
    on.is_some_and(|on| on == *term.upcast_ref::<gtk::Widget>() || on.is_ancestor(&term))
}

/// Stops reporting on the terminal `start` gave the pane `leaf`, which is
/// going: what it's running and where it is.
pub fn forget(leaf: &gtk::Widget) {
    leaf.remove_css_class(HAS_TERMINAL);
    SHELL_KEY.remove(leaf);
    SEARCH_KEY.remove(leaf);
}

/// What a terminal's own actions need, kept on it: its pane's
/// surroundings, its shell, its dimming and its custom links.
struct Parts {
    env: Env,
    leaf: glib::WeakRef<gtk::Box>,
    shell: Rc<Shell>,
    dim: crate::tint::Tint,
    /// Down the terminal's left, the time each row was written at, while
    /// the pane shows that.
    gutter: gtk::DrawingArea,
    /// VTE's tag for each custom link's pattern -> its place in the list.
    links: RefCell<HashMap<i32, usize>>,
    /// The terminal's own actions, those of its menu, which hold on to
    /// this.
    actions: glib::WeakRef<gio::SimpleActionGroup>,
    /// The background color a full-screen program paints what's in sight
    /// with, while one does (see `program_background`).
    program_bg: RefCell<Option<String>>,
    /// A look at it is due.
    program_due: Cell<bool>,
}

fn parts_of(term: &vte::Terminal) -> Option<Rc<Parts>> {
    PARTS_KEY.get(term)
}

/// Where the program in `term` is, for the files pasted or dropped on it
/// (see `dropped`): on the machine its connection reaches, when something
/// runs sh there, else on this computer. With what says in its window that
/// something went wrong. `None` for a terminal that only shows another's,
/// as a preview does.
pub fn place_of(term: &vte::Terminal) -> Option<(dropped::Place, dropped::Toast)> {
    let parts = parts_of(term)?;
    let launch = parts.shell.program.as_ref().and_then(|p| p.launch.as_ref());
    let place = launch
        .and_then(|launch| {
            let profile = parts.env.shared.settings.borrow().profile.clone();
            let sh = crate::connection::remote_sh(&profile, launch)?;
            Some(dropped::Place::There { name: launch.name.clone(), sh })
        })
        .unwrap_or(dropped::Place::Here);
    Some((place, parts.env.toast.clone()))
}

impl Parts {
    fn leaf(&self) -> Option<gtk::Widget> {
        self.leaf.upgrade().map(|l| l.upcast())
    }

    /// Gives `term` the patterns that make text a link: the custom links
    /// first, so they win over the URLs and files that are links anyway.
    fn links(&self, term: &vte::Terminal, custom: &[crate::settings::CustomLink]) {
        term.match_remove_all();
        let mut tags = self.links.borrow_mut();
        tags.clear();
        for (i, _) in triggers::links(custom) {
            if let Ok(regex) = vte::Regex::for_match(&custom[i].pattern, PCRE2_MULTILINE) {
                let tag = term.match_add_regex(&regex, 0);
                term.match_set_cursor_name(tag, "pointer");
                tags.insert(tag, i);
            }
        }
        for pattern in [URL_PATTERN, LINE_PATTERN, VIEWABLE_PATTERN, PATH_PATTERN] {
            if let Ok(regex) = vte::Regex::for_match(pattern, PCRE2_MULTILINE) {
                let tag = term.match_add_regex(&regex, 0);
                term.match_set_cursor_name(tag, "pointer");
            }
        }
    }

    /// Reads the branch of the repository `dir` is in, for `${branch}`,
    /// and watches its HEAD to read it again when that changes. `None` for
    /// a directory on another machine, which has none here.
    fn follow_branch(self: &Rc<Self>, dir: Option<&str>) {
        let head = dir.and_then(|dir| crate::branch::head_of(Path::new(dir)));
        if *self.shell.head.borrow() != head {
            let watch = head.as_ref().and_then(|head| {
                let watch = gio::File::for_path(head).monitor_file(gio::FileMonitorFlags::NONE, gio::Cancellable::NONE);
                let watch = watch.ok()?;
                let weak = Rc::downgrade(self);
                watch.connect_changed(move |_, _, _, _| {
                    if let Some(parts) = weak.upgrade()
                        && parts.read_branch()
                    {
                        parts.retitle();
                    }
                });
                Some(watch)
            });
            if let Some(old) = self.shell.head_watch.replace(watch) {
                old.cancel();
            }
            *self.shell.head.borrow_mut() = head;
        }
        self.read_branch();
    }

    /// Reads the branch the HEAD it watches says. Whether that changed it.
    fn read_branch(&self) -> bool {
        let head = self.shell.head.borrow().clone();
        let branch = head.and_then(|head| crate::branch::named(&std::fs::read_to_string(head).ok()?));
        self.shell.branch.replace(branch.clone()) != branch
    }

    /// Shows the pane's title as the preferences make it, with what's
    /// known now.
    fn retitle(&self) {
        let Some(leaf) = self.leaf() else { return };
        let template = self.env.shared.settings.borrow().terminal_title.clone();
        let template = if template.trim().is_empty() { "${title}" } else { template.as_str() };
        let workspace = self.env.workspace.as_deref();
        let title = panes::expand(template, &|var| {
            variable(&self.shell, workspace, var).or_else(|| crate::agents::variable(leaf.upcast_ref(), var))
        });
        panes::set_title(&leaf, title, &self.env.host);
    }

    /// Takes what the terminal shows now as seen, unless it's a full-screen
    /// program's: what's behind that can't be read.
    fn see(&self, term: &vte::Terminal) {
        self.shell.last_new.set(None);
        let mut written = self.shell.written.borrow_mut();
        if !on_alternate(term) {
            *written = Some(Written::on(term));
        } else if written.is_none() {
            *written = Some(Written::default());
        }
    }

    /// The terminal was written to. Out of sight, looks for something new
    /// in it once it has been still for a moment, so as not to see half of
    /// what's drawn again, unless its pane says there is already.
    fn look_soon(self: &Rc<Self>, term: &vte::Terminal) {
        let Some(leaf) = self.leaf() else { return };
        let (mark, grace) = {
            let settings = self.env.shared.settings.borrow();
            (settings.terminal_mark, settings.grace())
        };
        let away = !panes::in_sight(&leaf) && !panes::just_hidden(&leaf, grace);
        if !away {
            self.shell.last_row.set(term.cursor_position().1);
        }
        if leaf.is_mapped() || self.shell.look_due.get() && self.shell.look_counts.get() {
            return;
        }
        if self.shell.resumed.get().is_some() && (mark == OutputMark::Off || (self.env.is_marked)(&leaf)) {
            return;
        }
        self.shell.look_counts.set(self.shell.look_counts.get() || away);
        if !self.shell.look_due.replace(true) {
            let after = self.shell.looked.get().map_or(STILL, |at| LOOK_BY.saturating_sub(at.elapsed()).max(STILL));
            look_once_still(Rc::downgrade(self), term.downgrade(), Instant::now() + LOOK_BY, after);
        }
    }

    /// Looks whether what was written out of sight is something new: not
    /// what draws the same text again, as a shell does with its prompt and
    /// a program with its screen, and not what a full-screen program draws.
    fn look(self: &Rc<Self>, term: &vte::Terminal) {
        let counts = self.shell.look_counts.take();
        let shown = self.leaf().is_none_or(|leaf| leaf.is_mapped());
        if shown || on_alternate(term) || self.shell.written.borrow().is_none() {
            return;
        }
        self.shell.looked.set(Some(Instant::now()));
        let now = Written::on(term);
        let still = self.shell.written.borrow().as_ref().is_some_and(|before| now.is_still(before));
        *self.shell.written.borrow_mut() = Some(now);
        if counts && !still {
            self.note_resumed();
            self.shell.last_new.set(Some(Instant::now()));
            self.new_output();
        }
    }

    /// The terminal showed something new out of sight. That marks its pane
    /// at once or once output settles, as the preferences say, but not
    /// while its program reports progress: that marks it as it ends.
    fn new_output(self: &Rc<Self>) {
        let Some(leaf) = self.leaf() else { return };
        if self.shell.progress.get() {
            return;
        }
        let (mark, settle) = {
            let settings = self.env.shared.settings.borrow();
            (settings.terminal_mark, settings.settle())
        };
        match mark {
            OutputMark::Immediate => (self.env.on_output)(&leaf),
            OutputMark::Settled if !self.shell.settling.replace(true) => mark_once_settled(Rc::downgrade(self), settle),
            OutputMark::Settled | OutputMark::Off => {}
        }
    }

    /// What the program reports of its progress changed. While it reports
    /// any, its tab shows a spinner; once it stops, its pane is marked as
    /// new output marks it.
    fn progress_changed(&self, term: &vte::Terminal) {
        let (value, hint) = (term.termprop_uint(PROGRESS_VALUE), term.termprop_int(PROGRESS_HINT).unwrap_or(0));
        let active = value.is_some() || hint != 0;
        let Some(leaf) = self.leaf() else { return };
        let shown = active.then(|| panes::Progress {
            fraction: value.filter(|_| hint != PROGRESS_UNKNOWN).map(|v| v.min(100) as f64 / 100.0),
            state: match hint {
                PROGRESS_FAILED => panes::ProgressState::Failed,
                PROGRESS_PAUSED => panes::ProgressState::Paused,
                _ => panes::ProgressState::Going,
            },
        });
        let changed = panes::progress(&leaf) != shown;
        panes::set_progress(&leaf, shown);
        if self.shell.progress.replace(active) == active {
            if changed {
                show_progress(&leaf);
            }
            return;
        }
        match active {
            true => leaf.add_css_class(IN_PROGRESS),
            false => leaf.remove_css_class(IN_PROGRESS),
        }
        show_progress(&leaf);
        if !active && self.env.shared.settings.borrow().terminal_mark != OutputMark::Off {
            (self.env.on_output)(&leaf);
        }
    }

    /// Whether its programs can copy to the clipboard: as its pane says,
    /// else as the profile does.
    fn copies(&self) -> bool {
        self.shell.copies.get().unwrap_or_else(|| self.env.shared.settings.borrow().terminal_copy)
    }

    /// The menu's switch for that, as it is now.
    fn show_copies(&self) {
        let action = self.actions.upgrade().and_then(|actions| actions.lookup_action("allow-copy"));
        if let Some(action) = action.and_downcast::<gio::SimpleAction>() {
            action.set_state(&self.copies().to_variant());
        }
    }

    /// A program copied something with OSC 52, which insulrd took and says
    /// so in the output: puts it on the clipboard, or for the primary
    /// selection there, while its programs can.
    fn copied(&self, term: &vte::Terminal) {
        let (Some(number), Some(id)) =
            (term.termprop_uint(terminals::COPIED_TERMPROP), self.shell.kept.borrow().clone())
        else {
            return;
        };
        if !self.copies() {
            return;
        }
        let term = term.downgrade();
        glib::spawn_future_local(async move {
            let Ok(Reply::Copied { copy: Some(copy) }) = daemon::call(Request::Copied { id }).await else { return };
            let Some(term) = term.upgrade().filter(|_| copy.number >= number) else { return };
            let clipboard = if copy.primary { term.primary_clipboard() } else { term.clipboard() };
            insulr_compositor::copies::copy(&clipboard, &gdk::ContentProvider::for_value(&copy.text.to_value()));
        });
    }

    /// Notes where output out of sight began, the first time there's some:
    /// after the row the cursor was on in sight.
    fn note_resumed(&self) {
        if self.shell.resumed.get().is_none() {
            self.shell.resumed.set(Some((self.shell.last_row.get(), glib::real_time() / 1_000_000)));
        }
    }

    /// Notes when the rows the cursor reached are written to, and shows
    /// it, while the pane shows timestamps.
    fn stamp(&self, term: &vte::Terminal) {
        let mut stamps = self.shell.stamps.borrow_mut();
        let Some(stamps) = stamps.as_mut() else { return };
        let (_, row) = term.cursor_position();
        stamps.reach(row, glib::real_time() / 1_000_000);
        self.gutter.queue_draw();
    }

    /// Shows down the terminal's left the time each row was written at,
    /// from the next one on, or stops and forgets them.
    fn show_stamps(&self, term: &vte::Terminal, on: bool) {
        let (_, row) = term.cursor_position();
        *self.shell.stamps.borrow_mut() = on.then(|| Stamps { first: row + 1, times: VecDeque::new() });
        self.gutter.set_visible(on);
        self.gutter.queue_draw();
    }

    /// The terminal was reset, its rows counted afresh: timestamps start
    /// again from the next one.
    fn restamp(&self, term: &vte::Terminal) {
        if self.shell.stamps.borrow().is_some() {
            self.show_stamps(term, true);
        }
    }

    /// Has insulrd append the terminal's output to a file, or stop, and
    /// shows which in its header.
    fn log(&self, on: bool, action: &gio::SimpleAction) {
        let id = self.shell.kept.borrow().clone().filter(|_| self.shell.is_held());
        let Some(id) = id else {
            action.set_state(&false.to_variant());
            (self.env.toast)(&gettext(
                // Translators: Keep panes when Insulr closes is the name of a
                // setting.
                "Only terminals Insulr keeps running can log their output: Keep panes when Insulr closes is off for \
                 this profile",
            ));
            return;
        };
        let (leaf, action, shell, toast) =
            (self.leaf.clone(), action.downgrade(), self.shell.clone(), self.env.toast.clone());
        glib::spawn_future_local(async move {
            let logged = match daemon::call(Request::Log { id, on, path: None }).await {
                Ok(Reply::Log { path }) => path,
                Ok(_) => return toast(&gettext("insulrd doesn't log terminals: restart it to have it do so")),
                Err(e) => return toast(&gettext!("Couldn't log the output: {error}", error = e)),
            };
            if let Some(path) = &logged {
                toast(&gettext!("Logging the output to {path}", path = tilde(path)));
            }
            *shell.logged.borrow_mut() = logged;
            if let (Some(leaf), Some(action)) = (leaf.upgrade(), action.upgrade()) {
                show_logged(leaf.upcast_ref(), &shell, &action);
            }
        });
    }

    /// The background color of the full-screen program in sight, while the
    /// profile's terminals show it around the text.
    fn program_color(&self) -> Option<String> {
        let wanted = self.env.shared.settings.borrow().terminal_program_background;
        self.program_bg.borrow().clone().filter(|_| wanted != ProgramBackground::Off)
    }

    /// Looks at what a full-screen program paints, once the terminal has
    /// shown what it's showing now.
    fn look_at_program_soon(self: &Rc<Self>, term: &vte::Terminal) {
        if self.program_due.replace(true) {
            return;
        }
        let (parts, term) = (Rc::downgrade(self), term.downgrade());
        glib::timeout_add_local_once(PROGRAM_LOOK, move || {
            if let (Some(parts), Some(term)) = (parts.upgrade(), term.upgrade()) {
                parts.program_due.set(false);
                parts.look_at_program(&term);
            }
        });
    }

    /// Takes the background color a full-screen program paints what's in
    /// sight with, while the profile's terminals show it. Out of sight,
    /// what it had stays.
    fn look_at_program(&self, term: &vte::Terminal) {
        let wanted = self.env.shared.settings.borrow().terminal_program_background;
        if wanted != ProgramBackground::Off && !term.is_mapped() {
            return;
        }
        let found = match wanted {
            ProgramBackground::Off => None,
            _ => term.text_format(vte::Format::Html).and_then(|html| program_background(&html)),
        };
        if *self.program_bg.borrow() != found {
            *self.program_bg.borrow_mut() = found;
            self.paint_program(term);
        }
    }

    /// Paints what's around `term`'s text in the program's background
    /// color, as opaque as the window, and its pane's header too when
    /// the preferences say, or in the scheme's color again. The header
    /// is on the scheme's color otherwise.
    fn paint_program(&self, term: &vte::Terminal) {
        let found = self.program_color();
        let settings = self.env.shared.settings.borrow();
        let mut background = match &found {
            Some(color) => {
                let mut color = gdk::RGBA::parse(color).unwrap_or(gdk::RGBA::BLACK);
                color.set_alpha(window_opacity(&settings) as f32);
                color
            }
            None => {
                let dark = adw::StyleManager::default().is_dark();
                gdk::RGBA::parse(&settings.terminal_colors(dark).background).unwrap_or(gdk::RGBA::BLACK)
            }
        };
        if found.is_none() {
            background.set_alpha(background_opacity(&settings) as f32);
        }
        term.set_color_background(&background);
        let header = match found.is_some() && settings.terminal_program_background == ProgramBackground::Header {
            true => background,
            false => {
                let dark = adw::StyleManager::default().is_dark();
                let mut scheme =
                    gdk::RGBA::parse(&settings.terminal_colors(dark).background).unwrap_or(gdk::RGBA::BLACK);
                scheme.set_alpha(background_opacity(&settings) as f32);
                scheme
            }
        };
        drop(settings);
        if let Some(leaf) = self.leaf() {
            panes::set_background(leaf.upcast_ref(), Some(&header));
        }
        self.color_dim();
    }

    /// Dims the terminal while another pane of its tab has the focus, as
    /// much as the preferences say.
    fn redim(&self) {
        let Some(leaf) = self.leaf() else { return };
        let dims = self.env.shared.settings.borrow().layout.dim > 0;
        self.dim.set_visible(dims && !leaf.has_css_class("active"));
        self.color_dim();
    }

    /// Has the dimming fade the terminal toward its background, the
    /// program's or the scheme's, as far as the preferences say.
    fn color_dim(&self) {
        let background = self.program_color();
        let settings = self.env.shared.settings.borrow();
        let dark = adw::StyleManager::default().is_dark();
        let background = background.unwrap_or_else(|| settings.terminal_colors(dark).background);
        let mut color = gdk::RGBA::parse(&background).unwrap_or(gdk::RGBA::BLACK);
        color.set_alpha(settings.layout.dim.min(crate::look::MAX_DIM) as f32 / 100.0);
        drop(settings);
        self.dim.set_color(color);
    }

    /// Takes in what the shell said once VTE has told all it read: a
    /// command started, and when it's prompting again, the command ended.
    fn settle_soon(self: &Rc<Self>, term: &vte::Terminal) {
        let (parts, term) = (Rc::downgrade(self), term.downgrade());
        glib::idle_add_local_full(glib::Priority::HIGH, move || {
            if let (Some(parts), Some(term)) = (parts.upgrade(), term.upgrade()) {
                parts.settle(&term);
            }
            glib::ControlFlow::Break
        });
    }

    fn settle(self: &Rc<Self>, term: &vte::Terminal) {
        let (started, prompting) = (self.shell.said_preexec.take(), self.shell.said_precmd.take());
        if started {
            self.command_started(term);
        }
        if prompting {
            self.shell.running.set(false);
            self.shell.prompted.set(true);
            self.command_ended(term);
            self.retitle();
        } else if started {
            self.shell.running.set(true);
        }
    }

    /// A command started, now unless one already had: what it is is looked
    /// at once it has had a moment to start.
    fn command_started(self: &Rc<Self>, term: &vte::Terminal) {
        if self.shell.started.get().is_some() {
            return;
        }
        self.shell.started.set(Some(Instant::now()));
        self.shell.command.borrow_mut().take();
        let (parts, term) = (Rc::downgrade(self), term.downgrade());
        glib::timeout_add_local_once(Duration::from_millis(400), move || {
            let (Some(parts), Some(_)) = (parts.upgrade(), term.upgrade()) else { return };
            if parts.shell.started.get().is_none() {
                return;
            }
            let name = parts.shell.pid.get().and_then(foreground_program);
            *parts.shell.command.borrow_mut() = name;
            parts.retitle();
        });
    }

    /// The command that was running ended: says so on the desktop when it
    /// ran long enough and its pane is out of sight. insulrd tells of the
    /// commands of the terminals it keeps here, and those are said as it
    /// tells (see `window::history`).
    fn command_ended(&self, _term: &vte::Terminal) {
        let (Some(started), Some(leaf)) = (self.shell.started.take(), self.leaf()) else { return };
        let command = self.shell.command.take().filter(|c| !c.is_empty());
        let status = self.shell.exit.take();
        if kept(&leaf).is_some() {
            return;
        }
        let (tell, after) = {
            let settings = self.env.shared.settings.borrow();
            (settings.notify_command_done, Duration::from_secs(settings.notify_command_seconds.into()))
        };
        let took = started.elapsed();
        if !tell || took < after || !notify::out_of_sight(&leaf) {
            return;
        }
        let (kind, title) = finished_words(command.as_deref(), None, status.and_then(|s| i64::try_from(s).ok()));
        notify::send(&leaf, kind, &title, &{
            // Translators: Where a command finished. {pane} is a pane's number
            // and title, such as "2: zsh", and {time} how long it took, such
            // as "3 min".
            gettext!("In {pane}, after {time}", pane = notify::pane_label(&leaf), time = duration(took))
        });
    }

    /// The shell is about to prompt, on the row the cursor is on.
    fn remember_prompt(&self, term: &vte::Terminal) {
        let (_, row) = term.cursor_position();
        let mut prompts = self.shell.prompts.borrow_mut();
        if prompts.back() != Some(&row) {
            prompts.push_back(row);
        }
        while prompts.len() > PROMPTS_KEPT {
            prompts.pop_front();
        }
    }

    /// Has the triggers look at the lines the terminal has shown since they
    /// last did, once it has caught up.
    fn scan_soon(self: &Rc<Self>, term: &vte::Terminal) {
        if self.shell.scan_due.replace(true) {
            return;
        }
        let (parts, term) = (Rc::downgrade(self), term.downgrade());
        glib::idle_add_local_full(glib::Priority::LOW, move || {
            if let (Some(parts), Some(term)) = (parts.upgrade(), term.upgrade()) {
                parts.shell.scan_due.set(false);
                parts.scan(&term);
            }
            glib::ControlFlow::Break
        });
    }

    /// Runs the triggers on each whole line above the cursor that they
    /// haven't looked at yet.
    fn scan(&self, term: &vte::Terminal) {
        let found = self.env.shared.triggers();
        let (_, row) = term.cursor_position();
        // From now, when the triggers are new or the terminal was cleared.
        let from = match self.shell.scanned.get() {
            Some(from) if !found.is_empty() && from <= row => from,
            _ => {
                self.shell.scanned.set(Some(row));
                return;
            }
        };
        self.shell.scanned.set(Some(row));
        if from == row {
            return;
        }
        let from = from.max(row - triggers::LINES_AT_ONCE as i64);
        let (Some(text), _) = term.text_range_format(vte::Format::Text, from, 0, row - 1, term.column_count()) else {
            return;
        };
        let Some(leaf) = self.leaf() else { return };
        let matched: Vec<_> = text.lines().flat_map(|line| found.matching(line)).take(ACTIONS_AT_ONCE).collect();
        for (trigger, groups) in matched {
            crate::events::trigger_matched(&leaf, &trigger.pattern, crate::settings::Choice::name(trigger.action));
            self.act(term, &leaf, &trigger, &groups);
        }
    }

    /// Does what `trigger` says, now that it matched what `groups` has.
    fn act(&self, term: &vte::Terminal, leaf: &gtk::Widget, trigger: &Trigger, groups: &[String]) {
        let parameter = triggers::substitute(&trigger.parameter, groups);
        let parameter = parameter.as_str();
        match trigger.action {
            TriggerAction::Notify => {
                // Translators: A trigger acts on what a terminal prints.
                let title = if parameter.is_empty() { gettext("Trigger") } else { parameter.to_string() };
                notify::send(leaf, history::Kind::Trigger, &title, &notify::pane_label(leaf));
            }
            TriggerAction::Rename => panes::set_name(leaf, Some(parameter), &self.env.host),
            TriggerAction::Mark => {
                if leaf.is_mapped() {
                    panes::flash(leaf);
                } else {
                    (self.env.on_output)(leaf);
                }
                notify::say_marked(leaf, &gettext("Trigger"));
            }
            TriggerAction::Send => term.feed_child(triggers::typed(&trigger.parameter, groups).as_bytes()),
            TriggerAction::Run => {
                let env = command_env(leaf, &self.shell, self.env.workspace.as_deref());
                if let Err(e) = triggers::run(&trigger.parameter, groups, directory(leaf).as_deref(), &env) {
                    (self.env.toast)(&e);
                }
            }
            TriggerAction::Secret => type_secret(term, &self.env),
        }
    }
}

/// How long after a terminal shows something what a full-screen program
/// paints is looked at again.
const PROGRAM_LOOK: Duration = Duration::from_millis(150);

/// What a row of the screen is mostly painted with.
#[derive(Debug, PartialEq)]
enum RowPaint {
    /// Nothing VTE says: the row is empty, or was cleared.
    Blank,
    /// The scheme's background, or no one color.
    Scheme,
    Color(String),
}

/// What `row`, a row of VTE's HTML of the screen, is mostly painted with.
/// VTE wraps text with a background of its own in a `span` that says it.
fn row_paint(row: &str) -> RowPaint {
    let mut counts: Vec<(Option<&str>, usize)> = Vec::new();
    let mut spans: Vec<Option<&str>> = Vec::new();
    let mut rest = row;
    while let Some(c) = rest.chars().next() {
        if c == '<' {
            let Some(end) = rest.find('>') else { break };
            let tag = &rest[1..end];
            if let Some(attributes) = tag.strip_prefix("span") {
                let own = attributes
                    .split("background-color:")
                    .nth(1)
                    .and_then(|value| value.trim_start().get(..7))
                    .filter(|value| value.starts_with('#'));
                spans.push(own.or(spans.last().copied().flatten()));
            } else if tag == "/span" {
                spans.pop();
            }
            rest = &rest[end + 1..];
            continue;
        }
        // An entity, such as &lt;, is one character.
        let len = match c {
            '&' => rest.find(';').map_or(1, |i| i + 1),
            _ => c.len_utf8(),
        };
        let painted = spans.last().copied().flatten();
        match counts.iter_mut().find(|(color, _)| *color == painted) {
            Some((_, n)) => *n += 1,
            None => counts.push((painted, 1)),
        }
        rest = &rest[len..];
    }
    let total: usize = counts.iter().map(|(_, n)| n).sum();
    match counts.into_iter().max_by_key(|(_, n)| *n) {
        None => RowPaint::Blank,
        Some((Some(color), n)) if n * 2 > total => RowPaint::Color(color.to_ascii_lowercase()),
        Some(_) => RowPaint::Scheme,
    }
}

/// The background color a full-screen program such as Neovim paints what's
/// in sight with, as `#rrggbb`, from `html`, VTE's HTML of the screen: the
/// color most of the rows that show anything are mostly painted with, a
/// quarter of all rows at least, which the top and bottom rows are too.
/// VTE leaves out what a row ends with that was cleared, so a row cleared
/// in the program's color shows nothing, and says nothing against it.
/// `None` at a shell's prompt, and while no one color has the screen.
fn program_background(html: &str) -> Option<String> {
    let html = html.strip_prefix("<pre>").unwrap_or(html);
    let html = html.strip_suffix("</pre>").unwrap_or(html);
    let html = html.strip_suffix('\n').unwrap_or(html);
    let rows: Vec<RowPaint> = html.split('\n').map(row_paint).collect();
    let mut counts: Vec<(&str, usize)> = Vec::new();
    for row in &rows {
        if let RowPaint::Color(color) = row {
            match counts.iter_mut().find(|(c, _)| c == color) {
                Some((_, n)) => *n += 1,
                None => counts.push((color, 1)),
            }
        }
    }
    let (color, n) = counts.into_iter().max_by_key(|(_, n)| *n)?;
    let shown = rows.iter().filter(|row| **row != RowPaint::Blank).count();
    if n * 2 < shown || n * 4 < rows.len() {
        return None;
    }
    let agrees = |row: Option<&RowPaint>| match row {
        Some(RowPaint::Color(c)) => c == color,
        Some(RowPaint::Scheme) => false,
        Some(RowPaint::Blank) | None => true,
    };
    (agrees(rows.first()) && agrees(rows.last())).then(|| color.to_string())
}

/// The environment of a command that a trigger or a custom link runs for
/// the terminal in `leaf`: what its shell has to tell `insulr` which pane
/// and terminal it's in, and its workspace.
fn command_env(leaf: &gtk::Widget, shell: &Shell, workspace: Option<&str>) -> Vec<(String, String)> {
    let mut env = panes::program_env(leaf);
    if let Some(id) = shell.kept.borrow().clone().filter(|_| shell.is_held()) {
        env.push(("INSULR_TERMINAL".into(), id));
    }
    if let Some(workspace) = workspace {
        env.push(("INSULR_WORKSPACE".into(), workspace.into()));
    }
    env
}

/// What `${var}` in a terminal's title stands for, as `shell` has it now,
/// without the characters `disarmed` takes out of what its program said.
fn variable(shell: &Shell, workspace: Option<&str>, var: &str) -> Option<Said> {
    let seen = shell.seen.borrow().clone();
    let own_host: String = glib::host_name().into();
    let local = |host: &str| host.is_empty() || host.eq_ignore_ascii_case(&own_host);
    // As shells show it: with ~ for the home directory on this computer.
    let directory = || {
        let (host, dir) = seen.clone()?;
        let home = glib::home_dir();
        Some(match Path::new(&dir).strip_prefix(&home) {
            Ok(rest) if local(&host) && rest.as_os_str().is_empty() => "~".to_string(),
            Ok(rest) if local(&host) => format!("~/{}", rest.display()),
            _ => dir,
        })
    };
    let value =
        match var {
            "title" => return Some(shell.title.borrow().clone().map(disarmed)),
            "directory" => directory().unwrap_or_default(),
            "directory_name" => directory()
                .map(|d| {
                    if d == "~" || d == "/" {
                        d
                    } else {
                        d.rsplit('/').find(|p| !p.is_empty()).unwrap_or(&d).to_string()
                    }
                })
                .unwrap_or_default(),
            "host" => seen.map(|(host, _)| host).filter(|h| !h.is_empty()).unwrap_or(own_host),
            "program" => shell
                .command
                .borrow()
                .clone()
                .filter(|_| shell.started.get().is_some())
                .or_else(|| match shell.far.borrow().as_ref() {
                    Some(far) => far.busy().filter(|busy| !busy.is_empty()).or_else(|| far.program()),
                    None => shell.pid.get().and_then(|pid| foreground_program(pid).or_else(|| program_run_by(pid))),
                })
                .unwrap_or_default(),
            "workspace" => insulr_core::Workspace::short(workspace.unwrap_or_default()).to_string(),
            "branch" => shell.branch.borrow().clone().unwrap_or_default(),
            _ => return None,
        };
    Some(disarmed(&value).into())
}

/// What runs in the terminal whose shell is `shell`, for its pane's header:
/// the program in the foreground, which a command line the shell said it
/// started names, else the process group that has the terminal; or what
/// runs in place of a shell. None while the shell waits.
fn running(shell: &Shell, workspace: Option<&str>) -> panes::Running {
    let pid = shell.pid.get();
    let far = shell.far.borrow().clone();
    let program = match (&shell.program, &far) {
        (Some(_), Some(far)) => far.program(),
        (Some(_), None) => pid.and_then(program_run_by),
        (None, _) => shell
            .command
            .borrow()
            .as_deref()
            .filter(|_| shell.started.get().is_some())
            .and_then(terminals::command_name)
            .or_else(|| match &far {
                Some(far) => far.busy().filter(|busy| !busy.is_empty()),
                None => pid.and_then(foreground_program),
            }),
    };
    panes::Running {
        program: program.filter(|p| !p.is_empty()),
        directory: variable(shell, workspace, "directory").unwrap_or_default().shown,
    }
}

/// What a notification says of a command that finished: `command` is its
/// program when that's known, `line` its command line when that is, and
/// `status` its exit status when the shell said. A line of several
/// commands is named by the line, not by a program, which may not be the
/// one that failed, and with the status first, where it isn't cut off.
pub fn finished_words(command: Option<&str>, line: Option<&str>, status: Option<i64>) -> (history::Kind, String) {
    let several = line.map(str::trim).filter(|line| [";", "&&", "|", "\n"].iter().any(|s| line.contains(s)));
    match (status, several, command) {
        (Some(status), Some(line), _) if status != 0 => (
            history::Kind::Failed,
            // Translators: {command} is a command line.
            gettext!("Failed with exit status {status}: {command}", status, command = shortened(line)),
        ),
        (Some(status), None, Some(program)) if status != 0 => {
            (history::Kind::Failed, gettext!("{program} failed (exit status {status})", program, status))
        }
        (Some(status), None, None) if status != 0 => {
            (history::Kind::Failed, gettext!("A command failed (exit status {status})", status))
        }
        (_, Some(line), _) => (history::Kind::Finished, gettext!("Finished: {command}", command = shortened(line))),
        (_, _, Some(program)) => (history::Kind::Finished, gettext!("{program} finished", program)),
        _ => (history::Kind::Finished, gettext("A command finished")),
    }
}

/// A command line as a notification shows it: its first 80 characters.
fn shortened(line: &str) -> String {
    match line.char_indices().nth(80) {
        Some((at, _)) => format!("{}…", &line[..at]),
        None => line.to_string(),
    }
}

/// How long something took, as a notification says it.
pub fn duration(took: Duration) -> String {
    let secs = took.as_secs();
    match (secs / 3600, secs / 60 % 60, secs % 60) {
        // Translators: Seconds.
        (0, 0, s) => ngettext!("{n} s", "{n} s", s as usize),
        // Translators: Minutes.
        (0, m, 0) => ngettext!("{n} min", "{n} min", m as usize),
        // Translators: Minutes and seconds.
        (0, m, s) => gettext!("{m} min {s} s", m, s),
        // Translators: Hours.
        (h, 0, _) => ngettext!("{n} h", "{n} h", h as usize),
        // Translators: Hours and minutes.
        (h, m, _) => gettext!("{h} h {m} min", h, m),
    }
}

/// Gives the pane `leaf` the parts of its header and menu that are a
/// terminal's, once, whichever of its terminals they then act on.
pub(crate) fn furnish(leaf: &gtk::Box) {
    if FURNISHED.is_set(leaf) {
        return;
    }
    FURNISHED.set(leaf, true);
    // Shown while it takes no input; clicking it takes input again.
    let locked = panes::new_chip(
        "changes-prevent-symbolic",
        // Translators: On a terminal that ignores what's typed. Short, in
        // capitals where your language has them.
        &pgettext("a chip", "READ-ONLY"),
        "read-only-button",
        "term.read-only",
    );
    locked.set_tooltip_text(Some(&gettext("Read-only: what's typed doesn't reach it. Click to type in it again.")));
    panes::add_chip(leaf.upcast_ref(), &locked);
    // Shown while insulrd logs its output; clicking it stops that.
    // Translators: On a terminal whose output is being logged to a file.
    // Short, in capitals where your language has them.
    let logging = panes::new_chip("media-record-symbolic", &pgettext("a chip", "LOG"), "log-button", "term.log-output");
    panes::add_chip(leaf.upcast_ref(), &logging);
    // Shown while another window, or insulr terminal attach elsewhere, has the
    // terminal's size; clicking it gives the terminal this pane's.
    let sized =
        // Translators: On a terminal whose size another window sets. Short, in
        // capitals where your language has them.
        panes::new_chip("zoom-fit-best-symbolic", &pgettext("a chip", "SIZED"), "sized-button", "term.take-size");
    panes::add_chip(leaf.upcast_ref(), &sized);
    // As the right-click menu groups them.
    let output = gio::Menu::new();
    output.append(Some(&gettext("Copy Last Output")), Some("term.copy-last-output"));
    output.append(Some(&gettext("Copy Last Command and Output")), Some("term.copy-last-command"));
    output.append(Some(&gettext("Save Output…")), Some("term.save-output"));
    output.append(Some(&gettext("Log Output")), Some("term.log-output"));
    output.append(Some(&gettext("Show Timestamps")), Some("term.timestamps"));
    output.append(Some(&gettext("Notify When Quiet")), Some("term.watch-quiet"));
    output.append(Some(&gettext("Report Usage From Here")), Some("term.report-usage"));
    let control = gio::Menu::new();
    let allowed = gio::Menu::new();
    allowed.append(Some(&pgettext("a terminal", "Read-Only")), Some("term.read-only"));
    allowed.append(Some(&gettext("Let Programs Copy")), Some("term.allow-copy"));
    control.append_section(None, &allowed);
    let reset = gio::Menu::new();
    reset.append(Some(&pgettext("an action", "Reset")), Some("term.reset"));
    reset.append(Some(&gettext("Reset and Clear")), Some("term.reset-clear"));
    control.append_section(None, &reset);
    let menu = gio::Menu::new();
    menu.append(Some(&gettext("Copy Mode")), Some("term.copy-mode"));
    menu.append(Some(&gettext("Type a Secret…")), Some("term.type-secret"));
    let search = gio::MenuItem::new(Some(&gettext("Search the Web for the Selection")), Some("term.search-web"));
    search.set_attribute_value("hidden-when", Some(&"action-disabled".to_variant()));
    menu.append_item(&search);
    let send = gio::MenuItem::new(Some(&gettext("Send Selection to a Terminal…")), Some("term.send-selection"));
    send.set_attribute_value("hidden-when", Some(&"action-disabled".to_variant()));
    menu.append_item(&send);
    // Translators: A menu in a terminal's menu, of what to do with what
    // programs printed.
    menu.append_submenu(Some(&gettext("Output")), &output);
    // Translators: A menu in a terminal's menu, of what to do with the
    // terminal itself. Also the preference for which terminal new panes use.
    menu.append_submenu(Some(&gettext("Terminal")), &control);
    panes::add_menu_section(leaf.upcast_ref(), &menu);
    // Dimmed while another pane of its tab has the focus.
    leaf.connect_css_classes_notify(|leaf| {
        if let Some(parts) = panes::find::<vte::Terminal>(leaf.upcast_ref()).and_then(|t| parts_of(&t)) {
            parts.redim();
        }
    });
}

/// What has a terminal's size, `by` as `insulr terminal attach` says it,
/// which is in English, in the user's language.
fn shown_by(by: &str) -> String {
    const COMMAND: &str = "insulr terminal attach";
    let command = by.strip_prefix(COMMAND);
    if by == "another Insulr window" {
        gettext("another Insulr window")
    } else if let Some(host) = by.strip_prefix("an Insulr window on ") {
        gettext!("an Insulr window on {host}", host)
    } else if let Some(address) = command.and_then(|rest| rest.strip_prefix(" over ssh from ")) {
        gettext!("{command} over ssh from {address}", command = COMMAND, address)
    } else if let Some(host) = command.and_then(|rest| rest.strip_prefix(" on ")) {
        // Translators: {host} is another machine.
        gettext!("{command} on {host}", command = COMMAND, host)
    } else {
        by.to_string()
    }
}

/// Shows in the pane `leaf`'s header who has its terminal's size, `by`,
/// when that's another than the pane, which then shows what was drawn
/// for another size; `None` hides it.
pub(crate) fn show_sized(leaf: &gtk::Widget, by: Option<&str>) {
    if let (Some(chip), Some(by)) = (panes::tool(leaf, "sized-button"), by) {
        chip.set_tooltip_text(Some(&gettext!(
            // Translators: {by} is what else shows it: another window of
            // Insulr's, or a command.
            "The terminal has the size of {by}, so what it shows here was drawn for another size. Click to give it \
             this pane's size, as typing here would.",
            by = shown_by(by),
        )));
    }
    panes::show_tool(leaf, "sized-button", by.is_some());
}

/// Gives the terminal the pane `leaf` shows the pane's size, when another
/// window or `insulr terminal attach` has it.
fn take_size(leaf: &gtk::Widget) {
    let Some(shell) = shell_of(leaf) else { return };
    let (Some(id), connection) = (shell.kept.borrow().clone(), shell.connection.get()) else { return };
    if connection == 0 {
        return;
    }
    glib::spawn_future_local(async move {
        let _ = daemon::call(Request::TakeSize { id, connection }).await;
    });
}

/// Makes `term` take no input, or take it again, which its pane shows.
fn set_read_only(term: &vte::Terminal, on: bool) {
    term.set_input_enabled(!on);
    let Some(leaf) = panes::leaf_of(term.upcast_ref()) else { return };
    if on {
        leaf.add_css_class(panes::READ_ONLY);
    } else {
        leaf.remove_css_class(panes::READ_ONLY);
    }
    panes::show_tool(&leaf, "read-only-button", on);
    // A read-only terminal takes no part in synchronized input.
    if let Some(root) = panes::root_of(&leaf) {
        panes::show_sync(&root);
    }
}

/// Saves what `term` shows and has scrolled out of sight to a file the
/// desktop's file chooser picks.
fn save_output(term: &vte::Terminal, env: &Env) {
    let dialog =
        gtk::FileDialog::builder().title(gettext("Save Output")).initial_name("output.txt").modal(true).build();
    if let Some(dir) = panes::leaf_of(term.upcast_ref()).and_then(|leaf| directory(&leaf)) {
        dialog.set_initial_folder(Some(&gio::File::for_path(dir)));
    }
    let window = term.root().and_downcast::<gtk::Window>();
    let (term, toast) = (term.clone(), env.toast.clone());
    dialog.save(window.as_ref(), None::<&gio::Cancellable>, move |result| {
        let Ok(file) = result else { return };
        let written = file
            .replace(None, false, gio::FileCreateFlags::REPLACE_DESTINATION, None::<&gio::Cancellable>)
            .and_then(|stream| {
                term.write_contents_sync(&stream, vte::WriteFlags::Default, None::<&gio::Cancellable>)?;
                stream.close(None::<&gio::Cancellable>)
            });
        if let Err(e) = written {
            toast(&gettext!("Couldn't save the output: {error}", error = e));
        }
    });
}

/// Lists the secrets `term` can have typed into it, and the variables
/// whose values commands give: its workspace's, or in the Host view, those
/// of the profile's workspaces. Picking one types its value, as insulrd
/// has it, and with the preferences' say, Enter.
fn type_secret(term: &vte::Terminal, env: &Env) {
    let profile = env.shared.settings.borrow().profile.clone();
    let listed: Vec<(String, insulr_core::api::EnvStatus)> = {
        let status = env.status.borrow();
        status
            .workspaces
            .iter()
            .filter(|w| match &env.workspace {
                Some(workspace) => &w.name == workspace,
                None => w.profile == profile,
            })
            .flat_map(|w| {
                let typed = w.environment.iter().filter(|s| !matches!(s.def.source, EnvSource::Value { .. }));
                typed.map(|s| (w.name.clone(), s.clone()))
            })
            .collect()
    };
    let dialog = adw::Dialog::builder().content_width(420).build();
    asking::titled(&dialog, said!("Type a Secret"));
    let new_list =
        || gtk::ListBox::builder().css_classes(["boxed-list"]).selection_mode(gtk::SelectionMode::None).build();
    // A list for each workspace, under its name in the Host view.
    let mut lists: Vec<(String, gtk::ListBox)> = Vec::new();
    if listed.is_empty() {
        let list = new_list();
        list.append(
            &adw::ActionRow::builder()
                .title(gettext("No secrets"))
                .subtitle(if env.workspace.is_some() {
                    gettext("Add them in the workspace's settings")
                } else {
                    gettext("Add them in a workspace's settings")
                })
                .build(),
        );
        lists.push((String::new(), list));
    }
    for (workspace, secret) in listed {
        let heading = workspace.clone();
        let subtitle = match &secret.def.source {
            EnvSource::Secret if secret.stored => pgettext("a secret's value", "Stored").to_string(),
            EnvSource::Secret => gettext("Stored, but there's no value yet").to_string(),
            // Translators: Where a secret comes from: {command} prints it.
            EnvSource::Command { command } => gettext!("From {command}", command),
            EnvSource::Value { value } => value.clone(),
        };
        let row = adw::ActionRow::builder()
            .title(glib::markup_escape_text(&secret.def.name))
            .subtitle(glib::markup_escape_text(&subtitle))
            .activatable(true)
            .build();
        row.add_suffix(&gtk::Image::from_icon_name("input-keyboard-symbolic"));
        let (term, toast, settings, dialog) =
            (term.downgrade(), env.toast.clone(), env.shared.settings.clone(), dialog.downgrade());
        let name = secret.def.name.clone();
        row.connect_activated(move |_| {
            if let Some(dialog) = dialog.upgrade() {
                dialog.close();
            }
            let (term, toast, settings, workspace, name) =
                (term.clone(), toast.clone(), settings.clone(), workspace.clone(), name.clone());
            glib::spawn_future_local(async move {
                let request = Request::SecretValue { name: workspace, secret: name.clone() };
                match daemon::call(request).await {
                    Ok(Reply::Secret { value }) => {
                        let Some(term) = term.upgrade() else { return };
                        let enter = if settings.borrow().secret_enter { "\r" } else { "" };
                        term.feed_child(format!("{value}{enter}").as_bytes());
                        term.grab_focus();
                    }
                    Ok(_) => toast(&gettext!("insulrd didn't give {name}: restart it to have it do so", name)),
                    Err(e) => toast(&gettext!("Couldn't get {name}: {error}", name, error = e)),
                }
            });
        });
        match lists.last() {
            Some((last, list)) if *last == heading => list.append(&row),
            _ => {
                let list = new_list();
                list.append(&row);
                lists.push((heading, list));
            }
        }
    }
    let note = gtk::Label::builder()
        .label(gettext("It's typed as if from the keyboard, so make sure the program is asking for it."))
        .wrap(true)
        .xalign(0.0)
        .css_classes(["caption", "dim-label"])
        .build();
    let body = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(12)
        .margin_top(12)
        .margin_bottom(18)
        .margin_start(18)
        .margin_end(18)
        .build();
    for (workspace, list) in lists {
        if env.workspace.is_none() && !workspace.is_empty() {
            body.append(&gtk::Label::builder().label(&workspace).xalign(0.0).css_classes(["heading"]).build());
        }
        body.append(&list);
    }
    body.append(&note);
    let scrolled = gtk::ScrolledWindow::builder()
        .child(&body)
        .hscrollbar_policy(gtk::PolicyType::Never)
        .propagate_natural_height(true)
        .max_content_height(480)
        .build();
    let toolbar = adw::ToolbarView::new();
    toolbar.add_top_bar(&adw::HeaderBar::new());
    toolbar.set_content(Some(&scrolled));
    dialog.set_child(Some(&toolbar));
    dialog.present(Some(term));
}

/// Scrolls the terminal at `leaf` to the prompt before the top of what it
/// shows, or with `later`, the one after it, else to the end. False when
/// there's none that way, for the keys to go on to the terminal.
pub fn go_to_prompt(leaf: &gtk::Widget, later: bool) -> bool {
    let (Some(shell), Some(term)) = (shell_of(leaf), panes::find::<vte::Terminal>(leaf)) else { return false };
    let Some(adjustment) = term.vadjustment() else { return false };
    // The prompts' rows are counted as the cursor's are, from the start;
    // scrolling counts from the first row kept.
    let start = first_row(&term, &shell.first_row).unwrap_or(0);
    let top = adjustment.value().round() as i64 + start;
    let first = adjustment.lower() as i64 + start;
    let last = adjustment.upper() - adjustment.page_size();
    let target = {
        let prompts = shell.prompts.borrow();
        let rows = prompts.iter().copied().filter(|row| *row >= first);
        if later { rows.filter(|row| *row > top).min() } else { rows.filter(|row| *row < top).max() }
    };
    let before = adjustment.value();
    let to = match target {
        Some(row) => (row - start) as f64,
        None if later => last,
        None => return false,
    };
    adjustment.set_value(to.clamp(adjustment.lower(), last.max(adjustment.lower())));
    adjustment.value() != before
}

/// Shows the clipboard's text to change, or not paste after all, before
/// it's pasted into the terminal at `leaf`.
pub fn paste_special(leaf: &gtk::Widget) -> bool {
    let Some(term) = panes::find::<vte::Terminal>(leaf) else { return false };
    let Some(parts) = parts_of(&term) else { return false };
    paste::paste(&term, &parts.env.shared.settings, true);
    true
}

/// Activates the terminal action `name` of the pane at `leaf`, as its menu
/// would. False when it has none.
pub fn activate(leaf: &gtk::Widget, name: &str) -> bool {
    if panes::find::<vte::Terminal>(leaf).is_none() {
        return false;
    }
    leaf.activate_action(&format!("term.{name}"), None).is_ok()
}

/// Replaces the pane with a fresh terminal (e.g. after changing its
/// variables) where the old one's shell was, running `program` again if it
/// ran one, in `dir`, where that started, as it says nothing of where it is.
fn restart(
    leaf: &gtk::Widget,
    env: &Env,
    vars: Rc<Vars>,
    program: Option<Rc<Program>>,
    dir: Option<String>,
    again: bool,
) {
    // A terminal another machine keeps starts again there, in the
    // directory it was in. Started `again` once it has ended, as when its
    // link failed, it's the same one, which may still be running there.
    let far = shell_of(leaf).and_then(|shell| shell.far.borrow().clone());
    let fresh = match far {
        Some(far) => {
            if again && let Some(shell) = shell_of(leaf) {
                shell.kept.take();
            }
            let there = There { host: far.host.clone(), id: again.then(|| far.id.clone()) };
            build(env, vars, far_dir(leaf).or(dir), program, None, Some(there))
        }
        None => build(env, vars, directory(leaf).or(dir), program, None, None),
    };
    panes::replace_again(leaf, &fresh, &env.host);
    panes::focus(&fresh);
}

/// What `TERM_PROGRAM` holds in built-in terminals unless Preferences
/// say otherwise.
pub const TERM_PROGRAM: &str = "insulr";

/// The variables that say which terminal a program runs in, set by the
/// terminal Insulr itself was started in. They'd have the programs in
/// Insulr's terminals take them for that one, and wrap what they print
/// for a multiplexer or draw images by a protocol VTE hasn't, so Insulr
/// starts without them (see `forget_outer_terminal`). An Insulr started in
/// another's pane would otherwise hand its pane, terminal and workspace to
/// what it starts outside insulrd, and `insulr` there would act on that
/// pane's. With that terminal's token, insulrd would hold all that the
/// whole app asks for to one workspace.
const OUTER_TERMINAL: &[&str] = &[
    "TERM_PROGRAM",
    "TERM_PROGRAM_VERSION",
    "TERM_SESSION_ID",
    "TMUX",
    "TMUX_PANE",
    "STY",
    "INSULR_PANE",
    "INSULR_TERMINAL",
    terminals::TOKEN_VAR,
    sharing::VAR,
    "INSULR_WORKSPACE",
    "INSULR_APP_ID",
];

/// The prefixes of more such variables.
const OUTER_TERMINAL_PREFIXES: &[&str] =
    &["ALACRITTY_", "KITTY_", "GHOSTTY_", "WEZTERM_", "ITERM_", "KONSOLE_", "ZELLIJ"];

/// Takes the variables of the terminal Insulr was started in out of its
/// own environment, which its panes' programs start with.
///
/// # Safety
///
/// Changes the process's environment, so nothing may read or change it
/// meanwhile: call it before any other thread starts.
pub unsafe fn forget_outer_terminal() {
    let outer = |name: &str| {
        OUTER_TERMINAL.contains(&name) || OUTER_TERMINAL_PREFIXES.iter().any(|prefix| name.starts_with(prefix))
    };
    let names: Vec<std::ffi::OsString> =
        std::env::vars_os().map(|(name, _)| name).filter(|name| name.to_str().is_some_and(outer)).collect();
    for name in names {
        // SAFETY: nothing else reads it meanwhile, as the caller sees to.
        unsafe { std::env::remove_var(name) };
    }
}

#[allow(clippy::too_many_arguments)]
fn spawn(
    term: &vte::Terminal,
    env: &Env,
    vars: &Vars,
    shell: &Rc<Shell>,
    dir: Option<&str>,
    program: Option<&Program>,
    pane_env: &[(String, String)],
    kept: Option<&terminals::Info>,
) {
    let home = glib::home_dir();
    let mut envv: Vec<String> = pane_env.iter().map(|(k, v)| format!("{k}={v}")).collect();
    let term_program = env.shared.settings.borrow().term_program.trim().to_string();
    if !term_program.is_empty() {
        if term_program == TERM_PROGRAM {
            envv.push(format!("TERM_PROGRAM_VERSION={}", env!("CARGO_PKG_VERSION")));
        }
        envv.push(format!("TERM_PROGRAM={term_program}"));
    }
    let opened = crate::opener::env(&env.shared.settings.borrow(), env.workspace.is_some());
    envv.extend(opened.iter().map(|(k, v)| format!("{k}={v}")));
    if env.shared.settings.borrow().programs_in_panes {
        envv.extend(crate::ambient::terminal_env().iter().map(|(k, v)| format!("{k}={v}")));
    }
    let (login, integration) = {
        let settings = env.shared.settings.borrow();
        (settings.login_shells, settings.shell_integration)
    };
    let (argv, cwd): (Vec<String>, Option<String>) = match &env.workspace {
        Some(workspace) => {
            let mut argv = vec![insulr_path(), "workspace".into(), "shell".into(), workspace.clone()];
            if let Some(dir) = dir {
                argv.extend(["--directory".into(), dir.into()]);
            }
            if login && program.is_none() {
                argv.push("--login".into());
            }
            if integration && program.is_none() {
                argv.push("--integration".into());
            }
            if let Some(chosen) = vars.chosen.borrow().as_ref() {
                if chosen.is_empty() {
                    argv.push("--no-env".into());
                }
                for name in chosen {
                    argv.extend(["--env".into(), name.clone()]);
                }
            }
            let dotenv = vars.dotenv.borrow().trim().to_string();
            if !dotenv.is_empty() {
                argv.extend(["--dotenv".into(), dotenv]);
            }
            // insulr's sh runs it in its own place, so its pid is the
            // one VTE started
            if let Some(program) = program {
                argv.push("--".into());
                argv.extend(program.words.iter().cloned());
            }
            // Where `insulr workspace shell` takes it, so that what insulrd
            // keeps starts out there too, rather than where Insulr runs.
            let cwd = match dir.filter(|d| std::path::Path::new(d).is_dir()) {
                Some(dir) => {
                    envv.push(format!("PWD={dir}"));
                    dir.to_string()
                }
                None => env.source().filter(|source| source.is_dir()).unwrap_or(home).to_string_lossy().into_owned(),
            };
            (argv, Some(cwd))
        }
        None => {
            let cwd = match dir.filter(|d| std::path::Path::new(d).is_dir()) {
                // So the shell keeps the path as it was given, through
                // symlinks.
                Some(dir) => {
                    envv.push(format!("PWD={dir}"));
                    dir.to_string()
                }
                None => home.to_string_lossy().into_owned(),
            };
            let shell = || {
                let shell = std::env::var("SHELL").ok().filter(|s| !s.is_empty());
                insulr_core::integration::start_words(shell.as_deref().unwrap_or("bash"), login, integration)
            };
            (program.map_or_else(shell, |p| p.words.clone()), Some(cwd))
        }
    };
    let shown = argv[0].clone();
    // Under insulrd, what VTE runs is `insulr terminal attach`, which has
    // insulrd run the rest and shows it here; without insulrd it runs the
    // rest itself. For a terminal insulrd kept, there's nothing to run.
    let (argv, cwd) = match kept {
        Some(kept) => {
            // At the size it has, which what redraws it is drawn for; the
            // pane's own size follows once it has one.
            term.set_size(kept.size.cols.max(1).into(), kept.size.rows.max(1).into());
            *shell.kept.borrow_mut() = Some(kept.id.clone());
            *shell.link.borrow_mut() = Some(kept.id.clone());
            shell.hold();
            shell.pid.set(kept.ended.is_none().then_some(kept.pid));
            (attach_command(&kept.id), None)
        }
        None if env.shared.settings.borrow().keep_panes => {
            let id = terminals::new_id();
            let mut attach = kept_command(env, &id, program, vars);
            attach.extend(match program {
                Some(program) => program.made_again(&id, argv),
                None => argv,
            });
            *shell.link.borrow_mut() = Some(id.clone());
            *shell.kept.borrow_mut() = Some(id);
            (attach, cwd)
        }
        None => match program.filter(|program| program.reconnects.is_some()) {
            Some(program) => {
                let id = terminals::new_id();
                let argv = program.made_again(&id, argv);
                *shell.link.borrow_mut() = Some(id);
                (argv, cwd)
            }
            None => (argv, cwd),
        },
    };
    shell.opened_in.replace(cwd.clone());
    let argv: Vec<String> = wrapped::words().into_iter().chain(argv).collect();
    let argv: Vec<&str> = argv.iter().map(String::as_str).collect();
    let envv: Vec<&str> = envv.iter().map(String::as_str).collect();
    let shell = shell.clone();
    term.spawn_async(
        vte::PtyFlags::DEFAULT,
        cwd.as_deref(),
        &argv,
        &envv,
        glib::SpawnFlags::SEARCH_PATH,
        insulr_core::child::lower_file_limit,
        -1,
        None::<&gio::Cancellable>,
        glib::clone!(
            #[weak]
            term,
            move |result| match result {
                Ok(_) if shell.is_held() => {}
                Ok(pid) => {
                    shell.pid.set(Some(pid.0));
                    let id = shell.kept.borrow().clone();
                    if let Some(id) = id {
                        glib::spawn_future_local(find_held(shell, pid.0, id));
                    }
                }
                Err(e) => {
                    // Translators: Printed in the terminal itself, in red.
                    let said = gettext!("couldn't start {program}: {error}", program = shown, error = e);
                    term.feed(format!("\x1b[31m{said}\x1b[0m\r\n").as_bytes());
                }
            }
        ),
    );
}

/// Starts what shows the terminal `there` names for `shell` in `term`, as
/// `spawn` does for one this machine's insulrd keeps: `insulr terminal
/// attach --host`, which runs here and brings the link up in the pane
/// when it's down, and has the insulrd there run `program`, or a shell,
/// in `dir` there. Nothing of where this Insulr runs goes with it but the
/// `INSULR_*` variables that name the pane (see `terminals::LOGIN_ENV`).
#[allow(clippy::too_many_arguments)]
fn spawn_far(
    term: &vte::Terminal,
    env: &Env,
    vars: &Vars,
    shell: &Rc<Shell>,
    leaf: &gtk::Box,
    dir: Option<&str>,
    program: Option<&Program>,
    pane_env: &[(String, String)],
    kept: Option<&terminals::Info>,
    there: &There,
) {
    let id = kept.map(|kept| kept.id.clone()).or_else(|| there.id.clone()).unwrap_or_else(terminals::new_id);
    if let Some(kept) = kept {
        term.set_size(kept.size.cols.max(1).into(), kept.size.rows.max(1).into());
    }
    *shell.kept.borrow_mut() = Some(id.clone());
    let again = kept.is_some() || there.id.is_some();
    // Where the insulrd there is this Insulr's own, another Insulr's windows
    // tell of a new one only once it has it, as in `spawn`.
    let starting = far::shown().is_some() && !again;
    if !starting {
        shell.hold();
    }
    *shell.far.borrow_mut() = Some(far::Far::new(&there.host, &id, leaf.upcast_ref()));
    let in_workspace = far::shown().is_some() && env.workspace.is_some();
    let mut argv = far_options(env, &id, program, vars, &there.host, again);
    *shell.link.borrow_mut() = Some(id.clone());
    if let Some(dir) = dir.filter(|_| !in_workspace) {
        argv.extend(["--directory".into(), dir.into()]);
    }
    let words = far_words(env, vars, program, dir);
    if !words.is_empty() {
        argv.push("--".into());
        argv.extend(words);
    }
    let envv: Vec<String> = pane_env.iter().map(|(k, v)| format!("{k}={v}")).collect();
    let argv: Vec<String> = wrapped::words().into_iter().chain(argv).collect();
    let argv: Vec<&str> = argv.iter().map(String::as_str).collect();
    let envv: Vec<&str> = envv.iter().map(String::as_str).collect();
    let home = glib::home_dir();
    let shell = shell.clone();
    term.spawn_async(
        vte::PtyFlags::DEFAULT,
        home.to_str(),
        &argv,
        &envv,
        glib::SpawnFlags::SEARCH_PATH,
        insulr_core::child::lower_file_limit,
        -1,
        None::<&gio::Cancellable>,
        glib::clone!(
            #[weak]
            term,
            move |result| match result {
                Ok(pid) => {
                    shell.pid.set(Some(pid.0));
                    if starting {
                        glib::spawn_future_local(async move {
                            if held_pid_from(pid.0, id).await.is_some() {
                                shell.hold();
                                crate::events::look_soon();
                            }
                        });
                    }
                }
                Err(e) => {
                    let said = gettext!("couldn't start {program}: {error}", program = "insulr", error = e);
                    term.feed(format!("\x1b[31m{said}\x1b[0m\r\n").as_bytes());
                }
            }
        ),
    );
}

/// Learns from insulrd which process it started for terminal `id`, the
/// one `shell` is then. Until insulrd says, and when it has no such
/// terminal, `shell`'s process is the one VTE started, `started`.
async fn find_held(shell: Rc<Shell>, started: i32, id: String) {
    // Unless it has ended meanwhile.
    if let Some(pid) = held_pid_from(started, id).await.filter(|_| shell.pid.get().is_some()) {
        shell.pid.set(Some(pid));
        shell.hold();
        // The windows insulrd keeps have the pane from now on.
        crate::events::look_soon();
    }
}

/// The bar that finds text in a terminal's output, above it while open.
struct Search {
    revealer: gtk::Revealer,
    entry: gtk::SearchEntry,
    case: gtk::ToggleButton,
    regex: gtk::ToggleButton,
    /// How many times what's typed is in the output.
    count: gtk::Label,
    term: glib::WeakRef<vte::Terminal>,
}

impl Search {
    fn new(term: &vte::Terminal) -> Rc<Search> {
        let entry = gtk::SearchEntry::builder().placeholder_text(gettext("Find in the output")).hexpand(true).build();
        crate::a11y::name_entry(&entry);
        let toggle = |label: &str, tip: &str| {
            gtk::ToggleButton::builder().label(label).tooltip_text(tip).css_classes(["flat", "pane-button"]).build()
        };
        let case = toggle("Aa", &gettext("Match case"));
        let regex = toggle(".*", &gettext("Regular expression"));
        let button = |icon: &str, tip: &str| {
            gtk::Button::builder().icon_name(icon).tooltip_text(tip).css_classes(["flat", "pane-button"]).build()
        };
        let older = button("go-up-symbolic", &gettext("Earlier match (Enter)"));
        let newer = button("go-down-symbolic", &gettext("Later match (Shift+Enter)"));
        let close = button("window-close-symbolic", &gettext("Close (Esc)"));
        let count = gtk::Label::builder().visible(false).css_classes(["caption", "dim-label", "numeric"]).build();
        crate::a11y::say_changes(&count);
        let bar = gtk::Box::builder().spacing(4).css_classes(["find-bar"]).build();
        for w in [entry.upcast_ref::<gtk::Widget>(), count.upcast_ref(), case.upcast_ref(), regex.upcast_ref()] {
            bar.append(w);
        }
        for w in [&older, &newer, &close] {
            bar.append(w);
        }
        // Let narrow panes clip the bar rather than hold the terminal to
        // its width, open or not.
        let bar = gtk::ScrolledWindow::builder()
            .child(&bar)
            .hscrollbar_policy(gtk::PolicyType::External)
            .vscrollbar_policy(gtk::PolicyType::Never)
            .propagate_natural_height(true)
            .build();
        let revealer = gtk::Revealer::builder().child(&bar).reveal_child(false).build();
        let search = Rc::new(Search { revealer, entry, case, regex, count, term: term.downgrade() });
        let weak = Rc::downgrade(&search);
        let with = move |f: fn(&Search)| {
            let weak = weak.clone();
            move || {
                if let Some(search) = weak.upgrade() {
                    f(&search);
                }
            }
        };
        let changed = with(|s| {
            s.apply();
            s.step(false);
        });
        search.entry.connect_search_changed(move |_| changed());
        for toggle in [&search.case, &search.regex] {
            let changed = with(|s| {
                s.apply();
                s.step(false);
            });
            toggle.connect_toggled(move |_| changed());
        }
        let back = with(|s| s.step(false));
        search.entry.connect_activate(move |_| back());
        let back = with(|s| s.step(false));
        older.connect_clicked(move |_| back());
        let on = with(|s| s.step(true));
        newer.connect_clicked(move |_| on());
        let shut = with(Search::close);
        close.connect_clicked(move |_| shut());
        let shut = with(Search::close);
        search.entry.connect_stop_search(move |_| shut());
        // Shift+Enter goes the other way.
        let keys = gtk::EventControllerKey::new();
        let on = with(|s| s.step(true));
        keys.connect_key_pressed(move |_, key, _, state| {
            if matches!(key, gdk::Key::Return | gdk::Key::KP_Enter) && state.contains(gdk::ModifierType::SHIFT_MASK) {
                on();
                return glib::Propagation::Stop;
            }
            glib::Propagation::Proceed
        });
        search.entry.add_controller(keys);
        search
    }

    fn open(&self) {
        self.revealer.set_reveal_child(true);
        // Closing it left the terminal nothing to search for.
        if !self.entry.text().is_empty() {
            self.apply();
        }
        self.entry.grab_focus();
        self.entry.select_region(0, -1);
    }

    fn close(&self) {
        self.revealer.set_reveal_child(false);
        if let Some(term) = self.term.upgrade() {
            term.search_set_regex(None, 0);
            term.grab_focus();
        }
    }

    /// Searches for what's typed, as typed or as a regular expression.
    fn apply(&self) {
        let Some(term) = self.term.upgrade() else { return };
        let text = self.entry.text();
        self.entry.remove_css_class("error");
        self.count.set_visible(false);
        if text.is_empty() {
            term.search_set_regex(None, 0);
            term.unselect_all();
            return;
        }
        let pattern = if self.regex.is_active() { text.to_string() } else { glib::Regex::escape_string(&text).into() };
        let flags = PCRE2_MULTILINE | if self.case.is_active() { 0 } else { PCRE2_CASELESS };
        match vte::Regex::for_search(&pattern, flags) {
            Ok(regex) => {
                term.search_set_wrap_around(true);
                term.search_set_regex(Some(&regex), 0);
                if let Some(n) = matches_in(&term, &pattern, !self.case.is_active()) {
                    self.count.set_label(&counted(n));
                    self.count.set_visible(true);
                }
            }
            Err(_) => {
                term.search_set_regex(None, 0);
                self.entry.add_css_class("error");
            }
        }
    }

    /// Selects the next match up the output, or with `later` down it.
    fn step(&self, later: bool) {
        let Some(term) = self.term.upgrade() else { return };
        if term.search_get_regex().is_none() {
            return;
        }
        let found = if later { term.search_find_next() } else { term.search_find_previous() };
        if found {
            self.entry.remove_css_class("error");
        } else {
            self.entry.add_css_class("error");
        }
    }
}

/// How a find bar says how many matches there are.
pub fn counted(n: usize) -> String {
    match n {
        0 => gettext("No matches"),
        n => ngettext!("{n} match", "{n} matches", n),
    }
}

/// How many times `pattern` matches in `term`'s scrollback and screen, or
/// `None` when that's more text, or takes longer, than is worth it as each
/// letter is typed.
fn matches_in(term: &vte::Terminal, pattern: &str, caseless: bool) -> Option<usize> {
    const MOST: usize = 16 << 20;
    const WITHIN: Duration = Duration::from_millis(500);
    let stream = gio::MemoryOutputStream::new_resizable();
    term.write_contents_sync(&stream, vte::WriteFlags::Default, None::<&gio::Cancellable>).ok()?;
    stream.close(None::<&gio::Cancellable>).ok()?;
    let bytes = stream.steal_as_bytes();
    if bytes.len() > MOST {
        return None;
    }
    count(&String::from_utf8_lossy(&bytes).replace('\0', ""), pattern, caseless, WITHIN)
}

/// How many times `pattern` matches in the lines of `text`, each by itself,
/// as the terminal searches them, or `None` when it takes over `within` to
/// say. The pattern is compiled to machine code: PCRE's interpreter reads
/// all that's left of a line before each match, which on a very long one
/// takes minutes.
fn count(text: &str, pattern: &str, caseless: bool, within: Duration) -> Option<usize> {
    let mut compile = glib::RegexCompileFlags::MULTILINE | glib::RegexCompileFlags::OPTIMIZE;
    if caseless {
        compile |= glib::RegexCompileFlags::CASELESS;
    }
    let regex = glib::Regex::new(pattern, compile, glib::RegexMatchFlags::empty()).ok()??;
    let until = Instant::now() + within;
    let mut n = 0;
    for line in text.lines() {
        let line = glib::GString::from(line);
        let found = regex.match_(line.as_gstr(), glib::RegexMatchFlags::empty()).ok()?;
        while found.matches() {
            n += 1;
            if found.next().is_err() {
                break;
            }
            if Instant::now() > until {
                return None;
            }
        }
    }
    Some(n)
}

fn search_of(leaf: &gtk::Widget) -> Option<Rc<Search>> {
    SEARCH_KEY.get(leaf)
}

/// Opens the bar that finds text in the output of the terminal at `leaf`.
/// An editor pane's editor gets the keys instead, for its own. False when
/// it doesn't open.
pub fn find(leaf: &gtk::Widget) -> bool {
    let (Some(search), Some(shell)) = (search_of(leaf), shell_of(leaf)) else { return false };
    if shell.editor {
        return false;
    }
    search.open();
    true
}

/// Opens the find bar of the terminal at `leaf`, or closes it when it's
/// open. False when it doesn't open, as `find` says.
pub fn toggle_find(leaf: &gtk::Widget) -> bool {
    match search_of(leaf) {
        Some(search) if search.revealer.reveals_child() => {
            search.close();
            true
        }
        _ => find(leaf),
    }
}

/// The process the terminal at `leaf` started, while it runs: none for a
/// terminal another machine keeps, which runs there.
pub fn pids(leaf: &gtk::Widget) -> Vec<i32> {
    shell_of(leaf).filter(|shell| shell.far.borrow().is_none()).and_then(|shell| shell.pid.get()).into_iter().collect()
}

/// Whether the terminal at `leaf` is one the insulrd of another machine
/// keeps (see `far`).
pub fn is_far(leaf: &gtk::Widget) -> bool {
    shell_of(leaf).is_some_and(|shell| shell.far.borrow().is_some())
}

/// What the terminal pane at `leaf` is running, when it's running
/// something: the program's name, else (when only the shell's integration
/// says so) an empty string. Like Tilix, it's busy while a program other
/// than the shell has the terminal. One opened for a program is busy while
/// that runs, as closing the terminal ends it.
pub fn busy(leaf: &gtk::Widget) -> Option<String> {
    running_in(leaf, true)
}

/// `busy`, but for the program the pane was opened for.
pub fn busy_beside(leaf: &gtk::Widget) -> Option<String> {
    running_in(leaf, false)
}

fn running_in(leaf: &gtk::Widget, own: bool) -> Option<String> {
    let shell = shell_of(leaf)?;
    let pid = shell.pid.get()?;
    // A connection's is as the shell of its pane.
    let opened_for = shell.program.as_ref().filter(|program| own && program.kind == Kind::Terminal);
    // As the insulrd there last said.
    if let Some(far) = shell.far.borrow().as_ref() {
        if shell.editor {
            return Some(far.program().unwrap_or_default());
        }
        return far
            .busy()
            .or_else(|| far.opened_program(&opened_for?.words))
            .or_else(|| shell.running.get().then(String::new));
    }
    if shell.editor {
        return Some(program_name(pid).unwrap_or_default());
    }
    foreground_program(pid)
        .or_else(|| opened_program(pid, &opened_for?.words))
        .or_else(|| shell.running.get().then(String::new))
}

/// The name of the program that runs as process `pid` in a terminal opened
/// for the command `words`, unless it's a shell, which only waits for what's
/// typed.
pub fn opened_program(pid: i32, words: &[String]) -> Option<String> {
    let running = command_line(pid);
    // What has insulrd start it, until it has.
    let starting = *running.first()? == insulr_path();
    if terminals::is_shell(words) || terminals::is_shell(&running) {
        return None;
    }
    Some(terminals::program_name(if starting { words } else { &running }).unwrap_or_default())
}

/// The name of the program in the foreground of the terminal whose shell
/// is process `pid`, when that isn't the shell itself.
pub fn foreground_program(pid: i32) -> Option<String> {
    let group = foreground(pid).filter(|group| *group > 0 && *group != pid)?;
    Some(program_name(group).unwrap_or_default())
}

/// The process group in the foreground of the terminal process `pid` is
/// on, which is the terminal's shell's own while nothing else runs there.
/// Read from `/proc`, as the terminal may be one insulrd holds.
fn foreground(pid: i32) -> Option<i32> {
    let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    // After the name, which can hold anything: state, ppid, pgrp, session,
    // tty_nr, tpgid.
    stat.rsplit_once(')')?.1.split_whitespace().nth(5)?.parse().ok()
}

/// Shows the title of the pane `leaf` again, as Preferences make it for a
/// built-in terminal, with what its `${…}` stand for now.
pub fn retitle(leaf: &gtk::Widget) {
    match panes::find::<vte::Terminal>(leaf).and_then(|term| parts_of(&term)) {
        Some(parts) => parts.retitle(),
        None => panes::retitle(leaf),
    }
}

/// What the terminal pane at `leaf` runs in place of a shell, if it does.
pub fn program(leaf: &gtk::Widget) -> Option<Program> {
    shell_of(leaf)?.program.as_deref().cloned()
}

/// Types `text` into the shell of the terminal pane at `leaf`, and Enter,
/// once it has prompted, or after a few seconds when its integration
/// doesn't say. False when the pane has no built-in terminal.
pub fn type_when_ready(leaf: &gtk::Widget, text: &str) -> bool {
    let (Some(term), Some(shell)) = (panes::find::<vte::Terminal>(leaf), shell_of(leaf)) else { return false };
    let (term, text) = (term.downgrade(), format!("{text}\r"));
    let started = Instant::now();
    glib::timeout_add_local(Duration::from_millis(100), move || {
        let Some(term) = term.upgrade() else { return glib::ControlFlow::Break };
        if !shell.prompted.get() && started.elapsed() < Duration::from_secs(5) {
            return glib::ControlFlow::Continue;
        }
        shell.typed.set(true);
        term.feed_child(text.as_bytes());
        // As Enter typed at a prompt starts a command (see `start`).
        if shell.prompted.get()
            && !shell.running.get()
            && let Some(parts) = parts_of(&term)
        {
            parts.command_started(&term);
        }
        glib::ControlFlow::Break
    });
    true
}

/// The id of the terminal insulrd is to keep running for the pane at
/// `leaf`, if its terminal is one.
pub fn kept(leaf: &gtk::Widget) -> Option<String> {
    shell_of(leaf).filter(|shell| !shell.far_off())?.kept.borrow().clone()
}

/// `kept`, once insulrd has the terminal, as the windows insulrd keeps say
/// it. Until then nothing but this Insulr knows of it, and insulrd may never
/// have it: the pane then runs its program itself. One that has ended
/// before insulrd said it had it counts, as any that has ended does.
pub fn kept_running(leaf: &gtk::Widget) -> Option<String> {
    let shell = shell_of(leaf)?;
    kept(leaf).filter(|_| shell.is_held() || shell.restart.borrow().is_some())
}

/// When insulrd was known to have the terminal at `leaf`.
pub fn held_since(leaf: &gtk::Widget) -> Option<Instant> {
    shell_of(leaf)?.held.get()
}

/// `kept`, for the pane `term` is in.
pub fn kept_of(term: &vte::Terminal) -> Option<String> {
    kept(&parts_of(term)?.leaf()?)
}

/// Whether what runs in the terminal pane at `leaf` carries on when its
/// window closes with Insulr: insulrd has it.
pub fn outlives_insulr(leaf: &gtk::Widget) -> bool {
    shell_of(leaf).is_some_and(|shell| shell.is_held() && shell.kept.borrow().is_some())
}

/// Where a pane split from the terminal pane at `leaf` starts: the last
/// directory its shell said it was in on its own machine, or for an editor,
/// the one it's in.
pub fn directory(leaf: &gtk::Widget) -> Option<String> {
    let shell = shell_of(leaf)?;
    // One there is no directory here: what opens beside it there finds it
    // with `beside`.
    if shell.far.borrow().is_some() {
        return None;
    }
    let said = shell.dir.borrow().clone();
    said.or_else(|| editor_directory(shell.pid.get().filter(|_| shell.editor)?))
}

/// The directory the terminal at `leaf` was started in, on this machine.
pub fn opened_in(leaf: &gtk::Widget) -> Option<String> {
    let shell = shell_of(leaf)?;
    if shell.far.borrow().is_some() {
        return None;
    }
    shell.opened_in.borrow().clone()
}

/// The directory of the editor started as `pid`. Neovim's interface is a
/// process of its own, whose child (`nvim --embed`) edits and follows
/// `:cd`, so it's the last process down from `pid` with the same name.
pub fn editor_directory(pid: i32) -> Option<String> {
    let name = program_name(pid);
    let mut editor = pid;
    while let Some(child) = std::fs::read_to_string(format!("/proc/{editor}/task/{editor}/children"))
        .ok()
        .and_then(|c| c.split_whitespace().filter_map(|p| p.parse().ok()).find(|p| program_name(*p) == name))
    {
        editor = child;
    }
    std::fs::read_link(format!("/proc/{editor}/cwd")).ok()?.to_str().map(String::from)
}

/// Where the shell at the other end of a connection in `leaf` last said it
/// was, while that's on the machine it first said it was on, which isn't
/// this one: not where a shell it went on to, over ssh, is. In another
/// terminal, only one kept there says, as the insulrd there last did.
pub fn far_directory(leaf: &gtk::Widget) -> Option<String> {
    let Some(shell) = shell_of(leaf) else { return crate::app::far(leaf)?.directory(false) };
    if shell.far.borrow().is_some() {
        return far_dir(leaf);
    }
    let (host, dir) = shell.seen.borrow().clone()?;
    let first = shell.first_host.borrow().clone()?;
    let own_host: String = glib::host_name().into();
    let far = !host.is_empty() && !host.eq_ignore_ascii_case(&own_host) && host.eq_ignore_ascii_case(&first);
    far.then_some(dir)
}

/// Leaves the terminal of the pane `leaf` running as the terminal there
/// goes, when another machine keeps it, and says which it is: for what
/// takes its place to show it again.
pub fn let_go(leaf: &gtk::Widget) -> Option<String> {
    shell_of(leaf).filter(|shell| shell.far.borrow().is_some())?.kept.take()
}

/// For the pane `leaf`, when another machine than the one this Insulr's
/// insulrd is on keeps its terminal: that machine's host, the terminal's
/// id there, and what makes the pane again (see `far::far_of`).
pub fn far_saved(leaf: &gtk::Widget) -> Option<(String, String, Saved)> {
    let shell = shell_of(leaf).filter(|shell| shell.far_off())?;
    let far = shell.far.borrow().clone()?;
    let parts = panes::find::<vte::Terminal>(leaf).and_then(|term| parts_of(&term))?;
    let saved = Saved {
        app: crate::APP_ID.into(),
        view: parts.env.view.clone(),
        program: shell.program.as_deref().cloned(),
        env: None,
        dotenv: String::new(),
    };
    Some((far.host.clone(), far.id.clone(), saved))
}

/// Where the shell of the terminal at `leaf`, which another machine
/// keeps, is there, or for an editor, where it is: as the insulrd there
/// last said, else as the shell last said.
pub fn far_dir(leaf: &gtk::Widget) -> Option<String> {
    let shell = shell_of(leaf)?;
    let far = shell.far.borrow().clone()?;
    far.directory(shell.editor).or_else(|| shell.seen.borrow().as_ref().map(|(_, dir)| dir.clone()))
}

fn shell_of(leaf: &gtk::Widget) -> Option<Rc<Shell>> {
    SHELL_KEY.get(leaf)
}

/// The directory the shell last said it was in, and the machine it named
/// (empty if none).
fn reported_directory(term: &vte::Terminal) -> Option<(String, String)> {
    // The bindings have no getter for the vte.cwd termprop's URI.
    #[allow(deprecated)]
    let uri = term.current_directory_uri()?;
    let (path, host) = glib::filename_from_uri(&uri).ok()?;
    Some((host.map(String::from).unwrap_or_default(), path.to_str()?.to_string()))
}

/// The command line of process `pid`, empty when it can't be read.
fn command_line(pid: i32) -> Vec<String> {
    let cmdline = std::fs::read(format!("/proc/{pid}/cmdline")).unwrap_or_default();
    let words = cmdline.strip_suffix(&[0]).unwrap_or(&cmdline);
    if words.is_empty() {
        return Vec::new();
    }
    words.split(|b| *b == 0).map(|word| String::from_utf8_lossy(word).into()).collect()
}

/// The name a process was started with, without its directory.
pub fn program_name(pid: i32) -> Option<String> {
    terminals::program_name(&command_line(pid))
}

/// The name of what process `pid` runs in its terminal: its own, or for
/// what makes a connection again by itself, that of the connection's
/// program, while there is one.
fn program_run_by(pid: i32) -> Option<String> {
    let cmdline = std::fs::read(format!("/proc/{pid}/cmdline")).ok()?;
    let words: Vec<String> = cmdline.split(|b| *b == 0).map(|word| String::from_utf8_lossy(word).into()).collect();
    if insulr_core::reconnect::runs(&words).len() == words.len() {
        return program_name(pid);
    }
    let children = std::fs::read_to_string(format!("/proc/{pid}/task/{pid}/children")).ok()?;
    children.split_whitespace().next()?.parse().ok().and_then(program_name)
}

/// Has `f` get what `term` sends its program. vte4's own `connect_commit`
/// gives it as text, which it needn't be: a paste that comes in parts can be
/// cut inside a character, and a mouse report past column 95 has bytes that
/// begin none.
fn connect_sent<F: Fn(&vte::Terminal, &[u8]) + 'static>(term: &vte::Terminal, f: F) {
    unsafe extern "C" fn sent<F: Fn(&vte::Terminal, &[u8]) + 'static>(
        term: *mut vte::ffi::VteTerminal,
        text: *const c_char,
        size: c_uint,
        f: glib::ffi::gpointer,
    ) {
        // SAFETY: VTE says so of a terminal of its own, with a string that a
        // NUL ends, and `f` is what's connected below, which GLib keeps for
        // as long as it calls this.
        let (term, text, f) = unsafe { (from_glib_borrow(term), CStr::from_ptr(text), &*(f as *const F)) };
        // Ctrl+Space sends a NUL, which ends the string it's given as.
        match text.to_bytes() {
            [] => f(&term, &vec![0; size as usize]),
            bytes => f(&term, bytes),
        }
    }
    let handler: unsafe extern "C" fn(_, _, _, _) = sent::<F>;
    // SAFETY: the signal has these arguments, and GLib calls the handler with
    // what it was connected with.
    unsafe {
        glib::signal::connect_raw(
            term.as_ptr().cast(),
            c"commit".as_ptr(),
            Some(std::mem::transmute::<
                unsafe extern "C" fn(*mut vte::ffi::VteTerminal, *const c_char, c_uint, glib::ffi::gpointer),
                unsafe extern "C" fn(),
            >(handler)),
            Box::into_raw(Box::new(f)),
        );
    }
}

thread_local! {
    /// While VTE takes a middle click with its own paste turned off (see
    /// `checked_pastes`): whether it sent the click to the program.
    static MIDDLE_REPORTED: Cell<Option<bool>> = const { Cell::new(None) };
    /// While VTE takes a right click that opens no menu at once (see
    /// `context_menu`): whether it sent the click to the program.
    static RIGHT_REPORTED: Cell<Option<bool>> = const { Cell::new(None) };
}

/// Has every way of pasting into `term` ask first as the preferences say:
/// the clipboard, which Ctrl+Shift+V, Ctrl+Shift+Insert and the menus
/// paste with the `paste-clipboard` signal, and the primary selection,
/// which VTE pastes itself on a middle click and on Shift+Insert.
fn checked_pastes(term: &vte::Terminal, settings: &Rc<RefCell<Settings>>) {
    term.connect_paste_clipboard(glib::clone!(
        #[strong]
        settings,
        move |term| {
            term.stop_signal_emission_by_name("paste-clipboard");
            paste::paste(term, &settings, false);
        }
    ));
    let keys = gtk::EventControllerKey::new();
    keys.set_propagation_phase(gtk::PropagationPhase::Capture);
    keys.connect_key_pressed(glib::clone!(
        #[strong]
        settings,
        move |keys, key, _, state| {
            let shift_alone = (state & gtk::accelerator_get_default_mod_mask()) == gdk::ModifierType::SHIFT_MASK;
            let Some(term) = keys.widget().and_downcast::<vte::Terminal>() else { return glib::Propagation::Proceed };
            if !(shift_alone && matches!(key, gdk::Key::Insert | gdk::Key::KP_Insert)) {
                return glib::Propagation::Proceed;
            }
            paste::paste_primary(&term, &settings);
            glib::Propagation::Stop
        }
    ));
    term.add_controller(keys);
    // A middle click pastes the primary selection where the desktop lets
    // it, but goes to a program that reads the mouse unless Shift is held.
    // Only VTE knows whether the program does, so it gets the click with
    // the desktop's paste turned off for the moment, and the selection is
    // pasted here once it hasn't sent the program a report of the click.
    let middle = gtk::GestureClick::builder()
        .button(gdk::BUTTON_MIDDLE)
        .propagation_phase(gtk::PropagationPhase::Capture)
        .build();
    middle.connect_pressed(glib::clone!(
        #[strong]
        settings,
        move |middle, presses, _, _| {
            let Some(term) = middle.widget().and_downcast::<vte::Terminal>() else { return };
            let desktop = term.settings();
            if presses != 1 || !desktop.is_gtk_enable_primary_paste() {
                return;
            }
            if middle.current_event_state().contains(gdk::ModifierType::SHIFT_MASK) {
                middle.set_state(gtk::EventSequenceState::Claimed);
                paste::paste_primary(&term, &settings);
                return;
            }
            desktop.set_gtk_enable_primary_paste(false);
            MIDDLE_REPORTED.set(Some(false));
            let settings = settings.clone();
            glib::idle_add_local_once(move || {
                let reported = MIDDLE_REPORTED.take();
                // Back to what the desktop says.
                desktop.reset_property("gtk-enable-primary-paste");
                if reported == Some(false) {
                    paste::paste_primary(&term, &settings);
                }
            });
        }
    ));
    term.add_controller(middle);
    connect_sent(term, |_, bytes| {
        if MIDDLE_REPORTED.get().is_some() && (bytes.starts_with(b"\x1b[M") || bytes.starts_with(b"\x1b[<")) {
            MIDDLE_REPORTED.set(Some(true));
        }
    });
}

/// insulr next to this binary (a cargo build), else from PATH.
pub fn insulr_path() -> String {
    std::env::current_exe()
        .ok()
        .map(|exe| exe.with_file_name("insulr"))
        .filter(|p| p.exists())
        .map(|p| p.to_string_lossy().into_owned())
        .unwrap_or_else(|| "insulr".into())
}

/// Your shell on this computer, as a pane of another terminal than the
/// built-in one starts it there: with `login`, as a login shell.
pub fn shell_words(login: bool) -> Vec<String> {
    let shell = std::env::var("SHELL").ok().filter(|s| !s.is_empty()).unwrap_or_else(|| "bash".into());
    let mut words = vec![shell];
    if login {
        words.push("-l".into());
    }
    words
}

/// A context menu action, given the terminal and the link under the pointer.
type MenuAction = dyn Fn(&vte::Terminal, Option<Found>);

/// Opens a link from the terminal; with true, a web page in your
/// browser, outside Insulr.
type OpenLink = dyn Fn(&vte::Terminal, &Found, bool);

/// A link under the pointer: the text, the custom link it is, if it's one,
/// by its place in the preferences' list, and the address the program gave
/// the text, if it made it a link (OSC 8).
#[derive(Clone, PartialEq)]
struct Found {
    text: String,
    custom: Option<usize>,
    given: Option<String>,
}

/// Where a link that isn't a custom one goes.
#[derive(Debug, PartialEq)]
enum Goes {
    /// To a line of a file, in an editor or a viewer.
    Line(PathBuf, u32),
    /// To a file or a directory, in a viewer.
    View(PathBuf),
    /// To a web page, in the workspace's browser or yours.
    Web(String),
    /// To the app the desktop has for the address.
    Desktop(String),
}

/// Alt+right-click menu, or right-click with text selected (copy, paste,
/// links, the terminal's own actions, split, close, and for a shell's
/// terminal, synchronizing input), and Ctrl+click to open links. Links to
/// files viewers show open in a viewer, web pages in the workspace's
/// browser (with Shift too, in yours), any other address in the desktop's
/// app for it, once asked, and custom links go where their preferences say.
/// The terminal's right-click menu, on `holder`, the box it's in.
fn context_menu(term: &vte::Terminal, holder: &gtk::Box, leaf: &gtk::Box, parts: &Rc<Parts>, sync: bool) {
    let env = parts.env.clone();
    let shell = parts.shell.clone();
    let open: Rc<OpenLink> = Rc::new(glib::clone!(
        #[weak]
        leaf,
        #[strong]
        env,
        #[strong]
        shell,
        move |term, found, elsewhere| {
            let mut asks = true;
            let link = match found.custom {
                Some(i) => match custom_target(&env.shared.settings.borrow(), i, &found.text) {
                    Some(Target::Uri(uri, chosen)) => {
                        asks = !chosen;
                        uri
                    }
                    Some(Target::Command(command, groups)) => {
                        let vars = command_env(leaf.upcast_ref(), &shell, env.workspace.as_deref());
                        let dir = directory(leaf.upcast_ref());
                        if let Err(e) = triggers::run(&command, &groups, dir.as_deref(), &vars) {
                            (env.toast)(&e);
                        }
                        return;
                    }
                    None => return,
                },
                None => found.text.clone(),
            };
            // Text that looks like a path but names no file goes where the
            // program said, if it did.
            for link in std::iter::once(&link).chain(&found.given) {
                if let Some(launch) = shell.program.as_ref().and_then(|program| program.launch.clone())
                    && open_there(&leaf, &env, launch, link)
                {
                    return;
                }
                match goes(leaf.upcast_ref(), link) {
                    Some(Goes::Line(path, line)) => (env.open_line)(leaf.upcast_ref(), &path, line),
                    Some(Goes::View(path)) => (env.view_file)(leaf.upcast_ref(), &path),
                    Some(Goes::Web(uri)) if !elsewhere => (env.open_url)(leaf.upcast_ref(), &uri),
                    Some(Goes::Desktop(uri)) if asks && !opens_at_once(&uri) => ask_to_open(term, &uri),
                    Some(Goes::Web(uri) | Goes::Desktop(uri)) => open_uri(term.upcast_ref(), &uri),
                    None => continue,
                }
                return;
            }
        }
    ));
    let link: Rc<RefCell<Option<Found>>> = Rc::default();
    let actions = gio::SimpleActionGroup::new();
    let add = |name: &str, f: Box<MenuAction>| {
        let action = gio::SimpleAction::new(name, None);
        let term = term.downgrade();
        let link = link.clone();
        action.connect_activate(move |_, _| {
            if let Some(term) = term.upgrade() {
                f(&term, link.borrow().clone());
            }
        });
        actions.add_action(&action);
        action
    };
    let copy = add("copy", Box::new(|t, _| copy_selection(t, vte::Format::Text)));
    let copy_html = add("copy-html", Box::new(|t, _| copy_selection(t, vte::Format::Html)));
    let settings = env.shared.settings.clone();
    add("paste", Box::new(move |t, _| paste::paste(t, &settings, false)));
    let settings = env.shared.settings.clone();
    add("paste-special", Box::new(move |t, _| paste::paste(t, &settings, true)));
    add("select-all", Box::new(|t, _| t.select_all()));
    add(
        "find",
        Box::new(|t, _| {
            if let Some(search) = panes::leaf_of(t.upcast_ref()).and_then(|l| search_of(&l)) {
                search.open();
            }
        }),
    );
    let typing = env.clone();
    add("type-secret", Box::new(move |t, _| type_secret(t, &typing)));
    let copy_mode = gio::SimpleAction::new_stateful("copy-mode", None, &false.to_variant());
    copy_mode.connect_activate(glib::clone!(
        #[weak]
        term,
        move |action, _| {
            let action = action.downgrade();
            crate::copymode::toggle(&term, move |on| {
                if let Some(action) = action.upgrade() {
                    action.set_state(&on.to_variant());
                }
            });
        }
    ));
    actions.add_action(&copy_mode);
    add(
        "take-size",
        Box::new(|t, _| {
            if let Some(leaf) = panes::leaf_of(t.upcast_ref()) {
                take_size(leaf.upcast_ref());
            }
        }),
    );
    let saving = env.clone();
    add("save-output", Box::new(move |t, _| save_output(t, &saving)));
    for (name, with_line) in [("copy-last-output", false), ("copy-last-command", true)] {
        add(
            name,
            Box::new(move |t, _| {
                if let Some(leaf) = panes::leaf_of(t.upcast_ref()) {
                    panes::ask(leaf.upcast_ref(), Command::CopyLastOutput(with_line));
                }
            }),
        );
    }
    add(
        "report-usage",
        Box::new(|t, _| {
            // The script once the shell has turned echo off for it.
            let (line, script) = report::typed_in_shell();
            t.feed_child(format!("{line}\r").as_bytes());
            let term = t.downgrade();
            glib::timeout_add_local_once(std::time::Duration::from_millis(500), move || {
                if let Some(term) = term.upgrade() {
                    term.feed_child(format!("{script}\n").as_bytes());
                }
            });
        }),
    );
    let reset_parts = parts.clone();
    add(
        "reset",
        Box::new(move |t, _| {
            t.reset(true, false);
            reset_parts.restamp(t);
        }),
    );
    let reset_parts = parts.clone();
    add(
        "reset-clear",
        Box::new(move |t, _| {
            t.reset(true, true);
            reset_parts.restamp(t);
        }),
    );
    let searching = env.clone();
    let search_web = add(
        "search-web",
        Box::new(move |t, _| {
            let Some(text) = selected(t) else { return };
            let template = {
                let settings = searching.shared.settings.borrow();
                settings.search_engine.template(&settings.custom_search)
            };
            if let Some(leaf) = panes::leaf_of(t.upcast_ref()) {
                (searching.open_url)(&leaf, &crate::browser::search_url(&template, &text));
            }
        }),
    );
    search_web.set_enabled(false);
    let send_selection = add(
        "send-selection",
        Box::new(|t, _| {
            if let Some(leaf) = panes::leaf_of(t.upcast_ref()) {
                panes::ask(leaf.upcast_ref(), Command::SendSelection);
            }
        }),
    );
    send_selection.set_enabled(false);
    term.connect_selection_changed(glib::clone!(
        #[weak]
        search_web,
        #[weak]
        send_selection,
        move |t| {
            search_web.set_enabled(selected(t).is_some());
            send_selection.set_enabled(t.has_selection());
        }
    ));
    let timestamps = gio::SimpleAction::new_stateful("timestamps", None, &false.to_variant());
    timestamps.connect_activate(glib::clone!(
        #[weak]
        term,
        #[strong]
        parts,
        move |action, _| {
            let on = !action.state().and_then(|s| s.get::<bool>()).unwrap_or(false);
            action.set_state(&on.to_variant());
            parts.show_stamps(&term, on);
        }
    ));
    actions.add_action(&timestamps);
    let log_output = gio::SimpleAction::new_stateful("log-output", None, &false.to_variant());
    log_output.connect_activate(glib::clone!(
        #[strong]
        parts,
        move |action, _| {
            let on = !action.state().and_then(|s| s.get::<bool>()).unwrap_or(false);
            parts.log(on, action);
        }
    ));
    actions.add_action(&log_output);
    let allow_copy = gio::SimpleAction::new_stateful("allow-copy", None, &parts.copies().to_variant());
    allow_copy.connect_activate(glib::clone!(
        #[strong]
        parts,
        move |action, _| {
            let on = !action.state().and_then(|s| s.get::<bool>()).unwrap_or(false);
            parts.shell.copies.set(Some(on));
            action.set_state(&on.to_variant());
        }
    ));
    actions.add_action(&allow_copy);
    let read_only = gio::SimpleAction::new_stateful("read-only", None, &false.to_variant());
    read_only.connect_activate(glib::clone!(
        #[weak]
        term,
        move |action, _| {
            let on = !action.state().and_then(|s| s.get::<bool>()).unwrap_or(false);
            action.set_state(&on.to_variant());
            set_read_only(&term, on);
        }
    ));
    actions.add_action(&read_only);
    let watch_quiet = gio::SimpleAction::new_stateful("watch-quiet", None, &false.to_variant());
    watch_quiet.connect_activate(glib::clone!(
        #[weak]
        term,
        #[strong]
        parts,
        move |action, _| {
            let on = !action.state().and_then(|s| s.get::<bool>()).unwrap_or(false);
            action.set_state(&on.to_variant());
            if on {
                watch_quiet_soon(&term, &parts, action);
            }
        }
    ));
    actions.add_action(&watch_quiet);
    let copy_link = add(
        "copy-link",
        Box::new(glib::clone!(
            #[strong(rename_to = settings)]
            env.shared.settings,
            move |t, link| {
                let Some(found) = link else { return };
                // A custom link's URL, else what it says.
                let uri = match found.custom.and_then(|i| custom_target(&settings.borrow(), i, &found.text)) {
                    Some(Target::Uri(uri, _)) => uri,
                    _ => found.text,
                };
                t.clipboard().set_text(&uri);
            }
        )),
    );
    let open_link = add(
        "open-link",
        Box::new(glib::clone!(
            #[strong]
            open,
            move |t, link| {
                if let Some(link) = link {
                    open(t, &link, false);
                }
            }
        )),
    );
    let open_elsewhere = add(
        "open-link-elsewhere",
        Box::new(glib::clone!(
            #[strong]
            open,
            move |t, link| {
                if let Some(link) = link {
                    open(t, &link, true);
                }
            }
        )),
    );
    leaf.insert_action_group("term", Some(&actions));
    parts.actions.set(Some(&actions));
    show_logged(leaf.upcast_ref(), &parts.shell, &log_output);

    // What the menu opens for comes first, and only what applies is there,
    // as it opens (see the right-click below): the link's items on a link,
    // the selection's while there's one. The terminal's and the pane's
    // settings are a level down.
    let more = gio::Menu::new();
    let own = gio::Menu::new();
    let input = gio::Menu::new();
    input.append(Some(&gettext("Copy Mode")), Some("term.copy-mode"));
    input.append(Some(&gettext("Paste Special…")), Some("term.paste-special"));
    input.append(Some(&gettext("Type a Secret…")), Some("term.type-secret"));
    own.append_section(None, &input);
    let output = gio::Menu::new();
    output.append(Some(&gettext("Copy Last Output")), Some("term.copy-last-output"));
    output.append(Some(&gettext("Copy Last Command and Output")), Some("term.copy-last-command"));
    output.append(Some(&gettext("Save Output…")), Some("term.save-output"));
    output.append(Some(&gettext("Log Output")), Some("term.log-output"));
    output.append(Some(&gettext("Show Timestamps")), Some("term.timestamps"));
    output.append(Some(&gettext("Notify When Quiet")), Some("term.watch-quiet"));
    output.append(Some(&gettext("Report Usage From Here")), Some("term.report-usage"));
    own.append_section(None, &output);
    let control = gio::Menu::new();
    control.append(Some(&pgettext("a terminal", "Read-Only")), Some("term.read-only"));
    control.append(Some(&gettext("Let Programs Copy")), Some("term.allow-copy"));
    control.append(Some(&pgettext("an action", "Reset")), Some("term.reset"));
    control.append(Some(&gettext("Reset and Clear")), Some("term.reset-clear"));
    own.append_section(None, &control);
    more.append_submenu(Some(&gettext("Terminal")), &own);
    more.append_submenu(Some(&pgettext("an action", "Split")), &panes::split_menu());
    let arrange = gio::Menu::new();
    arrange.append(Some(&gettext("Rename…")), Some("pane.rename"));
    arrange.append(Some(&gettext("Hide Header")), Some("pane.hide-header"));
    arrange.append(Some(&gettext("Move to a New Tab")), Some("pane.to-new-tab"));
    arrange.append(Some(&gettext("Pop Out to a Window")), Some("pane.pop-out"));
    arrange.append(Some(&gettext("Send Shortcuts to This Pane")), Some("pane.take-keys"));
    if sync {
        arrange.append(Some(&gettext("Synchronize Input")), Some("win.sync-input"));
    }
    // Translators: A menu in a terminal's menu, of what to do with its pane.
    more.append_submenu(Some(&gettext("Pane")), &arrange);
    // On the box the terminal is in, not the terminal: VTE lays out a
    // popover of its own a row shorter than its items, so the menu
    // scrolled and its last item was cut off. Set apart so it doesn't make
    // the box expand (see `panes::new_leaf`).
    let popover = gtk::PopoverMenu::from_model(None::<&gio::MenuModel>);
    popover.set_parent(holder);
    show_where_links_go(term, &popover, &env.shared.settings);
    popover.set_hexpand(false);
    popover.set_vexpand(false);
    popover.set_has_arrow(false);
    popover.set_halign(gtk::Align::Start);
    crate::window::keep_keys_in(&popover);
    term.connect_destroy(glib::clone!(
        #[weak]
        popover,
        move |_| popover.unparent()
    ));
    // The menu opens with keyboard focus, and so the highlight, on its first
    // item, and the pointer's next twitch over the menu clears it. Open it as
    // pointer menus are, with nothing highlighted until hovered: clear it
    // after the item has taken focus, before the menu is drawn.
    let focus = gtk::EventControllerFocus::new();
    focus.connect_enter(glib::clone!(
        #[weak]
        popover,
        move |_| {
            glib::idle_add_local_full(glib::Priority::HIGH, move || {
                unhighlight(popover.upcast_ref());
                glib::ControlFlow::Break
            });
        }
    ));
    popover.add_controller(focus);

    // Opens the menu for a click at `x`, `y` on the terminal, on the link
    // `found` there if any.
    let open_menu = Rc::new(glib::clone!(
        #[weak]
        term,
        #[weak]
        holder,
        #[weak]
        popover,
        #[weak]
        leaf,
        #[strong]
        link,
        #[strong]
        parts,
        move |x: f64, y: f64, found: Option<Found>| {
            copy.set_enabled(term.has_selection());
            copy_html.set_enabled(term.has_selection());
            copy_link.set_enabled(found.is_some());
            open_link.set_enabled(found.is_some());
            open_elsewhere.set_enabled(found.as_ref().is_some_and(|f| f.custom.is_none() && is_web(&f.text)));
            // Made afresh, without a section that would be empty, which
            // GTK leaves room for as if it weren't, making the menu scroll.
            let menu = gio::Menu::new();
            if let Some(found) = &found {
                let links = gio::Menu::new();
                links.append(Some(&gettext("Open Link")), Some("term.open-link"));
                if found.custom.is_none() && is_web(&found.text) {
                    links.append(Some(&gettext("Open Link in Your Browser")), Some("term.open-link-elsewhere"));
                }
                links.append(Some(&gettext("Copy Link")), Some("term.copy-link"));
                menu.append_section(None, &links);
            }
            *link.borrow_mut() = found;
            let edit = gio::Menu::new();
            if term.has_selection() {
                edit.append(Some(&pgettext("an action", "Copy")), Some("term.copy"));
                edit.append(Some(&gettext("Copy as HTML")), Some("term.copy-html"));
            }
            edit.append(Some(&pgettext("an action", "Paste")), Some("term.paste"));
            edit.append(Some(&gettext("Select All")), Some("term.select-all"));
            edit.append(Some(&gettext("Find…")), Some("term.find"));
            menu.append_section(None, &edit);
            if term.has_selection() {
                // Named after what's selected and the search engine.
                let selection = gio::Menu::new();
                if let Some(text) = selected(&term) {
                    let engine = parts.env.shared.settings.borrow().search_engine;
                    let mut shown: String = text.chars().take(24).collect();
                    if shown.len() < text.len() {
                        shown.push('…');
                    }
                    let label = match engine {
                        SearchEngine::Custom => gettext!("Search the Web for “{text}”", text = shown),
                        engine => gettext!(
                            "Search {engine} for “{text}”",
                            engine = crate::settings::Choice::label(engine),
                            text = shown,
                        ),
                    };
                    selection.append(Some(&label), Some("term.search-web"));
                }
                selection.append(Some(&gettext("Send Selection to a Terminal…")), Some("term.send-selection"));
                menu.append_section(None, &selection);
            }
            menu.append_section(None, &more);
            let pane = gio::Menu::new();
            let maximized = panes::is_maximized(leaf.upcast_ref());
            let maximize = if maximized { pgettext("an action", "Restore") } else { pgettext("an action", "Maximize") };
            pane.append(Some(&maximize), Some("pane.maximize"));
            pane.append(Some(&pgettext("an action", "Close")), Some("pane.close"));
            menu.append_section(None, &pane);
            // With the keys its items have now.
            popover.set_menu_model(Some(&shortcuts::with_keys(&menu)));
            let at = term
                .compute_point(&holder, &gtk::graphene::Point::new(x as f32, y as f32))
                .unwrap_or_else(|| gtk::graphene::Point::new(x as f32, y as f32));
            popover.set_pointing_to(Some(&gdk::Rectangle::new(at.x() as i32, at.y() as i32, 1, 1)));
            popover.popup();
        }
    ));
    let right = gtk::GestureClick::builder().button(gdk::BUTTON_SECONDARY).build();
    right.set_propagation_phase(gtk::PropagationPhase::Capture);
    right.connect_pressed(glib::clone!(
        #[weak]
        term,
        move |gesture, _, x, y| {
            // The program running there gets the click, as a mouse report
            // when it reads the mouse, unless Alt is held, text is
            // selected, for copying it, or it's on a link. Only VTE knows
            // whether it does, so it gets the click, and the menu opens
            // once it hasn't sent the program a report of it.
            let alt = gesture.current_event_state().contains(gdk::ModifierType::ALT_MASK);
            let found = link_at(&term, x, y);
            if alt || term.has_selection() || found.is_some() {
                gesture.set_state(gtk::EventSequenceState::Claimed);
                open_menu(x, y, found);
                return;
            }
            gesture.set_state(gtk::EventSequenceState::Denied);
            RIGHT_REPORTED.set(Some(false));
            let open_menu = open_menu.clone();
            glib::idle_add_local_once(move || {
                if RIGHT_REPORTED.take() == Some(false) {
                    open_menu(x, y, None);
                }
            });
        }
    ));
    term.add_controller(right);
    connect_sent(term, |_, bytes| {
        if RIGHT_REPORTED.get().is_some() && (bytes.starts_with(b"\x1b[M") || bytes.starts_with(b"\x1b[<")) {
            RIGHT_REPORTED.set(Some(true));
        }
    });

    let ctrl_click = gtk::GestureClick::builder().button(gdk::BUTTON_PRIMARY).build();
    ctrl_click.set_propagation_phase(gtk::PropagationPhase::Capture);
    ctrl_click.connect_pressed(glib::clone!(
        #[weak]
        term,
        move |gesture, _, x, y| {
            if !gesture.current_event_state().contains(gdk::ModifierType::CONTROL_MASK) {
                return;
            }
            if let Some(link) = link_at(&term, x, y) {
                gesture.set_state(gtk::EventSequenceState::Claimed);
                let elsewhere = gesture.current_event_state().contains(gdk::ModifierType::SHIFT_MASK);
                open(&term, &link, elsewhere);
            }
        }
    ));
    term.add_controller(ctrl_click);

    // Ctrl and the wheel zoom, as Ctrl and + or - do. A touchpad's smooth
    // scrolling adds up to a step at a time.
    let scroll = gtk::EventControllerScroll::new(gtk::EventControllerScrollFlags::VERTICAL);
    scroll.set_propagation_phase(gtk::PropagationPhase::Capture);
    let scrolled = Cell::new(0.0);
    scroll.connect_scroll(glib::clone!(
        #[weak]
        term,
        #[upgrade_or]
        glib::Propagation::Proceed,
        move |scroll, _, dy| {
            if !scroll.current_event_state().contains(gdk::ModifierType::CONTROL_MASK) {
                scrolled.set(0.0);
                return glib::Propagation::Proceed;
            }
            let step = if scroll.unit() == gdk::ScrollUnit::Surface { SURFACE_ZOOM_STEP } else { 1.0 };
            let total = scrolled.get() + dy / step;
            let steps = total.trunc();
            scrolled.set(total - steps);
            if steps != 0.0 {
                term.set_font_scale((term.font_scale() * ZOOM_STEP.powf(-steps)).clamp(MIN_ZOOM, MAX_ZOOM));
            }
            glib::Propagation::Stop
        }
    ));
    term.add_controller(scroll);
}

/// How much each step of zooming scales a terminal's text, and how far it
/// goes.
const ZOOM_STEP: f64 = 1.1;
const MIN_ZOOM: f64 = 0.4;
const MAX_ZOOM: f64 = 4.0;
/// How far a touchpad scrolls, in pixels, for each step.
const SURFACE_ZOOM_STEP: f64 = 30.0;

fn unhighlight(w: &gtk::Widget) {
    w.unset_state_flags(gtk::StateFlags::SELECTED);
    let mut child = w.first_child();
    while let Some(c) = child {
        unhighlight(&c);
        child = c.next_sibling();
    }
}

/// What's selected in `term`, on one line, when that's something to search
/// for.
/// The text selected in the terminal pane `leaf`, as it's selected.
pub fn selection(leaf: &gtk::Widget) -> Option<String> {
    let term = panes::find::<vte::Terminal>(leaf)?;
    term.text_selected(vte::Format::Text).map(|text| text.to_string()).filter(|text| !text.trim().is_empty())
}

fn selected(term: &vte::Terminal) -> Option<String> {
    let text = term.text_selected(vte::Format::Text)?;
    let words: Vec<&str> = text.split_whitespace().collect();
    (!words.is_empty() && words.join(" ").len() <= 2000).then(|| words.join(" "))
}

/// An OSC 8 hyperlink, or text a link pattern matches, under the pointer.
fn link_at(term: &vte::Terminal, x: f64, y: f64) -> Option<Found> {
    let (matched, tag) = term.check_match_at(x, y);
    let given = term.check_hyperlink_at(x, y).map(String::from);
    if let Some(text) = matched {
        let custom = parts_of(term).and_then(|parts| parts.links.borrow().get(&tag).copied());
        return Some(Found { text: text.to_string(), custom, given });
    }
    given.map(|given| Found { text: given.clone(), custom: None, given: Some(given) })
}

/// Where `link`, in the output of the terminal `leaf`, goes: nowhere when
/// it's a path that names no file a viewer shows.
fn goes(leaf: &gtk::Widget, link: &str) -> Option<Goes> {
    if let Some((path, line)) = file_at_line(leaf, link) {
        return Some(Goes::Line(path, line));
    }
    match viewable_file(leaf, link) {
        Some(path) => Some(Goes::View(path)),
        None if is_web(link) => Some(Goes::Web(link.to_string())),
        None => glib::Uri::peek_scheme(link).map(|_| Goes::Desktop(link.to_string())),
    }
}

/// Has pointing at a link in `term` show where it goes, when its text
/// doesn't say: one a program gave an address (OSC 8), or a custom one with
/// an address in `settings`. Not while its `menu` is open, which it would
/// cover.
fn show_where_links_go(term: &vte::Terminal, menu: &gtk::PopoverMenu, settings: &Rc<RefCell<Settings>>) {
    // A tooltip's own label breaks lines only at spaces.
    let label = address_label("");
    label.set_max_width_chars(60);
    // Not over text that's being selected, nor once it is, until the
    // pointer moves again: letting the button go is a motion too, to where
    // the pointer already was.
    let selecting = Rc::new(Cell::new(None));
    let motion = gtk::EventControllerMotion::new();
    motion.set_propagation_phase(gtk::PropagationPhase::Capture);
    motion.connect_motion(glib::clone!(
        #[strong]
        selecting,
        move |motion, x, y| {
            if motion.current_event_state().contains(gdk::ModifierType::BUTTON1_MASK) {
                selecting.set(Some((x, y)));
            } else if selecting.get() != Some((x, y)) {
                selecting.set(None);
            }
        }
    ));
    term.add_controller(motion);
    let settings = settings.clone();
    // The link the pointer was last at, and where it goes: this is asked
    // each time the pointer moves, and may have to look for a file.
    let last: RefCell<Option<(Found, Option<String>)>> = RefCell::default();
    menu.bind_property("visible", term, "has-tooltip").sync_create().invert_boolean().build();
    term.connect_query_tooltip(move |term, x, y, keyboard, tooltip| {
        if keyboard || selecting.get().is_some() {
            return false;
        }
        let mut last = last.borrow_mut();
        let Some(found) = link_at(term, f64::from(x), f64::from(y)) else {
            *last = None;
            return false;
        };
        if last.as_ref().is_none_or(|(at, _)| *at != found) {
            let shown = destination(term, &found, &settings.borrow());
            *last = Some((found, shown));
        }
        let Some((_, Some(shown))) = last.as_ref() else { return false };
        label.set_label(&without_middle(shown));
        tooltip.set_custom(Some(&label));
        true
    });
}

/// Where the link `found` in `term` goes, to read, when its text doesn't
/// say. What a program gave as the address isn't looked for, as pointing at
/// a link shouldn't reach for what it names.
fn destination(term: &vte::Terminal, found: &Found, settings: &Settings) -> Option<String> {
    let unsaid = |shown: String| (shown != found.text).then_some(shown);
    if let Some(i) = found.custom {
        return match custom_target(settings, i, &found.text)? {
            Target::Uri(uri, _) => unsaid(legible(&uri)),
            Target::Command(..) => None,
        };
    }
    let given = found.given.as_deref()?;
    if found.text == given {
        return Some(legible(given));
    }
    let leaf = panes::leaf_of(term.upcast_ref())?;
    let leaf = leaf.upcast_ref();
    let launch = shell_of(leaf).and_then(|shell| shell.program.as_ref()?.launch.clone());
    if path_there(&found.text).is_some()
        && launch
            .is_some_and(|launch| is_far(leaf) || crate::connection::remote_sh(&settings.profile, &launch).is_some())
    {
        return unsaid(disarmed(&found.text));
    }
    unsaid(match goes(leaf, &found.text) {
        Some(Goes::Line(path, line)) => format!("{}:{line}", disarmed(&path.to_string_lossy())),
        Some(Goes::View(path)) => disarmed(&path.to_string_lossy()),
        Some(Goes::Web(uri) | Goes::Desktop(uri)) => legible(&uri),
        None => legible(given),
    })
}

/// `uri` as it's shown to someone who decides whether to open it: what
/// isn't a visible ASCII character in percent-encoding, as an address has
/// it, so that nothing in it hides, turns the rest around or looks like
/// something else.
fn legible(uri: &str) -> String {
    let mut out = String::with_capacity(uri.len());
    for byte in uri.bytes() {
        match byte {
            b'!'..=b'~' => out.push(char::from(byte)),
            _ => out.push_str(&format!("%{byte:02X}")),
        }
    }
    out
}

/// A label of the address `shown`, broken wherever a line is full, without
/// the hyphens that would show there as though they were its own.
fn address_label(shown: &str) -> gtk::Label {
    let attributes = pango::AttrList::new();
    attributes.insert(pango::AttrInt::new_insert_hyphens(false));
    gtk::Label::builder()
        .label(shown)
        .attributes(&attributes)
        .wrap(true)
        .wrap_mode(pango::WrapMode::Char)
        .xalign(0.0)
        .build()
}

/// `shown` without its middle, when it's too long to read: how it starts
/// and how it ends say the most.
fn without_middle(shown: &str) -> String {
    const START: usize = 250;
    const END: usize = 150;
    let length = shown.chars().count();
    if length <= START + END {
        return shown.to_string();
    }
    let (start, end): (String, String) =
        (shown.chars().take(START).collect(), shown.chars().skip(length - END).collect());
    let left_out = ngettext!("… {n} more character …", "… {n} more characters …", length - START - END);
    format!("{start}\n{left_out}\n{end}")
}

/// Whether `uri` goes to the desktop without a question: a web page and an
/// address to write to do. What an app does with any other can be more than
/// showing it.
fn opens_at_once(uri: &str) -> bool {
    glib::Uri::peek_scheme(uri).is_some_and(|scheme| matches!(scheme.as_str(), "http" | "https" | "mailto"))
}

/// Asks whether to open `uri`, a link in `term`, in the desktop's app for
/// it, showing all of it that can be read.
fn ask_to_open(term: &vte::Terminal, uri: &str) {
    let shown = without_middle(&legible(uri));
    let dialog = asking::alert(
        said!("Open this link in another app?"),
        said!("The desktop opens it in the app it has for such links. Open it only if you know where it goes."),
        &[("cancel", said!("Cancel")), ("open", pgettext_noop("an action", "Open").said())],
    );
    let address = address_label(&shown);
    address.set_css_classes(&["monospace", "card", "link-address"]);
    dialog.set_extra_child(Some(&address));
    dialog.set_response_appearance("open", adw::ResponseAppearance::Suggested);
    dialog.set_default_response(Some("cancel"));
    dialog.set_close_response("cancel");
    let about = format!("opening a link of {:p}", term.as_ptr());
    let (parent, uri) = (term.clone(), uri.to_string());
    asking::choose(&dialog, term, &about, "open", vec![shown], move |response| {
        if response == "open" {
            open_uri(parent.upcast_ref(), &uri);
        }
    });
}

/// Where a custom link goes.
enum Target {
    /// An address, and whether its scheme is the preferences' own rather
    /// than something that matched.
    Uri(String, bool),
    /// A command line, and what its pattern matched and its groups, which
    /// sh gets as its `$0` to `$9`.
    Command(String, Vec<String>),
}

/// Where custom link `index` of `settings` goes for the text `text` it
/// matched.
fn custom_target(settings: &Settings, index: usize, text: &str) -> Option<Target> {
    let link = settings.custom_links.get(index)?;
    let groups = triggers::compile(&link.pattern)
        .ok()
        .and_then(|regex| triggers::groups(&regex, text))
        .unwrap_or_else(|| vec![text.to_string()]);
    let command = link.command.trim();
    let filled = triggers::substitute(command, &groups);
    let chosen = glib::Uri::peek_scheme(command).is_some();
    Some(if is_uri(&filled) { Target::Uri(filled, chosen) } else { Target::Command(command.to_string(), groups) })
}

/// Whether `link` is a web page's address, which the workspace's browser
/// shows.
fn is_web(link: &str) -> bool {
    glib::Uri::peek_scheme(link).is_some_and(|s| s == "http" || s == "https")
}

/// Whether `target` is a URL to open rather than a command to run.
fn is_uri(target: &str) -> bool {
    !target.contains(char::is_whitespace) && glib::Uri::peek_scheme(target).is_some()
}

/// How long a terminal out of sight is still before it's looked at for
/// something new.
const STILL: Duration = Duration::from_millis(100);

/// How long after it was written to it's looked at however much is written
/// since, and the least between two looks: a look reads its screen, which
/// adds up where many programs keep drawing.
const LOOK_BY: Duration = Duration::from_secs(1);

/// Whether a full-screen program has `term`, as insulrd says of the
/// terminals it runs. Of others, nothing does.
fn on_alternate(term: &vte::Terminal) -> bool {
    term.termprop_bool(terminals::ALTERNATE_TERMPROP).unwrap_or(false)
}

/// Looks for something new in `term`, `parts`' terminal, once it has been
/// still for a moment, or at the latest `by` then, checking `after` from
/// now.
fn look_once_still(parts: std::rc::Weak<Parts>, term: glib::WeakRef<vte::Terminal>, by: Instant, after: Duration) {
    glib::timeout_add_local_once(after, move || {
        let (Some(own), Some(shown)) = (parts.upgrade(), term.upgrade()) else { return };
        let since = own.shell.last_output.get().map_or(STILL, |at| at.elapsed());
        if since < STILL && Instant::now() < by {
            return look_once_still(parts, term, by, STILL - since);
        }
        own.shell.look_due.set(false);
        own.look(&shown);
    });
}

/// Marks the pane of `parts`' terminal once it has shown nothing new for
/// as long as the preferences say, checking again `after` from now.
/// Something new seen meanwhile marks nothing.
fn mark_once_settled(parts: std::rc::Weak<Parts>, after: Duration) {
    glib::timeout_add_local_once(after, move || {
        let Some(own) = parts.upgrade() else { return };
        let settle = own.env.shared.settings.borrow().settle();
        let since = own.shell.last_new.get().map(|at| at.elapsed());
        if let Some(since) = since.filter(|since| *since < settle || own.shell.look_due.get()) {
            return mark_once_settled(parts, settle.saturating_sub(since).max(STILL));
        }
        own.shell.settling.set(false);
        if let Some(leaf) = own.leaf().filter(|_| since.is_some() && !own.shell.progress.get()) {
            (own.env.on_output)(&leaf);
        }
    });
}

/// Shows a spinner on `leaf`'s tab while any of its terminals' programs
/// report progress, or an agent there is working.
fn show_progress(leaf: &gtk::Widget) {
    if let Some(root) = panes::root_of(leaf) {
        crate::window::mark_tab(&root);
    }
}

/// Watches the terminal for going quiet, while its pane's action says to:
/// once it has shown nothing new for as long as the preferences say, that
/// says so on the desktop, if it's out of sight, once until it shows more.
fn watch_quiet_soon(term: &vte::Terminal, parts: &Rc<Parts>, action: &gio::SimpleAction) {
    parts.shell.last_output.set(Some(Instant::now()));
    parts.shell.quiet_told.set(false);
    let (term, parts, action) = (term.downgrade(), Rc::downgrade(parts), action.downgrade());
    glib::timeout_add_seconds_local(1, move || {
        let (Some(_), Some(parts), Some(action)) = (term.upgrade(), parts.upgrade(), action.upgrade()) else {
            return glib::ControlFlow::Break;
        };
        if !action.state().and_then(|s| s.get::<bool>()).unwrap_or(false) {
            return glib::ControlFlow::Break;
        }
        let quiet = Duration::from_secs(parts.env.shared.settings.borrow().notify_silence_seconds.max(1).into());
        let shell = &parts.shell;
        if shell.last_output.get().is_some_and(|at| at.elapsed() >= quiet)
            && !shell.quiet_told.replace(true)
            && let Some(leaf) = parts.leaf().filter(notify::out_of_sight)
        {
            let body = gettext!("Nothing new for {time}", time = duration(quiet));
            // Translators: {pane} is a pane's number and title, such as "2:
            // zsh". Its program has printed nothing for a while.
            let title = gettext!("{pane} is quiet", pane = notify::pane_label(&leaf));
            notify::send(&leaf, history::Kind::Quiet, &title, &body);
        }
        glib::ControlFlow::Continue
    });
}

/// The file and line `link` names, as `src/main.rs:42` or
/// `src/main.rs:42:7` does, if the file exists: relative to where the
/// shell is.
fn file_at_line(leaf: &gtk::Widget, link: &str) -> Option<(PathBuf, u32)> {
    if is_far(leaf) {
        return None;
    }
    file_at_line_here(leaf, link)
}

/// The same, for whatever terminal it's in, as though its output came from
/// this computer.
fn file_at_line_here(leaf: &gtk::Widget, link: &str) -> Option<(PathBuf, u32)> {
    if link.contains("://") {
        return None;
    }
    let (file, line) = crate::cli::file_and_line(link, |_| false);
    let path = match file.strip_prefix("~/") {
        Some(rest) => glib::home_dir().join(rest),
        None if Path::new(&file).is_absolute() => PathBuf::from(&file),
        None => links_from(leaf)?.join(&file),
    };
    Some((path, line?)).filter(|(path, _)| path.is_file())
}

/// The file or directory a viewer shows that `link` names, if it exists: a
/// `file:` URI on this machine (`ls --hyperlink` prints them) or a path,
/// relative to where the shell is.
pub fn viewable_file(leaf: &gtk::Widget, link: &str) -> Option<PathBuf> {
    // What another machine's terminal names is there.
    if is_far(leaf) {
        return None;
    }
    viewable_file_here(leaf, link)
}

/// The same, for whatever terminal it's in, as though its output came from
/// this computer.
fn viewable_file_here(leaf: &gtk::Widget, link: &str) -> Option<PathBuf> {
    let path = if link.starts_with("file:") {
        let (path, host) = glib::filename_from_uri(link).ok()?;
        let own_host: String = glib::host_name().into();
        if host.is_some_and(|h| !h.is_empty() && !h.eq_ignore_ascii_case(&own_host)) {
            return None;
        }
        path
    } else if link.contains("://") {
        return None;
    } else if let Some(rest) = link.strip_prefix("~/") {
        glib::home_dir().join(rest)
    } else if Path::new(link).is_absolute() {
        PathBuf::from(link)
    } else {
        links_from(leaf)?.join(link)
    };
    viewer::shows(&path).then_some(path)
}

/// Where paths the terminal at `leaf` shows are relative to: where its
/// shell says it is, else, for a program run in place of one, which says
/// nothing, where that program is. For one in an application pane, where
/// its shell is.
fn links_from(leaf: &gtk::Widget) -> Option<PathBuf> {
    if let Some(dir) = directory(leaf).or_else(|| crate::app::directory(leaf)) {
        return Some(PathBuf::from(dir));
    }
    let pid = shell_of(leaf)?.pid.get()?;
    std::fs::read_link(format!("/proc/{pid}/cwd")).ok()
}

/// A file a link in a connection pane's output names on the machine the
/// connection reaches: its path there, as a person reads it, with `~/` for
/// one in the home directory there, and the line it names.
#[derive(Clone)]
struct FileThere {
    path: String,
    line: Option<u32>,
}

/// The file `link` names on the machine the connection the terminal at
/// `leaf` runs reaches, when it names one that a viewer shows or a line of
/// one: a `file:` URI, a path from the home directory there, a full one, or
/// one from the directory the shell there said it's in. `Err` says why
/// it can't be found.
fn file_there(leaf: &gtk::Widget, link: &str) -> Option<Result<FileThere, String>> {
    let (path, line) = path_there(link)?;
    if path.starts_with("~/") || path.starts_with('/') {
        return Some(Ok(FileThere { path, line }));
    }
    let Some(dir) = far_directory(leaf) else {
        return Some(Err(gettext!(
            "The shell there hasn't said which directory it's in, so {path} can't be found",
            path
        )));
    };
    let path = Path::new(&dir).join(&path).to_string_lossy().into_owned();
    Some(Ok(FileThere { path, line }))
}

/// The path `link` names, as it was shown, and the line it names, when it
/// names a line of a file or a file a viewer shows.
fn path_there(link: &str) -> Option<(String, Option<u32>)> {
    let (path, line) = if link.starts_with("file:") {
        let (path, _) = glib::filename_from_uri(link).ok()?;
        (path.to_string_lossy().into_owned(), None)
    } else if link.contains("://") {
        return None;
    } else {
        crate::cli::file_and_line(link, |_| false)
    };
    (line.is_some() || viewer::is_viewable(Path::new(&path))).then_some((path, line))
}

/// Opens what `link` names, in the output of the terminal `leaf` whose
/// pane runs the connection `launch`, when that reaches another machine:
/// one whose source runs sh there, or that keeps the shell there. A file's
/// path there is fetched, opened on this computer or copied, as the
/// connection, its source or the profile says, or as asked. Says whether
/// it was such a link.
fn open_there(leaf: &gtk::Box, env: &Env, launch: Launch, link: &str) -> bool {
    let profile = env.shared.settings.borrow().profile.clone();
    let sh = crate::connection::remote_sh(&profile, &launch);
    if sh.is_none() && !is_far(leaf.upcast_ref()) {
        return false;
    }
    let there = match file_there(leaf.upcast_ref(), link) {
        Some(Ok(there)) => there,
        Some(Err(why)) => {
            (env.toast)(&why);
            return true;
        }
        None => return false,
    };
    let file = model::File::load(&profile).unwrap_or_default();
    let links = file.file_links_of(&launch).unwrap_or(env.shared.settings.borrow().connection_file_links);
    let far = Far { leaf: leaf.downgrade(), env: env.clone(), launch, sh, there, link: link.to_string() };
    match links {
        FileLinks::Ask => far.ask(&profile),
        links => far.act(links),
    }
    true
}

/// A file's path in a connection pane's output, on the machine it reaches,
/// with what it takes to do something with it.
#[derive(Clone)]
struct Far {
    leaf: glib::WeakRef<gtk::Box>,
    env: Env,
    launch: Launch,
    /// What runs sh there, which fetches the file.
    sh: Option<String>,
    there: FileThere,
    /// The link as it was shown.
    link: String,
}

impl Far {
    /// What it's called where it says where the file is.
    fn name(&self) -> &str {
        &self.launch.name
    }

    /// Asks what to do with the file, and whether to do that from now on
    /// for the connection, which `profile` keeps.
    fn ask(self, profile: &str) {
        let Some(leaf) = self.leaf.upgrade() else { return };
        let file = model::File::load(profile).unwrap_or_default();
        let kept_by = file.file_links_kept_by(&self.launch);
        let dialog = adw::AlertDialog::new(
            Some(&gettext!("Open a file from {name}?", name = self.name())),
            Some(&gettext!(
                "{path} is on the machine {name} reaches, not on this computer.",
                path = self.there.path,
                name = self.name(),
            )),
        );
        dialog.add_responses(&[
            ("cancel", &gettext("Cancel")),
            ("copy", &gettext("Copy Path")),
            ("here", &gettext("Open Here")),
        ]);
        if self.sh.is_some() {
            dialog.add_response("fetch", &gettext("Fetch a Copy"));
            dialog.set_response_appearance("fetch", adw::ResponseAppearance::Suggested);
            dialog.set_default_response(Some("fetch"));
        } else {
            dialog.set_default_response(Some("here"));
        }
        dialog.set_close_response("cancel");
        let remember = kept_by.as_ref().map(|kept_by| {
            let label = match kept_by {
                model::LinksKept::Saved(name) => gettext!("Always do this for {name}", name),
                // Translators: {title} is a source of connections.
                model::LinksKept::Source(title) => gettext!("Always do this for connections from {title}", title),
            };
            let check = gtk::CheckButton::builder().label(label).halign(gtk::Align::Center).build();
            dialog.set_extra_child(Some(&check));
            check
        });
        let profile = profile.to_string();
        dialog.connect_response(None, move |_, response| {
            let links = match response {
                "fetch" => FileLinks::Fetch,
                "here" => FileLinks::Here,
                "copy" => FileLinks::Copy,
                _ => return,
            };
            if remember.as_ref().is_some_and(|check| check.is_active()) {
                self.remember(&profile, links);
            }
            self.act(links);
        });
        dialog.present(Some(&leaf));
    }

    /// Keeps `links` as what's done for the connection's file links from
    /// now on, as `File::remember_file_links` says.
    fn remember(&self, profile: &str, links: FileLinks) {
        let mut file = match model::File::load(profile) {
            Ok(file) => file,
            Err(e) => return (self.env.toast)(&gettext!("Couldn't remember it: {error}", error = format!("{e:#}"))),
        };
        let Some(kept) = file.remember_file_links(&self.launch, links) else { return };
        if let Err(e) = file.save(profile) {
            return (self.env.toast)(&gettext!("Couldn't remember it: {error}", error = format!("{e:#}")));
        }
        let said = match kept {
            model::LinksKept::Saved(name) => {
                // Translators: From now on it's done every time {name}, a
                // connection, connects. Ctrl+E is a key.
                gettext!("Done for {name} from now on; Ctrl+E on it in a connection list changes it", name)
            }
            model::LinksKept::Source(title) => {
                gettext!(
                    // Translators: From now on it's done every time one of
                    // these connects. {title} is a source of connections, and
                    // Connection Sources… an item of the pane's menu.
                    "Done for connections from {title} from now on; Connection Sources…, in the pane's menu, changes it",
                    title
                )
            }
        };
        (self.env.toast)(&said);
    }

    /// Does `links` with the file.
    fn act(&self, links: FileLinks) {
        let Some(leaf) = self.leaf.upgrade() else { return };
        match links {
            FileLinks::Ask => {}
            FileLinks::Fetch => self.fetch(),
            FileLinks::Here => {
                let leaf = leaf.upcast_ref();
                if let Some((path, line)) = file_at_line_here(leaf, &self.link) {
                    (self.env.open_line)(leaf, &path, line);
                } else if let Some(path) = viewable_file_here(leaf, &self.link) {
                    (self.env.view_file)(leaf, &path);
                } else {
                    (self.env.toast)(&gettext!("There's no {path} on this computer", path = self.there.path));
                }
            }
            FileLinks::Copy => {
                leaf.clipboard().set_text(&self.there.path);
                (self.env.toast)(&gettext!("Copied {path}", path = self.there.path));
            }
        }
    }

    /// Copies the file here, through what runs sh there, and opens the
    /// copy, which can't be changed, in a viewer or at its line.
    fn fetch(&self) {
        let Some(sh) = self.sh.clone() else {
            let why =
                // Translators: sh is a command. {name} is a connection.
                gettext!("{name}'s source has no command that runs sh there, to fetch it with", name = self.name());
            return (self.env.toast)(&why);
        };
        // Said only when it's slow, as the copy opening says it's done.
        let fetched = Rc::new(Cell::new(false));
        glib::timeout_add_local_once(Duration::from_secs(1), {
            let (fetched, far) = (fetched.clone(), self.clone());
            move || {
                if !fetched.get() {
                    (far.env.toast)(&gettext!("Fetching {path} from {name}", path = far.there.path, name = far.name()));
                }
            }
        });
        let far = self.clone();
        glib::spawn_future_local(async move {
            let name = far.name().to_string();
            let taken = dropped::take(&name, &sh, vec![far.there.path.clone()]).await;
            fetched.set(true);
            let copies = match taken {
                Ok(copies) => copies,
                Err(why) => return (far.env.toast)(&why),
            };
            let (Some(copy), Some(leaf)) = (copies.into_iter().next(), far.leaf.upgrade()) else { return };
            {
                use std::os::unix::fs::PermissionsExt;
                let _ = std::fs::set_permissions(&copy, std::fs::Permissions::from_mode(0o400));
            }
            match far.there.line {
                Some(line) => (far.env.open_line)(leaf.upcast_ref(), &copy, line),
                None => (far.env.view_file)(leaf.upcast_ref(), &copy),
            }
        });
    }
}

fn open_uri(widget: &gtk::Widget, uri: &str) {
    let window = widget.root().and_downcast::<gtk::Window>();
    crate::launch::open_uri(uri, window.as_ref());
}

/// Header button showing how many of its workspace's variables the pane
/// sets, with a popover to change them (restarting the shell).
fn env_button(env: &Env, vars: &Rc<Vars>, leaf: &gtk::Box) -> gtk::MenuButton {
    let count = env.active_vars(vars).len();
    let content = adw::ButtonContent::builder().icon_name(crate::window::ENV_ICON).label(count.to_string()).build();
    let button = gtk::MenuButton::builder()
        .child(&content)
        .tooltip_text(gettext("The workspace's variables this terminal sets"))
        .css_classes(["flat", "pane-button", "pane-env"])
        .build();
    button.set_visible(!env.workspace_vars().is_empty() || count > 0);
    let popover = gtk::Popover::new();
    button.set_popover(Some(&popover));
    let env = env.clone();
    let vars = vars.clone();
    let leaf = leaf.downgrade();
    popover.connect_show(move |popover| {
        let Some(leaf) = leaf.upgrade() else { return };
        popover.set_child(Some(&env_popover(&env, &vars, &leaf, popover)));
    });
    button
}

fn env_popover(env: &Env, vars: &Rc<Vars>, leaf: &gtk::Box, popover: &gtk::Popover) -> gtk::Widget {
    let active = env.active_vars(vars);
    let list = gtk::ListBox::builder().css_classes(["boxed-list"]).selection_mode(gtk::SelectionMode::None).build();
    let mut checks = Vec::new();
    let available = env.workspace_vars();
    if available.is_empty() {
        list.append(
            &adw::ActionRow::builder()
                .title(gettext("No variables"))
                .subtitle(gettext("Add them in the workspace's settings"))
                .css_classes(["dim-label"])
                .build(),
        );
    }
    for (name, default, secret) in available {
        let check = gtk::CheckButton::builder().active(active.contains(&name)).valign(gtk::Align::Center).build();
        let said = match (secret, default) {
            // Translators: What a variable of the workspace is: its value is a
            // secret, and new terminals get it.
            (true, true) => gettext("secret, on by default"),
            // Translators: What a variable of the workspace is: its value is a
            // secret, and new terminals don't get it.
            (true, false) => gettext("secret, off by default"),
            // Translators: What a variable of the workspace is: new terminals
            // get it.
            (false, true) => gettext("on by default"),
            // Translators: What a variable of the workspace is: new terminals
            // don't get it.
            (false, false) => gettext("off by default"),
        };
        let row = adw::ActionRow::builder()
            .title(glib::markup_escape_text(&name))
            .subtitle(said)
            .activatable_widget(&check)
            .build();
        row.add_prefix(&check);
        list.append(&row);
        checks.push((name, check));
    }
    let dotenv =
        // Translators: Them are the variables ticked above. .env is a file's
        // name.
        adw::EntryRow::builder().title(gettext("Also write them to a .env file")).text(&*vars.dotenv.borrow()).build();
    let dotenv_list =
        gtk::ListBox::builder().css_classes(["boxed-list"]).selection_mode(gtk::SelectionMode::None).build();
    dotenv_list.append(&dotenv);
    let note = gtk::Label::builder()
        .label(gettext!(
            // Translators: {directory} is a directory, or "your home
            // directory". Use a colon before it if that would need another
            // form.
            "Optional. A relative path is inside {directory}, and only these variables' lines are replaced. \
             Applying restarts this terminal.",
            directory = env.dotenv_base(),
        ))
        .wrap(true)
        .xalign(0.0)
        .max_width_chars(36)
        .css_classes(["caption", "dim-label"])
        .build();
    let apply = gtk::Button::builder().label(gettext("Apply")).css_classes(["suggested-action"]).build();
    let env = env.clone();
    let vars = vars.clone();
    let leaf = leaf.downgrade();
    let popover = popover.downgrade();
    apply.connect_clicked(move |_| {
        let chosen: Vec<String> = checks.iter().filter(|(_, c)| c.is_active()).map(|(n, _)| n.clone()).collect();
        *vars.chosen.borrow_mut() = Some(chosen);
        *vars.dotenv.borrow_mut() = dotenv.text().trim().to_string();
        if let Some(popover) = popover.upgrade() {
            popover.popdown();
        }
        if let Some(leaf) = leaf.upgrade() {
            restart(leaf.upcast_ref(), &env, vars.clone(), None, None, false);
        }
    });
    let body = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(10)
        .margin_top(6)
        .margin_bottom(6)
        .margin_start(6)
        .margin_end(6)
        .width_request(300)
        .build();
    body.append(
        &gtk::Label::builder()
            .label(gettext("Variables for this terminal"))
            .xalign(0.0)
            .css_classes(["heading"])
            .build(),
    );
    body.append(&list);
    body.append(&dotenv_list);
    body.append(&note);
    body.append(&apply);
    body.upcast()
}

/// The row VTE's scrolling counts from, as `cursor_position` and
/// `text_range_format` count rows: the first it keeps, which moves on as
/// the scrollback drops its oldest and when `clear` empties it. VTE says
/// neither, so it's found by matching the text in sight with where it can
/// be: where it was, moved on by the rows written since, then each place
/// the screen's top can be, a screen above the cursor or less. `known` is
/// what was found last.
pub(crate) fn first_row(term: &vte::Terminal, known: &Cell<Option<(i64, i64)>>) -> Option<i64> {
    let adjustment = term.vadjustment()?;
    let (_, cursor) = term.cursor_position();
    let (rows, columns) = (term.row_count(), term.column_count());
    let shown_top = adjustment.value().floor() as i64;
    // The screen's top, from the first row kept.
    let screen_top = (adjustment.upper() - adjustment.page_size()).round() as i64;
    let shown = term.text_format(vte::Format::Text).unwrap_or_default();
    let shown = shown.trim_end();
    let text = |from: i64, rows: i64| {
        term.text_range_format(vte::Format::Text, from, 0, from + rows - 1, columns).0.unwrap_or_default()
    };
    // Scrolled up, it can show the top of another row or two in the room
    // that's left below its last.
    let fits = |start: i64| {
        let from = start + shown_top;
        from >= 0 && shown.starts_with(text(from, rows).trim_end()) && text(from, rows + 2).starts_with(shown)
    };
    let lowest = cursor - rows + 1 - screen_top;
    let likely = known.get().into_iter().flat_map(|(at, start)| [start + (cursor - at), start]);
    let found = likely.chain((0..rows).map(|k| lowest + k)).find(|start| fits(*start))?;
    known.set(Some((cursor, found)));
    Some(found)
}

/// Shows in `leaf`'s header, and its menu's switch, whether insulrd logs
/// its terminal's output and where to.
fn show_logged(leaf: &gtk::Widget, shell: &Shell, action: &gio::SimpleAction) {
    let logged = shell.logged.borrow().clone();
    action.set_state(&logged.is_some().to_variant());
    panes::show_tool(leaf, "log-button", logged.is_some());
    if let (Some(path), Some(button)) = (&logged, panes::tool(leaf, "log-button")) {
        button.set_tooltip_text(Some(&gettext!("Logging the output to {path}. Click to stop.", path = tilde(path))));
    }
}

/// `path` with `~` for the home directory.
fn tilde(path: &Path) -> String {
    match path.strip_prefix(glib::home_dir()) {
        Ok(rest) => format!("~/{}", rest.display()),
        Err(_) => path.display().to_string(),
    }
}

/// Has `gutter` draw, beside `term`, the time each row was written at as
/// `shell`'s stamps say, at the size of `term`'s text, and say the whole
/// date of the one under the pointer.
fn draw_gutter(gutter: &gtk::DrawingArea, term: &vte::Terminal, shell: &Rc<Shell>, settings: &Rc<RefCell<Settings>>) {
    // Where row `row` of what `term` shows starts, below its padding.
    let top_of = |term: &vte::Terminal| {
        #[allow(deprecated)]
        let padding = term.style_context().padding();
        f64::from(padding.top())
    };
    let family_of = |term: &vte::Terminal| {
        term.font().and_then(|font| font.family().map(|f| f.to_string())).unwrap_or_else(|| "monospace".into())
    };
    let (weak_term, weak_shell, settings) = (term.downgrade(), Rc::downgrade(shell), settings.clone());
    gutter.set_draw_func(move |area, cr, w, h| {
        let (Some(term), Some(shell)) = (weak_term.upgrade(), weak_shell.upgrade()) else { return };
        let stamps = shell.stamps.borrow();
        let Some(stamps) = stamps.as_ref() else { return };
        let (background, foreground, opacity) = {
            let settings = settings.borrow();
            let dark = adw::StyleManager::default().is_dark();
            let colors = settings.terminal_colors(dark);
            let opacity = match settings.terminal_background_image.trim().is_empty() {
                true => f64::from(settings.layout.opacity.clamp(MIN_OPACITY, 100)) / 100.0,
                false => 0.0,
            };
            (colors.background, colors.foreground, opacity)
        };
        let rgba = |s: &str| gdk::RGBA::parse(s).unwrap_or(gdk::RGBA::BLACK);
        let (background, foreground) = (rgba(&background), rgba(&foreground));
        cr.set_source_rgba(background.red().into(), background.green().into(), background.blue().into(), opacity);
        cr.rectangle(0.0, 0.0, f64::from(w), f64::from(h));
        let _ = cr.fill();
        let Some(adjustment) = term.vadjustment() else { return };
        let row_height = term.char_height() as f64;
        if row_height <= 0.0 {
            return;
        }
        // A little smaller than the terminal's text.
        cr.select_font_face(&family_of(&term), gtk::cairo::FontSlant::Normal, gtk::cairo::FontWeight::Normal);
        cr.set_font_size((row_height * 0.6).max(6.0));
        let Ok(extents) = cr.text_extents("00:00:00") else { return };
        let wanted = extents.x_advance().ceil() as i32 + 12;
        if area.content_width() != wanted {
            area.set_content_width(wanted);
        }
        // Nothing while the cursor is above every row noted, as on the
        // alternate screen, whose rows are its own.
        let (_, cursor) = term.cursor_position();
        if cursor < stamps.first {
            return;
        }
        let Some(start) = first_row(&term, &shell.first_row) else { return };
        let top = adjustment.value();
        let first = top.floor() as i64;
        let pad = top_of(&term);
        cr.set_source_rgba(foreground.red().into(), foreground.green().into(), foreground.blue().into(), 0.5);
        let mut last = None;
        for row in first..=first + term.row_count() {
            let Some(time) = stamps.at(row + start) else { continue };
            // Each time once, by the first row written then.
            if last == Some(time) {
                continue;
            }
            last = Some(time);
            let Ok(Ok(when)) = glib::DateTime::from_unix_local(time).map(|when| when.format("%H:%M:%S")) else {
                continue;
            };
            // On the row's baseline, as near as the font allows.
            let y = pad + (row as f64 - top + 1.0) * row_height - (row_height - extents.height()) / 2.0;
            cr.move_to(6.0, y);
            let _ = cr.show_text(&when);
        }
    });
    let (weak_term, weak_shell) = (term.downgrade(), Rc::downgrade(shell));
    gutter.connect_query_tooltip(move |_, _, y, _, tooltip| {
        let (Some(term), Some(shell)) = (weak_term.upgrade(), weak_shell.upgrade()) else { return false };
        let (Some(adjustment), row_height) = (term.vadjustment(), term.char_height() as f64) else { return false };
        if row_height <= 0.0 {
            return false;
        }
        let row = (adjustment.value() + (f64::from(y) - top_of(&term)) / row_height).floor() as i64;
        let start = first_row(&term, &shell.first_row).unwrap_or(0);
        let Some(time) = shell.stamps.borrow().as_ref().and_then(|stamps| stamps.at(row + start)) else { return false };
        let Ok(when) = glib::DateTime::from_unix_local(time) else { return false };
        // Translators: When a line was written, such as "Monday 28 December
        // 2026, 14:30:05". %A is the day of the week, %-d the day, %B the
        // month's name, %Y the year, and %H:%M:%S the time. They can go in
        // another order with other words between them, and %-m is the month's
        // number.
        let format = pgettext("a date and time", "%A %-d %B %Y, %H:%M:%S");
        tooltip.set_text(when.format(&format).ok().as_deref());
        true
    });
    // Drawn again as the terminal scrolls and its text changes size.
    if let Some(adjustment) = term.vadjustment() {
        adjustment.connect_value_changed(glib::clone!(
            #[weak]
            gutter,
            move |_| {
                if gutter.is_visible() {
                    gutter.queue_draw();
                }
            }
        ));
    }
    term.connect_char_size_changed(glib::clone!(
        #[weak]
        gutter,
        move |_, _, _| gutter.queue_draw()
    ));
}

pub fn copy(leaf: &gtk::Widget) -> bool {
    panes::find::<vte::Terminal>(leaf).map(|t| copy_selection(&t, vte::Format::Text)).is_some()
}

pub fn paste(leaf: &gtk::Widget) -> bool {
    let Some(term) = panes::find::<vte::Terminal>(leaf) else { return false };
    match parts_of(&term) {
        Some(parts) => paste::paste(&term, &parts.env.shared.settings, false),
        None => term.paste_clipboard(),
    }
    true
}

pub fn zoom(leaf: &gtk::Widget, factor: Option<f64>) -> bool {
    let Some(term) = panes::find::<vte::Terminal>(leaf) else { return false };
    term.set_font_scale(factor.map_or(1.0, |f| (term.font_scale() * f).clamp(MIN_ZOOM, MAX_ZOOM)));
    true
}

/// How long the line where output began out of sight stays once its pane
/// is shown again, before it fades.
const LAST_READ_FOR: Duration = Duration::from_secs(5);
const LAST_READ_FADES: Duration = Duration::from_millis(700);

/// Over `backdrop`, `term`'s, a thin line across the row where output
/// began while its pane was out of sight, saying since when, once the pane
/// is shown again: it holds a few seconds, then fades. Not where that row
/// is out of view, nor once the terminal has been cleared or has gone to
/// another screen.
fn last_read(backdrop: &gtk::Overlay, term: &vte::Terminal, parts: &Rc<Parts>) {
    let Some(leaf) = parts.leaf() else { return };
    let line = gtk::Box::builder().spacing(6).can_target(false).visible(false).css_classes(["last-read"]).build();
    line.append(&gtk::Separator::builder().hexpand(true).valign(gtk::Align::Center).build());
    let said = gtk::Label::builder().css_classes(["caption"]).build();
    line.append(&said);
    line.append(&gtk::Separator::builder().hexpand(true).valign(gtk::Align::Center).build());
    backdrop.add_overlay(&line);
    // The row it marks, from the first kept, while it shows.
    let at: Rc<Cell<Option<i64>>> = Rc::default();
    let (weak_term, weak_shell, placed) = (term.downgrade(), Rc::downgrade(&parts.shell), at.clone());
    backdrop.connect_get_child_position(move |backdrop, child| {
        if !child.has_css_class("last-read") {
            return None;
        }
        let (term, shell, row) = (weak_term.upgrade()?, weak_shell.upgrade()?, placed.get()?);
        let y = row_top(&term, &shell, row, backdrop)?;
        let (_, height, ..) = child.measure(gtk::Orientation::Vertical, backdrop.width());
        // Centered on the row's top edge, but in the terminal, or out of
        // sight above.
        let y = match (0.0..f64::from(backdrop.height())).contains(&y) {
            true => (y as i32 - height / 2).max(0),
            false => -height - 10,
        };
        Some(gdk::Rectangle::new(0, y, backdrop.width(), height))
    });
    // Drawn again where it goes as the terminal scrolls.
    if let Some(adjustment) = term.vadjustment() {
        let (backdrop, line) = (backdrop.downgrade(), line.downgrade());
        adjustment.connect_value_changed(move |_| {
            if let (Some(backdrop), Some(line)) = (backdrop.upgrade(), line.upgrade())
                && line.is_visible()
            {
                backdrop.queue_allocate();
            }
        });
    }
    // Going out of sight starts it afresh.
    let shell = Rc::downgrade(&parts.shell);
    leaf.connect_unmap(move |_| {
        if let Some(shell) = shell.upgrade() {
            shell.resumed.set(None);
        }
    });
    let (weak_term, shell, backdrop, line) =
        (term.downgrade(), Rc::downgrade(&parts.shell), backdrop.downgrade(), line.downgrade());
    panes::on_shown_again(leaf.upcast_ref(), move || {
        let (Some(term), Some(shell), Some(backdrop), Some(line)) =
            (weak_term.upgrade(), shell.upgrade(), backdrop.upgrade(), line.upgrade())
        else {
            return;
        };
        let Some((row, time)) = shell.resumed.take() else { return };
        // Cleared, reset, or on the alternate screen since; or all it shows
        // is new, as in a terminal that showed nothing before.
        let (_, cursor) = term.cursor_position();
        if cursor < row || first_row(&term, &shell.first_row).is_none_or(|first| row <= first) {
            return;
        }
        let Ok(Ok(when)) = glib::DateTime::from_unix_local(time).map(|when| when.format("%H:%M")) else { return };
        // Translators: Over the output that came since the terminal was last
        // looked at. {time} is a time of day.
        said.set_label(&gettext!("new since {time}", time = when));
        at.set(Some(row));
        line.remove_css_class("fading");
        line.set_visible(true);
        backdrop.queue_allocate();
        let (line, at) = (line.downgrade(), at.clone());
        glib::timeout_add_local_once(LAST_READ_FOR, move || {
            let Some(line) = line.upgrade() else { return };
            line.add_css_class("fading");
            let line = line.downgrade();
            glib::timeout_add_local_once(LAST_READ_FADES, move || {
                if let Some(line) = line.upgrade().filter(|line| line.has_css_class("fading")) {
                    line.set_visible(false);
                    at.set(None);
                }
            });
        });
    });
}

/// Where the top of row `row` of `term`, counted as its cursor's row is,
/// is in `within`, while the terminal keeps it.
fn row_top(term: &vte::Terminal, shell: &Shell, row: i64, within: &impl IsA<gtk::Widget>) -> Option<f64> {
    let adjustment = term.vadjustment()?;
    let row_height = term.char_height() as f64;
    if row_height <= 0.0 {
        return None;
    }
    let start = first_row(term, &shell.first_row)?;
    // Inside the terminal's padding already.
    let origin = term.compute_point(within, &gtk::graphene::Point::new(0.0, 0.0))?;
    Some(f64::from(origin.y()) + (row as f64 - start as f64 - adjustment.value()) * row_height)
}

#[cfg(test)]
mod tests {
    use super::{Settings, Target, Written, custom_target, legible, opens_at_once, without_middle};
    use crate::settings::CustomLink;

    #[test]
    fn matches_in_long_output_are_counted_as_a_letter_is_typed() {
        let count = |text: &str, pattern: &str, caseless| count(text, pattern, caseless, Duration::from_secs(5));
        let text = "a line that has the letter o in it twice, and then goes on\n".repeat(50_000);
        assert_eq!(count(&text, "t", true), Some(400_000));
        assert_eq!(count(&text, "ON$", true), Some(50_000));
        assert_eq!(count(&text, "ON$", false), Some(0));
        assert_eq!(count("one\ntwo", "[", false), None);
        // on one line too, which would take minutes
        let line = text.replace('\n', " ");
        assert_eq!(count(&line, "t", true), Some(400_000));
        assert_eq!(count(&line, r"\bon\b", true), Some(50_000));
        // what isn't ASCII is text all the same
        assert_eq!(count("Été, ÉTÉ\nete", "été", true), Some(2));
        assert_eq!(count("été", "^...$", false), Some(1));
        // and there's an end to it
        assert_eq!(super::count(&line, "t", true, Duration::ZERO), None);
    }

    #[test]
    fn an_address_shows_as_it_is() {
        assert_eq!(legible("zotero://select/items/1_AB?x=%20y"), "zotero://select/items/1_AB?x=%20y");
        // nothing in it hides, turns the rest around, passes for something
        // else or breaks the line
        assert_eq!(legible("file:///a\u{202E}gpj.exe"), "file:///a%E2%80%AEgpj.exe");
        assert_eq!(legible("ssh://b\u{0430}nk\u{200B}/ a\n<b>"), "ssh://b%D0%B0nk%E2%80%8B/%20a%0A<b>");
        // and a long one keeps how it starts and ends
        assert_eq!(without_middle(&"a".repeat(400)), "a".repeat(400));
        let long = format!("evil:{}.end", "x".repeat(5000));
        let shown = without_middle(&long);
        assert!(shown.starts_with("evil:xxx") && shown.ends_with("xxx.end"), "{shown}");
        assert!(shown.contains("\n… 4609 more characters …\n") && shown.len() < 450, "{shown}");
    }

    #[test]
    fn only_web_pages_and_mail_open_without_asking() {
        for at_once in ["https://insulr.dev", "HTTP://insulr.dev", "mailto:a@example.com"] {
            assert!(opens_at_once(at_once), "{at_once}");
        }
        for asks in ["file:///tmp/a.zip", "ssh://box", "zotero://x", "javascript:x", "httpsx://a", "src/main.rs"] {
            assert!(!opens_at_once(asks), "{asks}");
        }
    }

    #[test]
    fn a_custom_links_own_scheme_is_the_preferences() {
        let link = |command: &str| CustomLink { pattern: r"(\w+)-(\S+)".into(), command: command.into() };
        let settings = Settings {
            custom_links: vec![link("zotero://select/$2"), link("$1:$2"), link("xdg-open $2")],
            ..Settings::default()
        };
        let target = |i| match custom_target(&settings, i, "evil-x").unwrap() {
            Target::Uri(uri, chosen) => (uri, Some(chosen)),
            Target::Command(command, _) => (command, None),
        };
        assert_eq!(target(0), ("zotero://select/x".to_string(), Some(true)));
        assert_eq!(target(1), ("evil:x".to_string(), Some(false)));
        assert_eq!(target(2), ("xdg-open $2".to_string(), None));
    }

    #[test]
    fn the_same_text_drawn_again_isnt_new() {
        let seen = Written::new("$ make\none two three four\n$ ", (24, 80));
        let still = |text: &str, size| Written::new(text, size).is_still(&seen);
        assert!(still("$ make\none two three four\n$ ", (24, 80)));
        // Blank lines and spaces are nothing to read.
        assert!(still("\n$ make\none  two three four\n\n$", (24, 80)));
        assert!(!still("$ make\none two three four\n$ make\n", (24, 80)));
        assert!(!still("$ make\none two three five\n$ ", (24, 80)));
        assert!(!still("three four\n$ ", (24, 80)));
        // For another width its lines are wrapped elsewhere, and a screen
        // with fewer rows has only the last of them, or one with more, some
        // from above.
        assert!(still("$ make\none two \nthree four\n$ ", (24, 10)));
        assert!(still("three four\n$ ", (2, 10)));
        assert!(still("$ ls\n$ make\none two three four\n$ ", (50, 80)));
        assert!(!still("three four\n$ make\n", (2, 10)));
        assert!(!still("", (2, 10)));
        // A new terminal's first words are new at any size.
        assert!(!seen.is_still(&Written::default()));
    }

    #[test]
    fn a_full_screen_programs_background_is_found() {
        let row = |text: &str| format!("<span style=\"background-color:#1E1E2E\">{text}</span>");
        // As Neovim's screen is: text and the ends of its buffer on its
        // own background, its status line on another, and a command line
        // it cleared.
        let mut rows: Vec<String> = vec![row("fn main() {"), row("    println!(&quot;hi&quot;);"), row("}")];
        rows.extend(std::iter::repeat_n(row("~"), 6));
        rows.push("<span style=\"background-color:#45475A\"><font color=\"#CDD6F4\">main.rs</font></span>".into());
        rows.push(String::new());
        let screen = format!("<pre>{}\n</pre>", rows.join("\n"));
        assert_eq!(super::program_background(&screen).as_deref(), Some("#1e1e2e"));
        // A shell's prompt under output, some of it colored.
        let shell = format!("<pre>{}\nls\n<b>src</b>  target\n$ \n</pre>", row("warning"));
        assert_eq!(super::program_background(&shell), None);
        // A bar of another color along the bottom, such as tmux's.
        let mut tmux = rows[..9].to_vec();
        tmux.push("<span style=\"background-color:#00C000\">[0] 0:nvim*</span>".into());
        assert_eq!(super::program_background(&format!("<pre>{}\n</pre>", tmux.join("\n"))), None);
        // One colored line on a screen that's otherwise clear.
        let lone = format!("<pre>{}{}\n</pre>", row("error"), "\n".repeat(20));
        assert_eq!(super::program_background(&lone), None);
        assert_eq!(super::program_background("<pre></pre>"), None);
    }

    use super::*;

    #[test]
    fn paths_there_are_read_as_they_are_shown() {
        let path = path_there;
        assert_eq!(path("main.rs:2"), Some(("main.rs".into(), Some(2))));
        assert_eq!(path("src/lib.rs:10:4"), Some(("src/lib.rs".into(), Some(10))));
        assert_eq!(path("~/notes.md"), Some(("~/notes.md".into(), None)));
        assert_eq!(path("file:///srv/shot.png"), Some(("/srv/shot.png".into(), None)));
        assert_eq!(path("https://example.com/shot.png"), None);
        // no line, and nothing a viewer shows
        assert_eq!(path("Cargo.toml"), None);
    }

    #[test]
    fn rows_are_stamped_as_the_cursor_reaches_them() {
        let mut stamps = Stamps { first: 10, times: VecDeque::new() };
        assert_eq!(stamps.at(10), None);
        stamps.reach(10, 100);
        stamps.reach(12, 105);
        assert_eq!([9, 10, 11, 12, 13].map(|row| stamps.at(row)), [None, Some(100), Some(105), Some(105), None]);
        // Going back up, as on the alternate screen, changes nothing.
        stamps.reach(3, 110);
        stamps.reach(11, 110);
        assert_eq!(stamps.at(11), Some(105));
        // A jump past all that's kept starts afresh there.
        let far = 12 + STAMPS_KEPT as i64 + 5;
        stamps.reach(far, 120);
        assert_eq!((stamps.at(12), stamps.at(far)), (None, Some(120)));
        assert!(stamps.times.len() <= STAMPS_KEPT);
    }

    #[test]
    fn a_line_of_several_commands_is_named_by_the_line() {
        let (_, said) = super::finished_words(Some("sleep"), Some("sleep 12; ls /nonexistent"), Some(2));
        assert_eq!(said, "Failed with exit status 2: sleep 12; ls /nonexistent");
        let (_, said) = super::finished_words(Some("make"), Some("make -j8"), Some(2));
        assert_eq!(said, "make failed (exit status 2)");
        let (_, said) = super::finished_words(Some("cargo"), Some("cargo build && cargo test"), Some(0));
        assert_eq!(said, "Finished: cargo build && cargo test");
        let (_, said) = super::finished_words(None, None, None);
        assert_eq!(said, "A command finished");
    }

    #[test]
    fn the_pane_type_is_kept_with_its_program() {
        let meta = |pane_type: Option<&str>| {
            let program = Program {
                kind: Kind::Terminal,
                label: "Git".into(),
                words: vec!["lazygit".into()],
                hold: false,
                launch: None,
                file: None,
                pane_type: pane_type.map(String::from),
                reconnects: None,
            };
            serde_json::to_string(&program).unwrap()
        };
        let kept = |meta: &str| serde_json::from_str::<Program>(meta).unwrap().pane_type;
        assert_eq!(kept(&meta(Some("Git"))).as_deref(), Some("Git"));
        // The same command, in a pane of no type.
        assert!(!meta(None).contains("pane_type"));
        assert_eq!(kept(&meta(None)), None);
    }

    #[test]
    fn a_terminal_is_busy_with_the_program_it_was_opened_for() {
        let words = |line: &str| line.split(' ').map(String::from).collect::<Vec<_>>();
        let mut child = std::process::Command::new("sleep").arg("30").spawn().unwrap();
        let pid = child.id() as i32;
        // Until it has started, its command line is this test's, or empty.
        while super::command_line(pid).first().is_none_or(|word| word != "sleep") {
            std::thread::yield_now();
        }
        let opened_for = |line: &str| super::opened_program(pid, &words(line));
        assert_eq!(opened_for("/usr/bin/sleep 30").as_deref(), Some("sleep"));
        // A script that has become another program.
        assert_eq!(opened_for("./serve").as_deref(), Some("sleep"));
        // A shell only waits for what's typed.
        assert_eq!(opened_for("bash -l"), None);
        child.kill().unwrap();
        child.wait().unwrap();
        assert_eq!(opened_for("/usr/bin/sleep 30"), None);
    }
}
