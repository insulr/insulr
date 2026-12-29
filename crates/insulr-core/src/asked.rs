//! What the Insulr window is asked to do: open, open a pane of any kind,
//! a terminal or a program with windows in an application pane, show a
//! file in a viewer, a web page in a browser or a file in an editor that's
//! there, list the panes, tabs and windows, go to, close, rename, color or
//! move one, close those a terminal opened, arrange a tab's panes, do what a shortcut does, read and use a browser pane that lets
//! agents in, ask the person to let them use one, save a picture of panes or a tab, apply or save a layout, show a workspace or a profile, read
//! and clear the queue and the notifications, read and change the
//! preferences, paste files into a terminal, or restart an insulrd that has
//! no service. `insulr` reads it off its command line and asks insulrd,
//! which hands it to the Insulr that answers for its application id, with
//! the [`Caller`] it came from (see [`crate::api::Request::Ask`]).

use std::io::IsTerminal;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::printed::Stdout;
use crate::windows::Labels;

/// The option `insulr-app` takes what it's asked after, for what it does
/// where `insulr` runs rather than in the Insulr that's open: run a
/// program for its windows to show in a pane, or say what a bug report
/// needs with no Insulr open.
pub const OPTION: &str = "--asked";

/// The option that starts `insulr-app` with no window, for `insulr` to ask
/// it through insulrd what to open. Given to an Insulr that's open, it does
/// nothing.
pub const NO_WINDOW: &str = "--no-window";

/// This build's application id: a debug build has its own, so it opens a
/// window of its own while an installed Insulr is open.
pub const APP_ID: &str = if cfg!(debug_assertions) { "dev.insulr.Insulr.Devel" } else { "dev.insulr.Insulr" };

/// The exit status of a command that Insulr answered with a dialog that
/// waits for a person, who didn't answer it in time.
pub const ASKED_A_PERSON: u8 = 7;

/// How long a command whose dialog waits for a person gives them to answer
/// it, unless its `--timeout` says otherwise.
pub const ASKS_WITHIN: std::time::Duration = std::time::Duration::from_secs(20);

/// What a pane's programs have in their environment, naming the Insulr
/// the pane is in.
pub const APP_ID_VAR: &str = "INSULR_APP_ID";

/// Whether the pane of a program `insulr open app --here` runs takes the
/// focus, in the program's environment: `yes` or `no`.
pub const OPEN_FOCUS: &str = "INSULR_OPEN_FOCUS";

/// The labels the pane of a program `insulr open app --here` runs is given,
/// in the program's environment, as `labels_line` writes them.
pub const OPEN_LABELS: &str = "INSULR_OPEN_LABELS";

/// A pane open in a workspace or a Host view, as a window says it to
/// [`Asked::InWorkspace`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InWorkspace {
    /// What it is, as `a viewer of notes.md`.
    pub what: String,
    /// The terminal it shows, or the program kept for it, by the id insulrd
    /// has for that.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kept: Option<String>,
}

/// A terminal that runs `program`, as [`InWorkspace::what`] has it. An
/// `insulr` there is most likely the command that asks, and doesn't say
/// what would end. An empty name couldn't be read.
pub fn terminal_running(program: Option<&str>) -> String {
    match program {
        None | Some("insulr") => "a terminal".into(),
        Some("") => "a terminal running a program".into(),
        Some(program) => format!("a terminal running {program}"),
    }
}

/// Labels as `OPEN_LABELS` has them: each `KEY=VALUE` on a line of its own,
/// which a value can't break, having no control characters.
pub fn labels_line(labels: &Labels) -> String {
    labels.iter().map(|(key, value)| format!("{key}={value}")).collect::<Vec<_>>().join("\n")
}

/// The labels `labels_line` wrote, leaving out any that can't be one.
pub fn labels_of_line(line: &str) -> Labels {
    line.lines().filter_map(|label| crate::windows::label(label).ok()).collect()
}

/// The application id of the Insulr that `insulr` asks: the one
/// `INSULR_APP_ID` names, as in a pane's terminal, so a debug build's
/// terminals reach the debug build, else this build's.
pub fn asked_app() -> String {
    std::env::var(APP_ID_VAR).ok().filter(|id| app_id_is_valid(id)).unwrap_or_else(|| APP_ID.into())
}

/// Whether `id` can be an application id, as GApplication takes them: up
/// to 255 letters, digits, `_`, `-` and dots, in two parts or more, none
/// empty or starting with a digit.
pub fn app_id_is_valid(id: &str) -> bool {
    let parts: Vec<&str> = id.split('.').collect();
    id.len() <= 255
        && parts.len() >= 2
        && parts.iter().all(|part| {
            part.chars().next().is_some_and(|c| !c.is_ascii_digit())
                && part.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
        })
}

/// Where something asked of the window comes from, as `insulr` found it
/// where it ran, which the window acts on as it would on a command run in
/// that pane.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Caller {
    /// The directory it ran in, which files it names are relative to.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cwd: Option<Directory>,
    /// `INSULR_TERMINAL`: the terminal insulrd keeps that it ran in.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub terminal: Option<String>,
    /// `INSULR_PANE`: the number of the pane it ran in.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pane: Option<u64>,
    /// `XDG_ACTIVATION_TOKEN` or `DESKTOP_STARTUP_ID`, as a desktop's
    /// launcher gives them: what lets the window it brings forward have the
    /// focus.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub activation: Option<String>,
    /// Where what the window prints for it goes, which says how it prints
    /// a list or JSON.
    #[serde(default, skip_serializing_if = "Stdout::is_piped")]
    pub stdout: Stdout,
    /// `--json` on `insulr open`, whose requests have no `json` of their
    /// own: it prints the pane as JSON.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub json: bool,
    /// `--focus` or `--no-focus` on `insulr open`: whether what it opens
    /// takes the focus, when it says.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub focus: Option<bool>,
    /// A program ran it, rather than a person typing it at a terminal:
    /// its input isn't a terminal, or it isn't the job in front there, as
    /// for a command an agent runs or a job in the background.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub by_program: bool,
    /// `--label` on `insulr open`: the labels the panes it opens are given.
    #[serde(default, skip_serializing_if = "Labels::is_empty")]
    pub labels: Labels,
}

impl Caller {
    /// This process, as it was run.
    pub fn here() -> Caller {
        let var = |name: &str| std::env::var(name).ok().filter(|value| !value.is_empty());
        Caller {
            cwd: working_directory(),
            terminal: var("INSULR_TERMINAL"),
            pane: var("INSULR_PANE").and_then(|pane| pane.parse().ok()),
            activation: var("XDG_ACTIVATION_TOKEN").or_else(|| var("DESKTOP_STARTUP_ID")),
            stdout: Stdout::here(),
            json: false,
            focus: None,
            by_program: !typed(),
            labels: Labels::new(),
        }
    }
}

/// Whether this process was typed at a terminal: its input is one, and
/// it's in the job in front there.
pub fn typed() -> bool {
    let input = std::io::stdin();
    input.is_terminal() && rustix::termios::tcgetpgrp(&input) == Ok(rustix::process::getpgrp())
}

/// A directory where `insulr` ran: its path, and the device and inode
/// numbers it has there.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Directory {
    pub path: PathBuf,
    pub dev: u64,
    pub ino: u64,
}

impl Directory {
    fn of(path: PathBuf) -> Option<Directory> {
        use std::os::unix::fs::MetadataExt;
        let found = std::fs::metadata(&path).ok()?;
        Some(Directory { dev: found.dev(), ino: found.ino(), path })
    }

    fn is(&self, other: &Directory) -> bool {
        (self.dev, self.ino) == (other.dev, other.ino)
    }

    /// Whether this process finds the same directory at its path, so that
    /// the files named from it are ones it can open. It doesn't on another
    /// computer, or in a container with files of its own there.
    pub fn is_here(&self) -> bool {
        Directory::of(self.path.clone()).is_some_and(|here| here.is(self))
    }
}

/// The directory this runs in, as the shell names it in `PWD` while that's
/// the same directory, which keeps the links it went through.
fn working_directory() -> Option<Directory> {
    let real = Directory::of(std::env::current_dir().ok()?)?;
    let named = std::env::var_os("PWD").map(PathBuf::from).filter(|pwd| pwd.is_absolute()).and_then(Directory::of);
    Some(named.filter(|named| named.is(&real)).unwrap_or(real))
}

/// A side of a pane.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Direction {
    Left,
    Right,
    Up,
    Down,
}

impl Direction {
    pub const ALL: [Direction; 4] = [Direction::Right, Direction::Down, Direction::Left, Direction::Up];

    pub fn name(self) -> &'static str {
        match self {
            Direction::Left => "left",
            Direction::Right => "right",
            Direction::Up => "up",
            Direction::Down => "down",
        }
    }

    pub fn named(name: &str) -> Option<Direction> {
        Direction::ALL.into_iter().find(|d| d.name() == name)
    }

    pub fn label(self) -> &'static str {
        match self {
            Direction::Left => "to the left",
            Direction::Right => "to the right",
            Direction::Up => "above",
            Direction::Down => "below",
        }
    }

    pub fn opposite(self) -> Direction {
        match self {
            Direction::Left => Direction::Right,
            Direction::Right => Direction::Left,
            Direction::Up => Direction::Down,
            Direction::Down => Direction::Up,
        }
    }
}

/// What a command line asks for.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum Asked {
    /// Open Insulr, or bring its window forward.
    Activate,
    /// `insulr open viewer --reuse FILE`: in a viewer of the tab of `pane`,
    /// or of the pane it's run in, or with `into` in viewer pane `into`.
    View {
        file: Option<String>,
        pane: Option<String>,
        into: Option<String>,
    },
    /// `insulr open browser --reuse URL`: in a new tab of a browser pane of
    /// the tab of `pane`, or of the pane it's run in, or with `into` of
    /// browser pane `into`.
    Browse {
        url: String,
        pane: Option<String>,
        into: Option<String>,
        /// With `--replace`: in place of the page that pane shows, rather
        /// than in a new tab.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        replace: bool,
        /// With `--xdg-open`: Insulr's `xdg-open` asked, for the program
        /// named here, if it could tell.
        xdg_open: Option<String>,
    },
    /// `insulr open link`: a link clicked in a terminal, which ran Insulr's
    /// `xdg-open` for it from process `clicked_in`.
    Link {
        link: String,
        clicked_in: u32,
    },
    Edit(Edit),
    App(App),
    Browser(Browsing),
    Open(Open),
    /// `insulr open KIND`, for a pane that runs nothing it's given.
    OpenPane(OpenPane),
    /// `insulr pane list`, as JSON with `--json`, and with what each pane's
    /// processes use with `--usage`. With `cursor`, the JSON is an object
    /// with that event cursor and the panes (see
    /// [`crate::events::listed_after`]); `insulr` takes the cursor from
    /// insulrd just before it asks, in place of the empty one `--cursor`
    /// gives.
    Panes {
        json: bool,
        usage: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        cursor: Option<String>,
    },
    /// `insulr tab list`, as JSON with `--json`.
    Tabs {
        json: bool,
    },
    /// `insulr window list`, as JSON with `--json`.
    Windows {
        json: bool,
    },
    /// What insulrd asks before it renames, moves or deletes a workspace, or
    /// deletes a profile, which closes the panes in the workspace or the
    /// profile's Host view, given its key: each of them, those of its peeks
    /// too, as a JSON array of [`InWorkspace`].
    InWorkspace(String),
    /// `insulr window toggle`: the window used last comes to the desktop
    /// workspace that's showing, with the focus, or hides while it has it.
    ToggleWindow,
    Layout(LayoutAsk),
    /// `insulr pane focus`: the pane named, or the one it's run in.
    Focus(Option<String>),
    /// `insulr pane close`: the pane named, or the one it's run in, without
    /// asking first with `yes`, and with `whole` the others of its stack.
    /// When it asks, the person has `within_ms` to answer (see
    /// [`ASKS_WITHIN`]).
    Close {
        pane: Option<String>,
        yes: bool,
        #[serde(default)]
        whole: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        within_ms: Option<u64>,
    },
    /// `insulr pane close --opened-by [PANE]`: every pane that the terminal
    /// of pane `opener` opened, or of the pane it's run in, asking first as
    /// `Close` does. Those the person has used since are left open, unless
    /// `all`. A request of its own, as an Insulr that doesn't know it must
    /// refuse it rather than close the pane it's run in.
    CloseOpened {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        opener: Option<String>,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        all: bool,
        yes: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        within_ms: Option<u64>,
    },
    /// `insulr pane label`: gives the pane, or the one it's run in, the
    /// labels `set` and takes those keyed `remove` away; with neither, it
    /// prints them.
    Label {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pane: Option<String>,
        #[serde(default, skip_serializing_if = "Labels::is_empty")]
        set: Labels,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        remove: Vec<String>,
    },
    /// `insulr pane rename` and `insulr tab rename`.
    Rename(Naming),
    /// `insulr pane color` and `insulr tab color`.
    Color(Naming),
    Move(Moving),
    Arrange(Arranging),
    /// `insulr pane change-to [--pane PANE] KIND`.
    Change {
        pane: Option<String>,
        kind: String,
    },
    /// `insulr pane resize [--pane PANE] SIDE [STEPS]`.
    Resize {
        pane: Option<String>,
        side: Direction,
        steps: u32,
    },
    /// `insulr pane reconnect [--pane PANE] [--stop]`: has the pane's
    /// connection, which dropped, tried now, or with `stop`, no more.
    Reconnect {
        pane: Option<String>,
        stop: bool,
    },
    /// `insulr pane output [--pane PANE]`: what the program of an
    /// application pane wrote to its standard output and error.
    Output(Option<String>),
    /// `insulr pane request-access [--pane PANE] [--timeout DURATION]`:
    /// asks the person to let agents use a browser or application pane,
    /// and waits up to `timeout_ms` milliseconds for their answer, 20
    /// seconds when it's `None`.
    RequestAccess {
        pane: Option<String>,
        timeout_ms: Option<u64>,
    },
    Screenshot(Screenshot),
    /// `insulr workspace archive WORKSPACE`.
    Archive(String),
    /// `insulr workspace unarchive WORKSPACE`.
    Unarchive(String),
    /// `insulr workspace show NAME` and `insulr profile show PROFILE`.
    Show {
        view: Option<String>,
        profile: Option<String>,
    },
    /// `insulr terminal paste [--pane PANE] FILE...`.
    Paste {
        pane: Option<String>,
        files: Vec<String>,
    },
    Queue(QueueAsk),
    History(HistoryAsk),
    Settings(SettingsAsk),
    /// `insulr action list`, as JSON with `json`, and with `all` the
    /// shortcuts `insulr action run` can't do too.
    Actions {
        json: bool,
        #[serde(default)]
        all: bool,
    },
    /// `insulr action run NAME [N] [--pane PANE]`, which with `yes`
    /// answers what it asks, as `insulr pane close --yes` does, and
    /// otherwise gives the person `within_ms` to answer.
    Run {
        action: String,
        n: Option<usize>,
        pane: Option<String>,
        #[serde(default)]
        yes: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        within_ms: Option<u64>,
    },
    /// `insulr daemon restart` where insulrd has no service and is the
    /// app's own, which asks the person before its terminals end.
    RestartDaemon,
    /// `insulr debug info`, as JSON with `json`: what a bug report needs,
    /// from the Insulr that's open, else from `insulr-app` itself.
    DebugInfo {
        json: bool,
    },
}

/// A pane of any kind to open, as `insulr open` asks.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OpenPane {
    /// Where it opens: `None` for beside the pane it's opened from.
    pub place: Option<PanePlace>,
    /// `terminal`, `local`, `browser`, `viewer`, `editor`, `app`,
    /// `connection`, or `type` for one of the profile's pane types.
    pub kind: String,
    /// The address, file or connection it opens on, or the pane type's
    /// name.
    pub arg: Option<String>,
    pub pane: Option<String>,
    pub dir: Option<String>,
    pub title: Option<String>,
    pub workspace: Option<String>,
    /// For a connection: where its shell is kept, in place of what the
    /// connection says (see `crate::connections::Keep`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub keep: Option<crate::connections::Keep>,
}

/// Where `insulr open` opens a pane.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum PanePlace {
    Open(Place),
    /// Stacked on the pane, in front.
    Stack,
    /// In a new tab under the pane's, in the tab tree.
    Child,
    /// In a new tab after the pane's, among its siblings.
    Sibling,
    /// In a peek over the window, in no tab, until it's moved into one: it
    /// closes when its program ends, and hidden, that runs on.
    Peek,
}

impl PanePlace {
    /// Where a terminal or an application pane opens, when it's in a tab, a
    /// window or a split.
    pub fn as_place(self) -> Option<Place> {
        match self {
            PanePlace::Open(place) => Some(place),
            PanePlace::Stack | PanePlace::Child | PanePlace::Sibling | PanePlace::Peek => None,
        }
    }
}

/// What `insulr pane rename` and `color` are given, or with `tab`,
/// `insulr tab rename` and `color`: the pane or its tab, and the name or
/// color, `None` to take it away.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Naming {
    pub tab: bool,
    pub pane: Option<String>,
    pub value: Option<String>,
}

/// Where `insulr pane move` moves a pane: `pane`, or the one it's run
/// from, or with `whole` that pane's stack, or with `tab`, for `insulr tab
/// move`, its tab.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Moving {
    pub pane: Option<String>,
    pub whole: bool,
    pub tab: bool,
    pub to: MoveTo,
}

/// What `insulr tab arrange` asks of the tab of `pane`, or of the pane
/// it's run from: to arrange its panes as `name` says, with its main pane
/// on `main`, taking `share` percent of the tab, and `mains` panes main,
/// or as a grid of `columns` columns, 0 for as many as it has rows. With
/// none of them, how it's arranged now.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Arranging {
    pub pane: Option<String>,
    pub name: Option<String>,
    pub main: Option<String>,
    pub share: Option<u32>,
    pub mains: Option<usize>,
    #[serde(default)]
    pub columns: Option<usize>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum MoveTo {
    /// Into the tab of the pane given, beside its active pane, or a new
    /// tab under its own.
    Tab(Option<String>),
    /// A new window, or for a tab, the window numbered this.
    Window(Option<u64>),
    Beside(Direction, String),
    Stack(String),
    Swap(String),
}

/// What `insulr queue` asks.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum QueueAsk {
    List {
        json: bool,
    },
    /// Puts the pane last in the queue.
    Later(Option<String>),
    /// Takes the pane out of the queue, as Delete does in its list.
    Aside(Option<String>),
}

/// What `insulr notification` asks.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum HistoryAsk {
    List {
        json: bool,
    },
    /// Marks one read, or with `None` every one.
    Read(Option<u64>),
    Remove(u64),
}

/// What `insulr preferences` asks, of the preferences of `profile` (`None`
/// for the profile shown), or with `app` of those every profile shares.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SettingsAsk {
    pub profile: Option<String>,
    pub app: bool,
    pub verb: SettingsVerb,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum SettingsVerb {
    Show,
    Get(String),
    Set(String, String),
    Reset(String),
    /// The set of keys the shortcuts have, or with a name, gives them that
    /// set (see `insulr preferences keys`).
    Keys(Option<String>),
}

/// Where a terminal or an application pane opens.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Place {
    Tab,
    Window,
    Split(Direction),
    /// A split along the longer side of the pane it's beside: to the right
    /// when the pane is wider than it's tall, else below.
    SplitAuto,
}

impl Place {
    /// Its name in `INSULR_OPEN_PLACE`, which says where the pane of a
    /// program that a terminal starts opens.
    pub fn name(self) -> &'static str {
        match self {
            Place::Tab => "tab",
            Place::Window => "window",
            Place::Split(dir) => dir.name(),
            Place::SplitAuto => "auto",
        }
    }

    pub fn named(name: &str) -> Option<Place> {
        match name {
            "tab" => Some(Place::Tab),
            "window" => Some(Place::Window),
            "auto" => Some(Place::SplitAuto),
            side => Direction::ALL.into_iter().find(|d| d.name() == side).map(Place::Split),
        }
    }
}

/// A program to run in an application pane, as `insulr open app` asks.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct App {
    /// Where the pane opens; `None` for beside the pane this is run from.
    pub place: Option<PanePlace>,
    /// The pane it opens beside, or in the window of, in place of the one
    /// this is run from.
    pub pane: Option<String>,
    pub dir: Option<String>,
    pub title: Option<String>,
    pub workspace: Option<String>,
    /// The program and its arguments; `None` for the pane's launcher.
    pub command: Option<Vec<String>>,
    /// Return once the program has ended, rather than at once.
    pub wait: bool,
    /// The `insulr` asked runs the program itself, where it is, and
    /// Insulr only shows its windows.
    pub here: bool,
    /// Print what `--here` gives a program in its environment, for a
    /// shell to take.
    pub env: bool,
    /// The connection whose machine the program runs on, by name, with
    /// its windows in the pane here. `dir` is then a directory there.
    #[serde(default)]
    pub connection: Option<String>,
}

/// What `insulr layout` asks: to apply the layout called `name`, in
/// `workspace` when it's given, to save a tab as it, the tab of `pane` when
/// it's given, to list the layouts, or to save, remove or open a
/// workspace's startup layout.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LayoutAsk {
    pub verb: LayoutVerb,
    pub name: String,
    pub workspace: Option<String>,
    pub pane: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum LayoutVerb {
    Apply,
    Save,
    StartupSave,
    StartupRemove,
    StartupOpen,
}

/// A file to edit, as `insulr open editor` asks with `--reuse` or
/// `--wait`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Edit {
    /// As given, perhaps with `:LINE` after it (see `file_and_line`).
    pub file: String,
    /// From `+LINE` before the file.
    pub line: Option<u32>,
    /// Return once the file's pane has closed, rather than at once.
    pub wait: bool,
    /// Hand it to an editor pane of the workspace that takes files, rather
    /// than open a new one.
    pub reuse: bool,
    /// The pane it opens beside, in place of the one this is run from.
    pub pane: Option<String>,
    /// The editor pane to hand it to, from `--reuse=PANE`.
    pub into: Option<String>,
}

/// What `insulr browser` asks of a browser pane.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Browsing {
    /// The pane's number, from `--pane`.
    pub pane: Option<String>,
    pub verb: BrowserVerb,
}

/// What `insulr pane screenshot` and `insulr tab screenshot` ask: a
/// picture of the panes named, or of the one it's run in, or with `tab` of
/// that pane's whole tab, saved in `file`, brought forward first with
/// `show`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Screenshot {
    pub tab: bool,
    pub panes: Vec<String>,
    pub show: bool,
    pub file: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum BrowserVerb {
    Read,
    Snapshot,
    Click(String),
    Fill(String, String),
    Eval(String),
    Screenshot { file: Option<String>, full: bool },
    Console { clear: bool },
}

/// A terminal to open, and what it runs.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Open {
    pub place: PanePlace,
    /// The pane it opens beside, or in the window and workspace of, in
    /// place of the one this is run from.
    pub pane: Option<String>,
    pub dir: Option<String>,
    pub title: Option<String>,
    pub workspace: Option<String>,
    /// The program and its arguments; `None` for a shell.
    pub command: Option<Vec<String>>,
    /// Return once the program has ended, with its exit status, rather
    /// than at once.
    pub wait: bool,
}

impl Asked {
    /// Whether `insulr` starts Insulr to ask it when Insulr isn't open:
    /// what opens something does, and everything else needs an Insulr
    /// that's there.
    pub fn opens_insulr(&self) -> bool {
        matches!(
            self,
            Asked::Activate
                | Asked::ToggleWindow
                | Asked::Open(_)
                | Asked::OpenPane(_)
                | Asked::App(_)
                | Asked::View { .. }
                | Asked::Browse { .. }
                | Asked::Edit(_)
        )
    }

    /// The files and directories it names, which are the caller's: on
    /// another computer, they aren't the window's.
    pub fn paths(&self) -> Vec<&str> {
        let file_kinds = ["viewer", "editor"];
        match self {
            Asked::View { file, .. } => file.iter().map(String::as_str).collect(),
            Asked::Edit(edit) => vec![edit.file.as_str()],
            Asked::Paste { files, .. } => files.iter().map(String::as_str).collect(),
            Asked::Browser(Browsing { verb: BrowserVerb::Screenshot { file, .. }, .. })
            | Asked::Screenshot(Screenshot { file, .. }) => file.iter().map(String::as_str).collect(),
            Asked::Open(Open { dir, .. }) | Asked::App(App { dir, .. }) => dir.iter().map(String::as_str).collect(),
            Asked::OpenPane(open) => {
                let file = open.arg.as_deref().filter(|_| file_kinds.contains(&open.kind.as_str()));
                open.dir.as_deref().into_iter().chain(file).collect()
            }
            _ => Vec::new(),
        }
    }

    /// The arguments that hand it to `insulr-app`, for what it does where
    /// `insulr` runs (see [`OPTION`]): none to open it.
    pub fn to_args(&self) -> Vec<String> {
        match self {
            Asked::Activate => Vec::new(),
            asked => vec![OPTION.to_string(), serde_json::to_string(asked).expect("what's asked is JSON")],
        }
    }

    /// What `insulr-app`'s arguments after its name ask: nothing for
    /// `Activate`, or what `to_args` gave.
    pub fn from_args(args: &[String]) -> Result<Asked, String> {
        match args {
            [] => Ok(Asked::Activate),
            [option, json] if option == OPTION => {
                serde_json::from_str(json).map_err(|e| format!("can't read what insulr asked: {e}"))
            }
            _ => Err("insulr-app takes no arguments: run insulr, and insulr --help for what it does".into()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_insulr_that_asks_is_not_what_a_terminal_runs() {
        assert_eq!(terminal_running(Some("make")), "a terminal running make");
        assert_eq!(terminal_running(Some("")), "a terminal running a program");
        assert_eq!([None, Some("insulr")].map(terminal_running), ["a terminal", "a terminal"]);
    }

    #[test]
    fn labels_go_through_the_environment_as_they_are() {
        let labels: Labels = [("role", "plot"), ("note", "a = b"), ("empty", "")]
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect();
        assert_eq!(labels_of_line(&labels_line(&labels)), labels);
        assert_eq!(labels_of_line(""), Labels::new());
        assert_eq!(labels_of_line("no key\nok=1"), Labels::from([("ok".into(), "1".into())]));
    }

    #[test]
    fn application_ids_are_checked_as_gapplication_checks_them() {
        for id in ["dev.insulr.Insulr", "dev.insulr.Insulr.Devel", "org.example.my-app_2"] {
            assert!(app_id_is_valid(id), "{id}");
        }
        for id in ["", "insulr", "dev..Insulr", "dev.2insulr", "dev.insulr.Insulr!", ".dev.insulr"] {
            assert!(!app_id_is_valid(id), "{id}");
        }
        assert!(app_id_is_valid(APP_ID));
    }

    #[test]
    fn a_caller_says_only_what_it_knows() {
        let caller = Caller { pane: Some(3), ..Caller::default() };
        let line = serde_json::to_string(&caller).unwrap();
        assert_eq!(line, r#"{"pane":3}"#);
        assert_eq!(serde_json::from_str::<Caller>(&line).unwrap(), caller);
        // from an insulr that says more than this one knows
        let newer: Caller = serde_json::from_str(r#"{"pane":3,"shell":"zsh"}"#).unwrap();
        assert_eq!(newer.pane, Some(3));
    }

    #[test]
    fn a_directory_is_here_while_its_path_finds_the_same_one() {
        let here = Directory::of(std::env::temp_dir()).unwrap();
        assert!(here.is_here());
        // as on another computer, with a directory of its own at that path
        assert!(!Directory { ino: here.ino + 1, ..here.clone() }.is_here());
        assert!(!Directory { dev: here.dev + 1, ..here.clone() }.is_here());
        assert!(!Directory { path: "/nowhere/insulr-ran".into(), ..here }.is_here());
    }

    #[test]
    fn what_names_files_says_which() {
        let edit = Asked::Edit(Edit {
            file: "src/main.rs:4".into(),
            line: None,
            wait: false,
            reuse: false,
            pane: None,
            into: None,
        });
        assert_eq!(edit.paths(), ["src/main.rs:4"]);
        let open = OpenPane {
            place: None,
            kind: "viewer".into(),
            arg: Some("notes.md".into()),
            pane: None,
            dir: Some("/srv".into()),
            title: None,
            workspace: None,
            keep: None,
        };
        assert_eq!(Asked::OpenPane(open.clone()).paths(), ["/srv", "notes.md"]);
        let browser = OpenPane { kind: "browser".into(), arg: Some("example.com".into()), dir: None, ..open };
        assert!(Asked::OpenPane(browser).paths().is_empty());
        assert!(Asked::Focus(Some("3".into())).paths().is_empty());
    }
}
