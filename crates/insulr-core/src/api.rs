//! insulrd control API: newline-delimited JSON over a unix socket.
//!
//! Each [`Request`] gets one [`Reply`], except [`Request::Subscribe`], after
//! which the connection carries [`Reply::Status`] until it's closed, or
//! the events asked for as [`Reply::Event`] (see [`crate::events`]),
//! [`Request::Attach`], after whose reply it carries a terminal's frames
//! (see [`crate::terminals`]), [`Request::Ask`], which gets
//! [`Reply::Said`] until the last, and [`Request::Answer`], after whose
//! reply the connection carries what's asked of the window one way and
//! its answers the other.
//!
//! What runs in one of insulrd's terminals has that terminal's token (see
//! [`terminals::TOKEN_VAR`]), and puts it in the first request on a
//! connection, as `token` beside the request's own fields. It holds for the
//! whole connection.

use std::collections::BTreeMap;
use std::io::{self, BufRead, BufReader, Read, Write};
use std::net::Shutdown;
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};

use crate::config::{EnvVar, Profile};
use crate::connections::Launch;
use crate::events::{Event, Follow, Told};
use crate::paths;
use crate::terminals;

/// A [`Request`] as it's sent, with the token of the terminal it comes
/// from.
#[derive(Serialize)]
struct Asking<'a> {
    #[serde(flatten)]
    request: &'a Request,
    #[serde(skip_serializing_if = "Option::is_none")]
    token: Option<String>,
}

/// The token beside the request in `line`, if there's one.
pub fn token_beside(line: &str) -> Option<String> {
    #[derive(Deserialize)]
    struct Beside {
        #[serde(default)]
        token: Option<String>,
    }
    serde_json::from_str::<Beside>(line).ok()?.token
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum Request {
    Status,
    /// With `events`, the connection carries those and not the status.
    Subscribe {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        events: Option<Follow>,
    },
    /// Tells of what happened in the app, for insulrd to number and send
    /// on with its own events. Only the kinds in
    /// [`crate::events::APP_KINDS`], and none is kept when one is refused.
    Emit {
        events: Vec<Told>,
    },
    Create {
        name: String,
        directory: Option<PathBuf>,
        /// The profile it belongs to; `None`: the default profile.
        #[serde(default)]
        profile: Option<String>,
        /// Its variables; secrets' values are set afterwards.
        #[serde(default)]
        environment: Vec<EnvVar>,
        /// What its terminal panes run in place of a shell, if anything.
        #[serde(default)]
        connection: Option<Launch>,
    },
    /// Delete a workspace. As for `RenameWorkspace` and
    /// `SetWorkspaceProfile`, what's open in it closes with it, so it's
    /// refused as [`code::OPEN`] while anything is, unless `close` says
    /// that's meant.
    Remove {
        name: String,
        /// Also delete its browser data and stored secret values.
        purge: bool,
        #[serde(default)]
        close: bool,
    },
    /// A new profile with the built-in defaults. Replies with its id.
    CreateProfile {
        name: String,
    },
    RenameProfile {
        id: String,
        name: String,
    },
    /// Delete a profile's settings. It must have no workspaces left, and the
    /// default profile stays. What's open in its Host view closes with it,
    /// as for `Remove`.
    RemoveProfile {
        id: String,
        #[serde(default)]
        close: bool,
    },
    /// Give a workspace another name, taking its stored secret values, browser
    /// data and application profiles with it.
    RenameWorkspace {
        name: String,
        new_name: String,
        #[serde(default)]
        close: bool,
    },
    /// Move a workspace to another profile.
    SetWorkspaceProfile {
        name: String,
        profile: String,
        #[serde(default)]
        close: bool,
    },
    /// Replace a workspace's variables (secrets' values are kept
    /// separately).
    SetEnvironment {
        name: String,
        environment: Vec<EnvVar>,
    },
    /// Set the directory a workspace's panes start in, or with `None` have
    /// them start in the home directory.
    SetDirectory {
        name: String,
        directory: Option<PathBuf>,
    },
    /// Set what a workspace's terminal panes run in place of a shell on
    /// this computer, or with `None` go back to that shell.
    SetConnection {
        name: String,
        connection: Option<Launch>,
    },
    /// Store (or with `None`, delete) a secret variable's value.
    SetSecretValue {
        name: String,
        secret: String,
        value: Option<String>,
    },
    /// Give secret variables the values of those they were called before:
    /// `renamed` has the new name of each by its old one.
    MoveSecretValues {
        name: String,
        renamed: BTreeMap<String, String>,
    },
    /// Prepare variables for a new terminal session: resolves their values
    /// and writes them where the session's shell reads them. `env: None`
    /// means the workspace's defaults. With `dotenv`, they're also written to
    /// that file (relative paths are relative to its directory).
    StageSession {
        name: String,
        env: Option<Vec<String>>,
        dotenv: Option<String>,
    },
    /// One variable's value, resolved as for a terminal session, to type it
    /// into a terminal, as a secret's is at a password prompt.
    SecretValue {
        name: String,
        secret: String,
    },
    /// The terminals insulrd keeps running.
    Terminals,
    /// One of them. With `wait_ms`, waits that long for it to be there
    /// before saying it isn't.
    Terminal {
        id: String,
        #[serde(default)]
        wait_ms: u64,
    },
    /// Hangs a terminal up, as closing its window would: what runs in it
    /// gets SIGHUP, and insulrd forgets it.
    CloseTerminal {
        id: String,
    },
    /// The pane that was to show terminal `id` runs its program itself, as
    /// insulrd didn't answer it in time. The pane says so and goes, so
    /// insulrd may read it long after. insulrd closes a terminal of that id
    /// that nothing shows, which one before it had opened for the pane, and
    /// says of the id from then on what became of it.
    NotKept {
        id: String,
    },
    /// Attaches this connection to a terminal, opening it with `open` when
    /// there's none with that id. The terminal takes the size given when
    /// nothing else shows it, and otherwise once something is typed here.
    /// After [`Reply::Attached`] come frames: first what redraws its
    /// screen, under the lines that scrolled out of it with `history`.
    Attach {
        id: String,
        size: terminals::Size,
        #[serde(default)]
        history: bool,
        #[serde(default)]
        open: Option<terminals::Open>,
        /// What it is, as the others showing the terminal are told while it
        /// has the size, such as `insulr terminal attach over ssh from 10.0.0.2`.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        from: Option<String>,
        /// Tell it with [`terminals::SIZED`] frames who has the size.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        sizes: bool,
    },
    /// Gives terminal `id` the size of its connection `connection`, as
    /// typing there would, without typing: the number a
    /// [`terminals::SIZED`] frame gave that connection.
    TakeSize {
        id: String,
        connection: u64,
    },
    /// The last `lines` of what terminal `id` shows, down to the one its
    /// cursor is on ([`Reply::LastLines`]): what a program there said last.
    LastLines {
        id: String,
        lines: usize,
    },
    /// Drops what's typed into terminal `id`, and what was and hasn't
    /// reached its program, until a program there reads keys as they come,
    /// as ssh does once it has logged in. The command that ran at its
    /// shell's prompt went with the connection ssh had before, and isn't
    /// told of as one that finished.
    DropTyped {
        id: String,
    },
    /// Which insulrd this is and the requests it knows ([`Reply::Hello`]),
    /// so that a command newer than it can say so.
    Hello,
    /// What a terminal shows, as text ([`Reply::Screen`]). With `after`, a
    /// revision an earlier reply gave, it first waits up to `wait_ms` for
    /// the terminal to show something after that.
    Read {
        id: String,
        /// At most this many lines from above the screen, before it.
        #[serde(default)]
        history: usize,
        /// Only what the last command at a shell's prompt printed, as the
        /// shell's OSC 133 marks say: the one running now, if one is. The
        /// reply has its command line too.
        #[serde(default)]
        last_command: bool,
        #[serde(default)]
        after: Option<u64>,
        #[serde(default)]
        wait_ms: u64,
        /// The screen alone, each row with the SGR sequences that color
        /// it, and the terminal's size: what a picture of it is drawn from.
        #[serde(default)]
        colored: bool,
    },
    /// Types `text` into a terminal, as keys would: a line break is Enter.
    /// With `paste`, it's pasted, as the program asked pastes to come, and
    /// line breaks stay. With `when_idle`, it waits up to `wait_ms` for an
    /// agent there to be done or idle and for nobody to be typing there,
    /// then pastes it and presses Enter, and refuses while the terminal's
    /// shell is at its prompt, with no agent running. It then waits up to
    /// `confirm_ms` for the agent to say it's working, or without it 10
    /// seconds while the agent says what it's doing, and replies `Taken`
    /// once it has.
    Send {
        id: String,
        text: String,
        #[serde(default)]
        paste: bool,
        #[serde(default)]
        when_idle: bool,
        #[serde(default)]
        wait_ms: u64,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        confirm_ms: Option<u64>,
    },
    /// Types `text` at the prompt of terminal `id`'s shell and presses
    /// Enter, then waits up to `wait_ms` for the command to end, as the
    /// shell's OSC 133 marks say, and replies [`Reply::Ran`] with what it
    /// printed and its exit status. It first waits, within the same time,
    /// for the shell to be at its prompt and for nobody to be typing there,
    /// and refuses with [`code::NO_PROMPT`] when an agent runs there, or
    /// when the shell has never marked its prompt and has written nothing
    /// for a moment. With `when_idle`, it's for an agent there instead: it
    /// sends `text` as [`Request::Send`] does with `when_idle`, then waits
    /// until the agent has ended the turn that started, and replies
    /// [`Reply::Ran`] with what the agent said then. That's refused when
    /// nothing there says what it's doing, as there's no turn to wait for.
    Run {
        id: String,
        text: String,
        #[serde(default)]
        when_idle: bool,
        #[serde(default)]
        wait_ms: u64,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        confirm_ms: Option<u64>,
    },
    /// Waits up to `wait_ms` for terminal `id`'s shell to be at its prompt,
    /// as its OSC 133 marks say, then replies [`Reply::Ok`]. Refused with
    /// [`code::NO_PROMPT`] when the shell has never marked its prompt and
    /// has written nothing for a moment.
    WaitPrompt {
        id: String,
        #[serde(default)]
        wait_ms: u64,
    },
    /// Presses `keys` in a terminal, one after another, each written as
    /// [`crate::keys::parse`] reads it, and sent as the modes its program
    /// has set then say.
    Keys {
        id: String,
        keys: Vec<String>,
    },
    /// After [`Reply::Ok`], the connection carries the lines terminal `id`'s
    /// program writes from then on, as [`Reply::Lines`], each line once the
    /// program has gone on to the next, until the program ends.
    ReadLines {
        id: String,
    },
    /// What an agent says it's doing (see [`crate::agents`]), as OSC 7501
    /// carries it after `7501;`: in terminal `id`, or the one this runs in.
    Report {
        #[serde(default)]
        id: Option<String>,
        data: String,
    },
    /// Someone has seen terminal `id`: an agent there that's done is idle
    /// from now.
    Seen {
        id: String,
    },
    /// Appends what terminal `id`'s program writes to a file, as it comes,
    /// or with `on` false stops. Without `path` the file is
    /// `~/.local/state/insulr/logs/<id>.log`. Replies with
    /// [`Reply::Log`].
    Log {
        id: String,
        on: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        path: Option<PathBuf>,
    },
    /// What the program in terminal `id` last copied with OSC 52
    /// ([`Reply::Copied`]). Its output carries
    /// [`crate::terminals::COPIED_TERMPROP`] with the copy's number right
    /// after it asked.
    Copied {
        id: String,
    },
    /// Asks the Insulr window something, as a command run where the
    /// [`crate::asked::Caller`] `caller` says would: what the Insulr
    /// answering for application id `app` is to do, an
    /// [`crate::asked::Asked`]. insulrd hands both on as they are, so a
    /// command newer than insulrd still reaches a window that knows it.
    /// With `wait_ms`, it waits that long for such an Insulr to be open
    /// before refusing with [`code::NOT_OPEN`]. The window's answer comes
    /// as [`Reply::Said`], as many as it says: the first, with nothing in
    /// it, as it takes up what's asked, and the last with its `code`.
    /// Until that one it sends another with nothing in it each
    /// [`ALIVE_EVERY`], however long it waits for a person.
    Ask {
        app: String,
        asked: serde_json::Value,
        caller: serde_json::Value,
        #[serde(default)]
        wait_ms: u64,
    },
    /// Makes this connection the Insulr window that answers for
    /// application id `app`, in place of any before it until it closes.
    /// After [`Reply::Ok`], insulrd sends it what's asked as
    /// [`Reply::Asked`], and it sends back an [`Answered`] line for each
    /// thing it says.
    Answer {
        app: String,
    },
    /// The windows of the Insulr with application id `app`, as insulrd
    /// keeps them ([`Reply::Windows`]): each window's views, their tabs,
    /// and how each tab's panes are split (see [`crate::windows`]).
    Windows {
        app: String,
    },
    /// Replaces them with `windows`, which was made from those of revision
    /// `base`. Refused with [`code::CONFLICT`] when insulrd's are newer,
    /// as another Insulr has changed them since: the sender takes those
    /// first. insulrd keeps `windows` as it came, so what a newer Insulr
    /// wrote there reaches the next one whole.
    PutWindows {
        app: String,
        base: u64,
        windows: serde_json::Value,
    },
    /// After which the connection carries [`Reply::Windows`]: at once, and
    /// each time they change.
    WatchWindows {
        app: String,
    },
    /// What runs in terminal `id` now ([`Reply::Process`]): what the app
    /// read in `/proc` itself while insulrd was always on its own machine.
    Process {
        id: String,
    },
    /// Says this connection is the link an Insulr on another machine
    /// reaches this insulrd through (see [`crate::hosts`]), for as long as
    /// it stays open: `agent` is the ssh agent's socket the link forwards,
    /// which insulrd points its terminals' `SSH_AUTH_SOCK` at, `env` what
    /// the login that made the link had in its environment, for the
    /// terminals that ask for some of it, and `from` where it came from.
    Link {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        agent: Option<PathBuf>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        env: Vec<(String, String)>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        from: Option<String>,
    },
    /// The programs kept running for application panes ([`Reply::Apps`]).
    Apps,
    /// Ends one of them, as closing its pane would.
    CloseApp {
        id: String,
    },
}

/// The requests this insulrd knows, by `op`, which [`Reply::Hello`] lists.
pub const REQUESTS: [&str; 45] = [
    "status",
    "subscribe",
    "emit",
    "create",
    "remove",
    "create_profile",
    "rename_profile",
    "remove_profile",
    "rename_workspace",
    "set_workspace_profile",
    "set_environment",
    "set_directory",
    "set_connection",
    "set_secret_value",
    "move_secret_values",
    "stage_session",
    "secret_value",
    "terminals",
    "terminal",
    "close_terminal",
    "attach",
    "hello",
    "read",
    "send",
    "report",
    "seen",
    "log",
    "copied",
    "take_size",
    "last_lines",
    "drop_typed",
    "ask",
    "answer",
    "windows",
    "put_windows",
    "watch_windows",
    "process",
    "link",
    "apps",
    "close_app",
    "keys",
    "read_lines",
    "run",
    "wait_prompt",
    "not_kept",
];

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Reply {
    Ok,
    /// For `Send` with `when_idle`: it was sent, and the agent said it was
    /// working on it.
    Taken,
    /// The request was refused: `message` says why, for a person, and
    /// `code`, one of [`code::ALL`], says what kind of refusal it was, for
    /// a program.
    Error {
        message: String,
        code: String,
    },
    Status(Box<Status>),
    /// For `StageSession`: the session file the shell should source, if any.
    Session {
        id: Option<String>,
    },
    /// For `SecretValue`.
    Secret {
        value: String,
    },
    /// For `CreateProfile`: the new profile's id.
    Profile {
        id: String,
    },
    /// For `Terminals`, and for `Terminal` with the one asked for.
    Terminals {
        terminals: Vec<terminals::Info>,
    },
    /// For `Attach`: the process the terminal runs, and whether this
    /// request opened it.
    Attached {
        pid: i32,
        created: bool,
    },
    /// After `Subscribe` with `events`: one of them.
    Event {
        event: Event,
    },
    /// For `Hello`: insulrd's version, the requests it knows, and the
    /// first panic it carried on after, if it had one.
    Hello {
        version: String,
        requests: Vec<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        panicked: Option<crate::crash::Panicked>,
    },
    /// For `Read`: the text, and the terminal's revision, which counts its
    /// output. `changed` is false when it waited for more and none came.
    Screen {
        revision: u64,
        text: String,
        changed: bool,
        /// With `colored`, the terminal's size.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        size: Option<terminals::Size>,
        /// With `last_command`, that command's command line, as it was
        /// typed at the prompt, when the shell's marks say where the prompt
        /// ended (OSC 133;B).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        command: Option<String>,
    },
    /// For `LastLines`: the text, and the directory on another machine that
    /// the shell there last said it was in, if it has.
    LastLines {
        text: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        directory: Option<String>,
    },
    /// After `ReadLines`: the lines the program wrote since the last of
    /// these, numbered from `first`, the first line written once it was
    /// asked being 1. The `missed` lines before them were left out, written
    /// faster than they were taken. The last has `ended`, the wait status
    /// the program ended with, after the line it hadn't finished, if any.
    Lines {
        first: u64,
        lines: Vec<String>,
        #[serde(default, skip_serializing_if = "is_zero")]
        missed: u64,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        ended: Option<i32>,
    },
    /// For `Run`: at a shell's prompt, what the command printed, as
    /// `Read` with `last_command` has it, its command line, and the exit
    /// status the shell said it ended with (OSC 133;D), if it said one.
    /// For an agent, what it said as it ended its turn.
    Ran {
        #[serde(default)]
        text: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        command: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        status: Option<i32>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        state: Option<crate::agents::AgentState>,
    },
    /// For `Log`: the file it appends to now, if any.
    Log {
        path: Option<PathBuf>,
    },
    /// For `Copied`: the copy's number, its text, and whether it was for
    /// the primary selection rather than the clipboard. `None` when it has
    /// copied nothing.
    Copied {
        copy: Option<terminals::Copy>,
    },
    /// For `Ask`: something the window said.
    Said(Said),
    /// After `Answer`: what's asked of the window, numbered for its answers,
    /// as [`Request::Ask`] has it. `status` is the number of the status
    /// insulrd had when it was asked ([`Status::number`]), which has all
    /// that commands before it changed: the window answers once its own
    /// copy is that one or a later one.
    Asked {
        number: u64,
        asked: serde_json::Value,
        caller: serde_json::Value,
        #[serde(default, skip_serializing_if = "is_zero")]
        status: u64,
    },
    /// For `Windows`, and after `WatchWindows`: the windows insulrd keeps,
    /// as they were put, and their revision, which counts the times they
    /// were: an empty object at revision 0 when they never were. For
    /// `PutWindows`: the revision they now have, without the windows the
    /// sender has just sent.
    Windows {
        revision: u64,
        #[serde(default)]
        windows: serde_json::Value,
    },
    /// For `Process`.
    Process(Box<terminals::Process>),
    /// For `Apps`.
    Apps {
        apps: Vec<crate::apps::Info>,
    },
    /// A reply from a newer insulrd, of a type this build doesn't know.
    /// insulrd never sends it: it's what such a reply is read as. Where
    /// replies come until the connection closes it's passed over, and
    /// [`Client::call`] fails on it with [`TOO_NEW`].
    #[serde(other, skip_serializing)]
    Unknown,
}

/// Something the Insulr window says to what's asked of it, as a command
/// line would: text it prints, on standard error with `err`, and with
/// `code` that it's done, which is its exit status. The one with `code` is
/// the last.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Said {
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub text: String,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub err: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub code: Option<u8>,
    /// Sent alone, in place of anything else: this window doesn't show
    /// where it was asked from, as an Insulr of another machine that
    /// answers here only for the terminals it shows doesn't, and insulrd
    /// hands what's asked to the next window that answers for the
    /// application id.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub pass: bool,
    /// What a newer window says that this Insulr doesn't know, which an
    /// older insulrd hands on as it was.
    #[serde(flatten)]
    pub rest: serde_json::Map<String, serde_json::Value>,
}

/// What a window that answers (see [`Request::Answer`]) sends insulrd: what
/// it says to the [`Reply::Asked`] numbered `number`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Answered {
    pub number: u64,
    #[serde(flatten)]
    pub said: Said,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(from = "SentStatus")]
pub struct Status {
    pub workspaces: Vec<WorkspaceStatus>,
    /// The default profile first, then the rest by name.
    pub profiles: Vec<ProfileStatus>,
    /// Higher than that of any status insulrd sent before it, and than any
    /// the insulrd before it sent: 0 from one that doesn't number them.
    #[serde(skip_serializing_if = "is_zero")]
    pub number: u64,
    /// The workspaces a newer insulrd sent that this build can't read, by
    /// name, which `workspaces` leaves out: one with a kind of variable or
    /// connection this build doesn't know, say.
    #[serde(skip)]
    pub unreadable: Vec<String>,
    /// Why each of `unreadable` can't be read, by name: the key and what
    /// this build couldn't make of it.
    #[serde(skip)]
    pub why_unreadable: std::collections::BTreeMap<String, String>,
}

/// A [`Status`] as insulrd sends it, its workspaces each read on its own,
/// so that one this build can't read leaves the others.
#[derive(Deserialize)]
struct SentStatus {
    workspaces: Vec<serde_json::Value>,
    profiles: Vec<ProfileStatus>,
    #[serde(default)]
    number: u64,
}

impl From<SentStatus> for Status {
    fn from(sent: SentStatus) -> Self {
        let mut workspaces = Vec::new();
        let mut unreadable = Vec::new();
        let mut why_unreadable = std::collections::BTreeMap::new();
        for workspace in sent.workspaces {
            match serde_path_to_error::deserialize::<_, WorkspaceStatus>(&workspace) {
                Ok(read) => workspaces.push(read),
                Err(e) => {
                    let Some(name) = workspace["name"].as_str() else { continue };
                    unreadable.push(name.to_string());
                    why_unreadable.insert(name.to_string(), e.to_string());
                }
            }
        }
        Status { workspaces, profiles: sent.profiles, number: sent.number, unreadable, why_unreadable }
    }
}

impl Status {
    pub fn profile(&self, id: &str) -> Option<&ProfileStatus> {
        self.profiles.iter().find(|p| p.id == id)
    }

    /// What's said of workspace `name` when it's one of `unreadable`: that
    /// insulrd is newer, what this build can't read of it, and what to do.
    pub fn unreadable_said(&self, name: &str) -> Option<String> {
        if !self.unreadable.iter().any(|unreadable| unreadable == name) {
            return None;
        }
        let why = self.why_unreadable.get(name).map(|why| format!(" ({why})")).unwrap_or_default();
        Some(format!(
            "insulrd is newer than this Insulr, {}, which can't read workspace {name}{why}; upgrade Insulr, or \
             restart it once it's upgraded, to match insulrd",
            env!("CARGO_PKG_VERSION")
        ))
    }

    /// What the profile is called, or its id when the daemon didn't say.
    pub fn profile_name<'a>(&'a self, id: &'a str) -> &'a str {
        self.profile(id).map_or(id, |p| p.name.as_str())
    }
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ProfileStatus {
    pub id: String,
    pub name: String,
}

impl From<&Profile> for ProfileStatus {
    fn from(p: &Profile) -> Self {
        Self { id: p.id.clone(), name: p.name.clone() }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct WorkspaceStatus {
    pub name: String,
    pub profile: String,
    #[serde(default)]
    pub directory: Option<PathBuf>,
    #[serde(default)]
    pub environment: Vec<EnvStatus>,
    /// What its terminal panes run in place of a shell, if anything.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub connection: Option<Launch>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EnvStatus {
    #[serde(flatten)]
    pub def: EnvVar,
    /// For a secret: whether a value is stored.
    pub stored: bool,
}

fn is_zero(n: &u64) -> bool {
    *n == 0
}

/// What a command says of an insulrd that doesn't know what it asks: the
/// version that does, and how to have insulrd become it.
pub const TOO_OLD: &str = concat!(
    "insulrd is older than this Insulr, ",
    env!("CARGO_PKG_VERSION"),
    ", and doesn't know what it asked; restart insulrd with insulr daemon restart, or with Restart insulrd in \
     Insulr's main menu"
);

/// What a command says of an insulrd that answered with a type of reply
/// this build doesn't know, which only a newer one sends.
pub const TOO_NEW: &str = concat!(
    "insulrd is newer than this Insulr, ",
    env!("CARGO_PKG_VERSION"),
    ", and answered with something it can't read; restart Insulr, or upgrade it, to match insulrd"
);

/// The error a connection insulrd closed before it replied is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct ClosedEarly;

impl std::fmt::Display for ClosedEarly {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("insulrd closed the connection")
    }
}

impl std::error::Error for ClosedEarly {}

/// Whether `e` is that insulrd went, or closed the connection, before it
/// replied.
pub fn cut_off(e: &anyhow::Error) -> bool {
    use io::ErrorKind::{BrokenPipe, ConnectionReset};
    e.chain().any(|cause| {
        let failed = cause.downcast_ref::<io::Error>();
        cause.is::<ClosedEarly>() || failed.is_some_and(|e| matches!(e.kind(), BrokenPipe | ConnectionReset))
    })
}

/// Whether `e` is that insulrd took longer than [`Client::set_timeout`]
/// gives it.
pub fn timed_out(e: &anyhow::Error) -> bool {
    use io::ErrorKind::{TimedOut, WouldBlock};
    e.chain().filter_map(|cause| cause.downcast_ref::<io::Error>()).any(|e| matches!(e.kind(), TimedOut | WouldBlock))
}

/// How often the window says that it's still there, of each thing asked
/// that it hasn't answered yet (see [`Request::Ask`]). It says so from its
/// main loop, so one that's stuck says nothing.
pub const ALIVE_EVERY: Duration = Duration::from_secs(5);
/// How long the window may say nothing before [`Client::ask`] gives up on
/// it: several times [`ALIVE_EVERY`], for a machine that's busy.
const SILENT_FOR: Duration = Duration::from_secs(30);

/// The error asking the window is when no answer came in time. Whether
/// it's the window or insulrd that's stuck can't be told from here.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NoAnswer {
    /// Nothing was heard for [`SILENT_FOR`].
    Silent,
    /// It took longer than what asked could wait.
    TooLate,
}

impl NoAnswer {
    /// Whether that's why `e` failed.
    pub fn is_behind(e: &anyhow::Error) -> bool {
        e.chain().any(|cause| cause.is::<NoAnswer>())
    }
}

impl std::fmt::Display for NoAnswer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            NoAnswer::Silent => {
                write!(f, "Insulr has stopped answering: it has said nothing for {} seconds", SILENT_FOR.as_secs())
            }
            NoAnswer::TooLate => f.write_str("Insulr didn't answer in time"),
        }
    }
}

impl std::error::Error for NoAnswer {}

/// The error connecting to insulrd is when none listens at the socket `at`:
/// the socket isn't there, or was left by one that's gone. Anything else
/// that keeps a program from connecting is an error of its own.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NotRunning {
    pub at: PathBuf,
}

impl NotRunning {
    /// The one behind `e`, if that's why it failed.
    pub fn of(e: &anyhow::Error) -> Option<&NotRunning> {
        e.chain().find_map(|cause| cause.downcast_ref())
    }

    /// Whether it's the insulrd of this machine, which `insulr daemon start`
    /// starts and the app does as it opens, rather than one at a socket
    /// [`paths::SOCKET_VAR`] names or a link forwards.
    pub fn is_own(&self) -> bool {
        self.at == paths::own_daemon_socket()
    }
}

impl std::fmt::Display for NotRunning {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self.is_own() {
            true => write!(f, "insulrd, Insulr's daemon, isn't running (nothing answers at {})", self.at.display()),
            false => write!(f, "no insulrd answers at {}", self.at.display()),
        }
    }
}

impl std::error::Error for NotRunning {}

/// The error a reply of a type this build doesn't know is: one from a
/// newer insulrd, which [`TOO_NEW`] says.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NewerReply;

impl std::fmt::Display for NewerReply {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(TOO_NEW)
    }
}

impl std::error::Error for NewerReply {}

/// What a command says of insulrd `theirs`, older than this build, that
/// couldn't read what it asked, as `why` says: a field or a value it
/// doesn't know in a request it does.
pub fn too_old(theirs: &str, why: &str) -> String {
    format!(
        "insulrd {theirs} is older than this Insulr, {}, and can't read what it asked ({why}); restart insulrd with \
         insulr daemon restart, or with Restart insulrd in Insulr's main menu",
        env!("CARGO_PKG_VERSION")
    )
}

/// What `e` says, when it's of the insulrd of another machine, `host`, which
/// ssh reaches as `destination`: one older than this build is upgraded
/// there with `insulr host install`, and one newer has Insulr here
/// upgraded, rather than either restarted. One that doesn't answer has no
/// link.
pub fn said_of_host(e: &anyhow::Error, host: &str, destination: &str) -> String {
    let ours = env!("CARGO_PKG_VERSION");
    let said: Vec<String> = e
        .chain()
        .map(|cause| {
            if cause.is::<NotRunning>() {
                return format!("no link to {host}; `insulr host connect {destination}` makes one");
            }
            if cause.is::<NewerReply>() {
                return format!(
                    "the insulrd of {host} is newer than this Insulr, {ours}, and answered with something it can't \
                     read; upgrade Insulr here to match it"
                );
            }
            match cause.downcast_ref::<Refused>() {
                Some(refused) if refused.code == code::UNKNOWN_REQUEST => format!(
                    "the insulrd of {host} is older than this Insulr, {ours}, and doesn't know what it asked; \
                     upgrade it with insulr host install {destination}"
                ),
                _ => cause.to_string(),
            }
        })
        .collect();
    said.join(": ")
}

/// Whether `e` is a reply insulrd sent that this build can't read, as a
/// newer insulrd's may be, rather than a connection that failed.
pub fn unreadable_reply(e: &anyhow::Error) -> bool {
    e.chain().any(|cause| cause.is::<serde_json::Error>())
}

/// How version `a` compares with `b`, as semver ranks them: by the
/// numbers between their dots first, so `0.10.0` is newer than `0.9.2`.
/// A pre-release, after `-`, comes before its release, and two of the
/// same release compare by their dotted parts in turn, numbers as numbers
/// and before words, and fewer parts first: `1.0.0-alpha` <
/// `1.0.0-alpha.1` < `1.0.0-beta.2` < `1.0.0-beta.11` < `1.0.0-rc.1` <
/// `1.0.0`. Build metadata, after `+`, is passed over.
pub fn compare_versions(a: &str, b: &str) -> std::cmp::Ordering {
    use std::cmp::Ordering;
    fn split(version: &str) -> (Vec<u64>, Option<&str>) {
        let version = version.trim().split('+').next().unwrap_or_default();
        let (release, pre) = match version.split_once('-') {
            Some((release, pre)) => (release, Some(pre)),
            None => (version, None),
        };
        let numbers = release
            .split('.')
            .map(|part| {
                let digits = part.find(|c: char| !c.is_ascii_digit()).unwrap_or(part.len());
                part[..digits].parse().unwrap_or(0)
            })
            .collect();
        (numbers, pre)
    }
    fn part(a: &str, b: &str) -> Ordering {
        let number = |part: &str| {
            (!part.is_empty() && part.bytes().all(|c| c.is_ascii_digit())).then(|| part.parse::<u128>().ok())
        };
        match (number(a), number(b)) {
            (Some(Some(a)), Some(Some(b))) => a.cmp(&b),
            (Some(_), Some(_)) => a.len().cmp(&b.len()).then_with(|| a.cmp(b)),
            (Some(_), None) => Ordering::Less,
            (None, Some(_)) => Ordering::Greater,
            (None, None) => a.cmp(b),
        }
    }
    let ((mut a_numbers, a_pre), (mut b_numbers, b_pre)) = (split(a), split(b));
    let parts = a_numbers.len().max(b_numbers.len());
    a_numbers.resize(parts, 0);
    b_numbers.resize(parts, 0);
    a_numbers.cmp(&b_numbers).then_with(|| match (a_pre, b_pre) {
        (None, None) => Ordering::Equal,
        (None, Some(_)) => Ordering::Greater,
        (Some(_), None) => Ordering::Less,
        (Some(a), Some(b)) => {
            let (mut a, mut b) = (a.split('.'), b.split('.'));
            loop {
                match (a.next(), b.next()) {
                    (None, None) => break Ordering::Equal,
                    (None, Some(_)) => break Ordering::Less,
                    (Some(_), None) => break Ordering::Greater,
                    (Some(a), Some(b)) => match part(a, b) {
                        Ordering::Equal => continue,
                        unequal => break unequal,
                    },
                }
            }
        }
    })
}

/// The requests this build knows that an insulrd knowing `requests`
/// doesn't, which it refuses as [`code::UNKNOWN_REQUEST`].
pub fn unknown_to(requests: &[String]) -> Vec<String> {
    REQUESTS.iter().filter(|op| !requests.iter().any(|known| known == *op)).map(|op| op.to_string()).collect()
}

/// What kind of refusal a [`Reply::Error`] is. A program goes by these
/// rather than by the message, whose words may change. The list only
/// grows, and a program takes a code it doesn't know as [`code::FAILED`].
pub mod code {
    /// The request can't be read, or something in it can't be: a name with
    /// a character a name can't have, a path that isn't a full one, a
    /// report that isn't one.
    pub const BAD_REQUEST: &str = "bad_request";
    /// insulrd doesn't know the request: it's older than what asked.
    /// insulrd sends it for an op it doesn't know, and a client says it
    /// in place of [`BAD_REQUEST`] from an insulrd whose version is lower
    /// than its own, which can't read a field or a value it sent.
    pub const UNKNOWN_REQUEST: &str = "unknown_request";
    /// There's no workspace, profile, terminal or variable of that name.
    pub const NOT_FOUND: &str = "not_found";
    /// The terminal has ended.
    pub const ENDED: &str = "ended";
    /// A workspace or profile of that name is there already.
    pub const EXISTS: &str = "exists";
    /// It can't be done as things are: the default profile can't be
    /// deleted, a profile with workspaces can't, a terminal can't be shown
    /// inside itself, and only a secret has a value stored apart.
    pub const CONFLICT: &str = "conflict";
    /// What's open would close with it, as with a workspace that's renamed,
    /// moved or deleted. The request's `close` says that's meant.
    pub const OPEN: &str = "open";
    /// The terminal, or the variable whose value is asked for, is in
    /// another workspace than the program asking, which is held to its own.
    pub const OTHER_WORKSPACE: &str = "other_workspace";
    /// What was sent is more than insulrd takes at once.
    pub const TOO_LARGE: &str = "too_large";
    /// It waited as long as it was told to, and what it waited for didn't
    /// come: the agent was still working, or someone was typing.
    pub const TIMEOUT: &str = "timeout";
    /// It waited, and the agent waits on a person.
    pub const BLOCKED: &str = "blocked";
    /// There's no agent to send to: the terminal's shell is at its prompt.
    pub const NO_AGENT: &str = "no_agent";
    /// It was sent, and the agent didn't say it was working on it in time.
    pub const NOT_TAKEN: &str = "not_taken";
    /// There's no shell at its prompt to run a command at: an agent runs
    /// there, or the shell doesn't mark its prompt (OSC 133).
    pub const NO_PROMPT: &str = "no_prompt";
    /// Something else went wrong: a file that couldn't be written, or the
    /// keyring.
    pub const FAILED: &str = "failed";
    /// insulrd couldn't read its configuration as it started, so it keeps
    /// its terminals running and does nothing else until it's restarted.
    pub const UNREAD_CONFIG: &str = "unread_config";
    /// No Insulr window answers for the application id asked: Insulr isn't
    /// open.
    pub const NOT_OPEN: &str = "not_open";
    /// The Insulr window asked closed before it answered: it was quitting,
    /// or it ended.
    pub const CLOSED: &str = "closed";

    pub const ALL: [&str; 17] = [
        BAD_REQUEST,
        UNKNOWN_REQUEST,
        NOT_FOUND,
        ENDED,
        EXISTS,
        CONFLICT,
        OTHER_WORKSPACE,
        TOO_LARGE,
        TIMEOUT,
        BLOCKED,
        NO_AGENT,
        NOT_TAKEN,
        NO_PROMPT,
        FAILED,
        UNREAD_CONFIG,
        NOT_OPEN,
        CLOSED,
    ];
}

/// A request insulrd refused, as an error: its message, and its [`code`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Refused {
    pub code: String,
    pub message: String,
}

impl Refused {
    pub fn new(code: &str, message: impl Into<String>) -> Self {
        Self { code: code.into(), message: message.into() }
    }

    /// The refusal a [`Reply::Error`] tells of. An insulrd that doesn't
    /// know the request is older than the command, which says so.
    pub fn read(code: String, message: String) -> Self {
        if code == code::UNKNOWN_REQUEST {
            return Self::new(code::UNKNOWN_REQUEST, TOO_OLD);
        }
        Self { code, message }
    }

    /// The code of the refusal behind `e`, if insulrd refused something.
    pub fn code_of(e: &anyhow::Error) -> Option<&str> {
        e.chain().find_map(|cause| cause.downcast_ref::<Refused>()).map(|refused| refused.code.as_str())
    }
}

impl std::fmt::Display for Refused {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for Refused {}

/// A line insulrd sent, read as a reply. One that can't be read is an
/// `Err` that [`unreadable_reply`] tells apart from a connection that
/// failed.
fn reply_of(line: impl AsRef<[u8]>) -> Result<Reply> {
    serde_json::from_slice(line.as_ref()).context("reading insulrd's reply")
}

/// The longest line taken from insulrd, in bytes, which may be another
/// machine's. The most there's a reason to send is all a terminal can keep,
/// 100,000 lines of 1,000 columns, which is 100 MB of plain text.
const LONGEST_REPLY: u64 = 128 << 20;

/// Adds the next line insulrd sent to `line`, as [`BufRead::read_line`]
/// does. One that's too long is an error of kind
/// [`InvalidData`](io::ErrorKind::InvalidData), and closes the connection,
/// as the rest of it can't be told from the next.
pub fn read_line(reader: &mut BufReader<UnixStream>, line: &mut String) -> io::Result<usize> {
    let mut read = Vec::new();
    read_on(reader, &mut read)?;
    line.push_str(std::str::from_utf8(&read).map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?);
    Ok(read.len())
}

/// `read_line` for a line whose start may be in `line` already. What had
/// come of it stays there when reading fails, as it does when it takes too
/// long.
fn read_on(reader: &mut BufReader<UnixStream>, line: &mut Vec<u8>) -> io::Result<usize> {
    let mut most = reader.by_ref().take(LONGEST_REPLY.saturating_sub(line.len() as u64));
    let read = most.read_until(b'\n', line);
    if most.limit() > 0 || line.ends_with(b"\n") {
        return read;
    }
    let _ = reader.get_ref().shutdown(Shutdown::Both);
    let message = format!("insulrd sent a line of more than {LONGEST_REPLY} bytes, which is too long to read");
    Err(io::Error::new(io::ErrorKind::InvalidData, message))
}

/// What insulrd says of itself as it's greeted (see [`Reply::Hello`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Greeting {
    pub version: String,
    pub requests: Vec<String>,
    /// The first panic it carried on after.
    pub panicked: Option<crate::crash::Panicked>,
}

pub struct Client {
    reader: BufReader<UnixStream>,
    writer: UnixStream,
    /// The socket it's connected to, to ask again on.
    at: Option<PathBuf>,
    /// What its first request has to say which terminal it comes from.
    token: Option<String>,
}

impl Client {
    /// Connects to insulrd: the one [`paths::SOCKET_VAR`] names, else this
    /// machine's own.
    pub fn connect() -> Result<Self> {
        match paths::named_daemon_socket() {
            Some(path) => Self::connect_at(&path),
            None => {
                paths::check_runtime_dir()?;
                Self::connect_at(&paths::own_daemon_socket())
            }
        }
    }

    /// Connects to the insulrd whose socket is at `path`. When none listens
    /// there, that's a [`NotRunning`].
    pub fn connect_at(path: &std::path::Path) -> Result<Self> {
        let stream = UnixStream::connect(path).map_err(|e| match e.kind() {
            io::ErrorKind::NotFound | io::ErrorKind::ConnectionRefused => {
                anyhow::Error::new(NotRunning { at: path.to_path_buf() })
            }
            _ => anyhow::Error::new(e).context(format!("connecting to insulrd at {}", path.display())),
        })?;
        let (reader, at) = (BufReader::new(stream.try_clone()?), Some(path.to_path_buf()));
        Ok(Self { reader, writer: stream, at, token: terminals::token_for(path) })
    }

    fn send(&mut self, request: &Request) -> Result<()> {
        let mut line = serde_json::to_vec(&Asking { request, token: self.token.take() })?;
        line.push(b'\n');
        self.writer.write_all(&line)?;
        Ok(())
    }

    fn recv(&mut self) -> Result<Reply> {
        let mut line = String::new();
        if read_line(&mut self.reader, &mut line)? == 0 {
            bail!(ClosedEarly);
        }
        reply_of(&line)
    }

    /// The next reply of a type this build knows, for a connection that
    /// carries replies until it closes: one of another type, from a newer
    /// insulrd, is passed over.
    fn recv_known(&mut self) -> Result<Reply> {
        loop {
            match self.recv()? {
                Reply::Unknown => {}
                reply => return Ok(reply),
            }
        }
    }

    /// Sends a request, turning [`Reply::Error`] into a [`Refused`] `Err`,
    /// and a reply of a type this build doesn't know into one that says
    /// insulrd is newer ([`NewerReply`]).
    pub fn call(&mut self, request: &Request) -> Result<Reply> {
        self.send(request)?;
        let reply = match self.recv() {
            Ok(reply) => reply,
            Err(e) => return Err(self.closed_by_panic(e)),
        };
        match reply {
            Reply::Error { message, code } => Err(self.refused(code, message).into()),
            Reply::Unknown => Err(NewerReply.into()),
            reply => Ok(reply),
        }
    }

    /// `e`, from reading a reply, and when insulrd closed the connection
    /// before it replied, as it does when answering the request panicked,
    /// what it says of the first panic it carried on after, if it had one.
    fn closed_by_panic(&self, e: anyhow::Error) -> anyhow::Error {
        if !e.is::<ClosedEarly>() {
            return e;
        }
        let panicked = self.at.as_deref().and_then(|at| {
            let mut again = Client::connect_at(at).ok()?;
            again.set_timeout(Duration::from_secs(2)).ok()?;
            // Not with `call`, which would come back here for as long as
            // each connection closes.
            again.send(&Request::Hello).ok()?;
            match again.recv().ok()? {
                Reply::Hello { panicked, .. } => panicked,
                _ => None,
            }
        });
        match panicked {
            Some(panicked) => anyhow::anyhow!("{e:#}; {}", panicked.said_of_insulrd()),
            None => e,
        }
    }

    /// The refusal a [`Reply::Error`] tells of. An insulrd that can't read
    /// a request it knows, one whose version is lower than this build's,
    /// is older than the command, which says so: what it can't read is a
    /// field or a value added since.
    fn refused(&mut self, code: String, message: String) -> Refused {
        if code != code::BAD_REQUEST {
            return Refused::read(code, message);
        }
        match self.version_of_insulrd() {
            Some(theirs) if compare_versions(&theirs, env!("CARGO_PKG_VERSION")).is_lt() => {
                Refused::new(code::UNKNOWN_REQUEST, too_old(&theirs, &message))
            }
            _ => Refused::read(code, message),
        }
    }

    /// insulrd's version, asked on this connection, or on a new one when
    /// insulrd closed this one as it refused.
    fn version_of_insulrd(&mut self) -> Option<String> {
        let hello = |client: &mut Client| -> Option<String> {
            client.send(&Request::Hello).ok()?;
            match client.recv().ok()? {
                Reply::Hello { version, .. } => Some(version),
                _ => None,
            }
        };
        if let Some(version) = hello(self) {
            return Some(version);
        }
        let mut again = Client::connect_at(self.at.as_deref()?).ok()?;
        again.set_timeout(Duration::from_secs(5)).ok()?;
        hello(&mut again)
    }

    /// insulrd's version and the requests it knows.
    pub fn hello(&mut self) -> Result<(String, Vec<String>)> {
        let Greeting { version, requests, .. } = self.greeting()?;
        Ok((version, requests))
    }

    /// All insulrd says of itself (see [`Reply::Hello`]).
    pub fn greeting(&mut self) -> Result<Greeting> {
        match self.call(&Request::Hello)? {
            Reply::Hello { version, requests, panicked } => Ok(Greeting { version, requests, panicked }),
            other => bail!("unexpected reply {other:?}"),
        }
    }

    pub fn status(&mut self) -> Result<Status> {
        match self.call(&Request::Status)? {
            Reply::Status(status) => Ok(*status),
            other => bail!("unexpected reply {other:?}"),
        }
    }

    pub fn terminals(&mut self) -> Result<Vec<terminals::Info>> {
        match self.call(&Request::Terminals)? {
            Reply::Terminals { terminals } => Ok(terminals),
            other => bail!("unexpected reply {other:?}"),
        }
    }

    /// What runs in terminal `id` now (see [`Request::Process`]).
    pub fn process(&mut self, id: &str) -> Result<terminals::Process> {
        match self.call(&Request::Process { id: id.into() })? {
            Reply::Process(process) => Ok(*process),
            other => bail!("unexpected reply {other:?}"),
        }
    }

    /// Makes the connection a link (see [`Request::Link`]) and hands it
    /// over: the link lasts until it's closed, and insulrd closing it is
    /// all there's left to read.
    pub fn link(mut self, request: &Request) -> Result<UnixStream> {
        match self.call(request)? {
            Reply::Ok => Ok(self.writer),
            other => bail!("unexpected reply {other:?}"),
        }
    }

    /// The windows insulrd keeps for the Insulr with application id `app`,
    /// and their revision (see [`Request::Windows`]).
    pub fn windows(&mut self, app: &str) -> Result<(u64, serde_json::Value)> {
        match self.call(&Request::Windows { app: app.to_string() })? {
            Reply::Windows { revision, windows } => Ok((revision, windows)),
            other => bail!("unexpected reply {other:?}"),
        }
    }

    /// Puts `windows` in place of those of revision `base`, and says the
    /// revision they then have (see [`Request::PutWindows`]).
    pub fn put_windows(&mut self, app: &str, base: u64, windows: serde_json::Value) -> Result<u64> {
        match self.call(&Request::PutWindows { app: app.to_string(), base, windows })? {
            Reply::Windows { revision, .. } => Ok(revision),
            other => bail!("unexpected reply {other:?}"),
        }
    }

    /// Blocks forever yielding the windows insulrd keeps for `app`, with
    /// their revision: those it has now, then each put (see
    /// [`Request::WatchWindows`]).
    pub fn watch_windows(mut self, app: &str) -> Result<impl Iterator<Item = Result<(u64, serde_json::Value)>>> {
        self.send(&Request::WatchWindows { app: app.to_string() })?;
        Ok(std::iter::from_fn(move || {
            Some(self.recv_known().and_then(|reply| match reply {
                Reply::Windows { revision, windows } => Ok((revision, windows)),
                Reply::Error { message, code } => Err(Refused::read(code, message).into()),
                other => bail!("unexpected reply {other:?}"),
            }))
        }))
    }

    /// Gives up on a reply that takes longer, for callers that can't wait
    /// on a daemon that has stopped answering.
    pub fn set_timeout(&self, timeout: Duration) -> Result<()> {
        self.writer.set_read_timeout(Some(timeout))?;
        self.writer.set_write_timeout(Some(timeout))?;
        Ok(())
    }

    /// Takes back what `set_timeout` set.
    pub fn no_timeout(&self) -> Result<()> {
        self.writer.set_read_timeout(None)?;
        self.writer.set_write_timeout(None)?;
        Ok(())
    }

    /// Says `request` and goes, for insulrd to read whenever it does.
    pub fn tell(mut self, request: &Request) -> Result<()> {
        self.send(request)
    }

    /// Attaches the connection to a terminal (see [`Request::Attach`]) and
    /// hands it over for the frames that follow: what's left to read, and
    /// the socket to write to.
    pub fn attach(mut self, request: &Request) -> Result<(i32, bool, BufReader<UnixStream>, UnixStream)> {
        match self.call(request)? {
            Reply::Attached { pid, created } => Ok((pid, created, self.reader, self.writer)),
            other => bail!("unexpected reply {other:?}"),
        }
    }

    /// Follows what terminal `id`'s program writes, a line at a time (see
    /// [`Request::ReadLines`]), which then arrives on what's returned.
    pub fn read_lines(mut self, id: &str) -> Result<Written> {
        match self.call(&Request::ReadLines { id: id.into() })? {
            Reply::Ok => Ok(Written { reader: self.reader }),
            other => bail!("unexpected reply {other:?}"),
        }
    }

    /// Blocks forever yielding events, starting with the current status.
    pub fn subscribe(mut self) -> Result<impl Iterator<Item = Result<Reply>>> {
        self.send(&Request::Subscribe { events: None })?;
        Ok(std::iter::from_fn(move || Some(self.recv_known())))
    }

    /// Asks for events (see [`Request::Subscribe`]), which then arrive on
    /// what's returned.
    pub fn events(mut self, follow: Follow) -> Result<Events> {
        self.send(&Request::Subscribe { events: Some(follow) })?;
        Ok(Events { reader: self.reader, line: Vec::new() })
    }

    /// Asks the Insulr window (see [`Request::Ask`]), handing `said`
    /// what it says as it says it, and returns its exit status. A refusal
    /// is an `Err`, [`code::NOT_OPEN`] among them. It gives up after
    /// `within`, when that's given, and always once it has heard nothing
    /// for [`SILENT_FOR`], besides the time the request has insulrd wait for
    /// an Insulr to be open: either is a [`NoAnswer`].
    pub fn ask(self, request: &Request, within: Option<Duration>, said: impl FnMut(&Said)) -> Result<u8> {
        self.ask_with(request, within, SILENT_FOR, said)
    }

    fn ask_with(
        mut self,
        request: &Request,
        within: Option<Duration>,
        silent_for: Duration,
        mut said: impl FnMut(&Said),
    ) -> Result<u8> {
        let opening = match request {
            Request::Ask { wait_ms, .. } => Duration::from_millis(*wait_ms),
            _ => Duration::ZERO,
        };
        let until = within.map(|within| Instant::now() + opening + within);
        let mut silent = silent_for.saturating_add(opening);
        self.set_timeout(silent)?;
        self.send(request)?;
        loop {
            let left = until.map(|until| until.saturating_duration_since(Instant::now()));
            // A wait of no time at all would be none.
            let wait = left.map_or(silent, |left| left.min(silent)).max(Duration::from_millis(1));
            self.writer.set_read_timeout(Some(wait))?;
            let mut line = String::new();
            match read_line(&mut self.reader, &mut line) {
                Ok(0) => bail!("insulrd stopped before Insulr answered"),
                Ok(_) => silent = silent_for,
                Err(e) if matches!(e.kind(), io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut) => {
                    match left.is_some_and(|left| left <= silent) {
                        true => bail!(NoAnswer::TooLate),
                        false => bail!(NoAnswer::Silent),
                    }
                }
                Err(e) => return Err(e.into()),
            }
            match reply_of(&line)? {
                Reply::Said(answer) => {
                    said(&answer);
                    if let Some(code) = answer.code {
                        return Ok(code);
                    }
                }
                Reply::Error { message, code } => return Err(self.refused(code, message).into()),
                Reply::Unknown => {}
                other => bail!("unexpected reply {other:?}"),
            }
        }
    }

    /// Makes this connection the window that answers for application id
    /// `app` (see [`Request::Answer`]), and hands it over: what's left to
    /// read, where [`Reply::Asked`] lines come, and the socket to send
    /// [`Answered`] lines to.
    pub fn answer(mut self, app: &str) -> Result<(BufReader<UnixStream>, UnixStream)> {
        match self.call(&Request::Answer { app: app.into() })? {
            Reply::Ok => Ok((self.reader, self.writer)),
            other => bail!("unexpected reply {other:?}"),
        }
    }
}

/// A connection that carries the lines a terminal's program writes (see
/// [`Client::read_lines`]).
pub struct Written {
    reader: BufReader<UnixStream>,
}

/// Lines a terminal's program wrote, as [`Reply::Lines`] has them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Lines {
    pub first: u64,
    pub lines: Vec<String>,
    pub missed: u64,
    pub ended: Option<i32>,
}

impl Written {
    /// The next lines, waiting for them. `None` once insulrd has closed the
    /// connection: after the lines with `ended`, or when it went away.
    pub fn wait(&mut self) -> Result<Option<Lines>> {
        loop {
            let mut line = String::new();
            match read_line(&mut self.reader, &mut line) {
                Ok(0) => return Ok(None),
                Ok(_) => {}
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                Err(e) if e.kind() == io::ErrorKind::InvalidData => return Err(e.into()),
                Err(_) => return Ok(None),
            }
            match reply_of(&line)? {
                Reply::Lines { first, lines, missed, ended } => return Ok(Some(Lines { first, lines, missed, ended })),
                Reply::Error { message, code } => return Err(Refused::read(code, message).into()),
                Reply::Unknown => {}
                other => bail!("unexpected reply {other:?}"),
            }
        }
    }
}

/// A connection that carries events.
pub struct Events {
    reader: BufReader<UnixStream>,
    /// What has come of the next line, when a wait ended before all of it
    /// had.
    line: Vec<u8>,
}

/// What comes of waiting for an event.
#[derive(Debug)]
pub enum Next {
    Event(Box<Event>),
    /// insulrd closed the connection: it sent what was asked for, or went
    /// away.
    Closed,
    /// None came within the time given (see [`Events::wait_at_most`]).
    TimedOut,
}

impl Events {
    /// Waits for the next event. `Err` when insulrd refuses what was asked
    /// for.
    pub fn wait(&mut self) -> Result<Next> {
        loop {
            match read_on(&mut self.reader, &mut self.line) {
                Ok(_) if self.line.ends_with(b"\n") => {}
                Ok(_) => return Ok(Next::Closed),
                Err(e) if matches!(e.kind(), io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut) => {
                    return Ok(Next::TimedOut);
                }
                Err(e) if e.kind() == io::ErrorKind::InvalidData => return Err(e.into()),
                Err(_) => return Ok(Next::Closed),
            }
            match reply_of(std::mem::take(&mut self.line))? {
                Reply::Event { event } => return Ok(Next::Event(Box::new(event))),
                Reply::Error { message, code } => return Err(Refused::read(code, message).into()),
                Reply::Unknown => {}
                other => bail!("unexpected reply {other:?}"),
            }
        }
    }

    /// Has `wait` give up after `wait`; `None` waits as long as it takes.
    pub fn wait_at_most(&self, wait: Option<Duration>) -> Result<()> {
        // A wait of no time at all would be none.
        self.reader.get_ref().set_read_timeout(wait.map(|wait| wait.max(Duration::from_millis(1))))?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use std::collections::{BTreeMap, BTreeSet};

    use super::*;

    #[test]
    fn terminal_requests_and_replies_are_lines_of_json() {
        let size = terminals::Size { rows: 40, cols: 120, xpixel: 1200, ypixel: 800 };
        let open = terminals::Open {
            argv: vec!["bash".into()],
            cwd: Some("/tmp".into()),
            env: vec![("TERM".into(), "xterm-256color".into())],
            meta: "{}".into(),
            history: Some(4096),
            workspace: Some("app1".into()),
            leave_running: true,
            login: true,
            take: vec!["EDITOR".into()],
        };
        let requests = [
            Request::Terminals,
            Request::Terminal { id: "a1".into(), wait_ms: 500 },
            Request::CloseTerminal { id: "a1".into() },
            Request::Attach {
                id: "a1".into(),
                size,
                history: true,
                open: Some(open),
                from: Some("insulr terminal attach".into()),
                sizes: true,
            },
            Request::TakeSize { id: "a1".into(), connection: 3 },
        ];
        for request in requests {
            let line = serde_json::to_string(&request).unwrap();
            assert!(!line.contains('\n'));
            assert_eq!(serde_json::to_string(&serde_json::from_str::<Request>(&line).unwrap()).unwrap(), line);
        }
        let info = terminals::Info {
            id: "a1".into(),
            pid: 42,
            argv: vec!["bash".into()],
            cwd: None,
            meta: String::new(),
            size,
            title: "zsh".into(),
            attached: 1,
            ended: None,
            created: 1,
            workspace: None,
            state: None,
            log: None,
            leave_running: false,
            hidden_input: false,
            bracketed_paste: false,
            login: false,
        };
        for reply in [Reply::Terminals { terminals: vec![info] }, Reply::Attached { pid: 42, created: true }] {
            let line = serde_json::to_string(&reply).unwrap();
            assert_eq!(serde_json::to_string(&serde_json::from_str::<Reply>(&line).unwrap()).unwrap(), line);
        }
    }

    /// Requests as each version that had them sent them, with every field
    /// each had. The API only grows: every line here must still be read as
    /// it was, by an insulrd that may be newer than the command that sent
    /// it. A field added to a request is pinned by a line of its own.
    const RELEASED: [&str; 45] = [
        r#"{"op":"status"}"#,
        r#"{"op":"subscribe","events":{"kinds":["pane.opened"],"after":{"boot":"b1","seq":7},"kept":true,"follow":true}}"#,
        r#"{"op":"emit","events":[{"kind":"pane.opened","terminal":"a1","workspace":"app1","fields":{"pane":1}}]}"#,
        concat!(
            r#"{"op":"create","name":"app1","directory":"/src/app1","profile":"work","environment":ENVIRONMENT,"#,
            r#""connection":LAUNCH}"#
        ),
        r#"{"op":"remove","name":"app1","purge":true,"close":true}"#,
        r#"{"op":"create_profile","name":"work"}"#,
        r#"{"op":"rename_profile","id":"work","name":"Work"}"#,
        r#"{"op":"remove_profile","id":"work","close":true}"#,
        r#"{"op":"rename_workspace","name":"app1","new_name":"app2","close":true}"#,
        r#"{"op":"set_workspace_profile","name":"app1","profile":"work","close":true}"#,
        r#"{"op":"set_environment","name":"app1","environment":ENVIRONMENT}"#,
        r#"{"op":"set_directory","name":"app1","directory":"/tmp"}"#,
        r#"{"op":"set_connection","name":"app1","connection":LAUNCH}"#,
        r#"{"op":"set_secret_value","name":"app1","secret":"KEY","value":"hunter2"}"#,
        r#"{"op":"move_secret_values","name":"app1","renamed":{"KEY":"TOKEN"}}"#,
        r#"{"op":"stage_session","name":"app1","env":["KEY"],"dotenv":"/src/app1/.env"}"#,
        r#"{"op":"secret_value","name":"app1","secret":"KEY"}"#,
        r#"{"op":"terminals"}"#,
        r#"{"op":"terminal","id":"a1","wait_ms":500}"#,
        r#"{"op":"close_terminal","id":"a1"}"#,
        concat!(
            r#"{"op":"attach","id":"a1","size":{"rows":24,"cols":80,"xpixel":800,"ypixel":480},"history":true,"#,
            r#""open":{"argv":["zsh"],"cwd":"/src/app1","env":[["KEY","value"]],"meta":"{}","history":1000,"#,
            r#""workspace":"app1","leave_running":true,"login":true,"take":["SSH_AUTH_SOCK"]},"from":"desk","#,
            r#""sizes":true}"#
        ),
        r#"{"op":"hello"}"#,
        r#"{"op":"read","id":"a1","history":100,"last_command":true,"after":5,"wait_ms":500,"colored":true}"#,
        r#"{"op":"send","id":"a1","text":"ls\n","paste":true,"when_idle":true,"wait_ms":500,"confirm_ms":200}"#,
        r#"{"op":"report","id":"a1","data":"state=working"}"#,
        r#"{"op":"seen","id":"a1"}"#,
        r#"{"op":"log","id":"a1","on":true,"path":"/tmp/a1.log"}"#,
        r#"{"op":"copied","id":"a1"}"#,
        r#"{"op":"take_size","id":"a1","connection":3}"#,
        r#"{"op":"last_lines","id":"a1","lines":6}"#,
        r#"{"op":"drop_typed","id":"a1"}"#,
        r#"{"op":"ask","app":"dev.insulr.Insulr","asked":{"Focus":null},"caller":{"host":"desk"},"wait_ms":500}"#,
        r#"{"op":"answer","app":"dev.insulr.Insulr"}"#,
        r#"{"op":"windows","app":"dev.insulr.Insulr"}"#,
        r#"{"op":"put_windows","app":"dev.insulr.Insulr","base":3,"windows":{"windows":[]}}"#,
        r#"{"op":"watch_windows","app":"dev.insulr.Insulr"}"#,
        r#"{"op":"process","id":"a1"}"#,
        r#"{"op":"link","agent":"/run/user/1000/ssh-agent.sock","env":[["DISPLAY",":0"]],"from":"desk"}"#,
        r#"{"op":"apps"}"#,
        r#"{"op":"close_app","id":"a1"}"#,
        r#"{"op":"keys","id":"a1","keys":["ctrl+left"]}"#,
        r#"{"op":"read_lines","id":"a1"}"#,
        r#"{"op":"run","id":"a1","text":"make","when_idle":true,"wait_ms":500,"confirm_ms":200}"#,
        r#"{"op":"wait_prompt","id":"a1","wait_ms":500}"#,
        r#"{"op":"not_kept","id":"a1"}"#,
    ];

    /// What `RELEASED` and `RELEASED_REPLIES` write `ENVIRONMENT` and
    /// `LAUNCH` for, to keep their lines short.
    const SHARED: [(&str, &str); 2] = [
        (
            "ENVIRONMENT",
            concat!(
                r#"[{"name":"KEY","source":{"kind":"secret"},"default":true},"#,
                r#"{"name":"LOG","source":{"kind":"value","value":"debug"},"default":false},"#,
                r#"{"name":"TOKEN","source":{"kind":"command","command":"gh auth token"},"default":true}]"#
            ),
        ),
        (
            "LAUNCH",
            concat!(
                r#"{"name":"devbox","command":"ssh -t {env} devbox {login-shell}","env":"-o SendEnv={name}","#,
                r#""source":"SSH hosts","remote_sh":"ssh -T devbox sh","tunnel":"ssh -N -D 127.0.0.1:{port} devbox","#,
                r#""forward":"ssh -N -R {remote}:{local} devbox","waypipe":"-c zstd","sound":true,"keep":"there"}"#
            ),
        ),
    ];

    /// Replies as each version that had them sent them, with every field
    /// each had, which an older app or `insulr` must go on reading.
    const RELEASED_REPLIES: [&str; 24] = [
        r#"{"type":"ok"}"#,
        r#"{"type":"taken"}"#,
        r#"{"type":"error","message":"there's no workspace app1","code":"not_found"}"#,
        concat!(
            r#"{"type":"status","workspaces":[{"name":"app1","profile":"work","directory":"/src/app1","#,
            r#""environment":[{"name":"KEY","source":{"kind":"secret"},"default":true,"stored":true}],"#,
            r#""connection":LAUNCH}],"profiles":[{"id":"work","name":"Work"}],"number":1767225600000000}"#
        ),
        r#"{"type":"session","id":"s1"}"#,
        r#"{"type":"secret","value":"hunter2"}"#,
        r#"{"type":"profile","id":"work"}"#,
        concat!(
            r#"{"type":"terminals","terminals":[{"id":"a1","pid":42,"argv":["zsh"],"cwd":"/src/app1","meta":"{}","#,
            r#""size":{"rows":24,"cols":80,"xpixel":800,"ypixel":480},"title":"vim","attached":1,"ended":0,"#,
            r#""created":1700000000,"workspace":"app1","state":{"state":"blocked","waiting_for":"permission","#,
            r#""app":"claude","title":"Run tests?","message":"Allow cargo test?","progress":40,"since":1700000100},"#,
            r#""log":"/tmp/a1.log","leave_running":true,"hidden_input":true,"#,
            r#""bracketed_paste":true,"login":true}]}"#
        ),
        r#"{"type":"attached","pid":42,"created":true}"#,
        concat!(
            r#"{"type":"event","event":{"v":1,"boot":"b1","seq":7,"time":"2026-01-01T00:00:00Z","#,
            r#""kind":"pane.opened","terminal":"a1","workspace":"app1","pane":1}}"#
        ),
        r#"{"type":"hello","version":"0.1.0","requests":["status"]}"#,
        concat!(
            r#"{"type":"screen","revision":3,"text":"$ ls","changed":true,"#,
            r#""size":{"rows":24,"cols":80,"xpixel":0,"ypixel":0},"command":"ls"}"#
        ),
        r#"{"type":"lines","first":10,"lines":["a","b"],"missed":2,"ended":0}"#,
        r#"{"type":"log","path":"/tmp/a1.log"}"#,
        r#"{"type":"copied","copy":{"number":2,"text":"hello","primary":true}}"#,
        r#"{"type":"said","text":"focused","err":true,"code":3,"pass":true}"#,
        r#"{"type":"asked","number":4,"asked":{"Focus":null},"caller":{"host":"desk"},"status":1767225600000000}"#,
        r#"{"type":"windows","revision":3,"windows":{"windows":[]}}"#,
        concat!(
            r#"{"type":"process","pid":42,"argv":["zsh"],"busy":true,"#,
            r#""foreground":{"pid":43,"argv":["vim"],"cwd":"/src/app1"},"cwd":"/src/app1","editor_cwd":"/src/app1/web"}"#
        ),
        concat!(
            r#"{"type":"apps","apps":[{"id":"a1","pid":42,"argv":["gimp"],"meta":"{}","#,
            r#""socket":"/run/user/1000/insulr/apps/a1.sock","wayland":"wayland-a1","protocol":1}]}"#
        ),
        r#"{"type":"said"}"#,
        r#"{"type":"error","message":"insulrd is older","code":"unknown_request"}"#,
        concat!(
            r#"{"type":"hello","version":"0.1.0","requests":["status"],"panicked":{"at":"src/scopes.rs:313:31","#,
            r#""message":"no reactor","report":"/home/a/.local/state/insulr/crashes/insulrd-1-2-0.txt"}}"#
        ),
        concat!(
            r#"{"type":"ran","text":"a b","command":"ls","status":2,"state":{"state":"done","app":"claude","#,
            r#""message":"Fixed it","since":1700000100}}"#
        ),
    ];

    /// `line` with what `SHARED` stands for put in.
    fn whole(line: &str) -> serde_json::Value {
        let line = SHARED.iter().fold(line.to_string(), |line, (name, value)| line.replace(name, value));
        serde_json::from_str(&line).unwrap_or_else(|e| panic!("{line}: {e}"))
    }

    /// Whether everything in `was` is in `is`, as it was: what's read and
    /// written again may have more, the fields added since.
    fn kept(was: &serde_json::Value, is: &serde_json::Value) -> bool {
        use serde_json::Value::{Array, Object};
        match (was, is) {
            (Object(was), Object(is)) => was.iter().all(|(key, was)| is.get(key).is_some_and(|is| kept(was, is))),
            (Array(was), Array(is)) => was.len() == is.len() && was.iter().zip(is).all(|(was, is)| kept(was, is)),
            _ => was == is,
        }
    }

    /// The keys of `value` and of what's in it, as `pane.size.rows`.
    fn keys(value: &serde_json::Value, at: &str, into: &mut BTreeSet<String>) {
        match value {
            serde_json::Value::Object(map) => {
                for (key, value) in map {
                    let key = if at.is_empty() { key.clone() } else { format!("{at}.{key}") };
                    keys(value, &key, into);
                    into.insert(key);
                }
            }
            serde_json::Value::Array(items) => items.iter().for_each(|item| keys(item, &format!("{at}[]"), into)),
            _ => {}
        }
    }

    /// Checks that each of `lines` reads as a `T` and is written again with
    /// everything it had, and that each field `T` writes is in some line of
    /// its kind, by `kind`, so that a new field is pinned too.
    fn still_read<T: serde::de::DeserializeOwned + Serialize>(lines: &[&str], kind: &str) {
        let mut pinned: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
        let mut written = Vec::new();
        for line in lines {
            let was = whole(line);
            let read: T = serde_json::from_value(was.clone()).unwrap_or_else(|e| panic!("{line}: {e}"));
            let is = serde_json::to_value(&read).unwrap();
            assert!(kept(&was, &is), "{line} is written again as {is}, without all it had");
            let of = was[kind].as_str().unwrap().to_string();
            keys(&was, "", pinned.entry(of.clone()).or_default());
            written.push((of, is));
        }
        for (of, is) in written {
            let mut has = BTreeSet::new();
            keys(&is, "", &mut has);
            let missing: Vec<&String> = has.difference(&pinned[&of]).collect();
            assert!(missing.is_empty(), "{of} has fields no released line pins: {missing:?}");
        }
    }

    #[test]
    fn released_requests_are_still_read() {
        still_read::<Request>(&RELEASED, "op");
        // one line for each request insulrd knows
        let ops: Vec<String> = RELEASED.iter().map(|line| whole(line)["op"].as_str().unwrap().to_string()).collect();
        assert_eq!(ops, REQUESTS);
        // `Asking` has it beside each
        assert!(RELEASED.iter().all(|line| whole(line).get("token").is_none()));
    }

    #[test]
    fn released_replies_are_still_read() {
        still_read::<Reply>(&RELEASED_REPLIES, "type");
    }

    #[test]
    fn an_insulrd_lacks_the_requests_it_doesnt_list() {
        let all: Vec<String> = REQUESTS.iter().map(|op| op.to_string()).collect();
        assert!(unknown_to(&all).is_empty());
        assert_eq!(unknown_to(&all[..all.len() - 1]), [REQUESTS[REQUESTS.len() - 1]]);
    }

    #[test]
    fn refusals_carry_a_code() {
        let reply = Reply::Error { message: "there's no workspace app1".into(), code: code::NOT_FOUND.into() };
        let line = serde_json::to_string(&reply).unwrap();
        assert_eq!(line, r#"{"type":"error","message":"there's no workspace app1","code":"not_found"}"#);
        let too_old = Refused::read(code::UNKNOWN_REQUEST.into(), "bad request".into());
        assert_eq!(too_old.message, TOO_OLD);
        let e = anyhow::Error::from(Refused::new(code::EXISTS, "taken")).context("creating app1");
        assert_eq!(Refused::code_of(&e), Some(code::EXISTS));
        assert_eq!(Refused::code_of(&anyhow::anyhow!("other")), None);
        let mut codes = code::ALL.to_vec();
        codes.dedup();
        assert_eq!(codes.len(), code::ALL.len());
    }

    #[test]
    fn what_the_window_says_is_lines_of_json() {
        let said = Said { text: "a1\n".into(), ..Said::default() };
        assert_eq!(serde_json::to_string(&Reply::Said(said.clone())).unwrap(), r#"{"type":"said","text":"a1\n"}"#);
        let done = Said { code: Some(0), ..Said::default() };
        assert_eq!(serde_json::to_string(&Reply::Said(done)).unwrap(), r#"{"type":"said","code":0}"#);
        let answered =
            Answered { number: 7, said: Said { text: "no".into(), err: true, code: Some(1), ..Said::default() } };
        let line = serde_json::to_string(&answered).unwrap();
        assert_eq!(line, r#"{"number":7,"text":"no","err":true,"code":1}"#);
        assert_eq!(serde_json::from_str::<Answered>(&line).unwrap(), answered);
        assert_eq!(serde_json::from_str::<Answered>(r#"{"number":7}"#).unwrap().said, Said::default());
        // a window that passes it to the next says so
        let passed = Answered { number: 7, said: Said { pass: true, ..Said::default() } };
        let line = serde_json::to_string(&passed).unwrap();
        assert_eq!(line, r#"{"number":7,"pass":true}"#);
        assert!(serde_json::from_str::<Answered>(&line).unwrap().said.pass);
        // what's asked goes on as it came, fields insulrd doesn't know
        // included
        let line = r#"{"type":"asked","number":1,"asked":{"Later":3},"caller":{"host":"desk","new":true}}"#;
        let Ok(Reply::Asked { caller, .. }) = serde_json::from_str::<Reply>(line) else { panic!("{line}") };
        assert_eq!(caller["new"], true);
        // and what's said back too
        let line = r#"{"number":7,"text":"no","shown":"desk"}"#;
        let Answered { said, .. } = serde_json::from_str(line).unwrap();
        let sent = serde_json::to_string(&Reply::Said(said)).unwrap();
        assert_eq!(sent, r#"{"type":"said","text":"no","shown":"desk"}"#);
        let Ok(Reply::Said(said)) = serde_json::from_str::<Reply>(&sent) else { panic!("{sent}") };
        assert_eq!(said.rest["shown"], "desk");
    }

    #[test]
    fn subscribing_asks_for_the_status_or_for_events() {
        assert_eq!(serde_json::to_string(&Request::Subscribe { events: None }).unwrap(), r#"{"op":"subscribe"}"#);
        assert!(matches!(serde_json::from_str(r#"{"op":"subscribe"}"#), Ok(Request::Subscribe { events: None })));
        let follow =
            Follow { kinds: vec!["terminal.exited".into()], after: "6f1c:412".parse().ok(), ..Follow::default() };
        let line = serde_json::to_string(&Request::Subscribe { events: Some(follow.clone()) }).unwrap();
        assert!(
            matches!(serde_json::from_str(&line), Ok(Request::Subscribe { events: Some(asked) }) if asked == follow)
        );
        let event = r#"{"type":"event","event":{"v":1,"boot":"6f1c","seq":1,"time":"t","kind":"terminal.bell","terminal":"a1"}}"#;
        let Ok(Reply::Event { event: read }) = serde_json::from_str::<Reply>(event) else { panic!("not an event") };
        assert_eq!(serde_json::to_string(&Reply::Event { event: read }).unwrap(), event);
    }

    /// A client of an insulrd that has sent `lines` and nothing more, with
    /// that insulrd's end of the connection, which takes what it sends.
    fn sent(lines: &[&str]) -> (Client, UnixStream) {
        let (mut insulrd, app) = UnixStream::pair().unwrap();
        for line in lines {
            writeln!(insulrd, "{line}").unwrap();
        }
        insulrd.shutdown(std::net::Shutdown::Write).unwrap();
        sent_by((app, insulrd))
    }

    /// A client of the insulrd at the other end of a pair of sockets.
    fn sent_by((app, insulrd): (UnixStream, UnixStream)) -> (Client, UnixStream) {
        let reader = BufReader::new(app.try_clone().unwrap());
        (Client { reader, writer: app, at: None, token: None }, insulrd)
    }

    /// Asks a window that says each of `lines` after waiting that many
    /// milliseconds, giving up on it after 400 of silence.
    fn asked_of(lines: &[(u64, &str)], wait_ms: u64, within: Option<Duration>) -> Result<u8> {
        let (client, mut insulrd) = sent_by(UnixStream::pair().unwrap());
        let ask = Request::Ask { app: "a".into(), asked: "Activate".into(), caller: "".into(), wait_ms };
        std::thread::scope(|scope| {
            // Its end closes once this has its answer.
            let asking = scope.spawn(move || client.ask_with(&ask, within, Duration::from_millis(400), |_| {}));
            for (after, line) in lines {
                std::thread::sleep(Duration::from_millis(*after));
                let _ = writeln!(insulrd, "{line}");
            }
            asking.join().unwrap()
        })
    }

    #[test]
    fn a_window_that_says_nothing_is_given_up_on() {
        let alive = (50, r#"{"type":"said"}"#);
        let done = (50, r#"{"type":"said","code":7}"#);
        // however long it takes, while it says it's there
        assert_eq!(asked_of(&[&[alive; 12][..], &[done]].concat(), 0, None).unwrap(), 7);
        // from the start, or once it has taken it up
        let gave_up = |e: anyhow::Error| e.downcast::<NoAnswer>().unwrap();
        assert_eq!(gave_up(asked_of(&[], 0, None).unwrap_err()), NoAnswer::Silent);
        assert_eq!(gave_up(asked_of(&[alive, alive], 0, None).unwrap_err()), NoAnswer::Silent);
        // but not while insulrd waits for one to open
        assert_eq!(asked_of(&[(600, done.1)], 1000, None).unwrap(), 7);
        // a limit on the whole is one, whatever it says
        let e = asked_of(&[alive; 8], 0, Some(Duration::from_millis(200))).unwrap_err();
        assert!(NoAnswer::is_behind(&e.context("finding a pane")));
    }

    #[test]
    fn a_connections_first_request_has_the_token_beside_it() {
        let (mut client, insulrd) = sent(&[r#"{"type":"ok"}"#, r#"{"type":"ok"}"#, r#"{"type":"ok"}"#]);
        client.token = Some("5ec4e7".into());
        let seen = Request::Seen { id: "a1".into() };
        for request in [&seen, &seen, &Request::Status] {
            client.call(request).unwrap();
        }
        drop(client);
        let lines: Vec<String> = BufReader::new(insulrd).lines().map(Result::unwrap).collect();
        assert_eq!(
            lines,
            [r#"{"op":"seen","id":"a1","token":"5ec4e7"}"#, r#"{"op":"seen","id":"a1"}"#, r#"{"op":"status"}"#]
        );
        assert!(matches!(serde_json::from_str(&lines[0]), Ok(Request::Seen { id }) if id == "a1"));
        assert_eq!(token_beside(&lines[0]).as_deref(), Some("5ec4e7"));
        assert_eq!(token_beside(&lines[1]), None);
        // beside a request with no fields of its own too
        let status = serde_json::to_string(&Asking { request: &Request::Status, token: Some("5ec4e7".into()) });
        assert!(matches!(serde_json::from_str(&status.unwrap()), Ok(Request::Status)));
    }

    // As ssh does with a host's socket when no insulrd is at the other end.
    #[test]
    fn connections_that_all_close_are_given_up_on() {
        let path = std::env::temp_dir().join(format!("insulr-closes-test-{}.sock", std::process::id()));
        let _ = std::fs::remove_file(&path);
        let listener = std::os::unix::net::UnixListener::bind(&path).unwrap();
        std::thread::spawn(move || {
            for asking in listener.incoming() {
                let _ = BufReader::new(asking.unwrap()).read_line(&mut String::new());
            }
        });
        let e = Client::connect_at(&path).unwrap().call(&Request::Status).unwrap_err();
        assert!(e.is::<ClosedEarly>(), "{e:#}");
        std::fs::remove_file(&path).unwrap();
    }

    // An insulrd that never ends its line, as another machine's might not,
    // is read no further than the longest there is, whatever was asked.
    #[test]
    fn a_line_that_is_too_long_is_refused_and_closes_the_connection() {
        let endless = |read: fn(Client) -> anyhow::Error| {
            let (client, mut insulrd) = sent_by(UnixStream::pair().unwrap());
            let sending = std::thread::spawn(move || {
                let mut sent = 0;
                while insulrd.write_all(&[b' '; 1 << 20]).is_ok() {
                    sent += 1 << 20;
                }
                sent
            });
            let refused = read(client);
            assert!(refused.to_string().contains("too long to read"), "{refused:#}");
            let sent: u64 = sending.join().unwrap();
            assert!((LONGEST_REPLY..LONGEST_REPLY + (8 << 20)).contains(&sent), "{sent}");
        };
        endless(|mut client| client.recv().unwrap_err());
        endless(|client| Written { reader: client.reader }.wait().unwrap_err());
        endless(|client| Events { reader: client.reader, line: Vec::new() }.wait().unwrap_err());
        endless(|client| client.ask(&Request::Hello, None, |_| {}).unwrap_err());
    }

    #[test]
    fn an_event_that_comes_in_parts_is_read_whole() {
        let (client, mut insulrd) = sent_by(UnixStream::pair().unwrap());
        let mut events = client.events(Follow { follow: true, ..Follow::default() }).unwrap();
        events.wait_at_most(Some(Duration::from_millis(20))).unwrap();
        let event =
            r#"{"type":"event","event":{"v":1,"boot":"b","seq":7,"time":"t","kind":"terminal.title","title":"é"}}"#;
        // The first part ends inside a character.
        let (first, rest) = event.as_bytes().split_at(event.find('é').unwrap() + 1);
        insulrd.write_all(first).unwrap();
        for _ in 0..2 {
            assert!(matches!(events.wait().unwrap(), Next::TimedOut));
        }
        insulrd.write_all(rest).unwrap();
        assert!(matches!(events.wait().unwrap(), Next::TimedOut));
        insulrd.write_all(b"\n").unwrap();
        let Next::Event(event) = events.wait().unwrap() else { panic!() };
        assert_eq!((event.seq, &event.fields["title"]), (7, &"é".into()));
        // One cut off for good is no event. What another test starts can
        // hold the connection open for a moment.
        events.wait_at_most(None).unwrap();
        insulrd.write_all(first).unwrap();
        drop(insulrd);
        assert!(matches!(events.wait().unwrap(), Next::Closed));
    }

    /// A reply of a type only a newer insulrd sends.
    const NEWER: &str = r#"{"type":"weather","sky":"blue","wind":[3,4]}"#;

    #[test]
    fn a_connection_that_carries_replies_passes_over_those_of_a_newer_type() {
        assert!(matches!(serde_json::from_str(NEWER), Ok(Reply::Unknown)));
        // which insulrd can't send
        assert!(serde_json::to_string(&Reply::Unknown).is_err());

        let event = r#"{"type":"event","event":{"v":1,"boot":"6f1c","seq":1,"time":"t","kind":"terminal.bell"}}"#;
        let (client, _insulrd) = sent(&[NEWER, event, NEWER]);
        let mut events = Events { reader: client.reader, line: Vec::new() };
        assert!(matches!(events.wait(), Ok(Next::Event(event)) if event.kind == "terminal.bell"));
        assert!(matches!(events.wait(), Ok(Next::Closed)));

        let (client, _insulrd) = sent(&[NEWER, r#"{"type":"lines","first":1,"lines":["a"]}"#]);
        let mut written = Written { reader: client.reader };
        let lines = Lines { first: 1, lines: vec!["a".into()], missed: 0, ended: None };
        assert_eq!(written.wait().unwrap(), Some(lines));
        assert_eq!(written.wait().unwrap(), None);

        let (client, _insulrd) = sent(&[NEWER, r#"{"type":"windows","revision":2,"windows":{}}"#]);
        let mut windows = client.watch_windows("dev.insulr.Insulr").unwrap();
        assert_eq!(windows.next().unwrap().unwrap().0, 2);

        let (client, _insulrd) = sent(&[NEWER, r#"{"type":"status","workspaces":[],"profiles":[]}"#]);
        let mut statuses = client.subscribe().unwrap();
        assert!(matches!(statuses.next(), Some(Ok(Reply::Status(_)))));

        let (client, _insulrd) = sent(&[r#"{"type":"said"}"#, NEWER, r#"{"type":"said","code":3}"#]);
        let asked = Request::Ask {
            app: "dev.insulr.Insulr".into(),
            asked: serde_json::Value::Null,
            caller: serde_json::Value::Null,
            wait_ms: 0,
        };
        assert_eq!(client.ask(&asked, None, |_| {}).unwrap(), 3);
    }

    #[test]
    fn a_single_reply_of_a_newer_type_says_insulrd_is_newer() {
        let (mut client, _insulrd) = sent(&[NEWER]);
        let e = client.call(&Request::Hello).unwrap_err();
        assert_eq!(format!("{e:#}"), TOO_NEW);
        assert!(e.is::<NewerReply>());
        // of another machine's, Insulr here is upgraded
        let there = said_of_host(&e.context("listing terminals"), "devbox", "me@devbox");
        assert!(there.starts_with("listing terminals: the insulrd of devbox is newer than this Insulr"), "{there}");
        assert!(there.ends_with("upgrade Insulr here to match it"), "{there}");
    }

    #[test]
    fn an_insulrd_that_isnt_running_is_told_from_one_that_cant_be_reached() {
        let connect = |path: &std::path::Path| Client::connect_at(path).err().unwrap();
        let dir = std::env::temp_dir().join(format!("insulr-connect-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let socket = dir.join("daemon.sock");
        let none = connect(&socket);
        assert_eq!(NotRunning::of(&none), Some(&NotRunning { at: socket.clone() }));
        assert_eq!(format!("{none:#}"), format!("no insulrd answers at {}", socket.display()));
        // one that went without taking its socket with it
        drop(std::os::unix::net::UnixListener::bind(&socket).unwrap());
        assert!(NotRunning::of(&connect(&socket).context("asking")).is_some());
        std::fs::remove_file(&socket).unwrap();
        std::fs::remove_dir(&dir).unwrap();
        // a path too long for a socket
        let other = connect(&dir.join("a".repeat(200)));
        assert!(NotRunning::of(&other).is_none());
        assert!(format!("{other:#}").starts_with("connecting to insulrd at "), "{other:#}");
        // the one of this machine is called what it is
        let own = NotRunning { at: paths::own_daemon_socket() };
        assert!(own.is_own() && own.to_string().starts_with("insulrd, Insulr's daemon, isn't running"), "{own}");
    }

    /// A request refused as one it can't read by an insulrd that says it's
    /// older is said to be for want of a newer insulrd; by one of this
    /// version or newer, it's the mistake it says it is.
    #[test]
    fn a_request_an_older_insulrd_cant_read_says_so() {
        let refusal = r#"{"type":"error","message":"bad request: unknown variant `vault`","code":"bad_request"}"#;
        for (theirs, older) in
            [("0.0.1", true), ("0.0.1-rc.1", true), (env!("CARGO_PKG_VERSION"), false), ("99.0.0", false)]
        {
            let hello = format!(r#"{{"type":"hello","version":"{theirs}","requests":[]}}"#);
            let (mut client, _insulrd) = sent(&[refusal, &hello]);
            let e = client.call(&Request::Status).unwrap_err();
            let refused = e.downcast_ref::<Refused>().unwrap();
            match older {
                true => {
                    assert_eq!(refused.code, code::UNKNOWN_REQUEST);
                    assert!(refused.message.starts_with(&format!("insulrd {theirs} is older than this Insulr")));
                    assert!(refused.message.contains("(bad request: unknown variant `vault`)"), "{}", refused.message);
                }
                false => assert_eq!(*refused, Refused::new(code::BAD_REQUEST, "bad request: unknown variant `vault`")),
            }
        }
        // one that closed the connection as it refused, and can't be asked
        let (mut client, _insulrd) = sent(&[refusal]);
        let e = client.call(&Request::Status).unwrap_err();
        assert_eq!(Refused::code_of(&e), Some(code::BAD_REQUEST));
    }

    #[test]
    fn a_reply_that_cant_be_read_is_told_apart_from_a_connection_that_failed() {
        let (mut client, _insulrd) = sent(&[r#"{"type":"hello","version":1}"#]);
        let e = client.call(&Request::Hello).unwrap_err();
        assert!(unreadable_reply(&e), "{e:#}");
        assert!(format!("{e:#}").starts_with("reading insulrd's reply: "), "{e:#}");
        let e = client.call(&Request::Hello).unwrap_err();
        assert!(!unreadable_reply(&e), "{e:#}");
    }

    #[test]
    fn a_workspace_this_build_cant_read_leaves_the_others() {
        let line = concat!(
            r#"{"type":"status","workspaces":["#,
            r#"{"name":"app1","profile":"default"},"#,
            r#"{"name":"work/app2","profile":"work","environment":"#,
            r#"[{"name":"TOKEN","source":{"kind":"vault","path":"kv/token"},"default":true,"stored":false}]},"#,
            r#"{"name":"app3","profile":"default","connection":{"name":"box","command":"ssh box","keep":"far"}},"#,
            r#"{"profile":"default","directory":7},"#,
            r#"{"name":"app4","profile":"default","shared":true},"#,
            r#"{"name":"app5","profile":"default","connection":{"name":"box","command":"ssh box","relay":"far"}},"#,
            r#"{"name":"app6","profile":"default","environment":"#,
            r#"[{"name":"TOKEN","source":{"kind":"secret"},"default":true,"stored":false,"expires":7}]}"#,
            r#"],"profiles":[{"id":"default","name":"Default"},{"id":"work","name":"Work"}]}"#
        );
        let Ok(Reply::Status(status)) = serde_json::from_str::<Reply>(line) else { panic!("{line}") };
        let read: Vec<&str> = status.workspaces.iter().map(|w| w.name.as_str()).collect();
        assert_eq!(read, ["app1", "app4"]);
        assert_eq!(status.unreadable, ["work/app2", "app3", "app5", "app6"]);
        assert_eq!(status.profiles.len(), 2);
        // each with why, for what says it can't be read
        assert!(status.why_unreadable["work/app2"].starts_with("environment[0]: unknown variant `vault`"));
        assert!(status.why_unreadable["app3"].starts_with("connection.keep: unknown variant `far`"));
        let said = status.unreadable_said("app3").unwrap();
        assert!(said.starts_with("insulrd is newer than this Insulr"), "{said}");
        assert!(said.contains("can't read workspace app3 (connection.keep: unknown variant `far`"), "{said}");
        assert_eq!(status.unreadable_said("app1"), None);
    }

    #[test]
    fn the_status_is_sent_as_it_was() {
        let status = Status {
            workspaces: vec![WorkspaceStatus {
                name: "app1".into(),
                profile: "default".into(),
                directory: Some("/src/app1".into()),
                environment: vec![EnvStatus {
                    def: EnvVar { name: "KEY".into(), source: crate::config::EnvSource::Secret, default: true },
                    stored: false,
                }],
                connection: None,
            }],
            profiles: vec![ProfileStatus { id: "default".into(), name: "Default".into() }],
            number: 7,
            unreadable: vec!["app2".into()],
            why_unreadable: [("app2".to_string(), "connection: it's from the future".to_string())].into(),
        };
        let line = serde_json::to_string(&Reply::Status(Box::new(status.clone()))).unwrap();
        assert_eq!(
            line,
            concat!(
                r#"{"type":"status","workspaces":[{"name":"app1","profile":"default","directory":"/src/app1","#,
                r#""environment":[{"name":"KEY","source":{"kind":"secret"},"default":true,"stored":false}]}],"#,
                r#""profiles":[{"id":"default","name":"Default"}],"number":7}"#
            )
        );
        let Ok(Reply::Status(read)) = serde_json::from_str::<Reply>(&line) else { panic!("{line}") };
        assert_eq!(*read, Status { unreadable: Vec::new(), why_unreadable: Default::default(), ..status });
    }

    #[test]
    fn versions_compare_by_their_numbers() {
        use std::cmp::Ordering::{Equal, Greater, Less};
        assert_eq!(compare_versions("0.10.0", "0.9.2"), Greater);
        assert_eq!(compare_versions("0.1.0", "0.1.1"), Less);
        assert_eq!(compare_versions("1.2", "1.2.0"), Equal);
        assert_eq!(compare_versions("2.0.0", "1.99.99"), Greater);
    }

    #[test]
    fn versions_rank_as_semver_has_them() {
        use std::cmp::Ordering::{Equal, Greater, Less};
        // a pre-release comes before its release, and after the one before
        assert_eq!(compare_versions("1.0.0-rc.1", "1.0.0"), Less);
        assert_eq!(compare_versions("0.2.0-beta.1", "0.2.0"), Less);
        assert_eq!(compare_versions("0.2.0-beta.1", "0.1.9"), Greater);
        assert_eq!(compare_versions("1.0.0", "1.0.0-rc.1"), Greater);
        // semver's own order
        let ranked = [
            "1.0.0-alpha",
            "1.0.0-alpha.1",
            "1.0.0-alpha.beta",
            "1.0.0-beta",
            "1.0.0-beta.2",
            "1.0.0-beta.11",
            "1.0.0-rc.1",
            "1.0.0",
            "1.0.1-0",
            "1.0.1",
        ];
        for (n, a) in ranked.iter().enumerate() {
            for (m, b) in ranked.iter().enumerate() {
                assert_eq!(compare_versions(a, b), n.cmp(&m), "{a} against {b}");
            }
        }
        // build metadata is passed over
        assert_eq!(compare_versions("1.0.0+build.5", "1.0.0"), Equal);
        assert_eq!(compare_versions("1.0.0-rc.1+build.5", "1.0.0-rc.1+build.6"), Equal);
        assert_eq!(compare_versions("1.0.0+build.5", "1.0.0-rc.1"), Greater);
        // a number with more digits than fit is still a number
        assert_eq!(compare_versions("1.0.0-99999999999999999999999999999999999999999", "1.0.0-2"), Greater);
        assert_eq!(compare_versions("1.0.0-1", "1.0.0-a"), Less);
    }
}
