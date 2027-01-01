//! What `insulr` takes on its command line: `open KIND` makes a pane of
//! any kind, and every other command is a noun and a verb, as in
//! `insulr pane close` or `insulr workspace create`. A verb that acts on a
//! pane or its terminal picks it with `--pane`, and acts on the pane it's
//! run in otherwise. The Insulr window answers some commands and insulrd
//! the rest (see `asked`), which the reader needn't know.

use std::path::PathBuf;

use clap::builder::NonEmptyStringValueParser;
use clap::{Args, Parser, Subcommand, ValueEnum};
use clap_complete::ArgValueCandidates;
use insulr_core::asked::{self, Asked, Direction, PanePlace, Place};
use insulr_core::events::Cursor;

use crate::events::Matching;
use crate::{complete, help};

#[derive(Parser, Debug)]
#[command(name = "insulr", override_help = help::top(), disable_help_subcommand = true, max_term_width = 80)]
#[command(about = "Terminals, browsers, and apps, side by side", long_about = help::TOP_DESCRIPTION)]
#[command(disable_version_flag = true, args_conflicts_with_subcommands = true)]
pub struct Cli {
    /// Print the versions of insulr and the insulrd running
    #[arg(short = 'V', long, exclusive = true)]
    pub version: bool,
    #[command(subcommand)]
    pub subcommand: Option<Cmd>,
    /// With no command, `insulr` opens Insulr. With these, it opens a
    /// terminal in a new tab, as `insulr open terminal --tab` does, which
    /// is how the desktop's "open a terminal here" asks.
    #[command(flatten)]
    pub opening: Opening,
    #[arg(last = true, value_name = "COMMAND", hide = true)]
    pub command: Vec<String>,
    /// Ask the insulrd of another machine, through its link (see insulr
    /// host); $INSULR_HOST when left out
    #[arg(long, global = true, value_name = "NAME", value_parser = NonEmptyStringValueParser::new(), add = hosts())]
    pub host: Option<String>,
}

#[derive(Subcommand, Debug)]
pub enum Cmd {
    /// Open a pane of any kind
    #[command(override_usage = "insulr open KIND [OPTIONS]", subcommand_value_name = "KIND")]
    #[command(subcommand_help_heading = "Kinds", after_help = help::styled(help::OPEN))]
    Open(OpenArgs),
    /// List, go to, close, name, color, move, or resize panes
    Pane(PaneArgs),
    /// List, name, color, or move tabs
    Tab(TabArgs),
    /// List the windows
    Window(WindowArgs),
    /// List, read, type into, wait on, log, attach to, or kill terminals
    Terminal(TerminalArgs),
    /// List or close the programs kept for application panes
    #[command(after_help = help::styled(help::APP))]
    App(AppArgs),
    /// Read and use a browser pane that lets agents in
    #[command(after_help = help::styled(help::BROWSER))]
    Browser(BrowserArgs),
    /// List, create, show, change, or delete workspaces
    #[command(after_help = help::styled(help::WORKSPACE))]
    Workspace(Workspace),
    /// List, create, show, rename, or delete profiles
    Profile(Profile),
    /// List, create, set, or delete a workspace's variables
    #[command(after_help = help::styled(help::ENV))]
    Env(Env),
    /// List, save, or delete what connection panes offer
    Connection(Connection),
    /// Apply or save a layout of tabs and panes
    #[command(after_help = help::styled(help::LAYOUT))]
    Layout(Layout),
    /// List the panes that need you, or put one last or aside
    Queue(Queue),
    /// List the notifications, newest first, or mark or delete one
    Notification(Notification),
    /// Print what happened lately or as it happens, or wait for it
    #[command(after_help = help::events())]
    Event(EventArgs),
    /// List what keyboard shortcuts do, or do one
    #[command(after_help = help::styled(help::ACTION))]
    Action(ActionArgs),
    /// Print the guide for AI agents, or report their state
    Agent(Agent),
    /// Print or change preferences
    #[command(after_help = help::styled(help::PREFERENCES))]
    Preferences(Preferences),
    /// List, connect to, disconnect from, or install Insulr on other machines
    #[command(after_help = help::styled(help::HOST))]
    Host(HostArgs),
    /// Install, start, or restart insulrd
    Daemon(Daemon),
    /// Print a script that other programs or machines run
    Script(Script),
    /// Print what a bug report needs
    Debug(DebugArgs),

    /// Write the manual pages and shell completions into a directory
    #[command(hide = true)]
    Generate {
        dir: PathBuf,
        /// Write the shell integration's scripts there instead, and print
        /// the path of the one that starts a shell with it
        #[arg(long)]
        shell_integration: bool,
    },
    /// Print help, or a command's
    #[command(hide = true)]
    Help { command: Vec<String> },
}

/// What a shell completes an argument with (see `complete`).
fn panes() -> ArgValueCandidates {
    ArgValueCandidates::new(complete::panes)
}

fn terminals() -> ArgValueCandidates {
    ArgValueCandidates::new(complete::terminals)
}

fn workspaces() -> ArgValueCandidates {
    ArgValueCandidates::new(complete::workspaces)
}

fn profiles() -> ArgValueCandidates {
    ArgValueCandidates::new(complete::profiles)
}

fn layouts() -> ArgValueCandidates {
    ArgValueCandidates::new(complete::layouts)
}

fn actions() -> ArgValueCandidates {
    ArgValueCandidates::new(complete::actions)
}

fn hosts() -> ArgValueCandidates {
    ArgValueCandidates::new(complete::hosts)
}

/// A side of a pane.
#[derive(ValueEnum, Clone, Copy, Debug, PartialEq, Eq)]
pub enum Side {
    Right,
    Down,
    Left,
    Up,
}

impl From<Side> for Direction {
    fn from(side: Side) -> Direction {
        match side {
            Side::Right => Direction::Right,
            Side::Down => Direction::Down,
            Side::Left => Direction::Left,
            Side::Up => Direction::Up,
        }
    }
}

/// The side of a pane a split opens on, or `auto` for its longer side.
#[derive(ValueEnum, Clone, Copy, Debug, PartialEq, Eq)]
pub enum SplitSide {
    Right,
    Down,
    Left,
    Up,
    Auto,
}

impl From<SplitSide> for Place {
    fn from(side: SplitSide) -> Place {
        match side {
            SplitSide::Right => Place::Split(Direction::Right),
            SplitSide::Down => Place::Split(Direction::Down),
            SplitSide::Left => Place::Split(Direction::Left),
            SplitSide::Up => Place::Split(Direction::Up),
            SplitSide::Auto => Place::SplitAuto,
        }
    }
}

#[derive(Args, Debug)]
pub struct OpenArgs {
    #[command(subcommand)]
    pub kind: OpenKind,
    /// Print the pane as JSON: its number and its terminal's id
    #[arg(long, global = true)]
    pub json: bool,
    /// Give the new pane the focus, even when a program runs this
    #[arg(long, global = true, conflicts_with = "no_focus")]
    pub focus: bool,
    /// Leave the focus where it is, even when a person types this
    #[arg(long, global = true)]
    pub no_focus: bool,
    /// Give the new pane the label KEY=VALUE, for programs to find it by;
    /// again for more
    #[arg(long = "label", global = true, value_name = "KEY=VALUE", value_parser = label)]
    pub labels: Vec<(String, String)>,
}

impl OpenArgs {
    /// Whether what it opens takes the focus, when it says.
    pub fn focus(&self) -> Option<bool> {
        match (self.focus, self.no_focus) {
            (true, _) => Some(true),
            (_, true) => Some(false),
            _ => None,
        }
    }
}

#[derive(Subcommand, Debug)]
pub enum OpenKind {
    /// A terminal, which runs a shell or a command
    #[command(override_usage = "insulr open terminal [OPTIONS] [-- COMMAND...]")]
    #[command(after_help = help::styled(help::OPEN_TERMINAL))]
    Terminal(OpenTerminal),
    /// A terminal on this computer, wherever the workspace's terminals
    /// connect
    Local(OpenPlain),
    /// A browser pane, on a page
    #[command(after_help = help::styled(help::OPEN_BROWSER))]
    Browser(OpenBrowser),
    /// A viewer, on a file or a directory
    #[command(after_help = help::styled(help::OPEN_VIEWER))]
    Viewer(OpenViewer),
    /// An editor pane, on a file
    #[command(
        override_usage = "insulr open editor [OPTIONS] [FILE[:LINE]]\n       insulr open editor [OPTIONS] +LINE FILE"
    )]
    #[command(after_help = help::styled(help::OPEN_EDITOR))]
    Editor(OpenEditor),
    /// An application pane, running a program with windows or on its
    /// launcher
    #[command(override_usage = "insulr open app [OPTIONS] [-- COMMAND...]\n       insulr open app --env")]
    #[command(after_help = help::styled(help::OPEN_APP))]
    App(OpenApp),
    /// A connection pane, on its list or connected
    Connection(OpenConnection),
    /// A link clicked in a terminal, which Insulr's xdg-open asks for
    #[command(hide = true)]
    Link(OpenLink),
    /// A pane of one of the profile's own pane types
    Type(OpenType),
}

/// Where a pane opens. Without any of these, it's beside the pane this
/// runs in, to its right.
#[derive(Args, Debug, Default, Clone)]
#[group(id = "place", multiple = false)]
pub struct Placement {
    /// Open it in a new tab
    #[arg(long, help_heading = "Where")]
    pub tab: bool,
    /// Open it in a new tab under this pane's, in the tab tree
    #[arg(long, help_heading = "Where")]
    pub child_tab: bool,
    /// Open it in a new tab after this pane's
    #[arg(long, help_heading = "Where")]
    pub sibling_tab: bool,
    /// Open it in a new window
    #[arg(long, help_heading = "Where")]
    pub window: bool,
    /// Open it on SIDE of this pane: right, down, left, up, or auto for its
    /// longer side
    #[arg(long, value_enum, value_name = "SIDE", hide_possible_values = true, help_heading = "Where")]
    pub split: Option<SplitSide>,
    /// Open it in front of this pane, in a stack
    #[arg(long, help_heading = "Where")]
    pub stack: bool,
    /// Open it in a peek over the window, which Escape hides and which
    /// closes when its program ends
    #[arg(long, help_heading = "Where")]
    pub peek: bool,
}

impl Placement {
    /// The one given, as clap lets only one be.
    fn place(&self) -> Option<PanePlace> {
        [
            (self.tab, PanePlace::Open(Place::Tab)),
            (self.child_tab, PanePlace::Child),
            (self.sibling_tab, PanePlace::Sibling),
            (self.window, PanePlace::Open(Place::Window)),
            (self.stack, PanePlace::Stack),
            (self.peek, PanePlace::Peek),
        ]
        .into_iter()
        .find_map(|(given, place)| given.then_some(place))
        .or(self.split.map(|side| PanePlace::Open(side.into())))
    }
}

/// The pane a new one opens beside, its workspace, and its directory and
/// name.
#[derive(Args, Debug, Default, Clone)]
pub struct Beside {
    /// Open it beside PANE, in its window and workspace, not the pane this
    /// runs in
    #[arg(long, value_name = "PANE", add = panes(), help_heading = "Where")]
    pub pane: Option<String>,
    /// Open it in workspace NAME
    #[arg(long, value_name = "NAME", add = workspaces(), help_heading = "Where")]
    pub workspace: Option<String>,
    /// Start in DIR, not the directory you're in
    #[arg(short = 'w', long, value_name = "DIR")]
    pub directory: Option<String>,
    /// Name the new pane NAME
    #[arg(short = 't', long = "name", value_name = "NAME")]
    pub title: Option<String>,
}

/// What a terminal that opens takes.
#[derive(Args, Debug, Default, Clone)]
pub struct Opening {
    #[command(flatten)]
    pub beside: Beside,
    /// Return when COMMAND ends, and exit as it did
    #[arg(long)]
    pub wait: bool,
    /// Run this in place of a shell: one word is a command line, split as
    /// a shell splits one, and several are the command and its arguments
    #[arg(short = 'e', short_alias = 'x', hide = true, num_args = 1.., allow_hyphen_values = true)]
    #[arg(value_name = "COMMAND", conflicts_with = "command")]
    pub execute: Option<Vec<String>>,
}

#[derive(Args, Debug)]
pub struct OpenTerminal {
    #[command(flatten)]
    pub opening: Opening,
    #[command(flatten)]
    pub place: Placement,
    /// What it runs in place of a shell, with its arguments as they are
    #[arg(trailing_var_arg = true, value_name = "COMMAND")]
    pub command: Vec<String>,
}

#[derive(Args, Debug)]
pub struct OpenPlain {
    #[command(flatten)]
    pub beside: Beside,
    #[command(flatten)]
    pub place: Placement,
}

/// What `--reuse`, and an editor's `--wait`, can't go with: what says where
/// a new pane opens and what it's called.
const NEW_PANE_ONLY: [&str; 4] = ["place", "workspace", "directory", "title"];

#[derive(Args, Debug)]
pub struct OpenBrowser {
    /// An address, :PORT for a port here, a file, or words to search for
    #[arg(value_name = "URL")]
    pub url: Option<String>,
    #[command(flatten)]
    pub beside: Beside,
    #[command(flatten)]
    pub place: Placement,
    /// Add it as a tab to a browser pane of this tab, else open a new pane;
    /// with =PANE, add it to browser pane PANE
    #[arg(long, value_name = "PANE", num_args = 0..=1, default_missing_value = "", require_equals = true)]
    #[arg(conflicts_with_all = NEW_PANE_ONLY, requires = "url", add = panes())]
    pub reuse: Option<String>,
    /// With --reuse, show it in place of the page the browser pane shows,
    /// rather than add a tab
    #[arg(long, requires = "reuse", conflicts_with_all = NEW_PANE_ONLY)]
    pub replace: bool,
    /// Insulr's xdg-open asks, for the program named
    #[arg(long, hide = true, num_args = 0..=1, default_missing_value = "", require_equals = true, requires = "reuse")]
    pub xdg_open: Option<String>,
}

#[derive(Args, Debug)]
pub struct OpenLink {
    /// The address or path the terminal gave xdg-open
    pub link: String,
    /// The process that ran xdg-open
    #[arg(long, value_name = "PID")]
    pub clicked_in: u32,
}

#[derive(Args, Debug)]
pub struct OpenViewer {
    /// The file or directory; the directory you're in without one
    #[arg(value_name = "FILE")]
    pub file: Option<String>,
    #[command(flatten)]
    pub beside: Beside,
    #[command(flatten)]
    pub place: Placement,
    /// Show it in a viewer of this tab that can, else in a new one; with
    /// =PANE, in viewer pane PANE
    #[arg(long, value_name = "PANE", num_args = 0..=1, default_missing_value = "", require_equals = true)]
    #[arg(conflicts_with_all = NEW_PANE_ONLY, requires = "file", add = panes())]
    pub reuse: Option<String>,
}

#[derive(Args, Debug)]
pub struct OpenEditor {
    /// +LINE, then the file, or FILE:LINE
    #[arg(num_args = 0..=2, value_name = "FILE", hide = true)]
    pub words: Vec<String>,
    #[command(flatten)]
    pub beside: Beside,
    #[command(flatten)]
    pub place: Placement,
    /// Hand it to an editor pane of this workspace that takes files, else
    /// open a new one; with =PANE, to editor pane PANE
    #[arg(long, value_name = "PANE", num_args = 0..=1, default_missing_value = "", require_equals = true)]
    #[arg(conflicts_with_all = NEW_PANE_ONLY, add = panes())]
    pub reuse: Option<String>,
    /// Return once it's closed, as EDITOR needs; it opens beside this pane
    #[arg(long, conflicts_with_all = NEW_PANE_ONLY)]
    pub wait: bool,
}

#[derive(Args, Debug)]
pub struct OpenApp {
    #[command(flatten)]
    pub beside: Beside,
    #[command(flatten)]
    pub place: Placement,
    /// Return when the program ends, with how
    #[arg(long, conflicts_with = "here", requires = "command")]
    pub wait: bool,
    /// Run COMMAND here, with its windows in panes
    #[arg(long, conflicts_with = "workspace", requires = "command")]
    pub here: bool,
    /// Print what shows this shell's programs in panes
    #[arg(long, exclusive = true)]
    pub env: bool,
    /// Run COMMAND on the machine connection NAME reaches
    #[arg(long, value_name = "NAME", conflicts_with = "here")]
    pub connection: Option<String>,
    /// The program and its arguments; the pane's launcher without one
    #[arg(last = true, value_name = "COMMAND")]
    pub command: Vec<String>,
}

#[derive(Args, Debug)]
pub struct OpenConnection {
    /// A saved connection, or one a source lists, by name; the list
    /// without one
    #[arg(value_name = "NAME")]
    pub name: Option<String>,
    /// Where its shell is kept: here, or there, by the insulrd of the
    /// machine it reaches, through a link; as the connection says when
    /// left out
    #[arg(long, value_name = "WHERE", value_parser = ["here", "there"], requires = "name")]
    pub keep: Option<String>,
    #[command(flatten)]
    pub beside: Beside,
    #[command(flatten)]
    pub place: Placement,
}

#[derive(Args, Debug)]
pub struct OpenType {
    /// The pane type's name, as Preferences lists it
    #[arg(value_name = "NAME")]
    pub name: String,
    #[command(flatten)]
    pub beside: Beside,
    #[command(flatten)]
    pub place: Placement,
}

#[derive(Args, Debug, Default)]
pub struct JsonList {
    /// Print them as JSON
    #[arg(long)]
    pub json: bool,
}

/// `--pane PANE`, for a command that acts on one pane or its terminal.
#[derive(Args, Debug, Default, Clone)]
pub struct PaneOnly {
    /// The pane, by its number in insulr pane list or its terminal's id;
    /// the one this is run in when left out
    #[arg(long, value_name = "PANE", add = panes())]
    pub pane: Option<String>,
}

/// The pane a command that acts on nothing else takes, as `PANE` or as
/// `--pane PANE`.
#[derive(Args, Debug, Default, Clone)]
pub struct PaneGiven {
    /// The pane, by its number in insulr pane list or its terminal's id
    #[arg(value_name = "PANE", add = panes(), conflicts_with = "pane")]
    pub at: Option<String>,
    #[command(flatten)]
    pub target: PaneOnly,
}

impl PaneGiven {
    fn pane(self) -> Option<String> {
        self.at.or(self.target.pane)
    }
}

/// `--pane PANE`, for a command that acts on a pane's tab.
#[derive(Args, Debug, Default, Clone)]
pub struct TabOf {
    /// The tab of pane PANE, by its number in insulr pane list or its
    /// terminal's id; this pane's when left out
    #[arg(long, value_name = "PANE", add = panes())]
    pub pane: Option<String>,
}

#[derive(Args, Debug)]
#[command(args_conflicts_with_subcommands = true)]
pub struct PaneArgs {
    #[command(subcommand)]
    pub command: Option<PaneCmd>,
    #[command(flatten)]
    pub list: PaneList,
}

#[derive(Args, Debug, Default)]
pub struct PaneList {
    /// Print them as JSON, with all that's known of each
    #[arg(long)]
    pub json: bool,
    /// Add the CPU and memory each pane's processes use, and the ports
    /// they listen on, which takes half a second to read
    #[arg(long)]
    pub usage: bool,
    /// With --json, print an object: the event cursor to follow from with
    /// `insulr event list --follow --after`, and the panes
    #[arg(long, requires = "json")]
    pub cursor: bool,
}

/// `insulr terminal list`'s options.
#[derive(Args, Debug, Default, Clone)]
pub struct TerminalList {
    /// Print them as JSON
    #[arg(long)]
    pub json: bool,
    /// With --json, print an object: the event cursor to follow from with
    /// `insulr event list --follow --after`, and the terminals
    #[arg(long, requires = "json")]
    pub cursor: bool,
}

#[derive(Subcommand, Debug)]
pub enum PaneCmd {
    /// List every pane of every window (the default)
    #[command(after_help = help::styled(help::PANES))]
    List(PaneList),
    /// Go to a pane
    Focus(PaneGiven),
    /// Close a pane
    #[command(after_help = help::styled(help::CLOSE))]
    Close(Close),
    /// Name a pane
    Rename(Rename),
    /// Label a pane, or print its labels
    #[command(after_help = help::styled(help::LABEL))]
    Label(Label),
    /// Color a pane
    #[command(after_help = help::styled(help::COLOR))]
    Color(Color),
    /// Move a pane or its stack
    #[command(override_usage = help::MOVE_USAGE, after_help = help::styled(help::MOVE))]
    Move(Move),
    /// Move a pane's divider
    #[command(after_help = help::styled(help::RESIZE))]
    Resize(Resize),
    /// Change a pane to another kind, as Change To does
    #[command(after_help = help::styled(help::CHANGE))]
    ChangeTo(Change),
    /// Connect a connection pane again now, or stop it from trying
    #[command(after_help = help::styled(help::RECONNECT))]
    Reconnect(Reconnect),
    /// Print what an application pane's program wrote
    Output(PaneGiven),
    /// Ask the person to let agents use a browser or application pane
    #[command(after_help = help::styled(help::REQUEST_ACCESS))]
    RequestAccess(RequestAccess),
    /// Save a picture of panes and print where
    #[command(after_help = help::styled(help::PANE_SCREENSHOT))]
    Screenshot(PaneScreenshot),
}

#[derive(Args, Debug)]
pub struct Reconnect {
    #[command(flatten)]
    pub given: PaneGiven,
    /// Leave it as it is, rather than have it connect again by itself
    #[arg(long)]
    pub stop: bool,
}

#[derive(Args, Debug)]
pub struct RequestAccess {
    /// The browser or application pane, by its number; of those that don't
    /// let agents in yet, the one in this tab, else the workspace's only
    /// one, when left out
    #[arg(long, value_name = "PANE", add = panes())]
    pub pane: Option<String>,
    /// Wait up to DURATION for the person's answer, 20s when left out; 0
    /// not to wait
    #[arg(long, value_name = "DURATION", value_parser = duration)]
    pub timeout: Option<f64>,
}

#[derive(Args, Debug)]
pub struct PaneScreenshot {
    /// The pane, by its number or its terminal's id; give it more than once
    /// for several panes of one tab; the one this is run in when left out
    #[arg(long, value_name = "PANE", add = panes())]
    pub pane: Vec<String>,
    /// Bring the panes forward first, from behind a stack or another tab
    #[arg(long)]
    pub show: bool,
    /// The file; one in $XDG_RUNTIME_DIR/insulr/screenshots when left out
    #[arg(value_name = "FILE")]
    pub file: Option<String>,
}

#[derive(Args, Debug)]
pub struct Close {
    /// The pane, by its number in insulr pane list or its terminal's id
    #[arg(value_name = "PANE", add = panes(), conflicts_with_all = ["pane", "opened_by"])]
    pub at: Option<String>,
    #[command(flatten)]
    pub target: PaneOnly,
    /// Close it without asking, even while it runs something
    #[arg(long, short)]
    pub yes: bool,
    /// Close the pane's whole stack
    #[arg(long)]
    pub whole: bool,
    /// Close every pane that pane PANE's terminal opened, by its number or
    /// its terminal's id, or this pane's when PANE is left out, rather than
    /// one pane
    #[arg(
        long,
        value_name = "PANE",
        num_args = 0..=1,
        default_missing_value = "",
        add = panes(),
        conflicts_with_all = ["pane", "whole"]
    )]
    pub opened_by: Option<String>,
    /// With --opened-by, close those the person has typed or clicked in
    /// since too
    #[arg(long, requires = "opened_by")]
    pub all: bool,
    /// When it asks, wait up to DURATION for the person's answer, 20s when
    /// left out
    #[arg(long, value_name = "DURATION", value_parser = duration, conflicts_with = "yes")]
    pub timeout: Option<f64>,
}

#[derive(Args, Debug)]
pub struct Label {
    #[command(flatten)]
    pub target: PaneOnly,
    /// The labels to give it, each KEY=VALUE, in place of any with that key
    #[arg(value_name = "KEY=VALUE", value_parser = label)]
    pub labels: Vec<(String, String)>,
    /// Take away the label KEY; again for more
    #[arg(long, value_name = "KEY")]
    pub remove: Vec<String>,
}

/// A label as `KEY=VALUE` (see `windows::label`).
fn label(text: &str) -> Result<(String, String), String> {
    insulr_core::windows::label(text)
}

#[derive(Args, Debug)]
#[command(group(clap::ArgGroup::new("naming").args(["name", "clear"]).required(true)))]
pub struct Rename {
    #[command(flatten)]
    pub target: PaneOnly,
    /// The name
    #[arg(value_name = "NAME")]
    pub name: Vec<String>,
    /// Take the name away, for the title to show again
    #[arg(long)]
    pub clear: bool,
}

#[derive(Args, Debug)]
#[command(group(clap::ArgGroup::new("coloring").args(["color", "clear"]).required(true)))]
pub struct Color {
    #[command(flatten)]
    pub target: PaneOnly,
    /// An accent color's name, or #rrggbb
    #[arg(value_name = "COLOR")]
    pub color: Option<String>,
    /// Take the color away
    #[arg(long)]
    pub clear: bool,
}

#[derive(Args, Debug)]
pub struct Move {
    #[command(flatten)]
    pub target: PaneOnly,
    /// Move the pane's whole stack
    #[arg(long)]
    pub whole: bool,
    /// Where to, and the pane it goes to
    #[arg(required = true, num_args = 1..=2, value_name = "WHERE", hide = true)]
    pub words: Vec<String>,
}

#[derive(Args, Debug)]
pub struct Resize {
    #[command(flatten)]
    pub target: PaneOnly,
    /// The side whose divider moves
    #[arg(value_enum, value_name = "right|down|left|up", hide_possible_values = true)]
    pub side: Side,
    /// How many steps, 1 when left out
    #[arg(value_name = "STEPS", default_value_t = 1, hide_default_value = true)]
    pub steps: u32,
}

#[derive(Args, Debug)]
pub struct Change {
    #[command(flatten)]
    pub target: PaneOnly,
    /// terminal, local, browser, viewer, editor, app, or connection, or a
    /// pane type's name
    #[arg(value_name = "KIND")]
    pub kind: String,
}

#[derive(Args, Debug)]
#[command(args_conflicts_with_subcommands = true)]
pub struct TabArgs {
    #[command(subcommand)]
    pub command: Option<TabCmd>,
    #[command(flatten)]
    pub list: JsonList,
}

#[derive(Subcommand, Debug)]
pub enum TabCmd {
    /// List every tab (the default)
    List(JsonList),
    /// Name a tab
    #[command(group(clap::ArgGroup::new("naming").args(["name", "clear"]).required(true)))]
    Rename {
        #[command(flatten)]
        target: TabOf,
        /// The name
        #[arg(value_name = "NAME")]
        name: Vec<String>,
        /// Take the name away, for the title to show again
        #[arg(long)]
        clear: bool,
    },
    /// Color a tab
    #[command(after_help = help::styled(help::COLOR))]
    #[command(group(clap::ArgGroup::new("coloring").args(["color", "clear"]).required(true)))]
    Color {
        #[command(flatten)]
        target: TabOf,
        /// An accent color's name, or #rrggbb
        #[arg(value_name = "COLOR")]
        color: Option<String>,
        /// Take the color away
        #[arg(long)]
        clear: bool,
    },
    /// Move a tab to another window
    #[command(override_usage = "insulr tab move [--pane PANE] window [N]", after_help = help::styled(help::TAB_MOVE))]
    Move {
        #[command(flatten)]
        target: TabOf,
        /// window, and a window's number for one already open
        #[arg(required = true, num_args = 1..=2, value_name = "WHERE", hide = true)]
        words: Vec<String>,
    },
    /// Arrange a tab's panes, or say how they're arranged
    #[command(after_help = help::styled(help::ARRANGE))]
    Arrange {
        #[command(flatten)]
        target: TabOf,
        /// scroll, main-stack, deck, grid, monocle, or manual; how it's
        /// arranged now when left out
        #[arg(value_name = "NAME")]
        name: Option<String>,
        /// The side the main pane is on: left, top, right, or bottom
        #[arg(long, value_name = "SIDE")]
        main: Option<String>,
        /// The main pane's share of the tab, in percent, from 10 to 90
        #[arg(long, value_name = "PERCENT", value_parser = clap::value_parser!(u32).range(10..=90))]
        share: Option<u32>,
        /// How many of the first panes are main, from 1 to 4
        #[arg(long, value_name = "N", value_parser = clap::value_parser!(u64).range(1..=4))]
        mains: Option<u64>,
        /// A grid's columns, from 1 to 8, or 0 for about as many as it has
        /// rows; in a tab that scrolls, how many fit across it
        #[arg(long, value_name = "N", value_parser = clap::value_parser!(u64).range(0..=8))]
        columns: Option<u64>,
    },
    /// Save a picture of a tab and print where
    #[command(after_help = help::styled(help::TAB_SCREENSHOT))]
    Screenshot {
        #[command(flatten)]
        target: TabOf,
        /// Bring the tab forward first, when another is shown
        #[arg(long)]
        show: bool,
        /// The file; one in $XDG_RUNTIME_DIR/insulr/screenshots when left
        /// out
        #[arg(value_name = "FILE")]
        file: Option<String>,
    },
}

#[derive(Args, Debug)]
#[command(args_conflicts_with_subcommands = true)]
pub struct WindowArgs {
    #[command(subcommand)]
    pub command: Option<WindowCmd>,
    #[command(flatten)]
    pub list: JsonList,
}

#[derive(Subcommand, Debug)]
pub enum WindowCmd {
    /// List every window (the default)
    List(JsonList),
    /// Show the window used last on the workspace you're on, or hide it
    /// while it has the focus
    Toggle,
}

#[derive(Args, Debug)]
#[command(args_conflicts_with_subcommands = true)]
pub struct AppArgs {
    #[command(subcommand)]
    pub command: Option<AppCmd>,
    #[command(flatten)]
    pub list: JsonList,
}

#[derive(Subcommand, Debug)]
pub enum AppCmd {
    /// List the programs kept running for application panes, shown or not
    /// (the default)
    List(JsonList),
    /// End a kept program, as closing its pane would
    Close {
        /// Its id, as `insulr app list` prints it
        id: String,
    },
}

#[derive(Args, Debug)]
#[command(args_conflicts_with_subcommands = true)]
pub struct TerminalArgs {
    #[command(subcommand)]
    pub command: Option<TerminalCmd>,
    #[command(flatten)]
    pub list: TerminalList,
}

#[derive(Subcommand, Debug)]
pub enum TerminalCmd {
    /// List the terminals kept running, in a window or not (the default)
    #[command(after_help = help::styled(help::TERMINALS))]
    List(TerminalList),
    /// Print what a terminal shows
    #[command(after_help = help::styled(help::READ))]
    Read(Read),
    /// Type text or press keys in a terminal
    #[command(after_help = help::send())]
    Send(Send),
    /// Paste files into a terminal, as their paths
    #[command(after_help = help::styled(help::PASTE))]
    Paste(Paste),
    /// Wait for a terminal or its agent
    #[command(override_usage = help::WAIT_USAGE, after_help = help::styled(help::WAIT))]
    Wait(Wait),
    /// Log a terminal's output to a file
    #[command(after_help = help::styled(help::LOG))]
    Log(Log),
    /// Show a terminal kept running, in this one
    #[command(after_help = help::styled(help::ATTACH))]
    Attach(Attach),
    /// End a terminal and what runs in it
    #[command(after_help = help::styled(help::KILL))]
    Kill(PaneOnly),
}

#[derive(Args, Debug)]
pub struct Read {
    #[command(flatten)]
    pub target: PaneOnly,
    /// Put up to LINES lines from above the screen before it
    #[arg(long, value_name = "LINES", default_value_t = 0, hide_default_value = true)]
    pub scrollback: usize,
    /// Print only what the last command at its prompt printed, or the one
    /// running now
    #[arg(long, conflicts_with = "scrollback")]
    pub last_command: bool,
    /// With --last-command, put its command line first, as it was typed
    #[arg(long, requires = "last_command")]
    pub with_command: bool,
    /// Print the lines its program writes from now on, each once it's
    /// finished, until the program ends, then exit as it did
    #[arg(long, conflicts_with_all = ["scrollback", "last_command", "with_command"])]
    pub follow: bool,
    /// Print it as JSON, with the terminal's revision; with --follow, a
    /// line at a time
    #[arg(long)]
    pub json: bool,
}

#[derive(Args, Debug)]
#[command(group = clap::ArgGroup::new("waiting").args(["when_idle", "wait"]).multiple(true))]
pub struct Send {
    #[command(flatten)]
    pub target: PaneOnly,
    /// The text, its words joined by spaces; - reads it from standard input
    #[arg(required_unless_present_any = ["secret", "keys"], conflicts_with = "keys")]
    pub text: Vec<String>,
    /// Press KEY; give it more than once for more keys, in turn
    #[arg(long = "key", value_name = "KEY", conflicts_with_all = ["paste", "when_idle", "wait", "secret"])]
    pub keys: Vec<String>,
    /// Paste the value of the workspace's variable VAR, such as a secret,
    /// without printing it
    #[arg(long, value_name = "VAR", conflicts_with_all = ["text", "when_idle", "wait"])]
    pub secret: Option<String>,
    /// Paste it, as the program there asks pastes to come, line breaks and
    /// all
    #[arg(long)]
    pub paste: bool,
    /// Wait until an agent there is done and nobody is typing there, then
    /// paste it and press Enter
    #[arg(long)]
    pub when_idle: bool,
    /// Run it as a command line at the shell's prompt, wait for it to end,
    /// print its output, and exit as it did; with --when-idle, wait for the
    /// agent to end the turn it starts
    #[arg(long, conflicts_with = "paste")]
    pub wait: bool,
    /// With --when-idle or --wait, give up after DURATION; 10m for
    /// --when-idle alone, no limit with --wait
    #[arg(long, value_name = "DURATION", value_parser = duration, requires = "waiting")]
    pub timeout: Option<f64>,
    /// With --when-idle, wait up to DURATION for the agent to say it's
    /// working on it; 10s when the agent says what it's doing, 0 not to
    #[arg(long, value_name = "DURATION", value_parser = duration, requires = "when_idle")]
    pub confirm: Option<f64>,
}

#[derive(Args, Debug)]
pub struct Paste {
    #[command(flatten)]
    pub target: PaneOnly,
    /// The files
    #[arg(required = true, value_name = "FILE")]
    pub files: Vec<String>,
}

#[derive(Args, Debug)]
#[command(group = clap::ArgGroup::new("until").required(true).args(["matching", "settled", "state", "exit", "prompt"]))]
pub struct Wait {
    /// The terminal shows text REGEX matches, on its screen or in the 200
    /// lines above, with ^ and $ the ends of a line; prints the line
    #[arg(long = "match", value_name = "REGEX", help_heading = "Wait until")]
    pub matching: Option<String>,
    /// It has shown nothing new for DURATION, or for 2s; prints its screen
    #[arg(long, value_name = "DURATION", value_parser = duration, num_args = 0..=1, default_missing_value = "2")]
    #[arg(help_heading = "Wait until")]
    pub settled: Option<f64>,
    /// Its agent is working, blocked, done, idle, or error, or none for no
    /// agent; prints what it said
    #[arg(long, value_name = "STATE", help_heading = "Wait until")]
    pub state: Option<String>,
    /// Its program ends, or has ended; exits as it did
    #[arg(long, help_heading = "Wait until")]
    pub exit: bool,
    /// Its shell is at its prompt, as its shell integration marks it
    #[arg(long, help_heading = "Wait until")]
    pub prompt: bool,
    /// The terminal, by its pane's number or its own id
    #[arg(long, value_name = "PANE", required = true, add = panes())]
    pub pane: String,
    /// Give up after DURATION; no limit when left out
    #[arg(long, value_name = "DURATION", value_parser = duration)]
    pub timeout: Option<f64>,
}

#[derive(Args, Debug)]
pub struct Log {
    #[command(flatten)]
    pub target: PaneOnly,
    /// The file; ~/.local/state/insulr/logs/ID.log when left out
    #[arg(long, value_name = "PATH", conflicts_with = "off")]
    pub file: Option<PathBuf>,
    /// Stop logging it
    #[arg(long)]
    pub off: bool,
}

#[derive(Args, Debug)]
pub struct Attach {
    /// The terminal's id, as insulr terminal list shows them
    #[arg(add = terminals())]
    pub id: String,
    /// For one started here: how many lines to keep of what scrolls out of
    /// view
    #[arg(long, value_name = "LINES")]
    pub scrollback: Option<usize>,
    /// For one started here: closing it leaves running what outlives the
    /// hang-up, such as nohup jobs
    #[arg(long)]
    pub leave_running: bool,
    /// What the app says of a pane's terminal, to bring the pane back
    #[arg(long, hide = true, default_value = "")]
    pub meta: String,
    /// Run by the app in a pane: without insulrd, the command runs in this
    /// terminal instead
    #[arg(long, hide = true)]
    pub in_pane: bool,
    /// Run by a connection pane for the connection called this
    #[arg(long, hide = true, value_name = "NAME")]
    pub connection: Option<String>,
    /// Run the command in this terminal, without insulrd keeping it
    #[arg(long, hide = true)]
    pub here: bool,
    /// Connect again by itself once it drops, for the connection called
    /// this: with --here its ssh, which the last word of the command has sh
    /// run, and with --host its link
    #[arg(long, hide = true, value_name = "NAME")]
    pub reconnect: Option<String>,
    /// With --reconnect and --here, where its shell starts at the other end
    #[arg(long, hide = true, value_name = "DIR", requires = "reconnect")]
    pub there: Option<String>,
    /// With --reconnect and --host, that the host kept this terminal before
    #[arg(long, hide = true, requires = "reconnect")]
    pub again: bool,
    /// The workspace one started here is in
    #[arg(long, hide = true, value_name = "NAME")]
    pub workspace: Option<String>,
    /// For one started here: the directory it starts in, in place of the
    /// one you're in, or with --host, of your home directory there
    #[arg(long, value_name = "DIR")]
    pub directory: Option<PathBuf>,
    /// With --host, for one started here: a variable it takes from the
    /// login that made the link, or with a * at its end, those starting so
    #[arg(long, value_name = "NAME")]
    pub take: Vec<String>,
    /// What to run in it when there's no terminal with that id yet; with
    /// --host, your shell there when left out
    #[arg(trailing_var_arg = true, value_name = "COMMAND")]
    pub command: Vec<String>,
}

#[derive(Args, Debug)]
pub struct BrowserArgs {
    #[command(subcommand)]
    pub command: BrowserCmd,
    /// The browser pane, by its number; the one in this tab, else the
    /// workspace's only one, when left out
    #[arg(long, value_name = "PANE", global = true, add = panes())]
    pub pane: Option<String>,
}

#[derive(Subcommand, Debug)]
pub enum BrowserCmd {
    /// Print the page's address, title, selected text, and text
    Read,
    /// List what can be used on the page, each with a ref
    Snapshot,
    /// Click something on the page
    Click {
        /// Its ref, from browser snapshot
        #[arg(value_name = "REF")]
        target: String,
    },
    /// Type text into a field, in place of what's there
    Fill {
        /// Its ref, from browser snapshot
        #[arg(value_name = "REF")]
        target: String,
        /// The text, its words joined by spaces
        #[arg(value_name = "TEXT")]
        text: Vec<String>,
    },
    /// Run a script in the page and print what it returns
    Eval {
        /// The script, its words joined by spaces
        #[arg(required = true, value_name = "SCRIPT")]
        script: Vec<String>,
    },
    /// Save a picture of the page and print where
    Screenshot {
        /// The file; one in $XDG_RUNTIME_DIR/insulr/screenshots when left out
        #[arg(value_name = "FILE")]
        file: Option<String>,
        /// The whole page, not only what shows
        #[arg(long)]
        full: bool,
    },
    /// Print what the page logged, and its errors
    Console {
        /// Forget them after
        #[arg(long)]
        clear: bool,
    },
}

#[derive(Args, Debug)]
#[command(args_conflicts_with_subcommands = true)]
pub struct Workspace {
    #[command(subcommand)]
    pub command: Option<WorkspaceCmd>,
    #[command(flatten)]
    pub list: WorkspaceList,
}

#[derive(Args, Debug, Default)]
pub struct WorkspaceList {
    /// Print them as JSON
    #[arg(long)]
    pub json: bool,
    /// Only those archived
    #[arg(long)]
    pub archived: bool,
}

#[derive(Subcommand, Debug)]
pub enum WorkspaceCmd {
    /// List the workspaces, each with its directory, variables, and connection
    /// (the default)
    List(WorkspaceList),
    /// Create a workspace
    Create {
        #[arg(value_name = "NAME")]
        name: String,
        /// The directory it works on, where its terminals start
        #[arg(long, value_name = "DIR")]
        directory: Option<PathBuf>,
        /// The profile it belongs to, by id or name; the default one when
        /// left out
        #[arg(long, value_name = "PROFILE", add = profiles())]
        profile: Option<String>,
        /// What its terminal panes run in place of a shell on this
        /// computer, such as "ssh devbox"
        #[arg(long, value_name = "COMMAND")]
        connection: Option<String>,
        /// Where its terminals are kept: here (the default), or there, by
        /// the insulrd of the machine they connect to, where they run on when
        /// the connection drops
        #[arg(long, value_name = "WHERE", value_parser = ["here", "there"], requires = "connection")]
        keep: Option<String>,
    },
    /// Show a workspace in the window
    Show {
        /// The workspace, or host for the Host view
        #[arg(value_name = "NAME", add = ArgValueCandidates::new(complete::views))]
        name: String,
        /// The profile the workspace, or the Host view, is in
        #[arg(long, value_name = "PROFILE", add = profiles())]
        profile: Option<String>,
    },
    /// Give a workspace another name
    #[command(after_help = help::styled(help::WORKSPACE_RENAME))]
    Rename {
        #[arg(value_name = "NAME", add = workspaces())]
        name: String,
        #[arg(value_name = "NEW_NAME")]
        new_name: String,
        /// Close what's open in it, and what runs there
        #[arg(long, short)]
        yes: bool,
    },
    /// Move a workspace to another profile
    #[command(after_help = help::styled(help::WORKSPACE_MOVE))]
    Move {
        #[arg(value_name = "NAME", add = workspaces())]
        name: String,
        /// The profile, by id or name
        #[arg(value_name = "PROFILE", add = profiles())]
        profile: String,
        /// Close what's open in it, and what runs there
        #[arg(long, short)]
        yes: bool,
    },
    /// Print or set the directory its panes start in
    Directory {
        #[arg(value_name = "NAME", add = workspaces())]
        name: String,
        /// The directory to set
        #[arg(value_name = "DIR")]
        dir: Option<PathBuf>,
        /// Start in the home directory instead
        #[arg(long, conflicts_with = "dir")]
        clear: bool,
    },
    /// Print or set what its terminals connect to
    Connection {
        #[arg(value_name = "NAME", add = workspaces())]
        name: String,
        /// The command its terminal panes run, such as "ssh devbox"
        #[arg(value_name = "COMMAND")]
        command: Option<String>,
        /// Where its terminals are kept: here (the default), or there, by
        /// the insulrd of the machine they connect to, where they run on when
        /// the connection drops. Without COMMAND, changes only that
        #[arg(long, value_name = "WHERE", value_parser = ["here", "there"])]
        keep: Option<String>,
        /// Go back to a shell on this computer
        #[arg(long, conflicts_with_all = ["command", "keep"])]
        clear: bool,
    },
    /// Take a workspace out of the sidebar, with its terminals still
    /// running
    Archive {
        #[arg(value_name = "NAME", add = workspaces())]
        name: String,
    },
    /// Put a workspace back in the sidebar
    Unarchive {
        #[arg(value_name = "NAME", add = workspaces())]
        name: String,
    },
    /// Delete a workspace
    #[command(after_help = help::styled(help::WORKSPACE_DELETE))]
    Delete {
        #[arg(value_name = "NAME", add = workspaces())]
        name: String,
        /// Delete its browser data and stored secret values too
        #[arg(long)]
        everything: bool,
        /// Close what's open in it, and what runs there
        #[arg(long, short)]
        yes: bool,
    },
    /// Run a shell or a command in its directory, with its environment, in
    /// this terminal
    Shell(Shell),
}

#[derive(Args, Debug)]
pub struct Shell {
    #[arg(value_name = "NAME", add = workspaces())]
    pub name: String,
    /// Set the workspace's variable VAR; give it more than once for more.
    /// Without any, those set in new terminals are
    #[arg(long = "env", value_name = "VAR")]
    pub env: Vec<String>,
    /// Set none of the workspace's variables
    #[arg(long, conflicts_with = "env")]
    pub no_env: bool,
    /// Also write the variables to this .env file, inside the workspace's
    /// directory when it's relative
    #[arg(long, value_name = "FILE")]
    pub dotenv: Option<String>,
    /// Start in DIR when it's there
    #[arg(short = 'w', long, value_name = "DIR")]
    pub directory: Option<String>,
    /// Start the shell as a login shell, which reads ~/.profile
    #[arg(long, short)]
    pub login: bool,
    /// Have bash and zsh load VTE's shell integration once their startup
    /// files have run, and fish Insulr's, as panes do
    #[arg(long)]
    pub integration: bool,
    /// What to run in place of the shell, with its arguments as they are
    #[arg(last = true, value_name = "COMMAND", conflicts_with_all = ["login", "integration"])]
    pub command: Vec<String>,
}

#[derive(Args, Debug)]
#[command(args_conflicts_with_subcommands = true)]
pub struct Profile {
    #[command(subcommand)]
    pub command: Option<ProfileCmd>,
    #[command(flatten)]
    pub list: JsonList,
}

#[derive(Subcommand, Debug)]
pub enum ProfileCmd {
    /// List the profiles and their workspaces (the default)
    List(JsonList),
    /// Create a profile and print its id
    Create {
        #[arg(value_name = "NAME")]
        name: String,
    },
    /// Show a profile in the window
    Show {
        /// The profile, by id or name
        #[arg(value_name = "PROFILE", add = profiles())]
        profile: String,
    },
    /// Give a profile another name; its id stays
    Rename {
        /// The profile, by id or name
        #[arg(value_name = "PROFILE", add = profiles())]
        profile: String,
        #[arg(value_name = "NEW_NAME")]
        new_name: String,
    },
    /// Delete a profile and its preferences
    #[command(after_help = help::styled(help::PROFILE_DELETE))]
    Delete {
        /// The profile, by id or name
        #[arg(value_name = "PROFILE", add = profiles())]
        profile: String,
        /// Close what's open in its Host view, and what runs there
        #[arg(long, short)]
        yes: bool,
    },
}

#[derive(Args, Debug)]
#[command(args_conflicts_with_subcommands = true)]
pub struct Env {
    #[command(subcommand)]
    pub command: Option<EnvCmd>,
    #[command(flatten)]
    pub list: EnvList,
}

/// `--workspace NAME`, the one this runs in when left out.
#[derive(Args, Debug, Default, Clone)]
pub struct InWorkspace {
    /// The workspace, by name or key; the one this is run in when left out
    #[arg(long, value_name = "NAME", add = workspaces())]
    pub workspace: Option<String>,
}

#[derive(Args, Debug, Default)]
pub struct EnvList {
    #[command(flatten)]
    pub workspace: InWorkspace,
    /// Print them as JSON
    #[arg(long)]
    pub json: bool,
}

#[derive(Subcommand, Debug)]
pub enum EnvCmd {
    /// List a workspace's variables (the default)
    List(EnvList),
    /// Define a variable, or define it again
    Create {
        #[arg(value_name = "VAR")]
        var: String,
        #[command(flatten)]
        workspace: InWorkspace,
        /// Give it this value, kept as plain text with the workspace's
        /// settings
        #[arg(long, value_name = "VALUE", conflicts_with_all = ["secret", "command"])]
        value: Option<String>,
        /// Make it a secret, whose value insulr env set stores apart and
        /// never shows; it is one without --value or --command
        #[arg(long, conflicts_with = "command")]
        secret: bool,
        /// Take its value from this host command, such as "gh auth token",
        /// run as each terminal starts
        #[arg(long, value_name = "COMMAND")]
        command: Option<String>,
        /// Don't set it in new terminals unless asked
        #[arg(long)]
        off: bool,
    },
    /// Set a variable's value, read from standard input: a secret's is
    /// stored apart, a plain value's kept with its definition
    Set {
        #[arg(value_name = "VAR")]
        var: String,
        #[command(flatten)]
        workspace: InWorkspace,
    },
    /// Delete a variable, and its value if it's a secret
    Delete {
        #[arg(value_name = "VAR")]
        var: String,
        #[command(flatten)]
        workspace: InWorkspace,
    },
}

#[derive(Args, Debug)]
#[command(args_conflicts_with_subcommands = true)]
pub struct Connection {
    #[command(subcommand)]
    pub command: Option<ConnectionCmd>,
    #[command(flatten)]
    pub list: ConnectionList,
}

/// `--profile PROFILE`, for the profile's connections.
#[derive(Args, Debug, Default, Clone)]
pub struct OfProfile {
    /// The profile whose connections these are, by id or name; the default
    /// one when left out
    #[arg(long, value_name = "PROFILE", add = profiles())]
    pub profile: Option<String>,
}

#[derive(Args, Debug, Default)]
pub struct ConnectionList {
    /// The profile whose connections to list, by id or name; the
    /// workspace's, else the default profile, when left out
    #[arg(long, value_name = "PROFILE", add = profiles())]
    pub profile: Option<String>,
    /// Run the sources' commands where workspace NAME's terminals run;
    /// this computer when left out
    #[arg(long, value_name = "NAME", add = workspaces())]
    pub workspace: Option<String>,
    /// Start the sources' commands in DIR
    #[arg(short = 'w', long, value_name = "DIR")]
    pub directory: Option<String>,
    /// Print them as JSON
    #[arg(long)]
    pub json: bool,
}

#[derive(Subcommand, Debug)]
pub enum ConnectionCmd {
    /// List what connection panes offer: where each is from, its name, and
    /// its command (the default)
    List(ConnectionList),
    /// Save a connection, in place of one called the same
    Save {
        #[arg(value_name = "NAME")]
        name: String,
        /// Its command line, which sh runs where the pane is. Left out, NAME
        /// is a connection saved or listed already, and the options given
        /// change it
        #[arg(long, value_name = "COMMAND")]
        command: Option<String>,
        /// What shows under its name; its command when left out
        #[arg(long, value_name = "TEXT")]
        detail: Option<String>,
        /// Where its panes' shells are kept: here (the default), or there,
        /// by the insulrd of the machine it reaches, through a link
        #[arg(long, value_name = "WHERE", value_parser = ["here", "there"])]
        keep: Option<String>,
        /// The color of its panes' headers while they run it: an accent
        /// color's name, such as teal, or #rrggbb
        #[arg(long, value_name = "COLOR")]
        color: Option<String>,
        /// Take its color away
        #[arg(long, conflicts_with = "color")]
        clear_color: bool,
        /// What a Ctrl+click on a file's path in its panes does: ask, fetch
        /// a copy, open the path here, or copy it. For a new one it's as its
        /// source or the profile's preferences say when left out
        #[arg(long, value_name = "WHAT", value_parser = ["ask", "fetch", "here", "copy"])]
        file_links: Option<String>,
        /// Have that be as its source or the profile's preferences say again
        #[arg(long, conflicts_with = "file_links")]
        clear_file_links: bool,
        #[command(flatten)]
        profile: OfProfile,
    },
    /// Delete a saved connection
    Delete {
        #[arg(value_name = "NAME")]
        name: String,
        #[command(flatten)]
        profile: OfProfile,
    },
    /// Turn a connection source on
    #[command(after_help = help::styled(help::SOURCES))]
    Enable {
        #[arg(value_name = "SOURCE")]
        source: String,
        #[command(flatten)]
        profile: OfProfile,
    },
    /// Turn a connection source off
    #[command(after_help = help::styled(help::SOURCES))]
    Disable {
        #[arg(value_name = "SOURCE")]
        source: String,
        #[command(flatten)]
        profile: OfProfile,
    },
    /// Run by an application pane, for a program on the machine a
    /// connection reaches
    #[command(hide = true)]
    Run {
        /// What to run and how, as the pane says it
        #[arg(long, value_name = "JSON")]
        spec: String,
    },
}

#[derive(Args, Debug)]
#[command(args_conflicts_with_subcommands = true)]
pub struct Layout {
    #[command(subcommand)]
    pub command: Option<LayoutCmd>,
    #[command(flatten)]
    pub list: JsonList,
}

#[derive(Subcommand, Debug)]
pub enum LayoutCmd {
    /// List the layouts (the default)
    List(JsonList),
    /// Build a layout as new tabs, and print the ids of the terminals it
    /// opens
    Apply {
        /// The layout, as insulr layout list names it
        #[arg(value_name = "NAME", add = layouts())]
        name: String,
        /// Build it in workspace NAME, not this pane's
        #[arg(long, value_name = "NAME", add = workspaces())]
        workspace: Option<String>,
    },
    /// Save a tab as a layout
    Save {
        /// What to call it; a layout that has the name already is replaced
        #[arg(value_name = "NAME")]
        name: String,
        /// Save PANE's tab, not this pane's
        #[arg(long, value_name = "PANE", add = panes())]
        pane: Option<String>,
    },
    /// A workspace's startup layout, which it opens with
    Startup {
        #[command(subcommand)]
        command: StartupCmd,
    },
}

#[derive(Subcommand, Debug)]
pub enum StartupCmd {
    /// Save a workspace's tabs as its startup layout
    Save(InWorkspace),
    /// Build a workspace's startup layout as new tabs
    Open(InWorkspace),
    /// Delete a workspace's startup layout
    Delete(InWorkspace),
}

#[derive(Args, Debug)]
#[command(args_conflicts_with_subcommands = true)]
pub struct Queue {
    #[command(subcommand)]
    pub command: Option<QueueCmd>,
    #[command(flatten)]
    pub list: JsonList,
}

#[derive(Subcommand, Debug)]
pub enum QueueCmd {
    /// List the panes in the queue (the default)
    List(JsonList),
    /// Put a pane last in the queue
    Later(PaneOnly),
    /// Take a pane out of the queue without going to it
    Aside(PaneOnly),
}

#[derive(Args, Debug)]
#[command(args_conflicts_with_subcommands = true)]
pub struct Notification {
    #[command(subcommand)]
    pub command: Option<NotificationCmd>,
    #[command(flatten)]
    pub list: JsonList,
}

#[derive(Subcommand, Debug)]
pub enum NotificationCmd {
    /// List the notifications, newest first (the default)
    List(JsonList),
    /// Mark a notification read, or all of them
    MarkRead {
        /// Its id, as the list gives it
        id: Option<u64>,
    },
    /// Delete a notification
    Delete {
        /// Its id, as the list gives it
        id: u64,
    },
}

#[derive(Args, Debug)]
#[command(args_conflicts_with_subcommands = true)]
pub struct EventArgs {
    #[command(subcommand)]
    pub command: Option<EventCmd>,
    #[command(flatten)]
    pub list: Events,
}

#[derive(Subcommand, Debug)]
pub enum EventCmd {
    /// Print what happened lately, or as it happens (the default)
    #[command(after_help = help::events())]
    List(Events),
    /// Wait for an event, and print it as JSON
    #[command(after_help = help::styled(help::EVENT_WAIT))]
    Wait(EventWait),
}

#[derive(Args, Debug, Default)]
pub struct Events {
    /// Print each as it happens from now on, until interrupted
    #[arg(long, short)]
    pub follow: bool,
    /// Print each as JSON, a line each when piped
    #[arg(long)]
    pub json: bool,
    /// Only events of KIND; give it more than once for more kinds
    #[arg(long = "kind", value_name = "KIND", value_parser = kinds(), hide_possible_values = true)]
    pub kinds: Vec<String>,
    /// Start after the event with this boot and sequence number, to miss
    /// none since
    #[arg(long, value_name = "BOOT:SEQ")]
    pub after: Option<Cursor>,
    /// Only events about workspace NAME, or about what's in it
    #[arg(long, value_name = "NAME", add = workspaces())]
    pub workspace: Option<String>,
    /// Only events whose FIELD has VALUE, or with FIELD!=VALUE another;
    /// give it more than once for more
    #[arg(long = "where", value_name = "FIELD=VALUE")]
    pub fields: Vec<Matching>,
}

#[derive(Args, Debug)]
pub struct EventWait {
    /// The kind of event
    #[arg(value_name = "KIND", value_parser = kinds(), hide_possible_values = true)]
    pub kind: String,
    /// Only events about this terminal, by its pane's number or its own id
    #[arg(long, value_name = "PANE", add = panes())]
    pub pane: Option<String>,
    /// Only events whose FIELD has VALUE, or with FIELD!=VALUE another;
    /// give it more than once for more
    #[arg(long = "where", value_name = "FIELD=VALUE")]
    pub fields: Vec<Matching>,
    /// Take the first such event after this one, as a list's --cursor gives
    /// it, so that one that came meanwhile counts
    #[arg(long, value_name = "BOOT:SEQ")]
    pub after: Option<Cursor>,
    /// Give up after DURATION; no limit when left out
    #[arg(long, value_name = "DURATION", value_parser = duration)]
    pub timeout: Option<f64>,
}

/// The longest time an option takes.
const LONGEST: f64 = 100.0 * 365.0 * 86_400.0;

/// A length of time, in seconds: a number of seconds, or numbers each with
/// a unit, as `500ms`, `30s`, `10m`, `1h` or `1m30s`.
pub(crate) fn duration(said: &str) -> Result<f64, String> {
    let wrong = || {
        format!(
            "{said:?} isn't a length of time: give seconds, or numbers with ms, s, m, or h, as 30, 500ms, 10m, or 1h30m"
        )
    };
    let seconds = match said.parse::<f64>() {
        Ok(seconds) => seconds,
        Err(_) if said.is_empty() => return Err(wrong()),
        Err(_) => {
            let (mut rest, mut seconds) = (said, 0.0);
            while !rest.is_empty() {
                let digits = rest.find(|c: char| !c.is_ascii_digit() && c != '.').ok_or_else(wrong)?;
                let number: f64 = rest[..digits].parse().map_err(|_| wrong())?;
                rest = &rest[digits..];
                let letters = rest.find(|c: char| c.is_ascii_digit() || c == '.').unwrap_or(rest.len());
                seconds += number
                    * match &rest[..letters] {
                        "ms" => 0.001,
                        "s" => 1.0,
                        "m" => 60.0,
                        "h" => 3600.0,
                        _ => return Err(wrong()),
                    };
                rest = &rest[letters..];
            }
            seconds
        }
    };
    if !seconds.is_finite() || seconds < 0.0 {
        return Err(wrong());
    }
    if seconds > LONGEST {
        return Err(format!("{said:?} is longer than 100 years"));
    }
    Ok(seconds)
}

/// `seconds`, as whole milliseconds.
fn milliseconds(seconds: f64) -> u64 {
    (seconds * 1000.0).round() as u64
}

/// The kinds of event there are, for an argument that names one.
fn kinds() -> clap::builder::PossibleValuesParser {
    insulr_core::events::kinds().collect::<Vec<_>>().into()
}

#[derive(Args, Debug)]
#[command(args_conflicts_with_subcommands = true)]
pub struct ActionArgs {
    #[command(subcommand)]
    pub command: Option<ActionCmd>,
    #[command(flatten)]
    pub list: ActionList,
}

#[derive(Args, Debug, Default)]
pub struct ActionList {
    /// Print them as JSON
    #[arg(long)]
    pub json: bool,
    /// List the shortcuts that can't be run too, such as split-right
    #[arg(long)]
    pub all: bool,
}

#[derive(Subcommand, Debug)]
pub enum ActionCmd {
    /// List the actions, a line each: the name, N for those that take a
    /// number, its keys, and what it does (the default)
    List(ActionList),
    /// Do what an action's shortcut does
    Run {
        /// The action, as the list names it
        #[arg(value_name = "NAME", add = actions())]
        name: String,
        /// For an action that takes one, which tab, pane, or workspace
        #[arg(value_name = "N")]
        n: Option<usize>,
        /// Do it on PANE, in its window
        #[arg(long, value_name = "PANE", add = panes())]
        pane: Option<String>,
        /// Answer yes to what it asks, as Quit Insulr? or Close Pane?, even
        /// while something runs that it stops
        #[arg(long, short)]
        yes: bool,
        /// When it asks, wait up to DURATION for the person's answer, 20s
        /// when left out
        #[arg(long, value_name = "DURATION", value_parser = duration, conflicts_with = "yes")]
        timeout: Option<f64>,
    },
}

#[derive(Args, Debug)]
pub struct Agent {
    #[command(subcommand)]
    pub command: AgentCmd,
}

#[derive(Subcommand, Debug)]
pub enum AgentCmd {
    /// Print the guide that teaches AI agents Insulr's commands
    Guide {
        /// Write it as a skill where Claude Code and other agents look for
        /// skills, after asking: ~/.claude/skills and ~/.agents/skills
        #[arg(long, conflicts_with = "skill")]
        install: bool,
        /// Print it as a skill, a SKILL.md, as --install writes it
        #[arg(long)]
        skill: bool,
        /// With --install, don't ask
        #[arg(long, requires = "install")]
        yes: bool,
    },
    /// Report what an agent is doing, from its hooks
    #[command(after_help = help::styled(help::AGENT_STATE))]
    State {
        /// working, blocked, done, idle, error, or clear to stop saying
        #[arg(value_name = "STATE")]
        state: String,
        /// With blocked: what it waits for, permission, question, or auth
        #[arg(long, value_name = "KIND")]
        waiting_for: Option<String>,
        /// The agent's name, such as codex
        #[arg(long, value_name = "NAME")]
        app: Option<String>,
        /// What it calls what it's doing
        #[arg(long)]
        title: Option<String>,
        /// What it said, such as its answer or its question
        #[arg(long)]
        message: Option<String>,
        /// Take the message from FIELD of the JSON the hook reads on its
        /// standard input, such as last_assistant_message
        #[arg(long, value_name = "FIELD")]
        message_field: Option<String>,
        /// The terminal, when this doesn't run in it
        #[arg(long, value_name = "PANE", add = panes())]
        pane: Option<String>,
    },
}

#[derive(Args, Debug)]
pub struct Preferences {
    #[command(subcommand)]
    pub command: Option<PreferencesCmd>,
    #[command(flatten)]
    pub whose: Whose,
}

/// Whose preferences.
#[derive(Args, Debug, Default, Clone)]
pub struct Whose {
    /// Use profile PROFILE's preferences, by its id or name, instead of
    /// those of the profile shown
    #[arg(long, value_name = "PROFILE", add = profiles(), conflicts_with = "app")]
    pub profile: Option<String>,
    /// Use the preferences every profile shares
    #[arg(long)]
    pub app: bool,
}

#[derive(Subcommand, Debug)]
pub enum PreferencesCmd {
    /// Print the preferences, as TOML (the default)
    List(Whose),
    /// Print one preference
    Get {
        /// Its key, such as terminal_font or layout.sidebar
        #[arg(value_name = "KEY")]
        key: String,
        #[command(flatten)]
        whose: Whose,
    },
    /// Change one preference
    Set {
        /// Its key, such as terminal_font or layout.sidebar
        #[arg(value_name = "KEY")]
        key: String,
        /// The value, its words joined by spaces
        #[arg(required = true, value_name = "VALUE", allow_negative_numbers = true)]
        value: Vec<String>,
        #[command(flatten)]
        whose: Whose,
    },
    /// Give one preference its default
    Reset {
        /// Its key, such as terminal_font or layout.sidebar
        #[arg(value_name = "KEY")]
        key: String,
        #[command(flatten)]
        whose: Whose,
    },
    /// Print the set of keys the shortcuts have, or give them one, for every
    /// profile
    Keys {
        /// full, compact, or prefix
        #[arg(value_name = "SET", value_parser = ["full", "compact", "prefix"])]
        set: Option<String>,
        #[command(flatten)]
        whose: Whose,
    },
}

#[derive(Args, Debug)]
pub struct Daemon {
    #[command(subcommand)]
    pub command: DaemonCmd,
}

#[derive(Subcommand, Debug)]
pub enum DaemonCmd {
    /// Install insulrd as a systemd user service
    #[command(after_help = help::styled(help::DAEMON_INSTALL))]
    Install,
    /// Start insulrd when it isn't running
    #[command(after_help = help::styled(help::DAEMON_START))]
    Start,
    /// Restart insulrd, which reads its configuration files again
    #[command(after_help = help::styled(help::DAEMON_RESTART))]
    Restart,
}

#[derive(Args, Debug)]
pub struct DebugArgs {
    #[command(subcommand)]
    pub command: DebugCmd,
}

#[derive(Subcommand, Debug)]
pub enum DebugCmd {
    /// Print the versions of Insulr, insulrd, and what they run on, and the
    /// profile's choices, for a bug report
    #[command(after_help = help::styled(help::DEBUG_INFO))]
    Info(JsonList),
}

#[derive(Args, Debug)]
pub struct Script {
    #[command(subcommand)]
    pub command: ScriptCmd,
}

#[derive(Subcommand, Debug)]
pub enum ScriptCmd {
    /// Print the script that reports a machine's usage
    #[command(after_help = help::styled(help::USAGE_REPORTER))]
    UsageReporter {
        /// Print one that reports the machine alone, as a line every two
        /// seconds, for a host's command in Preferences
        #[arg(long)]
        machine: bool,
    },
    /// Be this machine's end of a link from another (see insulr host)
    #[command(after_help = help::styled(help::LINK))]
    Link,
}

#[derive(Args, Debug)]
#[command(args_conflicts_with_subcommands = true)]
pub struct HostArgs {
    #[command(subcommand)]
    pub command: Option<HostCmd>,
    #[command(flatten)]
    pub list: JsonList,
}

#[derive(Subcommand, Debug)]
pub enum HostCmd {
    /// List the hosts connected to, and whether each link is up (the
    /// default)
    List(JsonList),
    /// Link to the insulrd of another machine, over ssh
    #[command(after_help = help::styled(help::HOST_CONNECT))]
    Connect {
        /// What ssh calls the machine: a Host of your ssh configuration, or
        /// USER@MACHINE; or the name of a host connected to before
        #[arg(value_name = "DESTINATION", add = hosts())]
        destination: String,
        /// What to call it here, in place of its destination
        #[arg(long, value_name = "NAME")]
        name: Option<String>,
    },
    /// Open an Insulr that shows the terminals and workspaces of a host
    #[command(after_help = help::styled(help::HOST_OPEN))]
    Open {
        /// The host, by its name here or what ssh calls it
        #[arg(value_name = "NAME", add = hosts())]
        name: String,
    },
    /// End the link to a host, whose terminals keep running
    Disconnect {
        /// The host, by its name here or what ssh calls it
        #[arg(value_name = "NAME", add = hosts())]
        name: String,
    },
    /// Put insulr and insulrd on another machine, in ~/.local/bin
    #[command(after_help = help::styled(help::HOST_INSTALL))]
    Install {
        /// What ssh calls the machine, or the name of a host connected to
        /// before
        #[arg(value_name = "DESTINATION", add = hosts())]
        destination: String,
    },
    /// End the link to a host and forget it
    Forget {
        /// The host, by its name here or what ssh calls it
        #[arg(value_name = "NAME", add = hosts())]
        name: String,
    },
}

/// What a terminal that opens is asked: where, how and running what.
fn open(place: PanePlace, opening: Opening, command: Vec<String>) -> Result<Asked, String> {
    let command = match opening.execute {
        Some(words) if words.len() == 1 => Some(split_line(&words[0])?),
        Some(words) => Some(words),
        None => Some(command).filter(|c| !c.is_empty()),
    };
    if opening.wait && command.is_none() {
        return Err("--wait waits for a command to end: give it after --".into());
    }
    let Beside { pane, workspace, directory, title } = opening.beside;
    Ok(Asked::Open(asked::Open { place, pane, dir: directory, title, workspace, command, wait: opening.wait }))
}

/// The words of a command line, as a shell splits them.
fn split_line(line: &str) -> Result<Vec<String>, String> {
    match shlex::split(line) {
        Some(words) if !words.is_empty() => Ok(words),
        Some(_) => Err("-e needs a command".into()),
        None => Err(format!("can't read the command {line}: its quotes don't close")),
    }
}

impl Cli {
    /// What the Insulr window is asked, for a command the window answers.
    pub fn asked(self) -> Option<Result<Asked, String>> {
        let Some(subcommand) = self.subcommand else {
            let opening = self.opening;
            let beside = &opening.beside;
            let asks_for_terminal = beside.pane.is_some()
                || beside.workspace.is_some()
                || beside.directory.is_some()
                || beside.title.is_some()
                || opening.wait
                || opening.execute.is_some()
                || !self.command.is_empty();
            return Some(match asks_for_terminal {
                true => open(PanePlace::Open(Place::Tab), opening, self.command),
                false => Ok(Asked::Activate),
            });
        };
        subcommand.asked()
    }
}

impl Cmd {
    /// Whether the Insulr window answers it, rather than insulrd.
    pub fn is_the_windows(&self) -> bool {
        match self {
            Cmd::Open(_)
            | Cmd::Pane(_)
            | Cmd::Tab(_)
            | Cmd::Window(_)
            | Cmd::Browser(_)
            | Cmd::Queue(_)
            | Cmd::Notification(_)
            | Cmd::Action(_)
            | Cmd::Preferences(_)
            | Cmd::Debug(_) => true,
            Cmd::Terminal(TerminalArgs { command, .. }) => matches!(command, Some(TerminalCmd::Paste(_))),
            Cmd::Workspace(Workspace { command, .. }) => matches!(
                command,
                Some(WorkspaceCmd::Show { .. } | WorkspaceCmd::Archive { .. } | WorkspaceCmd::Unarchive { .. })
            ),
            Cmd::Profile(Profile { command, .. }) => matches!(command, Some(ProfileCmd::Show { .. })),
            Cmd::Layout(Layout { command, .. }) => !matches!(command, None | Some(LayoutCmd::List(_))),
            _ => false,
        }
    }

    /// What the Insulr window is asked, for a command the window answers.
    pub fn asked(self) -> Option<Result<Asked, String>> {
        let asked = match self {
            Cmd::Open(OpenArgs { kind, .. }) => opening(kind),
            Cmd::Pane(PaneArgs { command, list }) => match command.unwrap_or(PaneCmd::List(list)) {
                PaneCmd::List(PaneList { json, usage, cursor }) => {
                    Ok(Asked::Panes { json, usage, cursor: cursor.then(String::new) })
                }
                PaneCmd::Focus(given) => Ok(Asked::Focus(given.pane())),
                PaneCmd::Close(Close { opened_by: Some(opener), all, yes, timeout, .. }) => {
                    let opener = Some(opener).filter(|opener| !opener.is_empty());
                    Ok(Asked::CloseOpened { opener, all, yes, within_ms: timeout.map(milliseconds) })
                }
                PaneCmd::Close(Close { at, target, yes, whole, timeout, opened_by: None, .. }) => {
                    let pane = at.or(target.pane);
                    Ok(Asked::Close { pane, yes, whole, within_ms: timeout.map(milliseconds) })
                }
                PaneCmd::Rename(Rename { target, name, clear }) => {
                    Ok(Asked::Rename(naming(false, target.pane, name, clear)))
                }
                PaneCmd::Label(Label { target, labels, remove }) => {
                    Ok(Asked::Label { pane: target.pane, set: labels.into_iter().collect(), remove })
                }
                PaneCmd::Color(Color { target, color, clear }) => {
                    Ok(Asked::Color(naming(false, target.pane, color.into_iter().collect(), clear)))
                }
                PaneCmd::Move(moving) => movement(moving).map(Asked::Move),
                PaneCmd::Resize(Resize { target, side, steps }) => {
                    Ok(Asked::Resize { pane: target.pane, side: side.into(), steps })
                }
                PaneCmd::ChangeTo(Change { target, kind }) => Ok(Asked::Change { pane: target.pane, kind }),
                PaneCmd::Reconnect(Reconnect { given, stop }) => Ok(Asked::Reconnect { pane: given.pane(), stop }),
                PaneCmd::Output(given) => Ok(Asked::Output(given.pane())),
                PaneCmd::RequestAccess(RequestAccess { pane, timeout }) => Ok(Asked::RequestAccess {
                    pane,
                    timeout_ms: timeout.map(|seconds| (seconds * 1000.0).round() as u64),
                }),
                PaneCmd::Screenshot(PaneScreenshot { pane, show, file }) => {
                    Ok(Asked::Screenshot(asked::Screenshot { tab: false, panes: pane, show, file }))
                }
            },
            Cmd::Tab(TabArgs { command, list }) => match command.unwrap_or(TabCmd::List(list)) {
                TabCmd::List(JsonList { json }) => Ok(Asked::Tabs { json }),
                TabCmd::Rename { target, name, clear } => Ok(Asked::Rename(naming(true, target.pane, name, clear))),
                TabCmd::Color { target, color, clear } => {
                    Ok(Asked::Color(naming(true, target.pane, color.into_iter().collect(), clear)))
                }
                TabCmd::Move { target, words } => tab_movement(target.pane, &words).map(Asked::Move),
                TabCmd::Arrange { target, name, main, share, mains, columns } => Ok(Asked::Arrange(asked::Arranging {
                    pane: target.pane,
                    name,
                    main,
                    share,
                    mains: mains.map(|mains| mains as usize),
                    columns: columns.map(|columns| columns as usize),
                })),
                TabCmd::Screenshot { target, show, file } => Ok(Asked::Screenshot(asked::Screenshot {
                    tab: true,
                    panes: target.pane.into_iter().collect(),
                    show,
                    file,
                })),
            },
            Cmd::Window(WindowArgs { command, list }) => match command.unwrap_or(WindowCmd::List(list)) {
                WindowCmd::List(JsonList { json }) => Ok(Asked::Windows { json }),
                WindowCmd::Toggle => Ok(Asked::ToggleWindow),
            },
            Cmd::Terminal(TerminalArgs { command: Some(TerminalCmd::Paste(Paste { target, files })), .. }) => {
                Ok(Asked::Paste { pane: target.pane, files })
            }
            Cmd::Browser(BrowserArgs { command, pane }) => Ok(Asked::Browser(asked::Browsing {
                pane,
                verb: match command {
                    BrowserCmd::Read => asked::BrowserVerb::Read,
                    BrowserCmd::Snapshot => asked::BrowserVerb::Snapshot,
                    BrowserCmd::Click { target } => asked::BrowserVerb::Click(target),
                    BrowserCmd::Fill { target, text } => asked::BrowserVerb::Fill(target, text.join(" ")),
                    BrowserCmd::Eval { script } => asked::BrowserVerb::Eval(script.join(" ")),
                    BrowserCmd::Screenshot { file, full } => asked::BrowserVerb::Screenshot { file, full },
                    BrowserCmd::Console { clear } => asked::BrowserVerb::Console { clear },
                },
            })),
            Cmd::Workspace(Workspace { command: Some(command), .. }) => match command {
                WorkspaceCmd::Show { name, profile } => Ok(Asked::Show { view: Some(name), profile }),
                WorkspaceCmd::Archive { name } => Ok(Asked::Archive(name)),
                WorkspaceCmd::Unarchive { name } => Ok(Asked::Unarchive(name)),
                _ => return None,
            },
            Cmd::Profile(Profile { command: Some(ProfileCmd::Show { profile }), .. }) => {
                Ok(Asked::Show { view: None, profile: Some(profile) })
            }
            Cmd::Layout(Layout { command: Some(command), .. }) => {
                let (verb, name, workspace, pane) = match command {
                    LayoutCmd::List(_) => return None,
                    LayoutCmd::Apply { name, workspace } => (asked::LayoutVerb::Apply, name, workspace, None),
                    LayoutCmd::Save { name, pane } => (asked::LayoutVerb::Save, name, None, pane),
                    LayoutCmd::Startup { command } => match command {
                        StartupCmd::Save(at) => (asked::LayoutVerb::StartupSave, String::new(), at.workspace, None),
                        StartupCmd::Open(at) => (asked::LayoutVerb::StartupOpen, String::new(), at.workspace, None),
                        StartupCmd::Delete(at) => (asked::LayoutVerb::StartupRemove, String::new(), at.workspace, None),
                    },
                };
                Ok(Asked::Layout(asked::LayoutAsk { verb, name, workspace, pane }))
            }
            Cmd::Queue(Queue { command, list }) => Ok(Asked::Queue(match command.unwrap_or(QueueCmd::List(list)) {
                QueueCmd::List(list) => asked::QueueAsk::List { json: list.json },
                QueueCmd::Later(pane) => asked::QueueAsk::Later(pane.pane),
                QueueCmd::Aside(pane) => asked::QueueAsk::Aside(pane.pane),
            })),
            Cmd::Notification(Notification { command, list }) => {
                Ok(Asked::History(match command.unwrap_or(NotificationCmd::List(list)) {
                    NotificationCmd::List(list) => asked::HistoryAsk::List { json: list.json },
                    NotificationCmd::MarkRead { id } => asked::HistoryAsk::Read(id),
                    NotificationCmd::Delete { id } => asked::HistoryAsk::Remove(id),
                }))
            }
            Cmd::Action(ActionArgs { command, list }) => match command.unwrap_or(ActionCmd::List(list)) {
                ActionCmd::List(ActionList { json, all }) => Ok(Asked::Actions { json, all }),
                ActionCmd::Run { name, n, pane, yes, timeout } => {
                    Ok(Asked::Run { action: name, n, pane, yes, within_ms: timeout.map(milliseconds) })
                }
            },
            Cmd::Debug(DebugArgs { command: DebugCmd::Info(JsonList { json }) }) => Ok(Asked::DebugInfo { json }),
            Cmd::Preferences(Preferences { command, whose: before }) => {
                let (verb, after) = match command {
                    None => (asked::SettingsVerb::Show, Whose::default()),
                    Some(PreferencesCmd::List(whose)) => (asked::SettingsVerb::Show, whose),
                    Some(PreferencesCmd::Get { key, whose }) => (asked::SettingsVerb::Get(key), whose),
                    Some(PreferencesCmd::Set { key, value, whose }) => {
                        (asked::SettingsVerb::Set(key, value.join(" ")), whose)
                    }
                    Some(PreferencesCmd::Reset { key, whose }) => (asked::SettingsVerb::Reset(key), whose),
                    Some(PreferencesCmd::Keys { set, whose }) => (asked::SettingsVerb::Keys(set), whose),
                };
                // --profile and --app go before the command's name or after it.
                let profile = after.profile.or(before.profile);
                let app = after.app || before.app;
                match (&profile, app) {
                    (Some(_), true) => Err("--profile and --app can't be used together".to_string()),
                    (Some(_), _) if matches!(verb, asked::SettingsVerb::Keys(_)) => {
                        Err("the set of keys is every profile's, so it takes no --profile".to_string())
                    }
                    _ => Ok(Asked::Settings(asked::SettingsAsk { profile, app, verb })),
                }
            }
            _ => return None,
        };
        Some(asked)
    }
}

/// What `insulr pane rename`, `insulr pane color` and the same for a tab
/// ask: the name or color given, or with `clear` or an empty one, for it to
/// go.
fn naming(tab: bool, pane: Option<String>, name: Vec<String>, clear: bool) -> asked::Naming {
    let value = Some(name.join(" ")).filter(|name| !name.is_empty() && !clear);
    asked::Naming { tab, pane, value }
}

/// What `insulr open KIND` asks. A terminal and a program run in an
/// application pane are asked for as they run; every other pane opens on
/// what it's given, unless `--reuse` asks for one that's there to show it.
fn opening(kind: OpenKind) -> Result<Asked, String> {
    match kind {
        OpenKind::Terminal(OpenTerminal { opening, place, command }) => {
            open(place.place().unwrap_or(PanePlace::Open(Place::Split(Direction::Right))), opening, command)
        }
        OpenKind::Local(OpenPlain { beside, place }) => Ok(pane_of("local", None, beside, place)),
        OpenKind::Browser(OpenBrowser { url, beside, place, reuse, replace, xdg_open }) => match reuse {
            None => Ok(pane_of("browser", url, beside, place)),
            Some(into) => {
                let into = named(into, &beside)?;
                let url = url.expect("clap asks for it");
                Ok(Asked::Browse { url, pane: beside.pane, into, replace, xdg_open })
            }
        },
        OpenKind::Link(OpenLink { link, clicked_in }) => Ok(Asked::Link { link, clicked_in }),
        OpenKind::Viewer(OpenViewer { file, beside, place, reuse }) => match reuse {
            None => Ok(pane_of("viewer", file, beside, place)),
            Some(into) => {
                let into = named(into, &beside)?;
                Ok(Asked::View { file: Some(file.expect("clap asks for it")), pane: beside.pane, into })
            }
        },
        OpenKind::Editor(OpenEditor { words, beside, place, reuse, wait }) => {
            let (file, line) = editing(&words)?;
            if reuse.is_none() && !wait {
                let arg = file.map(|file| match line {
                    Some(line) => format!("{file}:{line}"),
                    None => file,
                });
                return Ok(pane_of("editor", arg, beside, place));
            }
            let file = file.ok_or("--wait and --reuse open a file in it: give one")?;
            let into = reuse.clone().map(|into| named(into, &beside)).transpose()?.flatten();
            if into.is_some() && wait {
                return Err("--wait opens the file in a pane of its own, not in --reuse=PANE".into());
            }
            Ok(Asked::Edit(asked::Edit { file, line, wait, reuse: reuse.is_some(), pane: beside.pane, into }))
        }
        OpenKind::App(OpenApp { beside, place, wait, here, env, connection, command }) => {
            if command.is_empty() && !env && connection.is_none() {
                return Ok(pane_of("app", None, beside, place));
            }
            let place = place.place();
            if here && matches!(place, Some(PanePlace::Stack | PanePlace::Child | PanePlace::Sibling | PanePlace::Peek))
            {
                return Err("--here opens its program's panes in a tab, a window, or a split".into());
            }
            let Beside { pane, workspace, directory, title } = beside;
            Ok(Asked::App(asked::App {
                place,
                pane,
                dir: directory,
                title,
                workspace,
                command: Some(command).filter(|c| !c.is_empty()),
                wait,
                here,
                env,
                connection,
            }))
        }
        OpenKind::Connection(OpenConnection { name, keep, beside, place }) => {
            let mut asked = pane_of("connection", name, beside, place);
            if let Asked::OpenPane(open) = &mut asked {
                open.keep = keep.as_deref().and_then(insulr_core::connections::Keep::named);
            }
            Ok(asked)
        }
        OpenKind::Type(OpenType { name, beside, place }) => Ok(pane_of("type", Some(name), beside, place)),
    }
}

/// A pane of `kind` to open on `arg`, where `place` says.
fn pane_of(kind: &str, arg: Option<String>, beside: Beside, place: Placement) -> Asked {
    let Beside { pane, workspace, directory, title } = beside;
    Asked::OpenPane(asked::OpenPane {
        place: place.place(),
        kind: kind.into(),
        arg,
        pane,
        dir: directory,
        title,
        workspace,
        keep: None,
    })
}

/// The pane `--reuse=PANE` names, or `None` for `--reuse` alone, which
/// looks beside the pane `--pane` names.
fn named(into: String, beside: &Beside) -> Result<Option<String>, String> {
    match (into.is_empty(), &beside.pane) {
        (true, _) => Ok(None),
        (false, None) => Ok(Some(into)),
        (false, Some(_)) => Err("--reuse=PANE names the pane it shows in, so --pane isn't needed".into()),
    }
}

/// `insulr open editor`'s `+LINE`, as less and git give it to an editor,
/// and the file, or `FILE:LINE`.
fn editing(words: &[String]) -> Result<(Option<String>, Option<u32>), String> {
    let line = |word: &str| word[1..].parse::<u32>().map_err(|_| format!("{word} isn't +LINE, a line's number"));
    match words {
        [] => Ok((None, None)),
        [first, file] if first.starts_with('+') => Ok((Some(file.clone()), Some(line(first)?))),
        [file] if !file.starts_with('+') => Ok((Some(file.clone()), None)),
        _ => Err("open editor takes one file, with +LINE before it or :LINE after it".into()),
    }
}

/// `insulr pane move`'s where to.
fn movement(moving: Move) -> Result<asked::Moving, String> {
    let Move { target, whole, words } = moving;
    let pane = target.pane;
    let other = |word: &str| -> Result<String, String> {
        match &words[1..] {
            [other] => Ok(other.clone()),
            _ => Err(format!("pane move {word} needs the pane to go beside: its number or its terminal's id")),
        }
    };
    let to = match words[0].as_str() {
        "tab" => asked::MoveTo::Tab(words.get(1).cloned()),
        "window" if words.len() == 1 => asked::MoveTo::Window(None),
        "window" => return Err("pane move window takes nothing more".into()),
        "stack" => asked::MoveTo::Stack(other("stack")?),
        "swap" => asked::MoveTo::Swap(other("swap")?),
        word => match Direction::named(word) {
            Some(side) => asked::MoveTo::Beside(side, other(word)?),
            None => {
                return Err(format!(
                    "pane move goes to tab, window, right, down, left, up, stack, or swap, not {word}"
                ));
            }
        },
    };
    Ok(asked::Moving { pane, whole, tab: false, to })
}

/// `insulr tab move`'s where to: a new window, or one already open.
fn tab_movement(pane: Option<String>, words: &[String]) -> Result<asked::Moving, String> {
    let to = match words {
        [window] if window == "window" => asked::MoveTo::Window(None),
        [window, n] if window == "window" => asked::MoveTo::Window(Some(
            n.parse().map_err(|_| format!("{n} isn't a window's number; insulr window list shows them"))?,
        )),
        _ => return Err("tab move takes window, and a window's number for one already open".into()),
    };
    Ok(asked::Moving { pane, whole: false, tab: true, to })
}
