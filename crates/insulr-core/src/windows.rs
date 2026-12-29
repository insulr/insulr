//! What an Insulr's windows show, as insulrd keeps it: each window's
//! views, their tabs, how each tab's panes are split, and the peeks, whose
//! panes are in no tab. Every Insulr attached to an insulrd takes the
//! document from it and puts it back as its windows change (see
//! `api::Request::Windows`), so two of them show the same windows, and the
//! next one started puts them back where they were. The panes in it are
//! the terminals insulrd keeps running, the viewers, and the application
//! panes whose programs are kept running (see `crate::apps`); other browser
//! and application panes aren't.
//!
//! An Insulr writes what it read that it doesn't know back as it was: a
//! pane of a kind it has never heard of (see `Shape::Other`), and fields
//! beside the ones it knows in a window, a view, a tab and a peek.

use std::collections::{BTreeMap, HashMap};
use std::fmt;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

/// The format `written` writes. Raise it when what's written changes in a
/// way an older Insulr would misread or fail to read, so that it leaves
/// the document alone rather than losing the windows in it. A document
/// without a version, such as insulrd's empty `{}`, is version 0, which
/// every Insulr reads.
pub const VERSION: u32 = 1;

/// The share a main pane has of its tab unless its window says otherwise.
pub const MAIN_SHARE: f64 = 0.55;

#[derive(Debug, Default, Clone, PartialEq, Serialize, Deserialize)]
pub struct Windows {
    /// The window used last first.
    #[serde(default)]
    pub windows: Vec<Window>,
    /// What else the document says, that this Insulr doesn't know.
    #[serde(flatten)]
    pub rest: Map<String, Value>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Window {
    /// What tells it from the others, in every Insulr that shows it.
    pub id: String,
    /// The profile it showed.
    pub profile: String,
    /// The view it showed.
    #[serde(default)]
    pub view: Option<String>,
    #[serde(default)]
    pub views: Vec<View>,
    #[serde(flatten)]
    pub rest: Map<String, Value>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct View {
    /// A workspace's name, or the key of a profile's Host view.
    pub name: String,
    /// The tab it showed, by position.
    #[serde(default)]
    pub selected: usize,
    pub tabs: Vec<Tab>,
    /// The peeks whose panes run in it, the one that shows or was hidden
    /// last coming last.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub peeks: Vec<Peek>,
    #[serde(flatten)]
    pub rest: Map<String, Value>,
}

/// A peek: a pane over the window, in no tab, or a stack of them. Whether
/// it shows isn't written down: it comes back hidden.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Peek {
    /// What tells it from the others, in every Insulr that shows it.
    pub id: String,
    /// The tab it belongs to, by its id. None when that has no pane that's
    /// kept, so isn't here.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tab: Option<String>,
    pub shape: Shape,
    /// The pane type each pane of `shape` was opened as, by its name, for
    /// its key to show it again. None when no pane has one.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub types: Vec<Option<String>>,
    #[serde(flatten)]
    pub rest: Map<String, Value>,
}

/// A tab's place in its window's list of every workspace's tabs, mixed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct MixedPlace {
    /// Its place in the list.
    pub at: usize,
    /// The place of the tab it's under there.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub under: Option<usize>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Tab {
    /// What tells it from the others, in every Insulr that shows it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
    /// Its name, when it was given one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    /// The position of the tab it's under in the tab tree.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent: Option<usize>,
    /// Its active pane, by position among the panes of `shape`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub active: Option<usize>,
    /// The color it was given.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub color: Option<String>,
    /// Its place in the window's mixed list. Places of tabs left out since
    /// leave gaps, which keep the order.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mixed: Option<MixedPlace>,
    /// How it arranges its panes, while an arrangement places them:
    /// `shape` has them as that laid them out.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub arranged: Option<Arranged>,
    /// How many of its columns fit across it while it scrolls sideways,
    /// where it has a number of its own rather than its window's.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scroll_columns: Option<u32>,
    pub shape: Shape,
    #[serde(flatten)]
    pub rest: Map<String, Value>,
}

/// A tab as it's looked at: with a shape when it has a pane to bring back.
#[derive(Debug, Clone, Default)]
pub struct Seen {
    pub id: Option<String>,
    pub shape: Option<Shape>,
    pub title: Option<String>,
    pub parent: Option<usize>,
    pub active: Option<usize>,
    pub color: Option<String>,
    pub mixed: Option<MixedPlace>,
    pub arranged: Option<Arranged>,
    pub scroll_columns: Option<u32>,
    pub rest: Map<String, Value>,
}

/// How a stack of panes shows them: as tabs along the header of the one
/// in front or down a side, or each with its header in view, the one in
/// front open under its own.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StackTabs {
    #[default]
    Top,
    Left,
    Right,
    Accordion,
}

impl StackTabs {
    /// Every one, the default first.
    pub const ALL: &'static [StackTabs] = &[StackTabs::Top, StackTabs::Left, StackTabs::Right, StackTabs::Accordion];

    /// Its name where it's written down.
    pub fn name(self) -> &'static str {
        match self {
            StackTabs::Top => "top",
            StackTabs::Left => "left",
            StackTabs::Right => "right",
            StackTabs::Accordion => "accordion",
        }
    }

    /// The one after it, as a stack's button steps through them.
    pub fn next(self) -> StackTabs {
        match self {
            StackTabs::Top => StackTabs::Left,
            StackTabs::Left => StackTabs::Right,
            StackTabs::Right => StackTabs::Accordion,
            StackTabs::Accordion => StackTabs::Top,
        }
    }
}

/// How a tab arranges its panes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Arrangement {
    /// In columns on a strip that scrolls sideways.
    #[default]
    Scroll,
    /// The first with a share of the tab, the rest dividing what's left.
    MainStack,
    /// The first as in `MainStack`, the rest in one stack beside it.
    Deck,
    /// In equal shares, in rows.
    Grid,
    /// All in one stack.
    Monocle,
    /// Where each split put them.
    Manual,
}

impl Arrangement {
    /// Every one, the default first.
    pub const ALL: &'static [Arrangement] = &[
        Arrangement::Scroll,
        Arrangement::MainStack,
        Arrangement::Deck,
        Arrangement::Grid,
        Arrangement::Monocle,
        Arrangement::Manual,
    ];

    /// Its name where it's written down.
    pub fn name(self) -> &'static str {
        match self {
            Arrangement::Scroll => "scroll",
            Arrangement::MainStack => "main_stack",
            Arrangement::Deck => "deck",
            Arrangement::Grid => "grid",
            Arrangement::Monocle => "monocle",
            Arrangement::Manual => "manual",
        }
    }

    /// Whether the arrangement places the panes itself, rather than
    /// leaving them where splits put them.
    pub fn places(self) -> bool {
        !matches!(self, Arrangement::Scroll | Arrangement::Manual)
    }

    /// Whether it has a main pane, on a side of the others.
    pub fn has_main(self) -> bool {
        matches!(self, Arrangement::MainStack | Arrangement::Deck)
    }

    /// The key that picks it while arranging from the keyboard.
    pub fn key(self) -> char {
        match self {
            Arrangement::Scroll => 's',
            Arrangement::MainStack => 'm',
            Arrangement::Deck => 'd',
            Arrangement::Grid => 'g',
            Arrangement::Monocle => 'o',
            Arrangement::Manual => 'f',
        }
    }

    /// The one called `name`, as a command or a layout gives it, with `-`
    /// for `_` too.
    pub fn named(name: &str) -> Option<Arrangement> {
        let name = name.replace('-', "_");
        Arrangement::ALL.iter().copied().find(|a| a.name() == name)
    }
}

/// The side of a tab its main pane is on, in an arrangement with one.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MainSide {
    #[default]
    Left,
    Top,
    Right,
    Bottom,
}

impl MainSide {
    /// Every one, clockwise, the default first.
    pub const ALL: &'static [MainSide] = &[MainSide::Left, MainSide::Top, MainSide::Right, MainSide::Bottom];

    /// Its name where it's written down.
    pub fn name(self) -> &'static str {
        match self {
            MainSide::Left => "left",
            MainSide::Top => "top",
            MainSide::Right => "right",
            MainSide::Bottom => "bottom",
        }
    }

    /// The one after it clockwise, as turning the tab moves the main pane.
    pub fn turned(self, clockwise: bool) -> MainSide {
        let all = MainSide::ALL;
        let at = all.iter().position(|s| *s == self).unwrap_or(0);
        all[(at + if clockwise { 1 } else { all.len() - 1 }) % all.len()]
    }

    /// Whether the main pane is beside the others, rather than above or
    /// below them.
    pub fn beside(self) -> bool {
        matches!(self, MainSide::Left | MainSide::Right)
    }

    /// Whether the main pane comes after the others, to the right of them
    /// or below.
    pub fn after(self) -> bool {
        matches!(self, MainSide::Right | MainSide::Bottom)
    }

    pub fn named(name: &str) -> Option<MainSide> {
        let name = match name {
            "up" => "top",
            "down" => "bottom",
            name => name,
        };
        MainSide::ALL.iter().copied().find(|s| s.name() == name)
    }
}

/// How a tab arranges its panes: which arrangement, and for one with a
/// main pane, the side it's on, its share of the tab, and how many of the
/// first panes are main. A grid has `columns` columns, or with 0 about as
/// many as it has rows.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Arranged {
    pub arrangement: Arrangement,
    #[serde(default)]
    pub side: MainSide,
    #[serde(default = "main_share")]
    pub share: f64,
    #[serde(default = "one")]
    pub mains: usize,
    #[serde(default, skip_serializing_if = "is_zero")]
    pub columns: usize,
}

fn is_zero(n: &usize) -> bool {
    *n == 0
}

fn main_share() -> f64 {
    MAIN_SHARE
}

fn one() -> usize {
    1
}

impl Default for Arranged {
    fn default() -> Self {
        Arranged { arrangement: Arrangement::Manual, side: MainSide::Left, share: MAIN_SHARE, mains: 1, columns: 0 }
    }
}

impl Arranged {
    /// One with the settings an arrangement without a main pane has no use
    /// for as `defaults` has them.
    pub fn of(arrangement: Arrangement, defaults: Arranged) -> Arranged {
        Arranged { arrangement, ..defaults }
    }
}

/// What a pane only some Insulrs can show is (see `Shape::unshown`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Unshown<'a> {
    /// A program kept running, on another machine if it's named.
    Program(Option<&'a str>),
    /// A terminal, and the host it's on.
    Terminal(&'a str, &'a str),
    /// A pane of a kind this Insulr doesn't know, and that kind if it's
    /// named.
    Unknown(Option<&'a str>),
}

impl fmt::Display for Unshown<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Unshown::Program(Some(machine)) => write!(f, "A program kept running on {machine}"),
            Unshown::Program(None) => f.write_str("A program kept running for an application pane"),
            Unshown::Terminal(terminal, host) => write!(f, "Terminal {terminal} on {host}"),
            Unshown::Unknown(Some(kind)) => write!(f, "A pane of a kind this Insulr doesn't know ({kind})"),
            Unshown::Unknown(None) => f.write_str("A pane of a kind this Insulr doesn't know"),
        }
    }
}

/// How a tab's panes are laid out, for laying them out again: those that
/// can be brought back, which are the terminals insulrd keeps and the
/// viewers, or the panes a layout says to make.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Shape {
    /// A pane showing the terminal with this id.
    Terminal(String),
    /// A viewer showing this file, or listing this directory.
    Viewer(PathBuf),
    /// A pane a layout says to make, by its place among the layout tab's
    /// panes. Never written down.
    #[serde(skip)]
    Planned(usize),
    /// A program kept running for an application pane, by the id of what
    /// keeps it, the number of its view there, and the machine it runs on
    /// (see `paths::machine`), where an Insulr can show it. One written
    /// without a machine keeps its place, shown by none.
    App {
        app: String,
        view: u64,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        machine: Option<String>,
    },
    /// A terminal the insulrd of another machine keeps, by the host this
    /// machine links to it as (see `hosts`) and its id there, with what it
    /// takes to make its pane again. An Insulr without that host keeps its
    /// place.
    Far { host: String, terminal: String, saved: Value },
    /// A pane that was given a name, as it was typed.
    Named { name: String, pane: Box<Shape> },
    /// A pane that was given a color.
    Colored { color: String, pane: Box<Shape> },
    /// A pane that `insulr open` opened from a terminal, or that a program
    /// started there opened, by that terminal's id.
    Opened { by: String, pane: Box<Shape> },
    /// A pane that was given labels, as `KEY=VALUE` (see `label`).
    Labeled { labels: Labels, pane: Box<Shape> },
    /// Two parts with a divider between them, side by side or, with
    /// `down`, one above the other. `share` is the first part's share of
    /// both, which were `extent` pixels along.
    Split {
        down: bool,
        share: f64,
        #[serde(default)]
        extent: i32,
        first: Box<Shape>,
        second: Box<Shape>,
    },
    /// The columns of a tab that scrolls sideways, each with its share of
    /// the tab's width.
    Columns(Vec<(f64, Shape)>),
    /// A stack of panes, in their tabs' order, the one at `front` in front
    /// of the others, and where the stack lists them as tabs. `under` has
    /// for each pane the place of the pane its tab is under, if any.
    Stack {
        front: usize,
        #[serde(default, skip_serializing_if = "in_header")]
        tabs: StackTabs,
        #[serde(default, skip_serializing_if = "flat")]
        under: Vec<Option<usize>>,
        panes: Vec<Shape>,
    },
    /// A pane of a kind this Insulr doesn't know, as it was read: a newer
    /// Insulr wrote it, and it's written back as it was.
    #[serde(untagged)]
    Other(Value),
}

fn in_header(tabs: &StackTabs) -> bool {
    *tabs == StackTabs::Top
}

/// Whether no tab of a stack is under another.
fn flat(under: &[Option<usize>]) -> bool {
    under.iter().all(Option::is_none)
}

impl Shape {
    /// Its panes, in the order a tab's are counted in.
    pub fn panes(&self) -> Vec<&Shape> {
        match self {
            Shape::Split { first, second, .. } => [first.panes(), second.panes()].concat(),
            Shape::Columns(columns) => columns.iter().flat_map(|(_, column)| column.panes()).collect(),
            Shape::Stack { panes, .. } => panes.iter().flat_map(|pane| pane.panes()).collect(),
            Shape::Named { pane, .. }
            | Shape::Colored { pane, .. }
            | Shape::Opened { pane, .. }
            | Shape::Labeled { pane, .. } => pane.panes(),
            pane => vec![pane],
        }
    }

    /// The pane itself, when it's one with a name, a color, the terminal
    /// that opened it or labels.
    pub fn bare(&self) -> &Shape {
        match self {
            Shape::Named { pane, .. }
            | Shape::Colored { pane, .. }
            | Shape::Opened { pane, .. }
            | Shape::Labeled { pane, .. } => pane.bare(),
            shape => shape,
        }
    }

    /// The name a pane was given.
    pub fn name(&self) -> Option<&str> {
        match self {
            Shape::Named { name, .. } => Some(name),
            Shape::Colored { pane, .. } | Shape::Opened { pane, .. } | Shape::Labeled { pane, .. } => pane.name(),
            _ => None,
        }
    }

    /// The color a pane was given.
    pub fn color(&self) -> Option<&str> {
        match self {
            Shape::Colored { color, .. } => Some(color),
            Shape::Named { pane, .. } | Shape::Opened { pane, .. } | Shape::Labeled { pane, .. } => pane.color(),
            _ => None,
        }
    }

    /// The id of the terminal that opened a pane.
    pub fn opener(&self) -> Option<&str> {
        match self {
            Shape::Opened { by, .. } => Some(by),
            Shape::Named { pane, .. } | Shape::Colored { pane, .. } | Shape::Labeled { pane, .. } => pane.opener(),
            _ => None,
        }
    }

    /// The labels a pane was given.
    pub fn labels(&self) -> Option<&Labels> {
        match self {
            Shape::Labeled { labels, .. } => Some(labels),
            Shape::Named { pane, .. } | Shape::Colored { pane, .. } | Shape::Opened { pane, .. } => pane.labels(),
            _ => None,
        }
    }

    /// What tells a pane from every other, wherever it's shown: the
    /// terminal or the file it shows, or the program and the machine, as
    /// it's written down. A far terminal is its host and id, whatever was
    /// written down to make its pane again.
    pub fn identity(&self) -> String {
        match self.bare() {
            Shape::Far { host, terminal, .. } => {
                let far = Shape::Far { host: host.clone(), terminal: terminal.clone(), saved: Value::Null };
                serde_json::to_string(&far).unwrap_or_default()
            }
            shape => serde_json::to_string(shape).unwrap_or_default(),
        }
    }

    /// What a pane only some Insulrs can show is, for saying so in its
    /// place where it can't be. `None` for one every Insulr can.
    pub fn unshown(&self) -> Option<Unshown<'_>> {
        match self.bare() {
            Shape::App { machine, .. } => Some(Unshown::Program(machine.as_deref())),
            Shape::Far { host, terminal, .. } => Some(Unshown::Terminal(terminal, host)),
            Shape::Other(value) => {
                // As an Insulr that knows it wrote it: `{"kind": ...}`.
                let kind = value.as_object().and_then(|map| map.keys().next()).map(String::as_str);
                Some(Unshown::Unknown(kind.or(value.as_str())))
            }
            _ => None,
        }
    }

    /// The shape without the panes `keep` turns away, the rest taking
    /// their places. `None` when none is left.
    pub fn pruned(&self, keep: &dyn Fn(&Shape) -> bool) -> Option<Shape> {
        match self {
            Shape::Named { name, pane } => {
                pane.pruned(keep).map(|pane| Shape::Named { name: name.clone(), pane: Box::new(pane) })
            }
            Shape::Colored { color, pane } => {
                pane.pruned(keep).map(|pane| Shape::Colored { color: color.clone(), pane: Box::new(pane) })
            }
            Shape::Opened { by, pane } => {
                pane.pruned(keep).map(|pane| Shape::Opened { by: by.clone(), pane: Box::new(pane) })
            }
            Shape::Labeled { labels, pane } => {
                pane.pruned(keep).map(|pane| Shape::Labeled { labels: labels.clone(), pane: Box::new(pane) })
            }
            Shape::Split { down, share, extent, first, second } => match (first.pruned(keep), second.pruned(keep)) {
                (Some(first), Some(second)) => Some(Shape::Split {
                    down: *down,
                    share: *share,
                    extent: *extent,
                    first: Box::new(first),
                    second: Box::new(second),
                }),
                (one, other) => one.or(other),
            },
            Shape::Columns(columns) => {
                let left: Vec<(f64, Shape)> =
                    columns.iter().filter_map(|(share, column)| Some((*share, column.pruned(keep)?))).collect();
                (!left.is_empty()).then_some(Shape::Columns(left))
            }
            Shape::Stack { front, tabs, under, panes } => {
                let left: Vec<(usize, Shape)> =
                    panes.iter().enumerate().filter_map(|(i, pane)| Some((i, pane.pruned(keep)?))).collect();
                // The one in front, else the one that stays after it, else
                // the last.
                let front = left.iter().position(|(i, _)| i >= front).unwrap_or(left.len().saturating_sub(1));
                let kept: Vec<usize> = left.iter().map(|(i, _)| *i).collect();
                let under = kept_parents(under, &kept);
                stacked_shape(front, *tabs, under, left.into_iter().map(|(_, pane)| pane).collect())
            }
            Shape::Terminal(_)
            | Shape::Viewer(_)
            | Shape::Planned(_)
            | Shape::App { .. }
            | Shape::Far { .. }
            | Shape::Other(_) => keep(self).then(|| self.clone()),
        }
    }

    /// Whether `other` lays the same panes out the same way. A divider is
    /// where it was when it's within a pixel or so of it, and how many
    /// pixels a split had along doesn't count.
    fn same(&self, other: &Shape) -> bool {
        match (self, other) {
            (
                Shape::Split { down, share, extent, first, second },
                Shape::Split { down: down2, share: share2, extent: extent2, first: first2, second: second2 },
            ) => {
                down == down2 && near(*share, *share2, *extent, *extent2) && first.same(first2) && second.same(second2)
            }
            (Shape::Columns(these), Shape::Columns(those)) => {
                these.len() == those.len()
                    && these.iter().zip(those).all(|((a, this), (b, that))| near(*a, *b, 0, 0) && this.same(that))
            }
            (
                Shape::Stack { front, tabs, under, panes },
                Shape::Stack { front: front2, tabs: tabs2, under: under2, panes: panes2 },
            ) => {
                front == front2
                    && tabs == tabs2
                    && under == under2
                    && panes.len() == panes2.len()
                    && panes.iter().zip(panes2).all(|(this, that)| this.same(that))
            }
            (Shape::Named { name, pane }, Shape::Named { name: name2, pane: pane2 }) => {
                name == name2 && pane.same(pane2)
            }
            (Shape::Colored { color, pane }, Shape::Colored { color: color2, pane: pane2 }) => {
                color == color2 && pane.same(pane2)
            }
            (Shape::Opened { by, pane }, Shape::Opened { by: by2, pane: pane2 }) => by == by2 && pane.same(pane2),
            (Shape::Labeled { labels, pane }, Shape::Labeled { labels: labels2, pane: pane2 }) => {
                labels == labels2 && pane.same(pane2)
            }
            // What each Insulr showing it would write down to make it again
            // can differ, and changes nothing shown.
            (Shape::Far { .. }, Shape::Far { .. }) => self.identity() == other.identity(),
            (this, that) => this == that,
        }
    }

    /// Whether `other` lays other panes out, or the same ones another way,
    /// whatever size each Insulr showing them has them at.
    pub fn differs(&self, other: &Shape) -> bool {
        !self.same(other)
    }
}

/// Whether two shares of something `extent` and `extent2` pixels along,
/// where that's known, put a divider in the same place: within a pixel and
/// a half of each other on the smaller, which is as close as an Insulr
/// showing it at another size comes.
fn near(share: f64, share2: f64, extent: i32, extent2: i32) -> bool {
    let along = match (extent.max(0), extent2.max(0)) {
        (0, along) | (along, 0) => along,
        (a, b) => a.min(b),
    };
    let slack = if along > 0 { (1.5 / f64::from(along)).max(0.001) } else { 0.002 };
    (share - share2).abs() <= slack
}

/// A pane's labels, by their keys: what programs that open panes mark them
/// with, for themselves to find them by. Insulr doesn't read them.
pub type Labels = BTreeMap<String, String>;

/// The most labels a pane has.
pub const MOST_LABELS: usize = 64;

/// A label as `insulr` takes it, `KEY=VALUE`, as its key and value. A key
/// is up to 64 letters, digits and `-_./:` characters; the value, after
/// the first `=`, is up to 1024 bytes of anything but control characters,
/// and can be empty.
pub fn label(text: &str) -> Result<(String, String), String> {
    let Some((key, value)) = text.split_once('=') else {
        return Err(format!("a label is KEY=VALUE, and {text:?} has no ="));
    };
    let fits = |c: char| c.is_alphanumeric() || "-_./:".contains(c);
    if key.is_empty() || key.chars().count() > 64 || !key.chars().all(fits) {
        return Err(format!(
            "{key:?} can't be a label's key, which is 1 to 64 letters, digits, and - _ . / : characters"
        ));
    }
    if value.len() > 1024 || value.chars().any(char::is_control) {
        return Err(format!("the label {key}'s value is more than 1024 bytes, or has a control character"));
    }
    Ok((key.to_string(), value.to_string()))
}

/// The shape of a stack of `panes`: the pane itself when there's one, none
/// when there are none.
pub fn stacked_shape(front: usize, tabs: StackTabs, under: Vec<Option<usize>>, mut panes: Vec<Shape>) -> Option<Shape> {
    match panes.len() {
        0 => None,
        1 => panes.pop(),
        _ => Some(Shape::Stack { front, tabs, under: if flat(&under) { Vec::new() } else { under }, panes }),
    }
}

/// What's left of a tree when only the nodes at `kept` stay, in their
/// order, given each node's parent by its place (`parents`): each kept
/// node's parent is the nearest of its ancestors that stays, by its place
/// among those.
pub fn kept_parents(parents: &[Option<usize>], kept: &[usize]) -> Vec<Option<usize>> {
    kept.iter()
        .map(|&i| {
            let mut up = parents.get(i).copied().flatten();
            // A node's ancestors come before it. Nothing here makes a cycle,
            // but don't hang on one read from a file.
            for _ in 0..parents.len() {
                let p = up.filter(|&p| p < i)?;
                if let Some(at) = kept.iter().position(|&k| k == p) {
                    return Some(at);
                }
                up = parents.get(p).copied().flatten();
            }
            None
        })
        .collect()
}

impl Tab {
    /// Whether `other` is the same tab showing the same, leaving out what
    /// each Insulr showing it has its own of: its active pane, and how
    /// many pixels its splits had along. Its place in the mixed list is
    /// left to `Windows::differs`, which knows the window's other tabs.
    pub fn differs(&self, other: &Tab) -> bool {
        !self.same(other, false)
    }

    fn same(&self, other: &Tab, exactly: bool) -> bool {
        let arranged = match (&self.arranged, &other.arranged) {
            (Some(a), Some(b)) => {
                (a.arrangement, a.side, a.mains, a.columns) == (b.arrangement, b.side, b.mains, b.columns)
                    && near(a.share, b.share, 0, 0)
            }
            (None, None) => true,
            _ => false,
        };
        self.id == other.id
            && self.title == other.title
            && self.parent == other.parent
            && self.color == other.color
            && arranged
            && self.scroll_columns == other.scroll_columns
            && self.rest == other.rest
            && self.shape.same(&other.shape)
            && (!exactly || (self.active == other.active && self.mixed == other.mixed))
    }
}

impl Peek {
    /// Peek `id` of tab `tab`, whose panes are laid out as `shape` and were
    /// opened as `types`.
    pub fn new(id: String, tab: Option<String>, shape: Shape, mut types: Vec<Option<String>>) -> Peek {
        if types.iter().all(Option::is_none) {
            types.clear();
        }
        Peek { id, tab, shape, types, rest: Map::new() }
    }

    /// The peek without the panes `keep` turns away. `None` when none is
    /// left.
    fn pruned(&self, keep: &dyn Fn(&Shape) -> bool) -> Option<Peek> {
        let shape = self.shape.pruned(keep)?;
        let panes = self.shape.panes();
        let types = panes.iter().zip(&self.types).filter(|(pane, _)| keep(pane)).map(|(_, name)| name.clone());
        let peek = Peek::new(self.id.clone(), self.tab.clone(), shape, types.collect());
        Some(Peek { rest: self.rest.clone(), ..peek })
    }

    /// Whether `other` is another peek, or shows or belongs to something
    /// else.
    pub fn differs(&self, other: &Peek) -> bool {
        self.id != other.id
            || self.tab != other.tab
            || self.types != other.types
            || self.rest != other.rest
            || self.shape.differs(&other.shape)
    }
}

impl View {
    /// The view `name` with the tabs of `seen` that have a shape, and
    /// `peeks`. A tab under one that's left out moves up to what that one
    /// was under. `None` when there's neither.
    pub fn new(name: &str, seen: Vec<Seen>, selected: usize, peeks: Vec<Peek>) -> Option<View> {
        let kept: Vec<bool> = seen.iter().map(|tab| tab.shape.is_some()).collect();
        // Where each tab that stays ends up.
        let places: Vec<usize> = kept
            .iter()
            .scan(0, |next, kept| {
                let place = *next;
                *next += usize::from(*kept);
                Some(place)
            })
            .collect();
        let parents: Vec<Option<usize>> = seen.iter().map(|tab| tab.parent).collect();
        let parent_of = |i: usize| {
            let mut parent = parents[i].filter(|p| *p < i);
            while let Some(p) = parent.filter(|p| !kept[*p]) {
                parent = parents[p].filter(|above| *above < p);
            }
            parent.map(|p| places[p])
        };
        let tabs: Vec<Tab> = seen
            .iter()
            .enumerate()
            .filter_map(|(i, tab)| {
                let shape = tab.shape.clone()?;
                Some(Tab {
                    id: tab.id.clone(),
                    title: tab.title.clone(),
                    parent: parent_of(i),
                    active: tab.active,
                    color: tab.color.clone(),
                    mixed: tab.mixed,
                    arranged: tab.arranged,
                    scroll_columns: tab.scroll_columns,
                    shape,
                    rest: tab.rest.clone(),
                })
            })
            .collect();
        if tabs.is_empty() && peeks.is_empty() {
            return None;
        }
        // The tab shown, else the one before it that stays.
        let mut before = kept.iter().take(selected.saturating_add(1));
        let selected = before.rposition(|kept| *kept).map_or(0, |i| places[i]);
        Some(View { name: name.to_string(), selected, tabs, peeks, rest: Map::new() })
    }

    /// The view without the panes `keep` turns away.
    fn pruned(&self, keep: &dyn Fn(&Shape) -> bool) -> Option<View> {
        let seen = self
            .tabs
            .iter()
            .map(|tab| {
                // The active pane's place among those that stay.
                let panes = tab.shape.panes();
                let active = tab.active.filter(|at| panes.get(*at).is_some_and(|pane| keep(pane)));
                Seen {
                    id: tab.id.clone(),
                    shape: tab.shape.pruned(keep),
                    title: tab.title.clone(),
                    parent: tab.parent,
                    active: active.map(|at| panes[..at].iter().filter(|pane| keep(pane)).count()),
                    color: tab.color.clone(),
                    mixed: tab.mixed,
                    arranged: tab.arranged,
                    scroll_columns: tab.scroll_columns,
                    rest: tab.rest.clone(),
                }
            })
            .collect();
        let peeks = self.peeks.iter().filter_map(|peek| peek.pruned(keep)).collect();
        let mut view = View::new(&self.name, seen, self.selected, peeks)?;
        view.rest = self.rest.clone();
        Some(view)
    }
}

impl Windows {
    /// The document `value` is, or nothing when it isn't one. `Err` has the
    /// version of one in a newer format than this Insulr's, which it
    /// mustn't put another in the place of.
    pub fn of(mut value: Value) -> Result<Windows, u32> {
        let version = value.get("version").and_then(Value::as_u64).unwrap_or(0);
        if version > u64::from(VERSION) {
            return Err(u32::try_from(version).unwrap_or(u32::MAX));
        }
        if let Some(map) = value.as_object_mut() {
            map.remove("version");
        }
        Ok(serde_json::from_value(value).unwrap_or_default())
    }

    /// The document as it's kept, with the format's version.
    pub fn value(&self) -> Value {
        let mut map = Map::new();
        map.insert("version".into(), VERSION.into());
        map.insert("windows".into(), serde_json::to_value(&self.windows).unwrap_or_default());
        map.extend(
            self.rest.iter().filter(|(key, _)| *key != "version").map(|(key, value)| (key.clone(), value.clone())),
        );
        Value::Object(map)
    }

    /// The document without the views `known` doesn't know and the panes
    /// `keep` turns away, and without the tabs, views and windows that
    /// leaves empty.
    pub fn pruned(&self, known: &dyn Fn(&str) -> bool, keep: &dyn Fn(&Shape) -> bool) -> Windows {
        let windows = self
            .windows
            .iter()
            .filter_map(|window| {
                let views = window.views.iter().filter(|view| known(&view.name));
                let views: Vec<View> = views.filter_map(|view| view.pruned(keep)).collect();
                (!views.is_empty()).then(|| Window {
                    id: window.id.clone(),
                    profile: window.profile.clone(),
                    view: window.view.clone(),
                    views,
                    rest: window.rest.clone(),
                })
            })
            .collect();
        Windows { windows, rest: self.rest.clone() }
    }

    /// Every tab, with its window and its view.
    pub fn tabs(&self) -> impl Iterator<Item = (&Window, &View, &Tab)> {
        self.windows
            .iter()
            .flat_map(|window| window.views.iter().map(move |view| (window, view)))
            .flat_map(|(window, view)| view.tabs.iter().map(move |tab| (window, view, tab)))
    }

    /// Every peek, with its window and the view its panes run in.
    pub fn peeks(&self) -> impl Iterator<Item = (&Window, &View, &Peek)> {
        self.windows
            .iter()
            .flat_map(|window| window.views.iter().map(move |view| (window, view)))
            .flat_map(|(window, view)| view.peeks.iter().map(move |peek| (window, view, peek)))
    }

    /// Every pane, as `Shape::panes` gives a tab's: the tabs', then the
    /// peeks'.
    pub fn panes(&self) -> impl Iterator<Item = &Shape> {
        let peeks = self.peeks().flat_map(|(_, _, peek)| peek.shape.panes());
        self.tabs().flat_map(|(_, _, tab)| tab.shape.panes()).chain(peeks)
    }

    /// The terminals in it.
    pub fn terminals(&self) -> Vec<&str> {
        self.panes().filter_map(|pane| if let Shape::Terminal(id) = pane { Some(id.as_str()) } else { None }).collect()
    }

    /// Takes from `other` what it says of the same windows, views, tabs and
    /// peeks that this Insulr doesn't know, so that it's written back.
    pub fn keep_rest_of(&mut self, other: &Windows) {
        self.rest.clone_from(&other.rest);
        let tabs: HashMap<&str, &Tab> =
            other.tabs().filter_map(|(_, _, tab)| Some((tab.id.as_deref()?, tab))).collect();
        let peeks: HashMap<&str, &Peek> = other.peeks().map(|(_, _, peek)| (peek.id.as_str(), peek)).collect();
        for window in &mut self.windows {
            let was = other.windows.iter().find(|w| w.id == window.id);
            if let Some(was) = was {
                window.rest.clone_from(&was.rest);
            }
            for view in &mut window.views {
                if let Some(was) = was.and_then(|w| w.views.iter().find(|v| v.name == view.name)) {
                    view.rest.clone_from(&was.rest);
                }
                for tab in &mut view.tabs {
                    if let Some(was) = tab.id.as_deref().and_then(|id| tabs.get(id)) {
                        tab.rest.clone_from(&was.rest);
                    }
                }
                for peek in &mut view.peeks {
                    if let Some(was) = peeks.get(peek.id.as_str()) {
                        peek.rest.clone_from(&was.rest);
                    }
                }
            }
        }
    }

    /// Whether `other` has other windows, or shows something else in them,
    /// leaving out what each Insulr showing them has its own of: the order
    /// of the windows, the profile and the view each shows, the tab each
    /// view shows, each tab's active pane, which peek was hidden last, and
    /// how many pixels a split had along (its share is what counts). Places
    /// in a window's mixed list count by their order alone.
    pub fn differs(&self, other: &Windows) -> bool {
        if self.windows.len() != other.windows.len() || self.rest != other.rest {
            return true;
        }
        let by_id = |windows: &Windows| {
            let mut windows: Vec<Window> = windows.windows.clone();
            windows.sort_by(|a, b| a.id.cmp(&b.id));
            windows
        };
        by_id(self).iter().zip(&by_id(other)).any(|(a, b)| a.differs(b))
    }

    /// Whether `other` is the same document but for what's too little to
    /// put again: a divider a pixel from where it was, and how many pixels
    /// a split had along.
    pub fn same(&self, other: &Windows) -> bool {
        self.rest == other.rest
            && self.windows.len() == other.windows.len()
            && self.windows.iter().zip(&other.windows).all(|(a, b)| {
                a.id == b.id
                    && a.profile == b.profile
                    && a.view == b.view
                    && a.rest == b.rest
                    && a.views.len() == b.views.len()
                    && a.views.iter().zip(&b.views).all(|(a, b)| {
                        a.name == b.name
                            && a.selected == b.selected
                            && a.rest == b.rest
                            && a.tabs.len() == b.tabs.len()
                            && a.tabs.iter().zip(&b.tabs).all(|(a, b)| a.same(b, true))
                            && a.peeks.len() == b.peeks.len()
                            && a.peeks.iter().zip(&b.peeks).all(|(a, b)| !a.differs(b))
                    })
            })
    }
}

/// The places `places` has in a mixed list by their order alone: for each
/// that has one, where it comes among those that do, and the same for the
/// one it's under. The places themselves count the tabs each Insulr has
/// that the others don't.
pub fn mixed_order(places: &[Option<MixedPlace>]) -> Vec<Option<(usize, Option<usize>)>> {
    let mut all: Vec<usize> = places.iter().filter_map(|place| Some(place.as_ref()?.at)).collect();
    all.sort_unstable();
    let rank = |at: usize| all.iter().position(|place| *place == at);
    places
        .iter()
        .map(|place| {
            let place = place.as_ref()?;
            Some((rank(place.at)?, place.under.and_then(rank)))
        })
        .collect()
}

impl Window {
    /// Each tab's place in the mixed list, by order alone.
    fn mixed(&self) -> Vec<Option<(usize, Option<usize>)>> {
        let places: Vec<Option<MixedPlace>> =
            self.views.iter().flat_map(|view| &view.tabs).map(|tab| tab.mixed).collect();
        mixed_order(&places)
    }

    fn differs(&self, other: &Window) -> bool {
        if self.id != other.id || self.rest != other.rest || self.views.len() != other.views.len() {
            return true;
        }
        let by_name = |window: &Window| {
            let mut views: Vec<View> = window.views.clone();
            views.sort_by(|a, b| a.name.cmp(&b.name));
            for view in &mut views {
                view.peeks.sort_by(|a, b| a.id.cmp(&b.id));
            }
            Window { views, ..window.clone() }
        };
        let (this, that) = (by_name(self), by_name(other));
        this.mixed() != that.mixed()
            || this.views.iter().zip(&that.views).any(|(a, b)| {
                a.name != b.name
                    || a.rest != b.rest
                    || a.tabs.len() != b.tabs.len()
                    || a.tabs.iter().zip(&b.tabs).any(|(a, b)| a.differs(b))
                    || a.peeks.len() != b.peeks.len()
                    || a.peeks.iter().zip(&b.peeks).any(|(a, b)| a.differs(b))
            })
    }
}

/// The accent colors, which panes and tabs can have by name.
pub const ACCENT_COLORS: [&str; 9] = ["blue", "teal", "green", "yellow", "orange", "red", "pink", "purple", "slate"];

/// Whether `name` is a color a pane or a tab can have: one of the accent
/// colors, or any other as `#rrggbb`.
pub fn is_color(name: &str) -> bool {
    ACCENT_COLORS.contains(&name)
        || name.strip_prefix('#').is_some_and(|hex| hex.len() == 6 && hex.chars().all(|c| c.is_ascii_hexdigit()))
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn terminal(id: &str) -> Shape {
        Shape::Terminal(id.into())
    }

    fn viewer(path: &str) -> Shape {
        Shape::Viewer(path.into())
    }

    fn split(first: Shape, second: Shape) -> Shape {
        Shape::Split { down: false, share: 0.3, extent: 900, first: Box::new(first), second: Box::new(second) }
    }

    fn tab(shape: Shape) -> Tab {
        Tab {
            id: None,
            title: None,
            parent: None,
            active: None,
            color: None,
            mixed: None,
            arranged: None,
            scroll_columns: None,
            shape,
            rest: Map::new(),
        }
    }

    fn view(name: &str, selected: usize, tabs: Vec<Tab>) -> View {
        View { name: name.into(), selected, tabs, peeks: Vec::new(), rest: Map::new() }
    }

    fn peek(id: &str, tab: Option<&str>, shape: Shape) -> Peek {
        Peek::new(id.into(), tab.map(String::from), shape, Vec::new())
    }

    fn stack(front: usize, panes: Vec<Shape>) -> Shape {
        Shape::Stack { front, tabs: StackTabs::Top, under: Vec::new(), panes }
    }

    fn window(id: &str, profile: &str, shown: Option<&str>, views: Vec<View>) -> Window {
        Window { id: id.into(), profile: profile.into(), view: shown.map(String::from), views, rest: Map::new() }
    }

    fn windows(windows: Vec<Window>) -> Windows {
        Windows { windows, rest: Map::new() }
    }

    /// Whether a pane is one of the terminals `ids`, or something else.
    fn only<'a>(ids: &'a [&'a str]) -> impl Fn(&Shape) -> bool + 'a {
        move |pane| match pane {
            Shape::Terminal(id) => ids.contains(&id.as_str()),
            _ => true,
        }
    }

    #[test]
    fn kept_nodes_go_under_their_nearest_kept_ancestor() {
        // 0
        //   1
        //     2
        //   3
        // 4
        let parents = [None, Some(0), Some(1), Some(0), None];
        assert_eq!(kept_parents(&parents, &[0, 1, 2, 3, 4]), parents);
        assert_eq!(kept_parents(&parents, &[0, 2, 3]), [None, Some(0), Some(0)]);
        assert_eq!(kept_parents(&parents, &[2, 4]), [None, None]);
        assert_eq!(kept_parents(&[Some(1), Some(0)], &[0]), [None]);
    }

    #[test]
    fn named_panes_keep_their_names() {
        let named = |name: &str, pane: Shape| Shape::Named { name: name.into(), pane: Box::new(pane) };
        let shape = split(named("api ${directory_name}", terminal("a")), split(terminal("b"), viewer("/r.md")));
        // It counts as the pane it names, for the active pane's place too.
        assert_eq!(shape.panes(), [&terminal("a"), &terminal("b"), &viewer("/r.md")]);
        let text = serde_json::to_string(&shape).unwrap();
        assert_eq!(serde_json::from_str::<Shape>(&text).unwrap(), shape);
        // The name goes where its pane does, and with it.
        assert_eq!(
            shape.pruned(&only(&["a"])),
            Some(split(named("api ${directory_name}", terminal("a")), viewer("/r.md")))
        );
        assert_eq!(shape.pruned(&only(&["b"])), Some(split(terminal("b"), viewer("/r.md"))));
        // One without a name is its pane alone.
        let plain: Shape = serde_json::from_str(r#"{"terminal":"a"}"#).unwrap();
        assert_eq!(plain, terminal("a"));
    }

    #[test]
    fn colored_panes_keep_their_colors() {
        let colored = |color: &str, pane: Shape| Shape::Colored { color: color.into(), pane: Box::new(pane) };
        let named = Shape::Named { name: "prod".into(), pane: Box::new(colored("red", terminal("a"))) };
        let shape = split(named.clone(), colored("teal", terminal("b")));
        assert_eq!(shape.panes(), [&terminal("a"), &terminal("b")]);
        let text = serde_json::to_string(&shape).unwrap();
        assert_eq!(serde_json::from_str::<Shape>(&text).unwrap(), shape);
        assert_eq!(shape.pruned(&only(&["a"])), Some(named.clone()));
        assert_eq!(shape.pruned(&only(&[])), None);
        assert_eq!((named.name(), named.color(), named.bare()), (Some("prod"), Some("red"), &terminal("a")));
        assert_eq!(named.identity(), terminal("a").identity());
    }

    #[test]
    fn panes_keep_their_labels() {
        let labels =
            |pairs: &[(&str, &str)]| -> Labels { pairs.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect() };
        let labeled =
            |pairs: &[(&str, &str)], pane: Shape| Shape::Labeled { labels: labels(pairs), pane: Box::new(pane) };
        let opened = Shape::Opened { by: "a".into(), pane: Box::new(labeled(&[("role", "server")], terminal("b"))) };
        let named = Shape::Named { name: "web".into(), pane: Box::new(opened) };
        let text = serde_json::to_string(&labeled(&[("role", "server")], terminal("b"))).unwrap();
        assert_eq!(text, r#"{"labeled":{"labels":{"role":"server"},"pane":{"terminal":"b"}}}"#);
        assert_eq!(serde_json::from_str::<Shape>(&text).unwrap(), labeled(&[("role", "server")], terminal("b")));
        assert_eq!(named.labels(), Some(&labels(&[("role", "server")])));
        assert_eq!((named.name(), named.opener(), named.bare()), (Some("web"), Some("a"), &terminal("b")));
        assert_eq!(terminal("b").labels(), None);
        assert_eq!(split(terminal("a"), named.clone()).panes(), [&terminal("a"), &terminal("b")]);
        assert_eq!(split(terminal("a"), named.clone()).pruned(&only(&["b"])), Some(named));
        assert!(labeled(&[("role", "server")], terminal("b")).differs(&labeled(&[("role", "db")], terminal("b"))));
    }

    #[test]
    fn labels_are_read_as_typed() {
        assert_eq!(label("role=server"), Ok(("role".into(), "server".into())));
        assert_eq!(label("task=fix bug=12"), Ok(("task".into(), "fix bug=12".into())), "the first = ends the key");
        assert_eq!(label("empty="), Ok(("empty".into(), String::new())));
        assert_eq!(label("app.example/run-id=7"), Ok(("app.example/run-id".into(), "7".into())));
        for bad in ["role", "=server", "two words=x", "tab\tkey=x", "line=a\nb"] {
            assert!(label(bad).is_err(), "{bad:?}");
        }
        assert!(label(&format!("{}=x", "k".repeat(65))).is_err());
        assert!(label(&format!("k={}", "v".repeat(1025))).is_err());
    }

    #[test]
    fn panes_keep_the_terminal_that_opened_them() {
        let opened = |by: &str, pane: Shape| Shape::Opened { by: by.into(), pane: Box::new(pane) };
        let colored = Shape::Colored { color: "red".into(), pane: Box::new(opened("a", terminal("b"))) };
        let named = Shape::Named { name: "server".into(), pane: Box::new(colored) };
        let shape = split(terminal("a"), split(named.clone(), opened("a", viewer("/r.md"))));
        assert_eq!(shape.panes(), [&terminal("a"), &terminal("b"), &viewer("/r.md")]);
        let text = serde_json::to_string(&opened("a", terminal("b"))).unwrap();
        assert_eq!(text, r#"{"opened":{"by":"a","pane":{"terminal":"b"}}}"#);
        assert_eq!(serde_json::from_str::<Shape>(&text).unwrap(), opened("a", terminal("b")));
        let text = serde_json::to_string(&shape).unwrap();
        assert_eq!(serde_json::from_str::<Shape>(&text).unwrap(), shape);
        assert_eq!(
            (named.name(), named.color(), named.opener(), named.bare()),
            (Some("server"), Some("red"), Some("a"), &terminal("b"))
        );
        assert_eq!(named.identity(), terminal("b").identity());
        assert_eq!(terminal("a").opener(), None);
        // It stays with its pane when the terminal that opened it goes.
        assert_eq!(shape.pruned(&only(&["b"])), Some(split(named, opened("a", viewer("/r.md")))));
        assert_eq!(shape.pruned(&only(&["a"])), Some(split(terminal("a"), opened("a", viewer("/r.md")))));
        assert!(opened("a", terminal("b")).differs(&opened("c", terminal("b"))));
        assert!(opened("a", terminal("b")).differs(&terminal("b")));
    }

    #[test]
    fn stacks_come_back_together() {
        let stack =
            |front: usize, panes: Vec<Shape>| Shape::Stack { front, tabs: StackTabs::Top, under: vec![], panes };
        let named = Shape::Named { name: "logs".into(), pane: Box::new(terminal("b")) };
        let shape = split(terminal("a"), stack(1, vec![named.clone(), viewer("/r.md"), terminal("c")]));
        // Each counts as a pane of the tab, in its tabs' order.
        assert_eq!(shape.panes(), [&terminal("a"), &terminal("b"), &viewer("/r.md"), &terminal("c")]);
        let text = serde_json::to_string(&shape).unwrap();
        assert!(text.contains(r#"{"stack":{"front":1,"panes":["#), "{text}");
        assert_eq!(serde_json::from_str::<Shape>(&text).unwrap(), shape);
        // One that ended leaves the rest, with the same one in front.
        assert_eq!(
            shape.pruned(&only(&["a", "c"])),
            Some(split(terminal("a"), stack(0, vec![viewer("/r.md"), terminal("c")])))
        );
        // The one in front gone, the one after it comes forward, else the
        // last.
        let terminals = |pane: &Shape| matches!(pane, Shape::Terminal(_));
        assert_eq!(shape.pruned(&terminals), Some(split(terminal("a"), stack(1, vec![named.clone(), terminal("c")]))));
        let back = stack(2, vec![terminal("a"), terminal("b"), terminal("c")]);
        assert_eq!(back.pruned(&only(&["a", "b"])), Some(stack(1, vec![terminal("a"), terminal("b")])));
        // One left is a pane on its own, and none leaves nothing.
        assert_eq!(back.pruned(&only(&["b"])), Some(terminal("b")));
        assert_eq!(back.pruned(&only(&[])), None);
        assert_eq!(shape.pruned(&only(&["b"])), Some(stack(1, vec![named, viewer("/r.md")])));
        // Where a stack lists its tabs is kept when it isn't the header,
        // and stays with the panes left.
        let side =
            Shape::Stack { front: 0, tabs: StackTabs::Left, under: vec![], panes: vec![terminal("a"), terminal("b")] };
        let text = serde_json::to_string(&side).unwrap();
        assert!(text.contains(r#""tabs":"left""#), "{text}");
        assert_eq!(serde_json::from_str::<Shape>(&text).unwrap(), side);
        let three = Shape::Stack {
            front: 0,
            tabs: StackTabs::Right,
            under: vec![],
            panes: ["a", "b", "c"].map(terminal).to_vec(),
        };
        assert_eq!(
            three.pruned(&only(&["a", "c"])),
            Some(Shape::Stack {
                front: 0,
                tabs: StackTabs::Right,
                under: vec![],
                panes: vec![terminal("a"), terminal("c")]
            })
        );
    }

    #[test]
    fn stacked_tabs_keep_their_tree() {
        // a
        //   b
        //     c
        //   d
        let tree = Shape::Stack {
            front: 0,
            tabs: StackTabs::Left,
            under: vec![None, Some(0), Some(1), Some(0)],
            panes: ["a", "b", "c", "d"].map(terminal).to_vec(),
        };
        let text = serde_json::to_string(&tree).unwrap();
        assert!(text.contains(r#""under":[null,0,1,0]"#), "{text}");
        assert_eq!(serde_json::from_str::<Shape>(&text).unwrap(), tree);
        // One that ended leaves the tabs under it under the one it was
        // under, and none under another is no tree at all.
        let left = |under: Vec<Option<usize>>, panes: &[&str]| Shape::Stack {
            front: 0,
            tabs: StackTabs::Left,
            under,
            panes: panes.iter().map(|p| terminal(p)).collect(),
        };
        assert_eq!(tree.pruned(&only(&["a", "c", "d"])), Some(left(vec![None, Some(0), Some(0)], &["a", "c", "d"])));
        assert_eq!(tree.pruned(&only(&["b", "c"])), Some(left(vec![None, Some(0)], &["b", "c"])));
        assert_eq!(tree.pruned(&only(&["a", "b"])), Some(left(vec![None, Some(0)], &["a", "b"])));
        assert_eq!(tree.pruned(&only(&["c", "d"])), Some(left(vec![], &["c", "d"])));
        assert!(!serde_json::to_string(&left(vec![], &["c", "d"])).unwrap().contains("under"));
    }

    #[test]
    fn tabs_with_nothing_to_bring_back_are_left_out() {
        // 0: a   1: (browser, under 0)   2: b (under 1)   3: (application)   4: c
        let seen = || {
            let tab = |shape: Option<Shape>, title: Option<&str>, parent| Seen {
                shape,
                title: title.map(String::from),
                parent,
                color: title.map(|_| "teal".to_string()),
                ..Seen::default()
            };
            vec![
                tab(Some(terminal("a")), None, None),
                tab(None, None, Some(0)),
                tab(Some(terminal("b")), Some("logs"), Some(1)),
                tab(None, None, None),
                tab(Some(terminal("c")), None, None),
            ]
        };
        let view = View::new("api", seen(), 3, Vec::new()).unwrap();
        assert_eq!(view.tabs.iter().map(|t| t.shape.clone()).collect::<Vec<_>>(), ["a", "b", "c"].map(terminal));
        // b moves up to a, which the tab between them was under
        assert_eq!(view.tabs.iter().map(|t| t.parent).collect::<Vec<_>>(), [None, Some(0), None]);
        assert_eq!(view.tabs[1].title.as_deref(), Some("logs"));
        assert_eq!(view.tabs[1].color.as_deref(), Some("teal"));
        // the tab shown had nothing: the one before it that has
        assert_eq!(view.selected, 1);
        assert_eq!(View::new("api", seen(), 4, Vec::new()).unwrap().selected, 2);
        assert_eq!(View::new("api", vec![Seen::default()], 0, Vec::new()), None);
    }

    #[test]
    fn a_view_with_only_peeks_stays() {
        // Its one tab has a browser, which isn't kept.
        let of = |peeks: Vec<Peek>| View::new("api", vec![Seen::default()], 0, peeks);
        let view = of(vec![peek("p1", None, terminal("a"))]).unwrap();
        assert_eq!((view.selected, view.tabs.len(), view.peeks.len()), (0, 0, 1));
        assert_eq!(View::new("api", Vec::new(), 3, vec![peek("p1", None, terminal("a"))]).unwrap(), {
            View { selected: 0, ..view.clone() }
        });
        let session = windows(vec![window("w1", "default", Some("api"), vec![view])]);
        // Its terminals are kept as those of tabs are, and it's in no tab.
        assert_eq!((session.terminals(), session.tabs().count()), (vec!["a"], 0));
        let all = |_: &str| true;
        assert_eq!(session.pruned(&all, &only(&["a"])), session);
        assert_eq!(session.pruned(&all, &only(&[])), windows(Vec::new()));
        assert_eq!(session.pruned(&|view| view != "api", &only(&["a"])), windows(Vec::new()));
    }

    #[test]
    fn peeks_are_written_down_and_read_back() {
        let mut own = view("api", 0, vec![Tab { id: Some("t1".into()), ..tab(terminal("a")) }]);
        let without = serde_json::to_string(&own).unwrap();
        assert!(!without.contains("peeks"), "{without}");
        let typed = vec![None, Some("Lazygit".into())];
        own.peeks = vec![
            peek("p1", Some("t1"), viewer("/tmp/x.md")),
            Peek::new("p2".into(), None, stack(1, vec![terminal("b"), terminal("c")]), typed),
        ];
        let text = serde_json::to_string(&own).unwrap();
        assert!(text.contains(r#"{"id":"p1","tab":"t1","shape":{"viewer":"/tmp/x.md"}}"#), "{text}");
        assert!(text.contains(r#""types":[null,"Lazygit"]"#), "{text}");
        assert_eq!(serde_json::from_str::<View>(&text).unwrap(), own);
        // One written before there were any.
        assert_eq!(serde_json::from_str::<View>(&without).unwrap().peeks, []);
    }

    #[test]
    fn a_peek_keeps_the_panes_that_stay_with_their_types() {
        let typed = |types: &[Option<&str>]| types.iter().map(|name| name.map(String::from)).collect::<Vec<_>>();
        let panes = stack(1, ["a", "b", "c"].map(terminal).to_vec());
        let whole = Peek::new("p1".into(), Some("t1".into()), panes, typed(&[Some("htop"), None, Some("Lazygit")]));
        let left = whole.pruned(&only(&["a", "c"])).unwrap();
        assert_eq!(left.shape, stack(1, ["a", "c"].map(terminal).to_vec()));
        assert_eq!((left.types, left.tab.as_deref()), (typed(&[Some("htop"), Some("Lazygit")]), Some("t1")));
        // One left is no stack, and none left with a type has none to say.
        let left = whole.pruned(&only(&["b"])).unwrap();
        assert_eq!((left.shape, left.types), (terminal("b"), Vec::new()));
        assert_eq!(whole.pruned(&only(&[])), None);
    }

    #[test]
    fn peeks_differ_by_what_they_have_and_not_by_their_order() {
        let of = |peeks: Vec<Peek>| {
            let view = View { peeks, ..view("api", 0, vec![tab(terminal("a"))]) };
            windows(vec![window("w1", "default", Some("api"), vec![view])])
        };
        let (one, other) = (peek("p1", Some("t1"), terminal("b")), peek("p2", None, terminal("c")));
        let session = of(vec![one.clone(), other.clone()]);
        assert!(!session.differs(&session) && session.same(&session));
        // Each Insulr hides them in its own order, which is still written.
        let turned = of(vec![other.clone(), one.clone()]);
        assert!(!session.differs(&turned) && !session.same(&turned));
        let changed = [
            vec![one.clone()],
            vec![one.clone(), peek("p3", None, terminal("c"))],
            vec![one.clone(), peek("p2", Some("t1"), terminal("c"))],
            vec![one.clone(), peek("p2", None, stack(1, vec![terminal("c"), terminal("d")]))],
            vec![one, Peek { types: vec![Some("htop".into())], ..other }],
        ];
        for peeks in changed {
            let changed = of(peeks);
            assert!(session.differs(&changed) && changed.differs(&session) && !session.same(&changed));
        }
    }

    #[test]
    fn what_a_peek_says_that_this_insulr_doesnt_know_is_written_back() {
        let read: Peek = serde_json::from_value(json!({"id": "p1", "shape": {"terminal": "a"}, "later": 1})).unwrap();
        let of = |peek: Peek| {
            let view = View { peeks: vec![peek], ..view("api", 0, Vec::new()) };
            windows(vec![window("w1", "default", None, vec![view])])
        };
        let mut own = of(peek("p1", None, terminal("a")));
        assert!(own.differs(&of(read.clone())));
        own.keep_rest_of(&of(read.clone()));
        assert_eq!(own, of(read));
    }

    #[test]
    fn terminals_that_ended_leave_their_place_to_the_rest() {
        let columns = Shape::Columns(vec![(0.5, terminal("d")), (0.5, split(terminal("e"), terminal("f")))]);
        let at = |shape: Shape, active: usize| Tab {
            active: Some(active),
            mixed: Some(MixedPlace { at: active, under: active.checked_sub(1) }),
            ..tab(shape)
        };
        let session = windows(vec![
            window(
                "w1",
                "default",
                Some("api"),
                vec![
                    view("api", 1, vec![at(split(terminal("a"), terminal("b")), 1), at(columns, 2)]),
                    view("web", 0, vec![at(terminal("c"), 0)]),
                    view("gone", 0, vec![at(viewer("/tmp/x.md"), 0)]),
                ],
            ),
            window("w2", "work", None, vec![view("@host:work", 0, vec![at(terminal("g"), 0)])]),
        ]);
        assert_eq!(session.terminals(), ["a", "b", "d", "e", "f", "c", "g"]);
        assert_eq!(serde_json::from_str::<Windows>(&serde_json::to_string(&session).unwrap()).unwrap(), session);
        // A tab keeps how it's arranged, written only when it's arranged.
        let mut arranged = session.clone();
        let how = Arranged { arrangement: Arrangement::Deck, side: MainSide::Right, share: 0.6, mains: 2, columns: 0 };
        arranged.windows[0].views[0].tabs[0].arranged = Some(how);
        let text = serde_json::to_string(&arranged).unwrap();
        assert_eq!(text.matches("\"arranged\"").count(), 1);
        assert!(text.contains(r#""arranged":{"arrangement":"deck","side":"right","share":0.6,"mains":2}"#), "{text}");
        assert_eq!(serde_json::from_str::<Windows>(&text).unwrap(), arranged);
        let known_all = |_: &str| true;
        let kept = arranged.pruned(&known_all, &only(&["a", "b"]));
        assert_eq!(kept.windows[0].views[0].tabs[0].arranged, Some(how));
        let known = |view: &str| view != "gone";
        let left = session.pruned(&known, &only(&["b", "d", "f"]));
        assert_eq!(left.windows.len(), 1);
        assert_eq!(left.windows[0].id, "w1");
        assert_eq!(left.windows[0].views.len(), 1);
        let tabs = &left.windows[0].views[0].tabs;
        // a split with one side gone is the other side
        assert_eq!(tabs[0].shape, terminal("b"));
        // each keeps its place in the mixed list, for the order
        assert_eq!(tabs[1].mixed, Some(MixedPlace { at: 2, under: Some(1) }));
        assert_eq!(tabs[1].shape, Shape::Columns(vec![(0.5, terminal("d")), (0.5, terminal("f"))]));
        // the active panes, b and f, are where they now are among the rest
        assert_eq!((tabs[0].active, tabs[1].active), (Some(0), Some(1)));
        // one that went leaves the tab without one
        assert_eq!(session.pruned(&known, &only(&["a"])).windows[0].views[0].tabs[0].active, None);
        assert!(session.pruned(&known, &only(&[])).windows.is_empty());
        // a viewer needs no terminal to come back
        let viewers = session.pruned(&|_| true, &only(&[]));
        assert_eq!(viewers.windows[0].views[0].tabs[0].shape, viewer("/tmp/x.md"));
    }

    #[test]
    fn a_newer_format_is_left_alone() {
        let session = windows(vec![window("w1", "default", None, Vec::new())]);
        assert_eq!(session.value()["version"], VERSION);
        assert_eq!(Windows::of(session.value()), Ok(session.clone()));
        // without a version
        assert_eq!(Windows::of(json!({ "windows": [{ "id": "w1", "profile": "default" }] })), Ok(session));
        let newer = json!({ "version": VERSION + 1, "windows": [{ "shape": "round" }] });
        assert_eq!(Windows::of(newer), Err(VERSION + 1));
        assert_eq!(Windows::of(json!("not a document")), Ok(Windows::default()));
    }

    #[test]
    fn what_a_newer_insulr_wrote_is_written_back() {
        // A pane of a kind from later, in a split and in a stack, fields
        // from later beside the ones known, and the kinds kept for later.
        let text = concat!(
            r#"{"version":1,"windows":[{"id":"w","profile":"default","view":null,"views":[{"name":"api","#,
            r#""selected":0,"tabs":[{"id":"t","shape":{"split":{"down":true,"share":0.5,"extent":10,"#,
            r#""first":{"hologram":{"depth":3,"of":"a"}},"second":{"stack":{"front":0,"panes":["#,
            r#""mystery",{"app":{"app":"dev.x.Y","view":7}},{"far":{"host":"box","terminal":"t9","#,
            r#""saved":{"view":"api"}}},{"terminal":"a"}]}}}},"pinned":true}],"scroll":12}],"#,
            r#""monitor":"left"}],"theme":{"dark":true}}"#
        );
        let document: Value = serde_json::from_str(text).unwrap();
        let read = Windows::of(document.clone()).unwrap();
        assert_eq!(read.value(), document);
        let tab = &read.windows[0].views[0].tabs[0];
        // Each is a pane, in its place among the others.
        let panes = tab.shape.panes();
        assert_eq!(panes.len(), 5);
        assert!(matches!(panes[0], Shape::Other(_)), "{:?}", panes[0]);
        assert_eq!(panes[1], &Shape::Other(Value::String("mystery".into())));
        assert_eq!(panes[2], &Shape::App { app: "dev.x.Y".into(), view: 7, machine: None });
        assert!(matches!(panes[3], Shape::Far { host, terminal, .. } if host == "box" && terminal == "t9"));
        assert_eq!(panes[4], &terminal("a"));
        assert!(panes[..4].iter().all(|pane| pane.unshown().is_some()) && panes[4].unshown().is_none());
        assert_eq!(panes[0].unshown(), Some(Unshown::Unknown(Some("hologram"))));
        assert_eq!(panes[0].identity(), r#"{"hologram":{"depth":3,"of":"a"}}"#);
        // They stay or go as any pane does.
        let no_terminals = |pane: &Shape| !matches!(pane, Shape::Terminal(_));
        let left = read.pruned(&|_| true, &no_terminals);
        assert_eq!(left.panes().count(), 4);
        assert_eq!(left.windows[0].rest["monitor"], "left");
        assert_eq!(left.windows[0].views[0].rest["scroll"], 12);
        assert_eq!(left.windows[0].views[0].tabs[0].rest["pinned"], true);
        assert_eq!(left.rest["theme"]["dark"], true);
        let only_terminals = |pane: &Shape| matches!(pane, Shape::Terminal(_));
        assert_eq!(read.pruned(&|_| true, &only_terminals).windows[0].views[0].tabs[0].shape, terminal("a"));
        // A known kind that says something this Insulr can't read is kept
        // as it is too.
        let odd: Shape = serde_json::from_str(r#"{"terminal":{"id":"a"}}"#).unwrap();
        assert!(matches!(odd, Shape::Other(_)));
        assert_eq!(serde_json::to_string(&odd).unwrap(), r#"{"terminal":{"id":"a"}}"#);
        // What an Insulr looking at its own windows doesn't see comes from
        // the document it had.
        let mut seen = read.clone();
        seen.rest.clear();
        seen.windows[0].rest.clear();
        seen.windows[0].views[0].rest.clear();
        seen.windows[0].views[0].tabs[0].rest.clear();
        assert_ne!(seen, read);
        seen.keep_rest_of(&read);
        assert_eq!(seen, read);
    }

    #[test]
    fn a_kept_program_is_known_by_its_machine() {
        let app = |machine: Option<&str>| Shape::App { app: "k1".into(), view: 7, machine: machine.map(String::from) };
        let text = serde_json::to_string(&split(terminal("a"), app(Some("box")))).unwrap();
        assert!(text.contains(r#"{"app":{"app":"k1","view":7,"machine":"box"}}"#), "{text}");
        assert_eq!(serde_json::from_str::<Shape>(&text).unwrap(), split(terminal("a"), app(Some("box"))));
        // One written before panes said where they run reads without a
        // machine, and is written back as it was.
        let before = r#"{"app":{"app":"k1","view":7}}"#;
        let read: Shape = serde_json::from_str(before).unwrap();
        assert_eq!(read, app(None));
        assert_eq!(serde_json::to_string(&read).unwrap(), before);
        // The same program on another machine, or on none said, is another
        // pane.
        assert_ne!(app(Some("box")).identity(), app(Some("other")).identity());
        assert_ne!(app(Some("box")).identity(), app(None).identity());
        let named = Shape::Named { name: "web".into(), pane: Box::new(app(Some("box"))) };
        assert_eq!(named.identity(), app(Some("box")).identity());
        assert!(app(Some("box")).differs(&app(Some("other"))) && app(Some("box")).differs(&app(None)));
        assert!(!split(terminal("a"), app(Some("box"))).differs(&split(terminal("a"), app(Some("box")))));
        assert_eq!(app(Some("box")).unshown().unwrap().to_string(), "A program kept running on box");
        assert!(app(None).unshown().is_some());
    }

    #[test]
    fn a_far_terminal_is_known_by_its_host_and_id() {
        let far = |host: &str, id: &str, saved: Value| Shape::Far { host: host.into(), terminal: id.into(), saved };
        let saved = serde_json::json!({"app": "dev.insulr.Insulr", "view": "@host:default"});
        let text = serde_json::to_string(&split(terminal("a"), far("box", "t9", saved.clone()))).unwrap();
        assert!(text.contains(r#"{"far":{"host":"box","terminal":"t9","saved":{"#), "{text}");
        assert_eq!(
            serde_json::from_str::<Shape>(&text).unwrap(),
            split(terminal("a"), far("box", "t9", saved.clone()))
        );
        // Whatever each Insulr wrote down to make it again, it's the same
        // pane, and the same windows.
        let other = serde_json::json!({"app": "dev.insulr.Insulr", "view": "@host:default", "program": null});
        assert_eq!(far("box", "t9", saved.clone()).identity(), far("box", "t9", other.clone()).identity());
        let named = Shape::Named { name: "logs".into(), pane: Box::new(far("box", "t9", other.clone())) };
        assert_eq!(named.identity(), far("box", "t9", saved.clone()).identity());
        assert!(
            !split(terminal("a"), far("box", "t9", saved.clone()))
                .differs(&split(terminal("a"), far("box", "t9", other)))
        );
        // Another host's terminal with the same id, or another terminal
        // there, isn't.
        assert_ne!(far("box", "t9", saved.clone()).identity(), far("other", "t9", saved.clone()).identity());
        assert!(far("box", "t9", saved.clone()).differs(&far("box", "t8", saved.clone())));
        assert_ne!(far("box", "t9", saved.clone()).identity(), terminal("t9").identity());
        assert_eq!(far("box", "t9", saved).unshown().unwrap().to_string(), "Terminal t9 on box");
    }

    #[test]
    fn what_each_insulr_has_its_own_of_is_no_difference() {
        let a = at_tab("t1", split(terminal("a"), terminal("b")));
        let b = at_tab("t2", terminal("c"));
        let c = at_tab("t3", terminal("d"));
        let one = windows(vec![
            window("w1", "default", Some("api"), vec![view("api", 0, vec![a.clone(), b.clone()])]),
            window("w2", "default", Some("web"), vec![view("web", 0, vec![c.clone()])]),
        ]);
        assert!(!one.differs(&one) && one.same(&one));

        // The other way round, showing other views and tabs, with another
        // pane active, at another size.
        let mut other = windows(vec![one.windows[1].clone(), one.windows[0].clone()]);
        other.windows[1].view = None;
        other.windows[1].profile = "work".into();
        other.windows[1].views[0].selected = 1;
        other.windows[1].views[0].tabs[0].active = Some(1);
        other.windows[1].views[0].tabs[0].shape =
            Shape::Split { down: false, share: 0.3004, extent: 1400, first: bx("a"), second: bx("b") };
        assert!(!one.differs(&other) && !other.differs(&one));
        assert!(!one.same(&other));

        // Places in the mixed list count by their order.
        let mixed = |places: [(usize, Option<usize>); 2]| {
            let mut windows = one.clone();
            for (tab, (at, under)) in windows.windows[0].views[0].tabs.iter_mut().zip(places) {
                tab.mixed = Some(MixedPlace { at, under });
            }
            windows
        };
        assert!(!mixed([(0, None), (1, Some(0))]).differs(&mixed([(2, None), (5, Some(2))])));
        assert!(mixed([(0, None), (1, Some(0))]).differs(&mixed([(1, None), (0, None)])));
        assert!(mixed([(0, None), (1, Some(0))]).differs(&mixed([(0, None), (1, None)])));
        assert!(mixed([(0, None), (1, None)]).differs(&one));

        // What everyone showing them shares is one.
        let changed = |change: &dyn Fn(&mut Windows)| {
            let mut windows = one.clone();
            change(&mut windows);
            one.differs(&windows)
        };
        fn first(windows: &mut Windows) -> &mut Tab {
            &mut windows.windows[0].views[0].tabs[0]
        }
        assert!(changed(&|w| first(w).title = Some("logs".into())));
        assert!(changed(&|w| first(w).color = Some("red".into())));
        assert!(changed(&|w| first(w).parent = Some(0)));
        assert!(changed(&|w| first(w).id = Some("t9".into())));
        assert!(changed(&|w| first(w).arranged = Some(Arranged::default())));
        assert!(changed(&|w| first(w).scroll_columns = Some(3)));
        let grid = |columns| {
            let mut windows = one.clone();
            first(&mut windows).arranged =
                Some(Arranged { arrangement: Arrangement::Grid, columns, ..Arranged::default() });
            windows
        };
        assert!(grid(2).differs(&grid(3)));
        assert!(changed(&|w| first(w).shape = split(terminal("b"), terminal("a"))));
        assert!(changed(&|w| first(w).shape = terminal("a")));
        assert!(changed(
            &|w| first(w).shape = Shape::Split { down: true, share: 0.3, extent: 900, first: bx("a"), second: bx("b") }
        ));
        assert!(changed(&|w| first(w).shape =
            Shape::Split { down: false, share: 0.35, extent: 900, first: bx("a"), second: bx("b") }));
        assert!(changed(&|w| first(w).shape = split(Shape::Named { name: "n".into(), pane: bx("a") }, terminal("b"))));
        assert!(changed(
            &|w| first(w).shape = split(Shape::Colored { color: "red".into(), pane: bx("a") }, terminal("b"))
        ));
        assert!(changed(&|w| first(w).shape = split(terminal("a"), Shape::Opened { by: "a".into(), pane: bx("b") })));
        assert!(changed(&|w| first(w).rest = [("pinned".to_string(), Value::Bool(true))].into_iter().collect()));
        assert!(changed(&|w| w.windows[0].views[0].tabs.swap(0, 1)));
        assert!(changed(&|w| w.windows[0].views[0].name = "web".into()));
        assert!(changed(&|w| w.windows[0].id = "w3".into()));
        assert!(changed(&|w| {
            w.windows.pop();
        }));
        assert!(changed(&|w| {
            let tab = w.windows[0].views[0].tabs.pop().unwrap();
            w.windows[1].views[0].tabs.push(tab);
        }));

        // A stack's front and order count, as its panes do.
        let stack = |front: usize, panes: [&str; 2]| Shape::Stack {
            front,
            tabs: StackTabs::Top,
            under: vec![],
            panes: panes.map(terminal).to_vec(),
        };
        assert!(stack(0, ["a", "b"]).differs(&stack(1, ["a", "b"])));
        assert!(stack(0, ["a", "b"]).differs(&stack(0, ["b", "a"])));
        assert!(!stack(1, ["a", "b"]).differs(&stack(1, ["a", "b"])));
        // A divider is in the same place within a pixel and a half.
        let share =
            |share: f64, extent: i32| Shape::Split { down: false, share, extent, first: bx("a"), second: bx("b") };
        assert!(!share(0.5, 1000).differs(&share(0.501, 300)));
        assert!(share(0.5, 1000).differs(&share(0.506, 300)));
        assert!(share(0.5, 1000).differs(&share(0.502, 1000)));
        assert!(!share(0.5, 0).differs(&share(0.5015, 0)));
    }

    fn bx(id: &str) -> Box<Shape> {
        Box::new(terminal(id))
    }

    fn at_tab(id: &str, shape: Shape) -> Tab {
        Tab { id: Some(id.into()), ..tab(shape) }
    }
}
