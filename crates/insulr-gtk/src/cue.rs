//! The marks for the state of a pane, and the tallies of them on tabs,
//! workspaces and the queue's bell: one mark, the same everywhere, that
//! draws itself. An idle agent is a thin ring, a working one a faint ring
//! with a turning arc, and progress a program reports (OSC 9;4) the same
//! ring with an arc that fills clockwise from the top. An agent that needs
//! you is an amber plate with a glyph for what it waits for, one that
//! failed a cross, one done a tick, and new output out of sight lines of
//! text with a dot in the accent color on their corner, as an app's icon
//! has for something unread. A change between them animates once, as
//! GTK's animations allow, and then holds still.
//!
//! The colors are those of the window the mark is in: the states' own,
//! which a profile can choose (`--agent-*`), read from a probe the window
//! keeps (see `add_probe`), and the text's for the rest.

use std::cell::{Cell, RefCell};
use std::f64::consts::PI;
use std::time::Duration;

use gtk::prelude::*;
use gtk::subclass::prelude::*;
use gtk::{gdk, glib, graphene, pango};

use insulr_core::agents::{self, AgentState};

use crate::data::Key;
use crate::i18n::{self, gettext, ngettext, pgettext};

/// What an agent that needs you waits for, which its plate's glyph says.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Need {
    Permission,
    Question,
    /// A sign-in, or a password a program asks for.
    Auth,
    /// It didn't say.
    Other,
}

impl Need {
    /// What `state`, a blocked agent's or a hidden line's, waits for.
    pub fn of(state: &AgentState) -> Need {
        if crate::agents::is_hidden_input(state) {
            return Need::Auth;
        }
        match state.waiting_for.as_deref() {
            Some("permission") => Need::Permission,
            Some("question") => Need::Question,
            Some("auth") => Need::Auth,
            _ => Need::Other,
        }
    }
}

/// How the progress a program reports goes, which colors its arc.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tone {
    Going,
    Paused,
    Failed,
}

/// The state a mark shows.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Cue {
    Idle,
    Working,
    /// How far a program says it is, from 0 to 1, when it says.
    Progress(Option<f64>, Tone),
    Blocked(Need),
    Error,
    Done,
    New,
}

/// The states a tally counts, the one that most needs a person first.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Kind {
    Blocked,
    Error,
    Done,
    New,
    Working,
    Progress,
    Idle,
}

impl Kind {
    pub const ALL: [Kind; 7] =
        [Kind::Blocked, Kind::Error, Kind::Done, Kind::New, Kind::Working, Kind::Progress, Kind::Idle];

    /// What a pane in it is, in a word or two.
    pub fn words(self) -> String {
        match self {
            Kind::Blocked => pgettext("a pane", "needs you"),
            Kind::Error => pgettext("a pane", "failed"),
            Kind::Done => pgettext("a pane", "done"),
            Kind::New => pgettext("a pane", "new output"),
            Kind::Working => pgettext("a pane", "working"),
            Kind::Progress => pgettext("a pane", "reports progress"),
            Kind::Idle => pgettext("a pane", "idle"),
        }
    }

    /// That `n` panes are in it, as a list of such counts says it.
    pub fn counted(self, n: usize) -> String {
        match self {
            // Translators: How many panes need you, as in "1 needs you, 2
            // done".
            Kind::Blocked => ngettext!("{n} needs you", "{n} need you", n),
            // Translators: How many panes failed, as in "1 needs you, 2
            // failed".
            Kind::Error => ngettext!("{n} failed", "{n} failed", n),
            // Translators: How many panes are done, as in "1 needs you, 2
            // done".
            Kind::Done => ngettext!("{n} done", "{n} done", n),
            // Translators: How many panes have new output, as in "1 needs you,
            // 2 new output".
            Kind::New => ngettext!("{n} new output", "{n} new output", n),
            // Translators: How many panes are at work, as in "1 needs you, 2
            // working".
            Kind::Working => ngettext!("{n} working", "{n} working", n),
            // Translators: How many panes report progress, as in "1 needs you,
            // 2 report progress".
            Kind::Progress => ngettext!("{n} reports progress", "{n} report progress", n),
            // Translators: How many panes have an agent that does nothing, as
            // in "1 needs you, 2 idle".
            Kind::Idle => ngettext!("{n} idle", "{n} idle", n),
        }
    }
}

impl Cue {
    pub fn kind(self) -> Kind {
        match self {
            Cue::Blocked(_) => Kind::Blocked,
            Cue::Error => Kind::Error,
            Cue::Done => Kind::Done,
            Cue::New => Kind::New,
            Cue::Working => Kind::Working,
            Cue::Progress(..) => Kind::Progress,
            Cue::Idle => Kind::Idle,
        }
    }

    /// What an agent in `state` shows, as it was shown (see
    /// `agents::shown`).
    pub fn of_agent(state: &AgentState) -> Cue {
        match state.state.as_str() {
            agents::BLOCKED => Cue::Blocked(Need::of(state)),
            agents::ERROR => Cue::Error,
            agents::DONE => Cue::Done,
            agents::WORKING => Cue::Working,
            _ => Cue::Idle,
        }
    }

    /// What `progress` shows.
    pub fn of_progress(progress: &crate::panes::Progress) -> Cue {
        let tone = match progress.state {
            crate::panes::ProgressState::Going => Tone::Going,
            crate::panes::ProgressState::Paused => Tone::Paused,
            crate::panes::ProgressState::Failed => Tone::Failed,
        };
        Cue::Progress(progress.fraction, tone)
    }

    /// The CSS class a widget showing it has.
    pub fn class(self) -> &'static str {
        match self.kind() {
            Kind::Blocked => "cue-blocked",
            Kind::Error => "cue-error",
            Kind::Done => "cue-done",
            Kind::New => "cue-new",
            Kind::Working => "cue-working",
            Kind::Progress => "cue-progress",
            Kind::Idle => "cue-idle",
        }
    }

    /// What it says to a screen reader, and under the pointer where nothing
    /// says more.
    pub fn words(self) -> String {
        match self {
            // Translators: What a pane does, or the agent in it.
            Cue::Blocked(Need::Permission) => gettext("needs your permission"),
            // Translators: What a pane does, or the agent in it.
            Cue::Blocked(Need::Question) => gettext("has a question"),
            // Translators: What a pane does, or the agent in it.
            Cue::Blocked(Need::Auth) => gettext("needs you to sign in"),
            // Translators: How far the program in a pane is.
            Cue::Progress(Some(fraction), _) => gettext!("{percent}% done", percent = (fraction * 100.0).round()),
            other => other.kind().words(),
        }
    }

    /// One of several panes that's in it, as a sentence about them all says
    /// it.
    pub fn one(self) -> String {
        match self {
            Cue::Blocked(Need::Permission) => pgettext("a pane", "one that needs your permission"),
            Cue::Blocked(Need::Question) => pgettext("a pane", "one that has a question"),
            Cue::Blocked(Need::Auth) => pgettext("a pane", "one that needs you to sign in"),
            Cue::Progress(Some(fraction), _) => {
                // Translators: One is a pane, in "Maximized, hiding 2 other
                // panes in this tab, one that's 40% done."
                gettext!("one that's {percent}% done", percent = (fraction * 100.0).round())
            }
            other => match other.kind() {
                Kind::Blocked => pgettext("a pane", "one that needs you"),
                Kind::Error => pgettext("a pane", "one that failed"),
                Kind::Done => pgettext("a pane", "one that's done"),
                Kind::New => pgettext("a pane", "one with new output"),
                Kind::Working => pgettext("a pane", "one that's working"),
                Kind::Progress => pgettext("a pane", "one that reports progress"),
                Kind::Idle => pgettext("a pane", "one that's idle"),
            },
        }
    }
}

/// On a pane: the mark the storybook gives it in place of what its agent
/// and program say (see `window::storybook`).
const CANNED: Key<Option<Cue>> = Key::new("insulr-cue-canned");

/// Has the pane `leaf` show `cue` whatever its agent says, for the storybook.
pub fn set_canned(leaf: &gtk::Widget, cue: Option<Cue>) {
    CANNED.set(leaf, cue);
}

/// What the pane `leaf` shows: what its agent says it's doing, as its
/// profile's preferences show it, else with `new` its output out of sight,
/// else the progress its program reports.
pub fn of_pane(leaf: &gtk::Widget, new: bool) -> Option<Cue> {
    if let Some(canned) = CANNED.get(leaf) {
        return canned.filter(|cue| new || *cue != Cue::New);
    }
    let agent = crate::agents::shown_of(leaf).map(|state| Cue::of_agent(&state));
    let progress = crate::panes::progress(leaf).map(|p| Cue::of_progress(&p));
    match agent {
        Some(cue @ (Cue::Blocked(_) | Cue::Error | Cue::Done)) => Some(cue),
        _ if new && crate::panes::is_unseen(leaf) => Some(Cue::New),
        Some(Cue::Working) => Some(Cue::Working),
        agent => progress.or(agent),
    }
}

/// Since when the agent in the pane `leaf` has waited for you, in seconds
/// since 1970, while it does.
pub fn waiting_since(leaf: &gtk::Widget) -> Option<u64> {
    if let Some(canned) = CANNED.get(leaf) {
        let waits = matches!(canned, Some(Cue::Blocked(_)));
        return CANNED_SINCE.get(leaf).filter(|_| waits);
    }
    crate::agents::shown_of(leaf).filter(|state| state.state == agents::BLOCKED).map(|state| state.since)
}

/// On a pane: since when the storybook has its canned agent wait.
const CANNED_SINCE: Key<u64> = Key::new("insulr-cue-canned-since");

/// Has the storybook's pane `leaf` have waited since `since`.
pub fn set_canned_since(leaf: &gtk::Widget, since: u64) {
    CANNED_SINCE.set(leaf, since);
}

/// How many panes are in each state, of a tab, a workspace or the queue,
/// with since when the one that has waited longest for you has, and how
/// far the least far of those reporting progress is.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Summary {
    counts: [usize; 7],
    /// What the one that has waited longest waits for, and since when.
    pub waiting: Option<(Need, u64)>,
    /// The least far, of those that say.
    pub progress: Option<(Option<f64>, Tone)>,
}

impl Summary {
    /// The panes in `leaves`, each in the state it shows, with `new` their
    /// output out of sight.
    pub fn of(leaves: &[gtk::Widget], new: bool) -> Summary {
        let mut summary = Summary::default();
        for leaf in leaves {
            if let Some(cue) = of_pane(leaf, new) {
                summary.add(cue, waiting_since(leaf));
            }
        }
        summary
    }

    /// Counts a pane showing `cue`, which has waited since `since` if it
    /// needs you.
    pub fn add(&mut self, cue: Cue, since: Option<u64>) {
        self.counts[cue.kind() as usize] += 1;
        match cue {
            Cue::Blocked(need) => {
                let since = since.unwrap_or(u64::MAX);
                if self.waiting.is_none_or(|(_, longest)| since < longest) {
                    self.waiting = Some((need, since));
                }
            }
            Cue::Progress(fraction, tone) => {
                let least = match (self.progress, fraction) {
                    (None, _) => Some((fraction, tone)),
                    (Some((Some(was), _)), Some(now)) if now < was => Some((fraction, tone)),
                    (Some((Some(_), _)), None) => Some((None, tone)),
                    (kept, _) => kept,
                };
                let was = self.progress.map_or(tone, |(_, was)| was);
                self.progress = least.map(|(f, t)| (f, worse(worse(t, tone), was)));
            }
            _ => {}
        }
    }

    /// Counts `n` panes in `kind` more, with nothing else said of them.
    pub fn add_many(&mut self, kind: Kind, n: usize) {
        self.counts[kind as usize] += n;
    }

    /// How many panes are in `kind`.
    pub fn count(&self, kind: Kind) -> usize {
        self.counts[kind as usize]
    }

    /// How many are in a state but idle.
    pub fn busy(&self) -> usize {
        Kind::ALL.iter().filter(|k| **k != Kind::Idle).map(|k| self.count(*k)).sum()
    }

    /// The mark for `kind`, as the panes in it show it.
    pub fn cue(&self, kind: Kind) -> Cue {
        match kind {
            Kind::Blocked => Cue::Blocked(self.waiting.map_or(Need::Other, |(need, _)| need)),
            Kind::Error => Cue::Error,
            Kind::Done => Cue::Done,
            Kind::New => Cue::New,
            Kind::Working => Cue::Working,
            Kind::Progress => {
                let (fraction, tone) = self.progress.unwrap_or((None, Tone::Going));
                Cue::Progress(fraction, tone)
            }
            Kind::Idle => Cue::Idle,
        }
    }

    /// The state of those that most needs a person, idle left out.
    pub fn most_urgent(&self) -> Option<Cue> {
        Kind::ALL.into_iter().find(|kind| *kind != Kind::Idle && self.count(*kind) > 0).map(|kind| self.cue(kind))
    }

    /// Each state with how many are in it, as words: "1 needs you, 2 done".
    pub fn describe(&self, idle: bool) -> String {
        let counted: Vec<String> = Kind::ALL
            .into_iter()
            .filter(|kind| idle || *kind != Kind::Idle)
            .filter_map(|kind| match self.count(kind) {
                0 => None,
                n => Some(kind.counted(n)),
            })
            .collect();
        i18n::list(&counted)
    }
}

/// The worse of two progresses' tones.
fn worse(a: Tone, b: Tone) -> Tone {
    match (a, b) {
        (Tone::Failed, _) | (_, Tone::Failed) => Tone::Failed,
        (Tone::Paused, _) | (_, Tone::Paused) => Tone::Paused,
        _ => Tone::Going,
    }
}

/// One mark of a tally, with how many panes are in its state and what
/// follows that.
#[derive(Debug, Clone, PartialEq)]
pub struct Item {
    pub cue: Cue,
    pub count: Option<usize>,
    /// How long the one that has waited longest has, or how far progress
    /// is: on the first mark only.
    pub figure: Option<String>,
}

/// The most marks a tally shows when it folds the rest into a "+N", which
/// it does only for more than one more: a pill never stands for a single
/// state.
pub const SHOWN: usize = 2;

/// Where a tally is, which decides what it shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Style {
    /// On a row of a list, whose name says new output with a tag of its
    /// own (see `new_tag`): a count only after a mark more than one pane
    /// shows.
    Row,
    /// Beside the bell, with no rows round it: new output too, and a count
    /// after every mark.
    Bell,
    /// Down a strip's gutter: new output too, as a count.
    Gutter,
}

/// What a tally of `summary` shows at `now`, as `style` says: its marks,
/// most urgent first, each with how many panes are in its state, and how
/// many panes are in the states it leaves out. Idle agents aren't counted.
pub fn items(summary: &Summary, style: Style, now: u64) -> (Vec<Item>, usize) {
    let kinds: Vec<Kind> = Kind::ALL
        .into_iter()
        .filter(|kind| *kind != Kind::Idle && (style != Style::Row || *kind != Kind::New))
        .filter(|kind| summary.count(*kind) > 0)
        .collect();
    let shown_count = if kinds.len() > SHOWN + 1 { SHOWN } else { kinds.len() };
    let every_count = style == Style::Bell;
    let shown: Vec<Item> = kinds
        .iter()
        .take(shown_count)
        .enumerate()
        .map(|(i, &kind)| {
            let n = summary.count(kind);
            let figure = match (i, kind) {
                (0, Kind::Blocked) => summary
                    .waiting
                    .and_then(|(_, since)| long_wait(since, now))
                    .map(|since| crate::queue::age(since, now)),
                (0, Kind::Progress) => {
                    summary.progress.and_then(|(fraction, _)| fraction).map(|f| i18n::percent((f * 100.0).round(), 0))
                }
                _ => None,
            };
            Item { cue: summary.cue(kind), count: (every_count || n > 1).then_some(n), figure }
        })
        .collect();
    let more = kinds.iter().skip(shown_count).map(|kind| summary.count(*kind)).sum();
    (shown, more)
}

/// How long a wait is before its age shows, in seconds.
pub const SHOWN_AFTER: u64 = 60;

/// `since`, while a wait from it has gone on long enough to say so.
pub fn long_wait(since: u64, now: u64) -> Option<u64> {
    (since != u64::MAX && now.saturating_sub(since) >= SHOWN_AFTER).then_some(since)
}

/// The colors marks are drawn in, as the window they're in has them.
#[derive(Debug, Clone, Copy)]
pub struct Palette {
    /// A blocked agent's plate, and its glyph's ink.
    pub blocked: gdk::RGBA,
    pub ink: gdk::RGBA,
    pub error: gdk::RGBA,
    pub done: gdk::RGBA,
    /// Progress, paused progress.
    pub accent: gdk::RGBA,
    pub warning: gdk::RGBA,
}

/// On a window: the widgets whose colors are those of the states.
const PROBE: Key<glib::WeakRef<gtk::Box>> = Key::new("insulr-cue-probe");
const PROBED: [&str; 5] = ["blocked", "error", "done", "accent", "warning"];

/// Puts in `parent`, a box in a window, the widgets that marks in that
/// window read their colors from: they take none of its room.
pub fn add_probe(parent: &gtk::Box) {
    let probe = gtk::Box::builder().css_classes(["cue-probe"]).can_target(false).build();
    for class in PROBED {
        probe.append(&gtk::Box::builder().css_classes([class]).build());
    }
    parent.append(&probe);
    let weak = probe.downgrade();
    probe.connect_realize(move |probe| {
        if let Some(root) = probe.root() {
            PROBE.set(&root, weak.clone());
        }
    });
}

impl Palette {
    /// The colors of the window `widget` is in.
    pub fn of(widget: &impl IsA<gtk::Widget>) -> Palette {
        let probe = widget.as_ref().root().and_then(|root| PROBE.get(&root).and_then(|kept| kept.upgrade()));
        let read: Vec<gdk::RGBA> = match &probe {
            Some(probe) => {
                std::iter::successors(probe.first_child(), |c| c.next_sibling()).map(|c| c.color()).collect()
            }
            None => Vec::new(),
        };
        let color = |i: usize, fallback: &str| read.get(i).copied().unwrap_or_else(|| rgba(fallback));
        let blocked = color(0, "#e5a50a");
        Palette {
            blocked,
            ink: ink_on(blocked),
            error: color(1, "#e01b24"),
            done: color(2, "#3584e4"),
            accent: color(3, "#3584e4"),
            warning: color(4, "#e5a50a"),
        }
    }
}

fn rgba(color: &str) -> gdk::RGBA {
    gdk::RGBA::parse(color).unwrap_or(gdk::RGBA::BLACK)
}

/// What a glyph on `fill` is drawn in, to read on it: dark, as on the
/// amber plate in light and dark styles alike, but on a color chosen too
/// dark for it.
fn ink_on(fill: gdk::RGBA) -> gdk::RGBA {
    let linear = |c: f32| if c <= 0.04045 { c / 12.92 } else { ((c + 0.055) / 1.055).powf(2.4) };
    let luminance = 0.2126 * linear(fill.red()) + 0.7152 * linear(fill.green()) + 0.0722 * linear(fill.blue());
    if luminance > 0.18 { gdk::RGBA::new(0.11, 0.07, 0.0, 0.9) } else { gdk::RGBA::WHITE }
}

/// How a mark's layer is drawn in a moment of a change: how opaque, how
/// large, how much of a tick or cross is stroked, and how long a working
/// arc is, in turns, where that's other than its own.
#[derive(Debug, Clone, Copy)]
struct Layer {
    alpha: f64,
    scale: f64,
    reveal: f64,
    arc: Option<f64>,
}

const STILL: Layer = Layer { alpha: 1.0, scale: 1.0, reveal: 1.0, arc: None };
/// How much of a turn a working arc is.
const ARC: f64 = 0.3;

fn source(cr: &gtk::cairo::Context, color: &gdk::RGBA, alpha: f64) {
    cr.set_source_rgba(
        f64::from(color.red()),
        f64::from(color.green()),
        f64::from(color.blue()),
        f64::from(color.alpha()) * alpha,
    );
}

fn rounded(cr: &gtk::cairo::Context, x: f64, y: f64, w: f64, h: f64, r: f64) {
    cr.new_sub_path();
    cr.arc(x + w - r, y + r, r, -PI / 2.0, 0.0);
    cr.arc(x + w - r, y + h - r, r, 0.0, PI / 2.0);
    cr.arc(x + r, y + h - r, r, PI / 2.0, PI);
    cr.arc(x + r, y + r, r, PI, 3.0 * PI / 2.0);
    cr.close_path();
}

/// Strokes as much of the line through `points` as `reveal` says, from
/// its start.
fn polyline(cr: &gtk::cairo::Context, points: &[(f64, f64)], reveal: f64) {
    let lengths: Vec<f64> = points.windows(2).map(|p| (p[1].0 - p[0].0).hypot(p[1].1 - p[0].1)).collect();
    let mut left = lengths.iter().sum::<f64>() * reveal.clamp(0.0, 1.0);
    if left <= 0.0 {
        return;
    }
    cr.move_to(points[0].0, points[0].1);
    for (pair, length) in points.windows(2).zip(&lengths) {
        let part = (left / length).min(1.0);
        cr.line_to(pair[0].0 + (pair[1].0 - pair[0].0) * part, pair[0].1 + (pair[1].1 - pair[0].1) * part);
        left -= length;
        if left <= 0.0 {
            break;
        }
    }
    let _ = cr.stroke();
}

/// Draws `cue` in a box 16 units square at the origin, with `neutral` the
/// text's color and `spin` how far a working arc has turned, in turns.
fn paint(cr: &gtk::cairo::Context, cue: Cue, palette: &Palette, neutral: &gdk::RGBA, spin: f64, layer: Layer) {
    if layer.alpha <= 0.0 {
        return;
    }
    cr.save().ok();
    cr.translate(8.0, 8.0);
    cr.scale(layer.scale, layer.scale);
    cr.translate(-8.0, -8.0);
    cr.set_line_cap(gtk::cairo::LineCap::Round);
    cr.set_line_join(gtk::cairo::LineJoin::Round);
    let ring = |alpha: f64| {
        source(cr, neutral, alpha * layer.alpha);
        cr.set_line_width(1.6);
        cr.new_sub_path();
        cr.arc(8.0, 8.0, 5.3, 0.0, 2.0 * PI);
        let _ = cr.stroke();
    };
    let arc = |color: &gdk::RGBA, start: f64, turns: f64| {
        if turns <= 0.0 {
            return;
        }
        source(cr, color, 0.9 * layer.alpha);
        cr.set_line_width(1.9);
        cr.new_sub_path();
        let start = start * 2.0 * PI - PI / 2.0;
        cr.arc(8.0, 8.0, 5.3, start, start + turns.min(1.0) * 2.0 * PI);
        let _ = cr.stroke();
    };
    match cue {
        Cue::Idle => ring(0.54),
        Cue::Working => {
            ring(0.26);
            arc(neutral, spin, layer.arc.unwrap_or(ARC));
        }
        Cue::Progress(fraction, tone) => {
            ring(0.26);
            let color = match tone {
                Tone::Going => palette.accent,
                Tone::Paused => palette.warning,
                Tone::Failed => palette.error,
            };
            match fraction {
                Some(fraction) => arc(&color, 0.0, layer.arc.unwrap_or(fraction.clamp(0.0, 1.0)).max(0.02)),
                None => arc(&color, spin, layer.arc.unwrap_or(ARC)),
            }
        }
        Cue::Blocked(need) => {
            source(cr, &palette.blocked, layer.alpha);
            rounded(cr, 1.5, 1.5, 13.0, 13.0, 4.0);
            let _ = cr.fill();
            source(cr, &palette.ink, layer.alpha);
            match need {
                Need::Question => {
                    cr.set_line_width(1.7);
                    cr.new_sub_path();
                    cr.arc(8.0, 6.25, 2.1, PI, 2.0 * PI + 0.96);
                    cr.curve_to(8.5, 8.5, 8.0, 8.8, 8.0, 9.6);
                    let _ = cr.stroke();
                    cr.new_sub_path();
                    cr.arc(8.0, 11.6, 1.0, 0.0, 2.0 * PI);
                    let _ = cr.fill();
                }
                Need::Auth => {
                    cr.set_line_width(1.5);
                    cr.new_sub_path();
                    cr.arc(5.7, 8.0, 1.9, 0.0, 2.0 * PI);
                    let _ = cr.stroke();
                    for (x0, y0, x1, y1) in [(7.6, 8.0, 12.2, 8.0), (10.4, 8.0, 10.4, 9.9), (12.2, 8.0, 12.2, 9.5)] {
                        cr.move_to(x0, y0);
                        cr.line_to(x1, y1);
                    }
                    let _ = cr.stroke();
                }
                Need::Permission | Need::Other => {
                    for x in [5.3, 8.7] {
                        rounded(cr, x, 4.9, 2.0, 6.2, 0.5);
                    }
                    let _ = cr.fill();
                }
            }
        }
        Cue::Error => {
            source(cr, &palette.error, layer.alpha);
            cr.set_line_width(2.3);
            polyline(cr, &[(4.3, 4.3), (11.7, 11.7)], layer.reveal * 2.0);
            polyline(cr, &[(11.7, 4.3), (4.3, 11.7)], layer.reveal * 2.0 - 1.0);
        }
        Cue::Done => {
            source(cr, &palette.done, layer.alpha);
            cr.set_line_width(2.3);
            polyline(cr, &[(3.6, 8.5), (6.7, 11.4), (12.4, 4.9)], layer.reveal);
        }
        Cue::New => {
            // Three lines of text, with room cut out of them round the dot,
            // each on whole pixels, as at 12 pixels they'd blur: 4 apart in
            // 16 is 3 in 12.
            cr.push_group();
            source(cr, neutral, 0.75);
            let pixel = cr.matrix().yy().abs().max(0.01);
            let thick = (1.7 * pixel).round().max(1.0);
            cr.set_line_width(thick / pixel);
            for (y, end) in [(4.5, 8.2), (8.5, 11.5), (12.5, 9.0)] {
                let (_, on) = cr.user_to_device(0.0, y);
                let middle = (on - thick / 2.0).round() + thick / 2.0;
                let y = cr.device_to_user(0.0, middle).map_or(y, |(_, y)| y);
                cr.move_to(2.5, y);
                cr.line_to(end, y);
            }
            let _ = cr.stroke();
            cr.set_operator(gtk::cairo::Operator::Clear);
            cr.new_sub_path();
            cr.arc(12.6, 4.2, 3.7, 0.0, 2.0 * PI);
            let _ = cr.fill();
            let _ = cr.pop_group_to_source();
            let _ = cr.paint_with_alpha(layer.alpha);
            source(cr, &palette.accent, layer.alpha);
            cr.new_sub_path();
            cr.arc(12.6, 4.2, 2.6, 0.0, 2.0 * PI);
            let _ = cr.fill();
        }
    }
    cr.restore().ok();
}

/// Writes `text` centered on `cx`, `cy`, at the size a pill in a mark
/// `size` pixels tall has.
fn pill_text(
    snapshot: &gtk::Snapshot,
    widget: &gtk::Widget,
    text: &str,
    cx: f32,
    cy: f32,
    size: f64,
    color: &gdk::RGBA,
) {
    let layout = widget.create_pango_layout(Some(text));
    let mut font = widget.pango_context().font_description().unwrap_or_default();
    font.set_weight(pango::Weight::Heavy);
    font.set_absolute_size(8.5 * size / 16.0 * f64::from(pango::SCALE));
    layout.set_font_description(Some(&font));
    let attrs = pango::AttrList::new();
    attrs.insert(pango::AttrInt::new_letter_spacing((0.4 * f64::from(pango::SCALE)) as i32));
    layout.set_attributes(Some(&attrs));
    let (_, logical) = layout.pixel_extents();
    snapshot.save();
    snapshot.translate(&graphene::Point::new(cx - logical.width() as f32 / 2.0, cy - logical.height() as f32 / 2.0));
    snapshot.append_layout(&layout, color);
    snapshot.restore();
}

/// Draws `cue` still, `size` pixels tall, at `x`, `y` of `snapshot`, in
/// the colors of `widget`'s window and with its text's for the rest.
pub fn draw(snapshot: &gtk::Snapshot, widget: &impl IsA<gtk::Widget>, cue: Cue, x: f32, y: f32, size: f32) {
    let widget = widget.as_ref();
    let palette = Palette::of(widget);
    let neutral = widget.color();
    let cr = snapshot.append_cairo(&graphene::Rect::new(x, y, size, size));
    cr.translate(f64::from(x), f64::from(y));
    cr.scale(f64::from(size) / 16.0, f64::from(size) / 16.0);
    paint(&cr, cue, &palette, &neutral, 0.0, STILL);
}

/// Draws a neutral pill with `text` in it, `height` pixels tall, from
/// `x`, `y` of `snapshot`, and says how wide it is.
pub fn draw_pill(
    snapshot: &gtk::Snapshot,
    widget: &impl IsA<gtk::Widget>,
    text: &str,
    x: f32,
    y: f32,
    height: f32,
) -> f32 {
    let widget = widget.as_ref();
    let neutral = widget.color();
    let layout = widget.create_pango_layout(Some(text));
    let width = (layout.pixel_extents().1.width() as f32 * 0.8 + height * 0.5).max(height);
    let rect = graphene::Rect::new(x, y, width, height);
    let cr = snapshot.append_cairo(&rect);
    source(&cr, &neutral, 0.28);
    rounded(&cr, f64::from(x), f64::from(y), f64::from(width), f64::from(height), f64::from(height) / 2.0);
    let _ = cr.fill();
    drop(cr);
    pill_text(snapshot, widget, text, x + width / 2.0, y + height / 2.0, f64::from(height) * 16.0 / 12.0, &neutral);
    width
}

/// Writes `text` centered on `cx`, `cy`, in the text's color of `widget`
/// at `alpha` of its strength, at the size a pill beside a mark `size`
/// pixels tall has.
pub fn draw_text(
    snapshot: &gtk::Snapshot,
    widget: &impl IsA<gtk::Widget>,
    text: &str,
    (cx, cy): (f32, f32),
    size: f32,
    alpha: f32,
) {
    let widget = widget.as_ref();
    let color = widget.color();
    let color = gdk::RGBA::new(color.red(), color.green(), color.blue(), color.alpha() * alpha);
    pill_text(snapshot, widget, text, cx, cy, f64::from(size) * 16.0 / 12.0, &color);
}

/// `cue` drawn still at `size` pixels and `scale` times as many, as a
/// texture, as a tab bar's indicator takes it, in the colors of the
/// window `widget` is in.
pub fn texture(widget: &impl IsA<gtk::Widget>, cue: Cue, size: i32, scale: i32) -> Option<gdk::Texture> {
    let pixels = size * scale;
    let mut surface = gtk::cairo::ImageSurface::create(gtk::cairo::Format::ARgb32, pixels, pixels).ok()?;
    {
        let cr = gtk::cairo::Context::new(&surface).ok()?;
        cr.scale(f64::from(pixels) / 16.0, f64::from(pixels) / 16.0);
        paint(&cr, cue, &Palette::of(widget), &widget.as_ref().color(), 0.0, STILL);
    }
    surface.flush();
    let stride = surface.stride() as usize;
    let data = surface.data().ok()?.to_vec();
    let bytes = glib::Bytes::from_owned(data);
    Some(gdk::MemoryTexture::new(pixels, pixels, gdk::MemoryFormat::B8g8r8a8Premultiplied, &bytes, stride).upcast())
}

/// How long a change takes, in milliseconds, and a cleared mark to fade.
const CHANGE_MS: f64 = 420.0;
const FADE_MS: f64 = 330.0;
/// How long a working arc takes to turn once, and in how many steps: each
/// draws the window again, for as long as an agent works.
const TURN_MS: u64 = 1100;
const TURN_STEPS: u32 = 12;

thread_local! {
    /// The marks on screen with an arc that turns. One timer turns them
    /// together, so that a step of them all is one frame.
    static TURNING: RefCell<Vec<glib::WeakRef<StateMark>>> = RefCell::default();
    /// How many steps they've turned.
    static STEP: Cell<u32> = const { Cell::new(0) };
}

mod imp {
    use super::*;

    #[derive(Default)]
    pub struct StateMark {
        pub cue: Cell<Option<Cue>>,
        /// What it showed before its last change, and when that began, in
        /// microseconds of the frame clock, while it animates.
        pub was: Cell<Option<Cue>>,
        pub since: Cell<Option<i64>>,
        /// It's changing, from `was` or from nothing, or fading away,
        /// having been cleared.
        pub changing: Cell<bool>,
        pub fading: Cell<bool>,
        pub small: Cell<bool>,
        pub tick: RefCell<Option<gtk::TickCallbackId>>,
        /// Tells it that animations were turned on or off, while it's on
        /// screen.
        pub allowed: RefCell<Option<(gtk::Settings, glib::SignalHandlerId)>>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for StateMark {
        const NAME: &'static str = "InsulrStateMark";
        type Type = super::StateMark;
        type ParentType = gtk::Widget;

        fn class_init(class: &mut Self::Class) {
            class.set_css_name("statemark");
            class.set_accessible_role(gtk::AccessibleRole::Img);
        }
    }

    impl ObjectImpl for StateMark {
        fn dispose(&self) {
            if let Some(tick) = self.tick.take() {
                tick.remove();
            }
        }
    }

    impl WidgetImpl for StateMark {
        fn measure(&self, _orientation: gtk::Orientation, _for_size: i32) -> (i32, i32, i32, i32) {
            let size = self.obj().size();
            (size, size, -1, -1)
        }

        #[cfg(not(feature = "capture"))]
        fn snapshot(&self, snapshot: &gtk::Snapshot) {
            self.obj().draw_now(snapshot);
        }

        #[cfg(feature = "capture")]
        fn snapshot(&self, snapshot: &gtk::Snapshot) {
            self.obj().draw_named(snapshot);
        }

        fn map(&self) {
            self.parent_map();
            let mark = self.obj();
            let settings = mark.settings();
            let allowed = settings.connect_gtk_enable_animations_notify(glib::clone!(
                #[weak]
                mark,
                move |_| {
                    mark.animate();
                    mark.queue_draw();
                }
            ));
            self.allowed.replace(Some((settings, allowed)));
            mark.animate();
        }

        fn unmap(&self) {
            if let Some(tick) = self.tick.take() {
                tick.remove();
            }
            if let Some((settings, allowed)) = self.allowed.take() {
                settings.disconnect(allowed);
            }
            // Anything it was in the middle of is over.
            self.since.set(None);
            self.changing.set(false);
            self.was.set(None);
            if self.fading.replace(false) {
                self.obj().set_visible(false);
            }
            self.parent_unmap();
        }
    }
}

glib::wrapper! {
    pub struct StateMark(ObjectSubclass<imp::StateMark>)
        @extends gtk::Widget,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget;
}

impl Default for StateMark {
    fn default() -> Self {
        StateMark::new()
    }
}

impl StateMark {
    /// A mark showing nothing yet, hidden till it does.
    pub fn new() -> StateMark {
        let mark: StateMark = glib::Object::builder().property("visible", false).build();
        mark.set_valign(gtk::Align::Center);
        mark
    }

    /// One 12 pixels tall, not 16.
    pub fn small() -> StateMark {
        let mark = StateMark::new();
        mark.imp().small.set(true);
        mark
    }

    fn size(&self) -> i32 {
        if self.imp().small.get() { 12 } else { 16 }
    }

    pub fn cue(&self) -> Option<Cue> {
        self.imp().cue.get()
    }

    /// Shows `cue`, animating the change from what it showed, or with
    /// `None` fades away and hides.
    pub fn set_cue(&self, cue: Option<Cue>) {
        let imp = self.imp();
        let now = if imp.fading.get() { None } else { imp.cue.get() };
        if now == cue {
            return;
        }
        let animates = self.is_mapped() && crate::look::animates(self);
        match cue {
            None if animates && now.is_some() => {
                imp.was.set(now);
                imp.changing.set(false);
                imp.fading.set(true);
                imp.since.set(None);
            }
            None => {
                imp.fading.set(false);
                imp.changing.set(false);
                imp.was.set(None);
                self.set_visible(false);
            }
            Some(cue) => {
                imp.fading.set(false);
                // Only a change of state animates: progress moving along,
                // or a blocked agent asking something else, doesn't.
                let changed = now.is_none_or(|now| now.kind() != cue.kind());
                imp.changing.set(animates && changed);
                imp.was.set(if animates && changed { now } else { None });
                imp.since.set(None);
                self.set_visible(true);
                self.update_property(&[gtk::accessible::Property::Label(&cue.words())]);
            }
        }
        imp.cue.set(cue);
        self.animate();
        self.queue_draw();
    }

    /// Keeps a tick going while it changes or fades, and has its arc turn.
    fn animate(&self) {
        let imp = self.imp();
        if !self.is_mapped() || !crate::look::animates(self) {
            return;
        }
        if self.spins() {
            self.turn();
        }
        if imp.tick.borrow().is_some() || !(imp.changing.get() || imp.fading.get()) {
            return;
        }
        let id = self.add_tick_callback(|mark, clock| {
            let imp = mark.imp();
            let now = clock.frame_time();
            let begun = *imp.since.get().get_or_insert(now);
            imp.since.set(Some(begun));
            let elapsed = (now - begun) as f64 / 1000.0;
            let stopped = !crate::look::animates(mark);
            if imp.fading.get() && (stopped || elapsed >= FADE_MS) {
                imp.fading.set(false);
                imp.was.set(None);
                imp.since.set(None);
                mark.set_visible(false);
            } else if imp.changing.get() && (stopped || elapsed >= CHANGE_MS) {
                imp.changing.set(false);
                imp.was.set(None);
                imp.since.set(None);
            }
            mark.queue_draw();
            if imp.changing.get() || imp.fading.get() {
                return glib::ControlFlow::Continue;
            }
            imp.tick.take();
            glib::ControlFlow::Break
        });
        imp.tick.replace(Some(id));
    }

    /// Turns its arc with the others, while it's on screen with one.
    fn turn(&self) {
        let first = TURNING.with_borrow_mut(|turning| {
            let first = turning.is_empty();
            if !turning.iter().any(|mark| mark.upgrade().as_ref() == Some(self)) {
                turning.push(self.downgrade());
            }
            first
        });
        if !first {
            return;
        }
        glib::timeout_add_local(Duration::from_millis(TURN_MS / u64::from(TURN_STEPS)), || {
            STEP.set((STEP.get() + 1) % TURN_STEPS);
            let marks: Vec<StateMark> = TURNING.with_borrow_mut(|turning| {
                turning.retain(|mark| {
                    mark.upgrade().is_some_and(|m| m.is_mapped() && m.spins() && crate::look::animates(&m))
                });
                turning.iter().filter_map(|mark| mark.upgrade()).collect()
            });
            for mark in &marks {
                mark.queue_draw();
            }
            match marks.is_empty() {
                true => glib::ControlFlow::Break,
                false => glib::ControlFlow::Continue,
            }
        });
    }

    /// Whether what it shows turns.
    fn spins(&self) -> bool {
        matches!(self.imp().cue.get(), Some(Cue::Working | Cue::Progress(None, _))) && !self.imp().fading.get()
    }

    /// `draw_now`, with a turning arc's drawing in a node that says it's one,
    /// how large and of what color, for the screencast to turn it itself:
    /// its shots each have the arc where it was in that moment.
    #[cfg(feature = "capture")]
    fn draw_named(&self, snapshot: &gtk::Snapshot) {
        let steady = matches!(self.cue(), Some(Cue::Working)) && !self.imp().changing.get() && !self.imp().fading.get();
        if !steady {
            return self.draw_now(snapshot);
        }
        let drawing = gtk::Snapshot::new();
        self.draw_now(&drawing);
        let Some(drawn) = drawing.to_node() else { return };
        let message = format!("turning {} {}", self.size(), self.color());
        snapshot.append_node(gtk::gsk::DebugNode::new(&drawn, message.into()));
    }

    /// Draws it as it is at this moment of its change.
    fn draw_now(&self, snapshot: &gtk::Snapshot) {
        let imp = self.imp();
        let size = f64::from(self.size());
        let s = size / 16.0;
        let palette = Palette::of(self);
        let neutral = self.color();
        let elapsed = imp
            .since
            .get()
            .and_then(|since| self.frame_clock().map(|clock| (clock.frame_time() - since) as f64 / 1000.0))
            .unwrap_or(0.0);
        let spin = if crate::look::animates(self) { f64::from(STEP.get()) / f64::from(TURN_STEPS) } else { 0.0 };
        let shown = if imp.fading.get() { imp.was.get() } else { imp.cue.get() };
        let Some(shown) = shown else { return };
        let (width, height) = (self.width() as f32, self.height() as f32);
        let cr = snapshot.append_cairo(&graphene::Rect::new(0.0, 0.0, width.max(1.0), height.max(1.0)));
        // Centered in what it's given.
        let (x, y) = (((f64::from(width) - size) / 2.0).max(0.0), ((f64::from(height) - size) / 2.0).max(0.0));
        cr.translate(x, y);
        cr.scale(s, s);
        if imp.fading.get() {
            let p = (elapsed / FADE_MS).min(1.0);
            paint(&cr, shown, &palette, &neutral, spin, Layer { alpha: 1.0 - p, ..STILL });
        } else if imp.changing.get() {
            let p = (elapsed / CHANGE_MS).min(1.0);
            let from = imp.was.get();
            let (from_layer, to_layer) = change(from, shown, p);
            if let (Some(from), Some(layer)) = (from, from_layer) {
                paint(&cr, from, &palette, &neutral, spin, layer);
            }
            paint(&cr, shown, &palette, &neutral, spin, to_layer);
        } else {
            paint(&cr, shown, &palette, &neutral, spin, STILL);
        }
    }
}

/// How the mark that was, `from`, and the one coming, `to`, are drawn `p`
/// of the way through a change, from no mark with `from` none.
fn change(from: Option<Cue>, to: Cue, p: f64) -> (Option<Layer>, Layer) {
    let ease = 1.0 - (1.0 - p).powi(3);
    // Past its size and back, as the plate pops in.
    let pop = |p: f64| {
        let t = p.min(1.0);
        0.3 + 0.7 * (1.0 - (1.0 - t).powi(3)) + 0.18 * (PI * t).sin() * (1.0 - t)
    };
    let arcing = matches!(from, Some(Cue::Working | Cue::Progress(..)));
    match to {
        // The arc closes round the ring, then the tick strokes in.
        Cue::Done if arcing => {
            let close = (p / 0.45).min(1.0);
            let from_layer = Layer {
                alpha: 1.0 - ((p - 0.45) / 0.3).clamp(0.0, 1.0),
                arc: Some(ARC + (1.0 - ARC) * close),
                ..STILL
            };
            (Some(from_layer), Layer { reveal: ((p - 0.35) / 0.65).clamp(0.0, 1.0), ..STILL })
        }
        // The arc opens out and fades as the cross strokes in.
        Cue::Error if arcing => {
            let from_layer = Layer { alpha: 1.0 - ease, scale: 1.0 + 0.35 * ease, ..STILL };
            (Some(from_layer), Layer { reveal: ((p - 0.15) / 0.85).clamp(0.0, 1.0), ..STILL })
        }
        Cue::Done | Cue::Error => {
            let from_layer = from.map(|_| Layer { alpha: 1.0 - ease, ..STILL });
            (from_layer, Layer { reveal: ease, ..STILL })
        }
        Cue::Blocked(_) => {
            let from_layer = from.map(|_| Layer { alpha: 1.0 - ease, ..STILL });
            (from_layer, Layer { alpha: (p * 3.0).min(1.0), scale: pop(p), ..STILL })
        }
        Cue::New => {
            let from_layer = from.map(|_| Layer { alpha: 1.0 - ease, ..STILL });
            (from_layer, Layer { alpha: ease, scale: 0.6 + 0.4 * ease, ..STILL })
        }
        _ => (from.map(|_| Layer { alpha: 1.0 - ease, ..STILL }), Layer { alpha: ease, ..STILL }),
    }
}

/// A tally of the states of panes: at most `SHOWN` marks, most urgent
/// first, each with how many panes are in its state, and a "+N" for those
/// in the rest. Hovering over it lists every state, idle agents too.
pub fn new_tally() -> gtk::Box {
    let tally = gtk::Box::builder()
        .spacing(5)
        .valign(gtk::Align::Center)
        .visible(false)
        .css_classes(["cue-tally"])
        .accessible_role(gtk::AccessibleRole::Img)
        .build();
    let more =
        gtk::Label::builder().css_classes(["cue-more", "numeric"]).valign(gtk::Align::Center).visible(false).build();
    tally.append(&more);
    tally.set_has_tooltip(true);
    tally.connect_query_tooltip(|tally, _, _, _, tooltip| {
        let Some(summary) = summary_of(tally) else { return false };
        tooltip.set_custom(Some(&tally_tooltip(&summary, crate::queue::now())));
        true
    });
    tally
}

/// On a tally: the summary it shows, for its tooltip, and its items.
const SUMMARY: Key<Summary> = Key::new("insulr-tally-summary");

/// What `tally` shows, as `show_tally` was last given it.
pub fn summary_of(tally: &gtk::Box) -> Option<Summary> {
    SUMMARY.get(tally)
}

/// Shows `summary` in `tally`, as `new_tally` made it, as `style` says.
/// Shows nothing, and hides, while it has nothing to show.
pub fn show_tally(tally: &gtk::Box, summary: &Summary, style: Style) {
    SUMMARY.set(tally, summary.clone());
    let (items, more) = items(summary, style, crate::queue::now());
    let slots: Vec<gtk::Box> = std::iter::successors(tally.first_child(), |c| c.next_sibling())
        .filter_map(|c| c.downcast::<gtk::Box>().ok())
        .collect();
    let Some(more_label) = tally.last_child().and_downcast::<gtk::Label>() else { return };
    for i in slots.len()..items.len() {
        let slot = gtk::Box::builder().spacing(3).css_classes(["cue-item"]).build();
        slot.append(&StateMark::new());
        slot.append(&gtk::Label::builder().css_classes(["cue-count", "numeric"]).visible(false).build());
        slot.append(&gtk::Label::builder().css_classes(["cue-figure", "numeric"]).visible(false).build());
        slot.insert_before(tally, Some(&more_label));
        let _ = i;
    }
    let slots: Vec<gtk::Box> = std::iter::successors(tally.first_child(), |c| c.next_sibling())
        .filter_map(|c| c.downcast::<gtk::Box>().ok())
        .collect();
    for (i, slot) in slots.iter().enumerate() {
        let mark = slot.first_child().and_downcast::<StateMark>();
        let count = mark.as_ref().and_then(|m| m.next_sibling()).and_downcast::<gtk::Label>();
        let figure = count.as_ref().and_then(|c| c.next_sibling()).and_downcast::<gtk::Label>();
        let (Some(mark), Some(count), Some(figure)) = (mark, count, figure) else { continue };
        match items.get(i) {
            Some(item) => {
                slot.set_visible(true);
                mark.set_cue(Some(item.cue));
                count.set_visible(item.count.is_some());
                count.set_label(&item.count.map(|n| n.to_string()).unwrap_or_default());
                figure.set_visible(item.figure.is_some());
                figure.set_label(item.figure.as_deref().unwrap_or_default());
            }
            None => {
                slot.set_visible(false);
                mark.set_cue(None);
            }
        }
    }
    more_label.set_visible(more > 0);
    more_label.set_label(&format!("+{more}"));
    let shown = !items.is_empty();
    tally.set_visible(shown);
    crate::a11y::name(tally, &summary.describe(true));
    crate::a11y::said_anew(tally);
    if summary.waiting.is_some() {
        watch_ages(tally, style);
    }
}

/// That `n` panes are in state `kind`.
fn panes_in(kind: Kind, n: usize) -> String {
    match kind {
        // Translators: A tooltip, for one state of several panes.
        Kind::Blocked => ngettext!("{n} pane needs you", "{n} panes need you", n),
        // Translators: A tooltip, for one state of several panes: their
        // program or agent failed.
        Kind::Error => ngettext!("{n} pane failed", "{n} panes failed", n),
        // Translators: A tooltip, for one state of several panes: their
        // program or agent is done.
        Kind::Done => ngettext!("{n} pane done", "{n} panes done", n),
        // Translators: A tooltip, for one state of several panes: they have
        // new output.
        Kind::New => ngettext!("{n} pane new output", "{n} panes new output", n),
        // Translators: A tooltip, for one state of several panes: their agent
        // is at work.
        Kind::Working => ngettext!("{n} pane working", "{n} panes working", n),
        Kind::Progress => ngettext!("{n} pane reports progress", "{n} panes report progress", n),
        // Translators: A tooltip, for one state of several panes: their agent
        // does nothing.
        Kind::Idle => ngettext!("{n} pane idle", "{n} panes idle", n),
    }
}

/// Every state in `summary`, idle agents too, each with its mark, how many
/// panes are in it and a few words, as hovering over a tally shows them.
pub fn tally_tooltip(summary: &Summary, now: u64) -> gtk::Widget {
    let list = gtk::Grid::builder().column_spacing(8).row_spacing(4).build();
    for (row, kind) in Kind::ALL.into_iter().filter(|kind| summary.count(*kind) > 0).enumerate() {
        let row = row as i32;
        let n = summary.count(kind);
        let mark = StateMark::new();
        mark.set_cue(Some(summary.cue(kind)));
        let waited = summary.waiting.filter(|(_, since)| long_wait(*since, now).is_some());
        let words = match (kind, waited, summary.progress) {
            (Kind::Blocked, Some((_, since)), _) => ngettext!(
                "{n} pane needs you, the first for {age}",
                "{n} panes need you, the first for {age}",
                n,
                age = crate::queue::age(since, now)
            ),
            (Kind::Progress, _, Some((Some(fraction), _))) => ngettext!(
                "{n} pane reports progress, the least {percent}% done",
                "{n} panes report progress, the least {percent}% done",
                n,
                percent = (fraction * 100.0).round()
            ),
            _ => panes_in(kind, n),
        };
        list.attach(&mark, 0, row, 1, 1);
        list.attach(&gtk::Label::builder().label(words).xalign(0.0).build(), 1, row, 1, 1);
    }
    list.upcast()
}

thread_local! {
    /// The tallies and labels that say how long something has waited, to
    /// say it again as that grows.
    static AGES: RefCell<Vec<(glib::WeakRef<gtk::Widget>, Age)>> = RefCell::default();
    static AGING: Cell<bool> = const { Cell::new(false) };
}

/// What `AGES` says again of a widget.
#[derive(Clone)]
enum Age {
    /// A tally's figure, in its style.
    Tally(Style),
    /// A label that says how long something waits, and since when.
    Label(u64),
}

fn watch_ages(widget: &impl IsA<gtk::Widget>, style: Style) {
    watch(widget.as_ref(), Age::Tally(style));
}

fn watch(widget: &gtk::Widget, age: Age) {
    AGES.with_borrow_mut(|ages| {
        ages.retain(|(w, _)| w.upgrade().is_some_and(|w| &w != widget));
        ages.push((widget.downgrade(), age));
    });
    if AGING.replace(true) {
        return;
    }
    glib::timeout_add_seconds_local(15, || {
        let ages: Vec<(gtk::Widget, Age)> = AGES.with_borrow_mut(|ages| {
            ages.retain(|(w, _)| w.upgrade().is_some());
            ages.iter().filter_map(|(w, age)| Some((w.upgrade()?, age.clone()))).collect()
        });
        for (widget, age) in &ages {
            match age {
                Age::Tally(style) => {
                    if let (Some(tally), Some(summary)) =
                        (widget.downcast_ref::<gtk::Box>(), widget.downcast_ref::<gtk::Box>().and_then(summary_of))
                    {
                        show_tally(tally, &summary, *style);
                    }
                }
                Age::Label(since) => {
                    if let Some(label) = widget.downcast_ref::<gtk::Label>() {
                        show_age(label, Some(*since));
                    }
                }
            }
        }
        if ages.is_empty() {
            AGING.set(false);
            return glib::ControlFlow::Break;
        }
        glib::ControlFlow::Continue
    });
}

/// Shows in `label` how long something has waited, since `since`, once
/// that's `SHOWN_AFTER` or more, and again as it grows; hides it with
/// `None` or till then.
pub fn show_age(label: &gtk::Label, since: Option<u64>) {
    let now = crate::queue::now();
    let shown = since.and_then(|since| long_wait(since, now));
    label.set_visible(shown.is_some());
    if let Some(since) = shown {
        // Translators: On a pane that waits for you. {age} is such as "5m".
        label.set_label(&gettext!("waiting {age}", age = crate::queue::age(since, now)));
    }
    match since {
        Some(since) => watch(label.upcast_ref(), Age::Label(since)),
        None => AGES.with_borrow_mut(|ages| {
            ages.retain(|(w, _)| w.upgrade().is_some_and(|w| &w != label.upcast_ref::<gtk::Widget>()))
        }),
    }
}

/// What follows a row's name while panes of it have new output out of
/// sight: the small mark for it, beside the bold name rather than among the
/// marks at the row's end, so a tally's other states don't fold it away,
/// and how many panes when more than one.
pub fn new_tag() -> gtk::Box {
    let tag =
        gtk::Box::builder().spacing(2).valign(gtk::Align::Center).visible(false).css_classes(["cue-new-tag"]).build();
    let mark = StateMark::small();
    mark.set_cue(Some(Cue::New));
    tag.append(&mark);
    tag.append(&gtk::Label::builder().css_classes(["cue-count", "numeric"]).visible(false).build());
    tag
}

/// Shows on `tag`, as `new_tag` made it, that `panes` have new output, or
/// hides it with none.
pub fn show_new_tag(tag: &gtk::Box, panes: usize) {
    tag.set_visible(panes > 0);
    tag.set_tooltip_text(Some(&match panes {
        1 => gettext("New output"),
        n => ngettext!("New output in {n} pane", "New output in {n} panes", n),
    }));
    if let Some(count) = tag.last_child().and_downcast::<gtk::Label>() {
        count.set_visible(panes > 1);
        count.set_label(&panes.to_string());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn summary(cues: &[(Cue, Option<u64>)]) -> Summary {
        let mut summary = Summary::default();
        for (cue, since) in cues {
            summary.add(*cue, *since);
        }
        summary
    }

    #[test]
    fn two_marks_then_the_rest_folded() {
        let s = summary(&[
            (Cue::Done, None),
            (Cue::Working, None),
            (Cue::Blocked(Need::Question), Some(100)),
            (Cue::Blocked(Need::Permission), Some(40)),
            (Cue::Idle, None),
            (Cue::New, None),
            (Cue::Working, None),
        ]);
        // A row leaves new output to its name: three states, all shown, as
        // a "+1" would stand for one state.
        let (shown, more) = items(&s, Style::Row, 400);
        assert_eq!(
            shown,
            [
                // the longest waiting's kind, and how long it has
                Item { cue: Cue::Blocked(Need::Permission), count: Some(2), figure: Some("6m".into()) },
                Item { cue: Cue::Done, count: None, figure: None },
                Item { cue: Cue::Working, count: Some(2), figure: None },
            ]
        );
        assert_eq!(more, 0);
        assert_eq!(s.describe(false), "2 need you, 1 done, 1 new output, 2 working");
        assert_eq!(s.describe(true), "2 need you, 1 done, 1 new output, 2 working, 1 idle");
        // the bell has new output too: four, so two and the rest folded,
        // with a count after every mark
        let (shown, more) = items(&s, Style::Bell, 400);
        assert_eq!((shown.len(), shown[1].count, more), (2, Some(1), 3));
    }

    #[test]
    fn only_the_first_mark_has_a_figure() {
        // under a minute, no age
        let s = summary(&[(Cue::Blocked(Need::Auth), Some(380))]);
        assert_eq!(items(&s, Style::Row, 400).0[0].figure, None);
        let s =
            summary(&[(Cue::Progress(Some(0.6), Tone::Going), None), (Cue::Progress(Some(0.25), Tone::Paused), None)]);
        let (shown, more) = items(&s, Style::Row, 400);
        assert_eq!(
            shown,
            [Item { cue: Cue::Progress(Some(0.25), Tone::Paused), count: Some(2), figure: Some("25%".into()) }]
        );
        assert_eq!(more, 0);
        let s = summary(&[(Cue::Done, None), (Cue::Progress(Some(0.5), Tone::Going), None)]);
        assert_eq!(items(&s, Style::Row, 400).0[1].figure, None);
        // nothing but idle shows nothing
        let s = summary(&[(Cue::Idle, None)]);
        assert_eq!(items(&s, Style::Row, 400), (vec![], 0));
        assert_eq!(s.most_urgent(), None);
        assert_eq!(s.busy(), 0);
    }

    #[test]
    fn progress_is_the_least_far_and_the_worst_off() {
        let s =
            summary(&[(Cue::Progress(Some(0.8), Tone::Failed), None), (Cue::Progress(Some(0.3), Tone::Going), None)]);
        assert_eq!(s.cue(Kind::Progress), Cue::Progress(Some(0.3), Tone::Failed));
        // one that doesn't say how far turns
        let s = summary(&[(Cue::Progress(Some(0.3), Tone::Going), None), (Cue::Progress(None, Tone::Paused), None)]);
        assert_eq!(s.cue(Kind::Progress), Cue::Progress(None, Tone::Paused));
        assert_eq!(items(&s, Style::Row, 0).0[0].figure, None);
        // a wait not known to have begun never shows an age
        let s = summary(&[(Cue::Blocked(Need::Other), None)]);
        assert_eq!(items(&s, Style::Row, 10_000).0[0].figure, None);
    }

    #[test]
    fn needs_come_from_what_agents_wait_for() {
        let mut state = AgentState {
            state: "blocked".into(),
            waiting_for: Some("question".into()),
            app: None,
            title: None,
            message: None,
            progress: None,
            since: 0,
        };
        assert_eq!(Cue::of_agent(&state), Cue::Blocked(Need::Question));
        state.waiting_for = Some(crate::agents::HIDDEN_INPUT.into());
        assert_eq!(Cue::of_agent(&state), Cue::Blocked(Need::Auth));
        state.waiting_for = None;
        assert_eq!(Cue::of_agent(&state), Cue::Blocked(Need::Other));
        state.state = "done".into();
        assert_eq!(Cue::of_agent(&state), Cue::Done);
    }
}
