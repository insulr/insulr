//! Layouts: tabs written down once, each pane saying what it starts, in
//! `~/.config/insulr/layouts`. A named one, `<name>.toml`, is built as new
//! tabs by New Tab from Layout; a workspace's own, `workspaces/<key>.toml`,
//! as the tabs it opens with when it has no panes kept (see
//! `window::layouts`). A
//! tab's panes are listed in the order they're made, each after the first
//! splitting a side of an earlier one, as `insulr open terminal --split` does:
//!
//! ```toml
//! [[tab]]
//! name = "dev"
//!
//! [[tab.pane]]
//! command = ["npm", "run", "dev"]
//!
//! [[tab.pane]]
//! split = "right"
//! kind = "browser"
//! url = ":5173"
//! ```
//!
//! Reading a tab gives a `Shape` whose panes are `Shape::Planned`, for
//! `panes::build` to make, and saving one walks a tab's `Shape` back into
//! that list.

use std::path::{Path, PathBuf};

use gtk::glib;
use insulr_core::{formats, paths};
use serde::{Deserialize, Deserializer, Serialize};

use crate::i18n::{Said, said};
use crate::panes::{Arranged, Direction, Kind, MAX_COLUMNS, MAX_MAINS, Shape};
use crate::settings::{Arrangement, MainSide, StackTabs};

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Layout {
    #[serde(default, rename = "tab")]
    pub tabs: Vec<Tab>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Tab {
    /// Its name, as Rename gives a tab one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// The tab it's under in the tab tree: by name, one of the layout's
    /// before it, else one the workspace has; by number, the layout's own.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub under: Option<Under>,
    /// The color its row and tab show, one of the accent colors.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub color: Option<String>,
    /// How it arranges its panes (see `panes::arrange`). Left out, they're
    /// where each split puts them.
    #[serde(default, deserialize_with = "arrangement", skip_serializing_if = "Option::is_none")]
    pub arrange: Option<Arrangement>,
    /// In an arrangement with a main pane: the side it's on, its share of
    /// the tab in percent, and how many of the first panes are main.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub main: Option<MainSide>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub main_share: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mains: Option<usize>,
    /// In a grid: how many columns, with rows enough for its panes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub grid_columns: Option<usize>,
    /// Scrolling sideways: how many columns fit across it, rather than as
    /// many as its window has.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scroll_columns: Option<u32>,
    #[serde(default, rename = "pane")]
    pub panes: Vec<Pane>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum Under {
    /// The layout's tabs, counting from 1.
    Number(usize),
    Name(String),
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Pane {
    /// The side of the pane `of` it goes on, or `stack` for behind it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub split: Option<Side>,
    /// The earlier pane it splits, counting from 1; the one before it
    /// when it's missing.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub of: Option<usize>,
    /// Its share of the place it splits, in percent. In a tab of columns, a
    /// new column's share of the tab's width, the first pane's too.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub share: Option<u32>,
    /// The pane of its stack in front, rather than the first.
    #[serde(default, skip_serializing_if = "is_false")]
    pub front: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kind: Option<PaneKind>,
    /// A pane type's name, in place of `kind`.
    #[serde(default, rename = "type", skip_serializing_if = "Option::is_none")]
    pub pane_type: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// The color its header has, one of the accent colors.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub color: Option<String>,
    /// What a terminal or an application pane runs: a list of words, or
    /// a command line split as a shell would.
    #[serde(default, deserialize_with = "words", skip_serializing_if = "Option::is_none")]
    pub command: Option<Vec<String>>,
    /// Typed into a terminal's shell once it's ready, with Enter after it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub type_in: Option<String>,
    /// Where it starts, relative to the workspace's source directory.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub directory: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    /// What a viewer shows or an editor opens, relative to `directory`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub file: Option<String>,
    /// What a connection pane runs: a connection's name, or its command.
    /// For an application pane, the connection whose machine its program
    /// runs on.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub connection: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Side {
    Right,
    Down,
    Left,
    Up,
    Stack,
}

impl Side {
    fn direction(self) -> Option<Direction> {
        match self {
            Side::Right => Some(Direction::Right),
            Side::Down => Some(Direction::Down),
            Side::Left => Some(Direction::Left),
            Side::Up => Some(Direction::Up),
            Side::Stack => None,
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum PaneKind {
    #[default]
    Terminal,
    Browser,
    Viewer,
    Editor,
    Connection,
    App,
}

impl PaneKind {
    pub fn of(kind: Kind) -> PaneKind {
        match kind {
            Kind::Terminal => PaneKind::Terminal,
            Kind::Browser => PaneKind::Browser,
            Kind::App => PaneKind::App,
            Kind::Viewer => PaneKind::Viewer,
            Kind::Editor => PaneKind::Editor,
            Kind::Connection => PaneKind::Connection,
        }
    }

    fn called(self) -> &'static str {
        match self {
            PaneKind::Terminal => "a terminal",
            PaneKind::Browser => "a browser",
            PaneKind::Viewer => "a viewer",
            PaneKind::Editor => "an editor",
            PaneKind::Connection => "a connection pane",
            PaneKind::App => "an application pane",
        }
    }
}

fn is_false(b: &bool) -> bool {
    !*b
}

/// An arrangement by its name, with `-` for `_` too.
fn arrangement<'de, D: Deserializer<'de>>(de: D) -> Result<Option<Arrangement>, D::Error> {
    let name = String::deserialize(de)?;
    Arrangement::named(&name).map(Some).ok_or_else(|| {
        let names: Vec<&str> = Arrangement::ALL.iter().map(|a| a.name()).collect();
        serde::de::Error::custom(format!("arrange is {name:?}, which isn't one of {}", names.join(", ")))
    })
}

/// A command as a list of words, or as a line a shell would split.
fn words<'de, D: Deserializer<'de>>(de: D) -> Result<Option<Vec<String>>, D::Error> {
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum Words {
        Line(String),
        List(Vec<String>),
    }
    match Words::deserialize(de)? {
        Words::List(words) => Ok(Some(words)),
        Words::Line(line) => {
            let words = glib::shell_parse_argv(line.trim()).map_err(|e| serde::de::Error::custom(e.message()))?;
            Ok(Some(words.into_iter().map(|w| w.to_string_lossy().into_owned()).collect()))
        }
    }
}

/// The shares a part can have, in percent: some of the place, never all or
/// none.
const SHARES: std::ops::RangeInclusive<u32> = 5..=95;

/// A share as a file gives it, in percent, as a part of 1.
fn part(percent: u32) -> f64 {
    f64::from(percent) / 100.0
}

/// A part of 1 as a file gives it, in percent.
fn percent(part: f64) -> u32 {
    (part * 100.0).round() as u32
}

impl Pane {
    /// Its kind: a terminal unless it says otherwise.
    pub fn kind(&self) -> PaneKind {
        self.kind.unwrap_or_default()
    }

    /// Whether what it says to start fits its kind.
    fn check(&self) -> Result<(), String> {
        let kind = self.kind();
        if self.kind.is_some() && self.pane_type.is_some() {
            return Err("has a kind and a type: it takes one or the other".into());
        }
        let (what, takes): (String, &[&str]) = match (&self.pane_type, kind) {
            (Some(name), _) => (format!("a pane of type {name}"), &["directory"]),
            (None, PaneKind::Terminal) => (kind.called().into(), &["command", "type_in", "directory"]),
            (None, PaneKind::App) => (kind.called().into(), &["command", "directory", "connection"]),
            (None, PaneKind::Browser) => (kind.called().into(), &["url"]),
            (None, PaneKind::Viewer | PaneKind::Editor) => (kind.called().into(), &["file", "directory"]),
            (None, PaneKind::Connection) => (kind.called().into(), &["connection", "directory"]),
        };
        let given = [
            ("command", self.command.is_some()),
            ("type_in", self.type_in.is_some()),
            ("directory", self.directory.is_some()),
            ("url", self.url.is_some()),
            ("file", self.file.is_some()),
            ("connection", self.connection.is_some()),
        ];
        if let Some((field, _)) = given.iter().find(|(field, given)| *given && !takes.contains(field)) {
            return Err(format!("is {what}, which takes no {field}"));
        }
        if self.command.is_some() && self.type_in.is_some() {
            return Err("has a command and type_in: a terminal runs a command or types into its shell".into());
        }
        if self.command.as_ref().is_some_and(|words| words.is_empty()) {
            return Err("has an empty command".into());
        }
        check_color(self.color.as_deref())
    }
}

/// Whether `color`, as a layout gives it, is one a pane or a tab can have.
fn check_color(color: Option<&str>) -> Result<(), String> {
    match color {
        Some(color) if !crate::panes::is_color(color) => {
            let names: Vec<&str> = crate::profiles::COLORS.iter().map(|(name, _, _)| *name).collect();
            Err(format!("has the color {color:?}, which isn't one of {}, or #rrggbb", names.join(", ")))
        }
        _ => Ok(()),
    }
}

/// A tab's panes as they're put together: each by its place in the tab.
enum Node {
    Pane(usize),
    Stack(Vec<usize>),
    Split { down: bool, share: f64, first: Box<Node>, second: Box<Node> },
}

impl Node {
    fn holds(&self, i: usize) -> bool {
        match self {
            Node::Pane(pane) => *pane == i,
            Node::Stack(panes) => panes.contains(&i),
            Node::Split { first, second, .. } => first.holds(i) || second.holds(i),
        }
    }

    /// The place pane `i` is in: the pane, or its stack.
    fn place_of(&mut self, i: usize) -> Option<&mut Node> {
        match self {
            Node::Split { first, second, .. } => match first.holds(i) {
                true => first.place_of(i),
                false => second.place_of(i),
            },
            node => node.holds(i).then_some(node),
        }
    }

    /// Puts pane `new` beside or behind what's at this place, as `side`
    /// says, with `share` of it.
    fn add(&mut self, new: usize, side: Side, share: f64) {
        // 0.7 rather than 1.0 - 0.3.
        let rest = ((1.0 - share) * 10_000.0).round() / 10_000.0;
        let old = std::mem::replace(self, Node::Pane(new));
        *self = match (side.direction(), old) {
            (None, Node::Stack(mut panes)) => {
                panes.push(new);
                Node::Stack(panes)
            }
            (None, Node::Pane(pane)) => Node::Stack(vec![pane, new]),
            (None, split) => split,
            (Some(dir), old) => {
                let down = matches!(dir, Direction::Up | Direction::Down);
                let new = Box::new(Node::Pane(new));
                match dir {
                    Direction::Right | Direction::Down => {
                        Node::Split { down, share: rest, first: Box::new(old), second: new }
                    }
                    Direction::Left | Direction::Up => Node::Split { down, share, first: new, second: Box::new(old) },
                }
            }
        };
    }

    fn shape(self, panes: &[Pane], stacks: StackTabs) -> Shape {
        let leaf = |i: usize| {
            let pane = match &panes[i].color {
                Some(color) => Shape::Colored { color: color.clone(), pane: Box::new(Shape::Planned(i)) },
                None => Shape::Planned(i),
            };
            match &panes[i].name {
                Some(name) => Shape::Named { name: name.clone(), pane: Box::new(pane) },
                None => pane,
            }
        };
        match self {
            Node::Pane(i) => leaf(i),
            Node::Stack(members) => Shape::Stack {
                front: members.iter().position(|i| panes[*i].front).unwrap_or(0),
                tabs: stacks,
                under: Vec::new(),
                panes: members.into_iter().map(leaf).collect(),
            },
            Node::Split { down, share, first, second } => Shape::Split {
                down,
                share,
                extent: 0,
                first: Box::new(first.shape(panes, stacks)),
                second: Box::new(second.shape(panes, stacks)),
            },
        }
    }
}

impl Tab {
    /// What a message calls it: `tab 2` or `tab "dev"`, as `n` counts.
    fn called(&self, n: usize) -> String {
        match self.name.as_deref().filter(|name| !name.is_empty()) {
            Some(name) => format!("tab {name:?}"),
            None => format!("tab {n}"),
        }
    }

    /// Whether it scrolls sideways, its panes in columns.
    fn scrolls(&self) -> bool {
        self.arrange == Some(Arrangement::Scroll)
    }

    /// How it says its panes are arranged, with what it doesn't say as
    /// `defaults` has it. `None` when it says nothing: where each split
    /// puts them.
    pub fn arranged(&self, defaults: Arranged) -> Option<Arranged> {
        let arrangement = self.arrange?;
        Some(Arranged {
            arrangement,
            side: self.main.unwrap_or(defaults.side),
            share: self.main_share.map_or(defaults.share, part),
            mains: self.mains.unwrap_or(1),
            columns: self.grid_columns.unwrap_or(defaults.columns),
        })
    }

    /// Whether what it says of how its panes are arranged fits together.
    fn check_arranged(&self) -> Result<(), String> {
        let has_main = self.arrange.is_some_and(Arrangement::has_main);
        let given =
            [("main", self.main.is_some()), ("main_share", self.main_share.is_some()), ("mains", self.mains.is_some())];
        if let Some((field, _)) = given.iter().find(|(_, given)| *given && !has_main) {
            return Err(format!("has {field}, which only a tab arranged as main_stack or deck takes"));
        }
        if let Some(share) = self.main_share.filter(|share| !(10..=90).contains(share)) {
            return Err(format!("has a main_share of {share}: it's a percentage such as 60, from 10 to 90"));
        }
        if let Some(mains) = self.mains.filter(|mains| !(1..=MAX_MAINS).contains(mains)) {
            return Err(format!("has {mains} main panes: it has from 1 to {MAX_MAINS}"));
        }
        if self.grid_columns.is_some() && self.arrange != Some(Arrangement::Grid) {
            return Err("has grid_columns, which only a tab arranged as grid takes".into());
        }
        if let Some(columns) = self.grid_columns.filter(|columns| !(1..=MAX_COLUMNS).contains(columns)) {
            return Err(format!("has {columns} grid columns: it has from 1 to {MAX_COLUMNS}"));
        }
        if self.scroll_columns.is_some() && !self.scrolls() {
            return Err("has scroll_columns, which only a tab arranged as scroll takes".into());
        }
        let most = crate::strip::MOST_COLUMNS;
        if let Some(columns) = self.scroll_columns.filter(|columns| !(1..=most).contains(columns)) {
            return Err(format!("has {columns} scroll columns: it has from 1 to {most}"));
        }
        Ok(())
    }

    /// The panes of a tab whose arrangement places them, in the order
    /// they're listed, side by side for the arrangement to lay out: each a
    /// place of its own, but for one that's stacked on an earlier one.
    fn placed(&self, stacks: StackTabs) -> Result<Shape, String> {
        let at = |i: usize, e: String| format!("pane {}: {e}", i + 1);
        let mut places: Vec<Node> = Vec::new();
        for (i, pane) in self.panes.iter().enumerate() {
            pane.check().map_err(|e| at(i, e))?;
            if pane.split != Some(Side::Stack) || i == 0 {
                places.push(Node::Pane(i));
                continue;
            }
            let of = pane.of.unwrap_or(i);
            if of == 0 || of > i {
                return Err(at(i, format!("is stacked on pane {of}, which isn't one before it")));
            }
            let place = places.iter_mut().find(|node| node.holds(of - 1)).expect("an earlier pane is placed");
            place.add(i, Side::Stack, 0.5);
        }
        let mut places = places.into_iter().rev();
        let mut shape = places.next().ok_or("has no panes")?.shape(&self.panes, stacks);
        for (after, place) in places.enumerate() {
            shape = Shape::Split {
                down: false,
                share: 1.0 / (after + 2) as f64,
                extent: 0,
                first: Box::new(place.shape(&self.panes, stacks)),
                second: Box::new(shape),
            };
        }
        Ok(shape)
    }

    /// How its panes are laid out, each a `Shape::Planned` with its place
    /// among them; stacks list their tabs at `stacks`, and in a tab of
    /// columns, one that doesn't say how wide it is is `width` of the tab.
    /// In a tab whose arrangement places its panes, they're side by side
    /// in the order listed, for the arrangement to lay out.
    pub fn shape(&self, stacks: StackTabs, width: f64) -> Result<Shape, String> {
        let Some((first, rest)) = self.panes.split_first() else { return Err("has no panes".into()) };
        self.check_arranged()?;
        if self.arrange.is_some_and(Arrangement::places) {
            return self.placed(stacks);
        }
        let in_columns = self.scrolls();
        let at = |i: usize, e: String| format!("pane {}: {e}", i + 1);
        first.check().map_err(|e| at(0, e))?;
        if first.split.is_some() || first.of.is_some() || first.front {
            return Err(at(0, "is the first, so it splits nothing".into()));
        }
        match first.share {
            Some(_) if !in_columns => {
                return Err(at(
                    0,
                    "is the first, so it has no share; in a tab of columns it's the first column's".into(),
                ));
            }
            Some(share) if !(5..=100).contains(&share) => {
                return Err(at(0, format!("has a share of {share}: it's a percentage such as 50, from 5 to 100")));
            }
            _ => {}
        }
        let mut columns: Vec<(f64, Node)> = vec![(first.share.map_or(width, part), Node::Pane(0))];
        for (i, pane) in rest.iter().enumerate().map(|(i, pane)| (i + 1, pane)) {
            pane.check().map_err(|e| at(i, e))?;
            let side = pane.split.ok_or_else(|| at(i, "needs split: right, down, left, up, or stack".into()))?;
            let of = pane.of.unwrap_or(i);
            if of == 0 || of > i {
                return Err(at(i, format!("splits pane {of}, which isn't one before it")));
            }
            let of = of - 1;
            let column = columns.iter().position(|(_, node)| node.holds(of)).expect("an earlier pane is placed");
            let new_column = in_columns && matches!(side, Side::Right | Side::Left);
            let fits = if new_column { 5..=100 } else { SHARES };
            if let Some(share) = pane.share.filter(|share| !fits.contains(share)) {
                return Err(at(
                    i,
                    format!(
                        "has a share of {share}: it's a percentage such as 30, from {} to {}",
                        fits.start(),
                        fits.end()
                    ),
                ));
            }
            if pane.share.is_some() && side == Side::Stack {
                return Err(at(i, "is stacked, so it has the same place and no share of its own".into()));
            }
            if new_column {
                let place = if side == Side::Right { column + 1 } else { column };
                columns.insert(place, (pane.share.map_or(width, part), Node::Pane(i)));
                continue;
            }
            let place = columns[column].1.place_of(of).expect("the column holds it");
            place.add(i, side, pane.share.map_or(0.5, part));
        }
        let mut columns: Vec<(f64, Shape)> =
            columns.into_iter().map(|(share, node)| (share, node.shape(&self.panes, stacks))).collect();
        Ok(match in_columns {
            true => Shape::Columns(columns),
            false => columns.pop().expect("one column").1,
        })
    }
}

impl Layout {
    /// Whether each of its tabs can be laid out, and each tab it's under
    /// by number is one before it.
    pub fn check(&self) -> Result<(), String> {
        if self.tabs.is_empty() {
            return Err("has no tabs: each starts [[tab]], and its panes [[tab.pane]]".into());
        }
        for (i, tab) in self.tabs.iter().enumerate() {
            let called = tab.called(i + 1);
            tab.shape(StackTabs::Top, 0.5).map_err(|e| format!("{called}, {e}"))?;
            check_color(tab.color.as_deref()).map_err(|e| format!("{called} {e}"))?;
            match &tab.under {
                Some(Under::Number(n)) if *n == 0 || *n > i => {
                    return Err(format!("{called} is under tab {n}, which isn't one before it"));
                }
                Some(Under::Name(name)) if tab.name.as_ref() == Some(name) => {
                    return Err(format!("{called} is under itself"));
                }
                _ => {}
            }
        }
        Ok(())
    }
}

/// The layout tab that makes `shape` again, whose panes are
/// `Shape::Planned`, each standing for what that place in `made` is: its
/// panes in the order they're made, each split from the one that stands
/// for the part it was split from.
pub fn tab_of(shape: &Shape, made: &[Pane]) -> Tab {
    let mut flat = Flat { made, panes: Vec::new() };
    let arrange = matches!(shape, Shape::Columns(_)).then_some(Arrangement::Scroll);
    if let Some(at) = flat.add(shape, None, 0, None) {
        flat.walk(shape, at);
    }
    Tab { arrange, panes: flat.panes, ..Tab::default() }
}

/// The layout tab of a tab arranged as `how`, whose panes its arrangement
/// places: `places` in its order, each the panes of one place with the one
/// in front, as `made` has what each starts. The others of a place are
/// stacked on its first.
pub fn arranged_tab(how: Arranged, places: &[(Vec<Pane>, usize)]) -> Tab {
    let mut panes = Vec::new();
    for (stacked, front) in places {
        for (i, pane) in stacked.iter().enumerate() {
            let mut pane = pane.clone();
            (pane.split, pane.of, pane.share) = ((i > 0).then_some(Side::Stack), None, None);
            pane.front = i > 0 && i == *front;
            panes.push(pane);
        }
    }
    let main = how.arrangement.has_main();
    Tab {
        arrange: Some(how.arrangement),
        main: main.then_some(how.side),
        main_share: main.then(|| percent(how.share)),
        mains: Some(how.mains).filter(|mains| main && *mains > 1),
        grid_columns: Some(how.columns).filter(|columns| how.arrangement == Arrangement::Grid && *columns > 0),
        panes,
        ..Tab::default()
    }
}

struct Flat<'a> {
    made: &'a [Pane],
    panes: Vec<Pane>,
}

impl Flat<'_> {
    /// Lists the first pane of `shape`, splitting the pane listed at `of`
    /// (counting from 1) as `split` says. Where it's listed, if it is.
    fn add(&mut self, shape: &Shape, split: Option<Side>, of: usize, share: Option<f64>) -> Option<usize> {
        let (i, name, color) = first_pane(shape)?;
        let mut pane = self.made.get(i)?.clone();
        if let Some(name) = name {
            pane.name = Some(name.to_string());
        }
        if let Some(color) = color {
            pane.color = Some(color.to_string());
        }
        pane.split = split;
        pane.of = (split.is_some() && of != self.panes.len()).then_some(of);
        pane.share = share.map(percent);
        pane.front = false;
        self.panes.push(pane);
        Some(self.panes.len())
    }

    /// Lists the rest of `shape`'s panes, its first being listed at `at`.
    fn walk(&mut self, shape: &Shape, at: usize) {
        let even = |share: f64| Some(share).filter(|share| (share - 0.5).abs() >= 0.005);
        match shape {
            Shape::Named { pane, .. }
            | Shape::Colored { pane, .. }
            | Shape::Opened { pane, .. }
            | Shape::Labeled { pane, .. } => self.walk(pane, at),
            Shape::Split { down, share, first, second, .. } => {
                let side = if *down { Side::Down } else { Side::Right };
                let second_at = self.add(second, Some(side), at, even(1.0 - share));
                self.walk(first, at);
                if let Some(second_at) = second_at {
                    self.walk(second, second_at);
                }
            }
            Shape::Stack { front, panes, .. } => {
                for (i, member) in panes.iter().enumerate().skip(1) {
                    if let Some(listed) = self.add(member, Some(Side::Stack), at, None)
                        && i == *front
                    {
                        self.panes[listed - 1].front = true;
                    }
                }
            }
            Shape::Columns(columns) => {
                let Some(((width, _), rest)) = columns.split_first() else { return };
                self.panes[at - 1].share = Some(percent(*width));
                let mut heads = vec![at];
                for (width, column) in rest {
                    let after = *heads.last().expect("the first is there");
                    if let Some(head) = self.add(column, Some(Side::Right), after, Some(*width)) {
                        heads.push(head);
                    }
                }
                for ((_, column), head) in columns.iter().zip(heads) {
                    self.walk(column, head);
                }
            }
            Shape::Terminal(_)
            | Shape::Viewer(_)
            | Shape::Planned(_)
            | Shape::App { .. }
            | Shape::Far { .. }
            | Shape::Other(_) => {}
        }
    }
}

/// The first pane of `shape`, and the name and color it was given.
fn first_pane(shape: &Shape) -> Option<(usize, Option<&str>, Option<&str>)> {
    match shape {
        Shape::Planned(i) => Some((*i, None, None)),
        Shape::Named { name, pane } => first_pane(pane).map(|(i, own, color)| (i, own.or(Some(name)), color)),
        Shape::Colored { color, pane } => first_pane(pane).map(|(i, name, own)| (i, name, own.or(Some(color)))),
        // A layout makes its panes afresh, opened by none and unlabeled.
        Shape::Opened { pane, .. } | Shape::Labeled { pane, .. } => first_pane(pane),
        Shape::Split { first, second, .. } => first_pane(first).or_else(|| first_pane(second)),
        Shape::Columns(columns) => columns.iter().find_map(|(_, column)| first_pane(column)),
        Shape::Stack { panes, .. } => panes.iter().find_map(first_pane),
        Shape::Terminal(_) | Shape::Viewer(_) | Shape::App { .. } | Shape::Far { .. } | Shape::Other(_) => None,
    }
}

/// Words that say an option or a variable holds a secret.
const SECRET_WORDS: [&str; 11] =
    ["token", "secret", "password", "passwd", "pass", "auth", "credential", "credentials", "cookie", "key", "apikey"];

/// `text`, an address or a word that can have some in it, without what they
/// sign in with: a web address's name and password, as either can be a
/// token, and any other's password.
pub fn without_sign_in(text: &str) -> String {
    let (mut kept, mut rest) = (String::new(), text);
    while let Some(at) = rest.find("://") {
        let (scheme, after) = rest.split_at(at + 3);
        kept.push_str(scheme);
        let ends = |c: char| matches!(c, '/' | '?' | '#' | '"' | '\'' | '`') || c.is_whitespace();
        let (host, path) = after.split_at(after.find(ends).unwrap_or(after.len()));
        let scheme = scheme.to_ascii_lowercase();
        let web = scheme.ends_with("http://") || scheme.ends_with("https://");
        let (name, host) = match host.rsplit_once('@') {
            Some((_, host)) if web => (None, host),
            Some((signs_in, host)) => (Some(signs_in.split_once(':').map_or(signs_in, |(name, _)| name)), host),
            None => (None, host),
        };
        if let Some(name) = name {
            kept.push_str(name);
            kept.push('@');
        }
        kept.push_str(host);
        rest = path;
    }
    kept + rest
}

/// `words` as a layout keeps them: without the options and variables
/// that look like they hold secrets, and with `agent`, a program that has
/// said what it's doing as an agent does, without its prompt and options,
/// which can hold secrets, and would start it on the same task again.
pub fn sanitized(words: &[String], agent: bool) -> Vec<String> {
    let Some(program) = words.first() else { return Vec::new() };
    if agent {
        return vec![program.clone()];
    }
    let secret = |name: &str| {
        name.trim_start_matches('-')
            .split(['-', '_', '.'])
            .any(|word| SECRET_WORDS.contains(&word.to_ascii_lowercase().as_str()))
    };
    let variable = |word: &str| {
        word.split_once('=').is_some_and(|(name, _)| {
            !name.is_empty() && !name.starts_with('-') && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
        })
    };
    let mut kept = vec![program.clone()];
    let mut rest = words[1..].iter().peekable();
    while let Some(word) = rest.next() {
        if word.starts_with("--") && secret(word.split_once('=').map_or(word, |(name, _)| name)) {
            // Its value, given after it.
            if !word.contains('=') && rest.peek().is_some_and(|next| !next.starts_with('-')) {
                rest.next();
            }
            continue;
        }
        if variable(word) && secret(word.split_once('=').map_or("", |(name, _)| name)) {
            continue;
        }
        kept.push(without_sign_in(word));
    }
    kept
}

/// `dir` as a layout says it: relative to `base` when it's in there
/// (`None` for `base` itself), else from your home directory or the root.
pub fn relative(dir: &Path, base: &Path) -> Option<String> {
    if let Ok(inside) = dir.strip_prefix(base) {
        return (!inside.as_os_str().is_empty()).then(|| inside.display().to_string());
    }
    let home = glib::home_dir();
    match dir.strip_prefix(&home) {
        Ok(inside) if inside.as_os_str().is_empty() => Some("~".into()),
        Ok(inside) => Some(format!("~/{}", inside.display())),
        Err(_) => Some(dir.display().to_string()),
    }
}

/// Where `dir`, as a layout says it, is: from `base` unless it starts at
/// the root or with `~`.
pub fn resolve(dir: &str, base: &Path) -> PathBuf {
    match dir.strip_prefix('~') {
        Some("") => glib::home_dir(),
        Some(rest) if rest.starts_with('/') => glib::home_dir().join(&rest[1..]),
        _ => base.join(dir),
    }
}

/// Where the layout called `name` is kept.
pub fn path_of(name: &str) -> PathBuf {
    paths::layouts_dir().join(format!("{name}.toml"))
}

/// The layouts there are to apply, by name.
pub fn names() -> Vec<String> {
    let Ok(entries) = std::fs::read_dir(paths::layouts_dir()) else { return Vec::new() };
    let mut names: Vec<String> = entries
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| path.is_file() && path.extension().is_some_and(|e| e == "toml"))
        .filter_map(|path| path.file_stem()?.to_str().map(String::from))
        .filter(|name| check_name(name).is_ok())
        .collect();
    names.sort_by_key(|name| name.to_lowercase());
    names
}

/// A layout's name is its file's: on one line, up to 64 characters,
/// without '/', and not starting with '.'.
pub fn check_name(name: &str) -> Result<(), Said> {
    let ok = !name.is_empty()
        && name.chars().count() <= 64
        && name.trim() == name
        && !name.starts_with('.')
        && !name.chars().any(|c| c == '/' || c.is_control());
    match ok {
        true => Ok(()),
        false => {
            // Translators: Comes after a colon, in lower case if your language
            // has it so there.
            Err(said!("a layout's name is up to 64 characters on one line, without '/', and doesn't start with '.'"))
        }
    }
}

/// The layout in the file at `path`, if it can be laid out.
pub fn load(path: &Path) -> Result<Layout, String> {
    let text = std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let layout: Layout = formats::read(&formats::LAYOUT, path, &text).map_err(|e| e.to_string())?;
    layout.check().map_err(|e| format!("{}: {e}", path.display()))?;
    Ok(layout)
}

/// The layout called `name`.
pub fn named(name: &str) -> Result<Layout, String> {
    check_name(name).map_err(Said::english)?;
    let path = path_of(name);
    if !path.is_file() {
        return Err(format!("there's no layout called {name}, which would be {}", path.display()));
    }
    load(&path)
}

/// The startup layout at `path`, when there's one.
pub fn startup(path: &Path) -> Option<Result<Layout, String>> {
    path.is_file().then(|| load(path))
}

const HEADING: &str = "\
# Saved by Insulr, to edit as you like. Each pane after the first splits a
# side of an earlier one: `of` counts them from 1, and is the one before
# when it's missing. Layout files, in Insulr's reference, lists the fields.

";

/// What `save` writes: `HEADING`, then the layout with its `version`
/// first, and each command on one line.
fn text(layout: &Layout) -> Result<String, String> {
    let body = toml::to_string(layout).map_err(|e| e.to_string())?;
    Ok(format!("{HEADING}{}", formats::LAYOUT.versioned(&body)))
}

/// Writes `layout` to `path`, beside it first so a crash leaves the last
/// one whole.
pub fn save(path: &Path, layout: &Layout) -> Result<(), String> {
    formats::write(&formats::LAYOUT, path, &text(layout)?).map_err(|e| format!("{e:#}"))
}

#[cfg(test)]
mod tests {
    use insulr_core::formats::fixtures::{self, every};

    use super::*;

    fn parse(text: &str) -> Layout {
        formats::read(&formats::LAYOUT, Path::new("layout.toml"), text).unwrap()
    }

    fn planned(i: usize) -> Shape {
        Shape::Planned(i)
    }

    fn split(down: bool, share: f64, first: Shape, second: Shape) -> Shape {
        Shape::Split { down, share, extent: 0, first: Box::new(first), second: Box::new(second) }
    }

    const DEV: &str = r#"
        [[tab]]
        name = "dev"

        [[tab.pane]]
        command = ["npm", "run", "dev"]

        [[tab.pane]]
        split = "right"
        kind = "browser"
        url = ":5173"

        [[tab.pane]]
        split = "down"
        of = 1
        share = 30
        command = ["npm", "test", "--", "--watch"]

        [[tab]]
        name = "agent"
        under = "dev"

        [[tab.pane]]
        command = ["claude"]
    "#;

    #[test]
    fn reads_the_example() {
        let layout = parse(DEV);
        layout.check().unwrap();
        assert_eq!(layout.tabs.len(), 2);
        assert_eq!(layout.tabs[1].under, Some(Under::Name("dev".into())));
        let dev = &layout.tabs[0];
        assert_eq!(dev.panes[1].kind(), PaneKind::Browser);
        // The dev server on the left with the tests under it, the page on
        // the right.
        let shape = dev.shape(StackTabs::Top, 0.5).unwrap();
        assert_eq!(shape, split(false, 0.5, split(true, 0.7, planned(0), planned(2)), planned(1)));
    }

    #[test]
    fn commands_can_be_lines() {
        let layout = parse("[[tab]]\n[[tab.pane]]\ncommand = \"npm run 'dev server'\"\n");
        assert_eq!(layout.tabs[0].panes[0].command, Some(vec!["npm".into(), "run".into(), "dev server".into()]));
    }

    #[test]
    fn sides_and_stacks() {
        let layout = parse(
            r#"
            [[tab]]
            [[tab.pane]]
            name = "server"
            [[tab.pane]]
            split = "left"
            share = 25
            [[tab.pane]]
            split = "stack"
            of = 1
            [[tab.pane]]
            split = "stack"
            of = 3
            front = true
            [[tab.pane]]
            split = "up"
            of = 1
        "#,
        );
        let shape = layout.tabs[0].shape(StackTabs::Right, 0.5).unwrap();
        let named = Shape::Named { name: "server".into(), pane: Box::new(planned(0)) };
        // Splitting a stacked pane splits its stack.
        let stack = Shape::Stack {
            front: 2,
            tabs: StackTabs::Right,
            under: vec![],
            panes: vec![named, planned(2), planned(3)],
        };
        assert_eq!(shape, split(false, 0.25, planned(1), split(true, 0.5, planned(4), stack)));
    }

    #[test]
    fn columns() {
        let layout = parse(
            r#"
            [[tab]]
            arrange = "scroll"
            [[tab.pane]]
            [[tab.pane]]
            split = "right"
            share = 75
            [[tab.pane]]
            split = "down"
            of = 1
            [[tab.pane]]
            split = "left"
            of = 1
        "#,
        );
        let shape = layout.tabs[0].shape(StackTabs::Top, 0.5).unwrap();
        assert_eq!(
            shape,
            Shape::Columns(vec![
                (0.5, planned(3)),
                (0.5, split(true, 0.5, planned(0), planned(2))),
                (0.75, planned(1))
            ])
        );
    }

    #[test]
    fn says_what_is_wrong() {
        let wrong = |text: &str| parse(text).check().unwrap_err();
        assert!(wrong("").contains("no tabs"));
        assert!(wrong("[[tab]]\n").contains("no panes"));
        let two = |second: &str| wrong(&format!("[[tab]]\nname = \"dev\"\n[[tab.pane]]\n[[tab.pane]]\n{second}"));
        assert_eq!(two("of = 1"), "tab \"dev\", pane 2: needs split: right, down, left, up, or stack");
        assert_eq!(two("split = \"right\"\nof = 2"), "tab \"dev\", pane 2: splits pane 2, which isn't one before it");
        assert!(
            two("split = \"right\"\nshare = 96").contains("share of 96: it's a percentage such as 30, from 5 to 95")
        );
        assert!(
            two("split = \"right\"\nkind = \"browser\"\ncommand = [\"ls\"]")
                .contains("a browser, which takes no command")
        );
        assert!(two("split = \"down\"\nconnection = \"ssh devbox\"").contains("a terminal, which takes no connection"));
        let there = "[[tab]]\n[[tab.pane]]\nkind = \"app\"\ncommand = [\"gitg\"]\nconnection = \"devbox\"\n";
        assert!(parse(there).check().is_ok());
        assert!(two("split = \"down\"\ncommand = [\"ls\"]\ntype_in = \"ls\"").contains("a command and type_in"));
        assert!(two("split = \"down\"\nkind = \"viewer\"\ntype = \"logs\"").contains("a kind and a type"));
        assert!(wrong("[[tab]]\n[[tab.pane]]\nsplit = \"right\"\n").contains("pane 1: is the first"));
        assert!(wrong("[[tab]]\nunder = 1\n[[tab.pane]]\n").contains("under tab 1, which isn't one before it"));
        assert!(toml::from_str::<Layout>("[[tab]]\n[[tab.pane]]\ncomand = [\"ls\"]\n").is_err());
    }

    /// What `Flat` is given for pane `i`: a terminal running `i`.
    fn made(n: usize) -> Vec<Pane> {
        (0..n).map(|i| Pane { command: Some(vec![i.to_string()]), ..Pane::default() }).collect()
    }

    #[test]
    fn arranged_tabs_list_their_panes_in_the_order_they_are_placed() {
        let layout = parse(
            r#"
            [[tab]]
            arrange = "main-stack"
            main = "right"
            main_share = 60
            [[tab.pane]]
            [[tab.pane]]
            [[tab.pane]]
            split = "stack"
            [[tab.pane]]
            split = "down"
            of = 1
        "#,
        );
        layout.check().unwrap();
        let tab = &layout.tabs[0];
        let how = tab.arranged(Arranged::default()).unwrap();
        assert_eq!(
            (how.arrangement, how.side, how.share, how.mains),
            (Arrangement::MainStack, MainSide::Right, 0.6, 1)
        );
        // Side by side for the arrangement to lay out, the third stacked on
        // the second, whatever side the fourth says.
        let stack = Shape::Stack { front: 0, tabs: StackTabs::Top, under: vec![], panes: vec![planned(1), planned(2)] };
        assert_eq!(
            tab.shape(StackTabs::Top, 0.5).unwrap(),
            split(false, 1.0 / 3.0, planned(0), split(false, 0.5, stack, planned(3)))
        );
        // What it doesn't say is as the window has it.
        let grid = parse("[[tab]]\narrange = \"grid\"\n[[tab.pane]]\n[[tab.pane]]\n");
        let defaults = Arranged { side: MainSide::Top, share: 0.7, ..Arranged::default() };
        let how = grid.tabs[0].arranged(defaults).unwrap();
        assert_eq!((how.arrangement, how.side, how.share), (Arrangement::Grid, MainSide::Top, 0.7));
        let new = parse("[[tab]]\narrange = \"scroll\"\n[[tab.pane]]\n[[tab.pane]]\nsplit = \"right\"\n");
        assert!(
            matches!(new.tabs[0].shape(StackTabs::Top, 0.5).unwrap(), Shape::Columns(columns) if columns.len() == 2)
        );
        assert_eq!(parse("[[tab]]\n[[tab.pane]]\n").tabs[0].arranged(Arranged::default()), None);
    }

    #[test]
    fn arrangements_that_do_not_fit_are_turned_away() {
        let said = |text: &str| parse(text).check().unwrap_err();
        assert!(toml::from_str::<Layout>("[[tab]]\narrange = \"spiral\"\n[[tab.pane]]\n").is_err());
        assert!(said("[[tab]]\narrange = \"grid\"\nmain = \"left\"\n[[tab.pane]]\n").contains("main_stack or deck"));
        assert!(said("[[tab]]\narrange = \"deck\"\nmain_share = 95\n[[tab.pane]]\n").contains("main_share"));
        assert!(said("[[tab]]\narrange = \"deck\"\nmains = 9\n[[tab.pane]]\n").contains("main panes"));
        let stacked = "[[tab]]\narrange = \"grid\"\n[[tab.pane]]\n[[tab.pane]]\nsplit = \"stack\"\nof = 5\n";
        assert!(said(stacked).contains("isn't one before it"));
        assert!(said("[[tab]]\narrange = \"grid\"\nscroll_columns = 3\n[[tab.pane]]\n").contains("scroll_columns"));
        assert!(said("[[tab]]\narrange = \"scroll\"\nscroll_columns = 7\n[[tab.pane]]\n").contains("from 1 to 6"));
        parse("[[tab]]\narrange = \"scroll\"\nscroll_columns = 3\n[[tab.pane]]\n").check().unwrap();
    }

    #[test]
    fn an_arranged_tab_is_saved_as_its_panes_in_order() {
        let pane = |command: &str| Pane { command: Some(vec![command.into()]), ..Pane::default() };
        let how = Arranged { arrangement: Arrangement::Deck, side: MainSide::Top, share: 0.648, mains: 2, columns: 0 };
        let tab = arranged_tab(how, &[(vec![pane("a")], 0), (vec![pane("b"), pane("c")], 1), (vec![pane("d")], 0)]);
        assert_eq!(
            (tab.arrange, tab.main, tab.main_share, tab.mains),
            (Some(how.arrangement), Some(how.side), Some(65), Some(2))
        );
        let splits: Vec<(Option<Side>, bool)> = tab.panes.iter().map(|p| (p.split, p.front)).collect();
        assert_eq!(splits, [(None, false), (None, false), (Some(Side::Stack), true), (None, false)]);
        // Read back, it's arranged the same, its panes in the same order.
        let text = toml::to_string(&Layout { tabs: vec![tab.clone()] }).unwrap();
        let read = parse(&text);
        read.check().unwrap();
        assert_eq!(read.tabs[0], tab);
        assert_eq!(read.tabs[0].arranged(Arranged::default()), Some(Arranged { share: 0.65, ..how }));
        // One without a main pane says nothing of one.
        let grid = arranged_tab(Arranged { arrangement: Arrangement::Grid, ..how }, &[(vec![pane("a")], 0)]);
        assert_eq!((grid.main, grid.main_share, grid.mains, grid.grid_columns), (None, None, None, None));
        // A grid given its columns keeps them.
        let three =
            arranged_tab(Arranged { arrangement: Arrangement::Grid, columns: 3, ..how }, &[(vec![pane("a")], 0)]);
        assert_eq!(three.grid_columns, Some(3));
        let read = parse(&toml::to_string(&Layout { tabs: vec![three] }).unwrap());
        read.check().unwrap();
        assert_eq!(read.tabs[0].arranged(Arranged::default()).map(|how| how.columns), Some(3));
    }

    /// Reads back as the same shape, with the panes in the order it lists
    /// them.
    fn round_trip(shape: &Shape, n: usize, columns: bool) -> Tab {
        let columns = columns.then_some(Arrangement::Scroll);
        let tab = tab_of(shape, &made(n));
        assert_eq!(tab.arrange, columns);
        let order: Vec<usize> = tab.panes.iter().map(|p| p.command.as_ref().unwrap()[0].parse().unwrap()).collect();
        let read = tab.shape(StackTabs::Top, 0.5).unwrap();
        // The shape read has each pane by its place in the list.
        assert_eq!(renumber(&read, &order), *shape);
        tab
    }

    fn renumber(shape: &Shape, order: &[usize]) -> Shape {
        match shape {
            Shape::Planned(i) => Shape::Planned(order[*i]),
            Shape::Named { name, pane } => Shape::Named { name: name.clone(), pane: Box::new(renumber(pane, order)) },
            Shape::Colored { color, pane } => {
                Shape::Colored { color: color.clone(), pane: Box::new(renumber(pane, order)) }
            }
            Shape::Split { down, share, extent, first, second } => Shape::Split {
                down: *down,
                share: *share,
                extent: *extent,
                first: Box::new(renumber(first, order)),
                second: Box::new(renumber(second, order)),
            },
            Shape::Columns(columns) => Shape::Columns(columns.iter().map(|(w, c)| (*w, renumber(c, order))).collect()),
            Shape::Stack { front, tabs, under, panes } => Shape::Stack {
                front: *front,
                tabs: *tabs,
                under: under.clone(),
                panes: panes.iter().map(|p| renumber(p, order)).collect(),
            },
            other => other.clone(),
        }
    }

    #[test]
    fn saves_the_example_as_written() {
        let shape = split(false, 0.5, split(true, 0.7, planned(0), planned(2)), planned(1));
        let tab = round_trip(&shape, 3, false);
        let sides: Vec<_> = tab.panes.iter().map(|p| (p.split, p.of, p.share)).collect();
        assert_eq!(sides, [(None, None, None), (Some(Side::Right), None, None), (Some(Side::Down), Some(1), Some(30))]);
    }

    #[test]
    fn saves_nested_splits_stacks_and_columns() {
        let named = Shape::Named { name: "logs".into(), pane: Box::new(planned(1)) };
        let stack = Shape::Stack { front: 1, tabs: StackTabs::Top, under: vec![], panes: vec![planned(4), named] };
        let shape = split(true, 0.6, split(false, 0.4, planned(0), stack), split(false, 0.5, planned(2), planned(3)));
        let tab = round_trip(&shape, 5, false);
        let stacked = tab.panes.iter().find(|p| p.split == Some(Side::Stack)).unwrap();
        assert_eq!((stacked.name.as_deref(), stacked.front), (Some("logs"), true));

        let columns = Shape::Columns(vec![(0.5, split(true, 0.5, planned(0), planned(1))), (0.33, planned(2))]);
        let tab = round_trip(&columns, 3, true);
        assert_eq!(tab.panes[0].share, Some(50));
    }

    #[test]
    fn keeps_colors() {
        let colored = Shape::Colored { color: "red".into(), pane: Box::new(planned(1)) };
        let named = Shape::Named { name: "prod".into(), pane: Box::new(colored) };
        let tab = round_trip(&split(false, 0.5, planned(0), named), 2, false);
        assert_eq!((tab.panes[1].name.as_deref(), tab.panes[1].color.as_deref()), (Some("prod"), Some("red")));
        let read = parse("[[tab]]\ncolor = \"teal\"\n[[tab.pane]]\ncolor = \"orange\"\n");
        assert!(read.check().is_ok());
        assert!(parse("[[tab]]\ncolor = \"#1A2b3c\"\n[[tab.pane]]\ncolor = \"#ff0000\"\n").check().is_ok());
        assert!(parse("[[tab]]\n[[tab.pane]]\ncolor = \"#ff00\"\n").check().is_err());
        assert_eq!(read.tabs[0].color.as_deref(), Some("teal"));
        let wrong = |text: &str| parse(text).check().unwrap_err();
        assert!(wrong("[[tab]]\n[[tab.pane]]\ncolor = \"mauve\"\n").contains("isn't one of blue"));
        assert!(wrong("[[tab]]\ncolor = \"mauve\"\n[[tab.pane]]\n").starts_with("tab 1 has the color"));
    }

    #[test]
    fn writes_what_it_reads() {
        let layout = parse(DEV);
        let written = text(&layout).unwrap();
        assert_eq!(parse(&written), layout);
        assert!(written.starts_with(&format!("{HEADING}version = 1\n\n[[tab]]\n")), "{written}");
        assert!(written.contains("[[tab.pane]]\ncommand = [\"npm\", \"run\", \"dev\"]\n"), "{written}");
    }

    #[test]
    fn every_released_version_loads() {
        fixtures::released::<Layout>(env!("CARGO_MANIFEST_DIR"), &formats::LAYOUT);
    }

    /// Every key and variant, each with a value that's written, in a
    /// layout that needn't make sense to lay out.
    #[test]
    fn every_key_and_variant_is_in_the_current_version() {
        let sides = every(|side| match side {
            None => Some(Side::Right),
            Some(Side::Right) => Some(Side::Down),
            Some(Side::Down) => Some(Side::Left),
            Some(Side::Left) => Some(Side::Up),
            Some(Side::Up) => Some(Side::Stack),
            Some(Side::Stack) => None,
        });
        let kinds = every(|kind| match kind {
            None => Some(PaneKind::Terminal),
            Some(PaneKind::Terminal) => Some(PaneKind::Browser),
            Some(PaneKind::Browser) => Some(PaneKind::Viewer),
            Some(PaneKind::Viewer) => Some(PaneKind::Editor),
            Some(PaneKind::Editor) => Some(PaneKind::Connection),
            Some(PaneKind::Connection) => Some(PaneKind::App),
            Some(PaneKind::App) => None,
        });
        let arrangements = every(|arrangement| match arrangement {
            None => Some(Arrangement::Scroll),
            Some(Arrangement::Scroll) => Some(Arrangement::MainStack),
            Some(Arrangement::MainStack) => Some(Arrangement::Deck),
            Some(Arrangement::Deck) => Some(Arrangement::Grid),
            Some(Arrangement::Grid) => Some(Arrangement::Monocle),
            Some(Arrangement::Monocle) => Some(Arrangement::Manual),
            Some(Arrangement::Manual) => None,
        });
        let mains = every(|side| match side {
            None => Some(MainSide::Left),
            Some(MainSide::Left) => Some(MainSide::Top),
            Some(MainSide::Top) => Some(MainSide::Right),
            Some(MainSide::Right) => Some(MainSide::Bottom),
            Some(MainSide::Bottom) => None,
        });
        let unders = every(|under| match under {
            None => Some(Under::Number(1)),
            Some(Under::Number(_)) => Some(Under::Name("dev".into())),
            Some(Under::Name(_)) => None,
        });
        let pane = |n: usize| Pane {
            split: Some(sides[n % sides.len()]),
            of: Some(n),
            share: Some(25),
            front: true,
            kind: Some(kinds[n % kinds.len()]),
            pane_type: Some("lazygit".into()),
            name: Some(format!("pane {}", n + 1)),
            color: Some("teal".into()),
            command: Some(vec!["npm".into(), "run".into(), "dev".into()]),
            type_in: Some("make".into()),
            directory: Some("web".into()),
            url: Some(":5173".into()),
            file: Some("README.md".into()),
            connection: Some("devbox".into()),
        };
        // The first tab has every pane; the others have none.
        let panes = sides.len().max(kinds.len());
        let tab = |n: usize| Tab {
            name: Some(format!("tab {}", n + 1)),
            under: Some(unders[n % unders.len()].clone()),
            color: Some("orange".into()),
            arrange: Some(arrangements[n % arrangements.len()]),
            main: Some(mains[n % mains.len()]),
            main_share: Some(60),
            mains: Some(2),
            grid_columns: Some(3),
            scroll_columns: Some(2),
            panes: if n == 0 { (0..panes).map(pane).collect() } else { Vec::new() },
        };
        let tabs = arrangements.len().max(mains.len()).max(unders.len());
        let written = text(&Layout { tabs: (0..tabs).map(tab).collect() }).unwrap();
        let current = formats::LAYOUT.current();
        let fixture = format!("{}/formats/layout/v{current}.toml", env!("CARGO_MANIFEST_DIR"));
        assert!(
            written == std::fs::read_to_string(fixture).unwrap_or_default(),
            "a layout is written differently from formats/layout/v{current}.toml. A new key or variant needs a new \
             format (see docs/development/formats.md). Written:\n{written}"
        );
    }

    #[test]
    fn leaves_out_secrets() {
        let words = |line: &str| line.split(' ').map(String::from).collect::<Vec<_>>();
        assert_eq!(sanitized(&words("claude --resume abc Fix it"), true), words("claude"));
        assert_eq!(sanitized(&words("/usr/bin/codex exec go"), true), words("/usr/bin/codex"));
        // Called what it likes: what it said decides.
        assert_eq!(sanitized(&words("my-agent --model x Fix it"), true), words("my-agent"));
        assert_eq!(sanitized(&words("codex exec go"), false), words("codex exec go"));
        assert_eq!(
            sanitized(&words("deploy --api-key abc --region eu --token=xyz --keyboard us"), false),
            words("deploy --region eu --keyboard us")
        );
        assert_eq!(sanitized(&words("env GITHUB_TOKEN=abc LANG=C make"), false), words("env LANG=C make"));
        for (url, kept) in [
            ("https://me:abc@example.com:8080/a@b?c", "https://example.com:8080/a@b?c"),
            ("http://abc@example.com", "http://example.com"),
            ("https://example.com/?to=me@example.com", "https://example.com/?to=me@example.com"),
            ("ssh://git@example.com/a", "ssh://git@example.com/a"),
            ("HTTPS://me:abc@example.com", "HTTPS://example.com"),
            ("--index-url=https://me:abc@example.com/a", "--index-url=https://example.com/a"),
            ("postgres://me:a@c@localhost/recipes?a=b", "postgres://me@localhost/recipes?a=b"),
            ("about:blank", "about:blank"),
        ] {
            assert_eq!(without_sign_in(url), kept);
            assert_eq!(sanitized(&words(&format!("open {url}")), false), words(&format!("open {kept}")));
        }
        let script = |with| ["sh", "-c", with].map(String::from).to_vec();
        assert_eq!(
            sanitized(&script("curl 'https://me:abc@example.com' https://b.example | mail me@example.com"), false),
            script("curl 'https://example.com' https://b.example | mail me@example.com")
        );
    }

    #[test]
    fn directories() {
        let base = Path::new("/src/app");
        assert_eq!(relative(Path::new("/src/app"), base), None);
        assert_eq!(relative(Path::new("/src/app/web"), base), Some("web".into()));
        assert_eq!(relative(Path::new("/etc"), base), Some("/etc".into()));
        assert_eq!(relative(&glib::home_dir().join("notes"), base), Some("~/notes".into()));
        assert_eq!(resolve("web", base), PathBuf::from("/src/app/web"));
        assert_eq!(resolve("/etc", base), PathBuf::from("/etc"));
        assert_eq!(resolve("~/notes", base), glib::home_dir().join("notes"));
    }

    #[test]
    fn names() {
        assert!(check_name("dev").is_ok());
        assert!(check_name("my layout").is_ok());
        for bad in ["", ".hidden", "a/b", " dev", "two\nlines"] {
            assert!(check_name(bad).is_err(), "{bad:?}");
        }
    }
}
