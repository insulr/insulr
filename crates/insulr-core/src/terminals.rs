//! Terminals insulrd keeps running: what the control API says of them, and
//! the frames a connection attached to one carries.
//!
//! After [`crate::api::Reply::Attached`] the connection stops carrying
//! lines of JSON. Each frame is one byte of kind, the payload's length as
//! four little-endian bytes, and the payload.

use std::io::{self, Read};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

/// From the client: bytes typed into the terminal.
pub const INPUT: u8 = 0;
/// From the client: the terminal's new size, as [`Size::to_bytes`] gives
/// it.
pub const RESIZE: u8 = 1;
/// From insulrd: bytes the terminal's program wrote.
pub const OUTPUT: u8 = 0;
/// From insulrd: the program ended, with its wait status as four
/// little-endian bytes. Nothing follows it.
pub const EXIT: u8 = 1;
/// From insulrd, to a connection that asked for it as it attached: who
/// has the terminal's size, as [`Sizing`] says in JSON. It comes once the
/// connection is attached and whenever another takes the size.
pub const SIZED: u8 = 2;

/// The termprop `insulr terminal attach --in-pane` tells its pane with what a
/// [`SIZED`] frame said: empty while the pane has the terminal's size,
/// else the connection's number, a space, and who has it.
pub const SIZED_TERMPROP: &str = "vte.ext.insulr.sized";

/// What a [`SIZED`] frame says.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Sizing {
    /// The connection it's sent to, by the number
    /// [`crate::api::Request::TakeSize`] takes.
    pub you: u64,
    /// Who has the size, when another connection does: what it said it
    /// is as it attached.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub by: Option<String>,
}

/// No frame is longer, so a bad length can't ask for all of memory.
pub const MAX_FRAME: usize = 1 << 20;

/// A terminal's size in characters, and in pixels where that's known:
/// programs that draw images size them by it.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Size {
    pub rows: u16,
    pub cols: u16,
    #[serde(default)]
    pub xpixel: u16,
    #[serde(default)]
    pub ypixel: u16,
}

impl Size {
    /// Each of the four as two little-endian bytes.
    pub fn to_bytes(self) -> [u8; 8] {
        let mut bytes = [0u8; 8];
        for (i, n) in [self.rows, self.cols, self.xpixel, self.ypixel].into_iter().enumerate() {
            bytes[i * 2..i * 2 + 2].copy_from_slice(&n.to_le_bytes());
        }
        bytes
    }

    pub fn from_bytes(bytes: &[u8]) -> Option<Size> {
        let bytes: [u8; 8] = bytes.try_into().ok()?;
        let n = |i: usize| u16::from_le_bytes([bytes[i * 2], bytes[i * 2 + 1]]);
        Some(Size { rows: n(0), cols: n(1), xpixel: n(2), ypixel: n(3) })
    }
}

/// What insulrd says of a terminal it keeps.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Info {
    pub id: String,
    /// The process insulrd started in it, which leads the terminal's
    /// session.
    pub pid: i32,
    pub argv: Vec<String>,
    #[serde(default)]
    pub cwd: Option<PathBuf>,
    /// What whoever opened it said of it, as given.
    #[serde(default)]
    pub meta: String,
    pub size: Size,
    /// The title its program set last.
    #[serde(default)]
    pub title: String,
    /// How many connections are attached to it.
    #[serde(default)]
    pub attached: usize,
    /// The wait status its program ended with, while insulrd keeps what it
    /// printed for someone to read: one that failed with nobody attached.
    #[serde(default)]
    pub ended: Option<i32>,
    /// When it was opened, in seconds since 1970.
    #[serde(default)]
    pub created: u64,
    /// The workspace it was opened in, if any.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workspace: Option<String>,
    /// What an agent running in it last said it's doing.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub state: Option<crate::agents::AgentState>,
    /// The file its output is appended to, while it's logged.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub log: Option<PathBuf>,
    /// Closing it leaves running what outlives the hang-up, as [`Open`]
    /// said.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub leave_running: bool,
    /// The program in its foreground reads a line without showing what's
    /// typed, as a password prompt does, and has for a moment.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub hidden_input: bool,
    /// The program in it asked for what's pasted to come bracketed (mode
    /// 2004), so it reads a paste as one and runs none of its lines as
    /// they arrive.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub bracketed_paste: bool,
    /// It was started as a login on insulrd's machine, with an environment
    /// insulrd made, as [`Open::login`] asks: one opened from another
    /// machine, through a link (see `crate::hosts`).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub login: bool,
}

/// What a terminal's program copied with OSC 52.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Copy {
    /// Counts its copies, from 1.
    pub number: u64,
    pub text: String,
    /// For the primary selection, which a middle click pastes, rather than
    /// the clipboard.
    #[serde(default)]
    pub primary: bool,
}

/// The termprop insulrd adds to a terminal's output right after its
/// program copies something with OSC 52, as `OSC 666 ; <name>=<number>
/// ST`: the copy's number, which [`crate::api::Request::Copied`] gets the
/// text of. The text isn't in the output, as a termprop's length is
/// limited.
pub const COPIED_TERMPROP: &str = "vte.ext.insulr.copied";

/// The termprop insulrd adds to a terminal's output as its program goes to
/// the alternate screen, where full-screen programs draw, and resets as it
/// leaves: VTE doesn't say which of its screens it shows.
pub const ALTERNATE_TERMPROP: &str = "vte.ext.insulr.alternate";

/// The `OSC 666` that sets [`ALTERNATE_TERMPROP`], or resets it.
pub fn alternate_termprop(on: bool) -> String {
    format!("\x1b]666;{ALTERNATE_TERMPROP}{}\x1b\\", if on { "=1" } else { "" })
}

/// Where logged terminals' output goes unless a file is given.
pub fn logs_dir() -> PathBuf {
    crate::paths::state_dir().join("logs")
}

/// What runs in a terminal now, as its insulrd sees it.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Process {
    /// The process insulrd started in it.
    pub pid: i32,
    /// Its command line now, which isn't the one it was started with once
    /// it has run another program in its place.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub argv: Vec<String>,
    /// Whether something else is in its foreground: a program that shell
    /// runs.
    #[serde(default)]
    pub busy: bool,
    /// The program in its foreground, while that's another: the process
    /// that leads the terminal's foreground group.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub foreground: Option<Running>,
    /// The directory the process insulrd started is in.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cwd: Option<PathBuf>,
    /// The directory of the last process down from it that has its name,
    /// which is where an editor is when the process it's started as shows
    /// what a child of the same name edits.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub editor_cwd: Option<PathBuf>,
}

impl Process {
    /// The name of what has the terminal while that isn't the process
    /// insulrd started: its program's, without its directory, and empty
    /// when it can't be read.
    pub fn busy_with(&self) -> Option<String> {
        if !self.busy {
            return None;
        }
        Some(self.foreground.as_ref().and_then(Running::name).unwrap_or_default())
    }

    /// The name the process insulrd started has now, without its
    /// directory.
    pub fn name(&self) -> Option<String> {
        program_name(&self.argv)
    }

    /// The name of the program that runs in the terminal, empty when it
    /// can't be read: what `busy_with` says, else the process insulrd
    /// started, unless that's a shell (see `is_shell`).
    pub fn running(&self) -> Option<String> {
        self.busy_with().or_else(|| (!is_shell(&self.argv)).then(|| self.name().unwrap_or_default()))
    }
}

impl Running {
    /// The program's name, without its directory.
    pub fn name(&self) -> Option<String> {
        program_name(&self.argv)
    }
}

/// The shells there are, by the names they run by.
pub const SHELLS: [&str; 12] =
    ["sh", "bash", "zsh", "fish", "dash", "ksh", "mksh", "tcsh", "csh", "nu", "xonsh", "elvish"];

/// Whether `argv` is a shell that takes its commands from the terminal. One
/// given a command or a script to run is the program that is.
pub fn is_shell(argv: &[String]) -> bool {
    // A login shell can be named with a dash before.
    let named = program_name(argv).is_some_and(|name| SHELLS.contains(&name.trim_start_matches('-')));
    if !named {
        return false;
    }
    let mut args = argv[1..].iter();
    while let Some(arg) = args.next() {
        match arg.as_str() {
            // Its value isn't a script.
            "-o" | "+o" | "-O" | "+O" | "-C" | "--rcfile" | "--init-file" | "--init-command" | "--config"
            | "--env-config" => {
                args.next();
            }
            "--command" | "--commands" => return false,
            long if long.starts_with("--") => {
                if long.starts_with("--command=") || long.starts_with("--commands=") {
                    return false;
                }
            }
            short if short.starts_with('-') || short.starts_with('+') => {
                if short.contains('c') {
                    return false;
                }
            }
            _ => return false,
        }
    }
    true
}

/// The name of the program with command line `argv`, without its
/// directory.
pub fn program_name(argv: &[String]) -> Option<String> {
    let first = argv.first().filter(|word| !word.is_empty())?;
    Some(first.rsplit('/').next().unwrap_or(first).to_string())
}

/// A program running in a terminal.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Running {
    pub pid: i32,
    /// Its command line.
    pub argv: Vec<String>,
    /// The directory it's in.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cwd: Option<PathBuf>,
}

/// What to run in a terminal that isn't there yet.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Open {
    /// The command to run. With [`Open::login`] it may be empty, for your
    /// shell there.
    #[serde(default)]
    pub argv: Vec<String>,
    /// Where it starts; your home folder when that's missing or gone.
    #[serde(default)]
    pub cwd: Option<PathBuf>,
    /// Its whole environment: insulrd's own isn't the desktop's. With
    /// [`Open::login`], what to add to the one insulrd makes.
    #[serde(default)]
    pub env: Vec<(String, String)>,
    #[serde(default)]
    pub meta: String,
    /// How many lines insulrd keeps of what has scrolled out of view;
    /// `None` leaves it to insulrd.
    #[serde(default)]
    pub history: Option<usize>,
    /// The workspace it's opened in, by its key, which its events then
    /// name.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workspace: Option<String>,
    /// Closing it leaves running what outlives the hang-up: programs that
    /// ignore it, such as `nohup` jobs, and those that left its session.
    /// Otherwise insulrd ends them a moment after it hangs up.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub leave_running: bool,
    /// Starts it as a login on insulrd's machine, which the opener isn't
    /// on: insulrd makes the environment from its own and the account's,
    /// `env` adds to it (see [`LOGIN_ENV`] for what an opener sends), the
    /// directory is your home there unless `cwd` is one that machine has,
    /// and no command runs your shell there as a login shell.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub login: bool,
    /// With `login`, the variables it takes from the environment of the
    /// login the newest link came in on (see
    /// [`crate::api::Request::Link`]): each a variable's name, or the start
    /// of some when it ends in `*`. They come before `env`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub take: Vec<String>,
}

/// The variable that holds a terminal's token, beside `INSULR_TERMINAL`: a
/// secret only what runs in the terminal has been given, which tells insulrd
/// that a request comes from there. The socket of the insulrd that made it
/// is with it, since that's the only one it's for (see [`token_for`]).
pub const TOKEN_VAR: &str = "INSULR_TERMINAL_TOKEN";

/// A new token.
pub fn new_token() -> io::Result<String> {
    let mut bytes = [0u8; 32];
    std::fs::File::open("/dev/urandom")?.read_exact(&mut bytes)?;
    Ok(bytes.iter().map(|b| format!("{b:02x}")).collect())
}

/// What [`TOKEN_VAR`] holds in a terminal of the insulrd at `socket`.
pub fn token_value(token: &str, socket: &Path) -> String {
    format!("{token}@{}", socket.display())
}

/// The token of the terminal this process was started in, for a connection
/// to the insulrd at `socket`: none for another than the one that made it,
/// on another machine, say, which it would tell a secret of this one.
pub fn token_for(socket: &Path) -> Option<String> {
    token_in(&std::env::var(TOKEN_VAR).ok()?, socket)
}

fn token_in(value: &str, socket: &Path) -> Option<String> {
    let (token, made_by) = value.split_once('@')?;
    (!token.is_empty() && Path::new(made_by) == socket).then(|| token.to_string())
}

/// This process's environment, as it's sent to an insulrd: without
/// [`TOKEN_VAR`], which is for the terminal this runs in alone, and
/// [`crate::sharing::VAR`], for the terminal that shows it, and without what
/// isn't UTF-8.
pub fn sent_env() -> impl Iterator<Item = (String, String)> {
    std::env::vars_os()
        .filter(|(name, _)| name != TOKEN_VAR && name != crate::sharing::VAR)
        .filter_map(|(name, value)| Some((name.into_string().ok()?, value.into_string().ok()?)))
}

/// The variables an opener sends with [`Open::login`], of all it has: what
/// describes the terminal showing it and the language it's read in, which
/// insulrd leaves out when its machine hasn't got that language. Names
/// ending in `*` stand for every variable that starts so. `INSULR_SOCKET`
/// and `INSULR_HOST` name things of the opener's machine, and stay there, as
/// do the opener's terminal and its token.
pub const LOGIN_ENV: [&str; 5] = ["TERM", "COLORTERM", "LANG", "LC_*", "INSULR_*"];

/// Whether the variable `name` is one of `named`: equal to one of them, or
/// starting with one that ends in `*`, without the `*`.
pub fn names_variable(named: &[impl AsRef<str>], name: &str) -> bool {
    named.iter().any(|pattern| match pattern.as_ref().strip_suffix('*') {
        Some(start) => name.starts_with(start),
        None => pattern.as_ref() == name,
    })
}

/// What of `env` an opener sends with [`Open::login`] (see [`LOGIN_ENV`]).
pub fn login_env(env: impl IntoIterator<Item = (String, String)>) -> Vec<(String, String)> {
    let stays = [crate::paths::SOCKET_VAR, crate::hosts::HOST_VAR, "INSULR_TERMINAL", TOKEN_VAR];
    env.into_iter().filter(|(name, _)| names_variable(&LOGIN_ENV, name) && !stays.contains(&name.as_str())).collect()
}

/// What was chosen in a terminal other than the built-in one showing a
/// connection pane's connection, once that had failed: `insulr terminal attach
/// --connection` asks, and writes the answer down for the pane, since the
/// terminal exits as it likes whatever its program did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Choice {
    /// Enter: connect again.
    Again,
    /// Escape: pick another connection.
    Back,
}

impl Choice {
    fn name(self) -> &'static str {
        match self {
            Choice::Again => "again",
            Choice::Back => "back",
        }
    }
}

/// Where the choices made in terminals are written down.
fn choices_dir() -> PathBuf {
    crate::paths::runtime_dir().join("choices")
}

/// Writes down `choice`, made in terminal `id`, for the pane showing it.
pub fn write_choice(id: &str, choice: Choice) -> anyhow::Result<()> {
    crate::paths::private_runtime_dir()?;
    write_choice_in(&choices_dir(), id, choice)
}

fn write_choice_in(dir: &std::path::Path, id: &str, choice: Choice) -> anyhow::Result<()> {
    use std::os::unix::fs::DirBuilderExt;
    anyhow::ensure!(valid_id(id), "{id:?} isn't a terminal's id");
    std::fs::DirBuilder::new().recursive(true).mode(0o700).create(dir)?;
    std::fs::write(dir.join(id), choice.name())?;
    Ok(())
}

/// The choice made in terminal `id`, if one was written down, which is
/// then forgotten.
pub fn take_choice(id: &str) -> Option<Choice> {
    take_choice_in(&choices_dir(), id)
}

fn take_choice_in(dir: &std::path::Path, id: &str) -> Option<Choice> {
    if !valid_id(id) {
        return None;
    }
    let path = dir.join(id);
    let text = std::fs::read_to_string(&path).ok()?;
    let _ = std::fs::remove_file(&path);
    [Choice::Again, Choice::Back].into_iter().find(|choice| choice.name() == text.trim())
}

/// Wait status `status` as a shell's `$?` has it: the exit status, or 128
/// and the number of the signal that stopped the program.
pub fn shell_status(status: i32) -> u8 {
    match status & 0x7f {
        0 => ((status >> 8) & 0xff) as u8,
        signal => (128 + signal) as u8,
    }
}

/// The name of the program `command`, a line typed at a shell's prompt,
/// starts: its first word that doesn't set a variable, without its
/// directory.
pub fn command_name(command: &str) -> Option<String> {
    let sets = |word: &str| {
        word.split_once('=')
            .is_some_and(|(name, _)| !name.is_empty() && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_'))
    };
    let word = command.split_whitespace().find(|w| !sets(w))?;
    Some(word.rsplit('/').next().unwrap_or(word).to_string())
}

/// A command's `output` after its command line, `command`, as a copy of
/// the two has them, or the output alone when the line isn't known.
pub fn with_command_line(command: Option<&str>, output: &str) -> String {
    match command.filter(|line| !line.is_empty()) {
        Some(line) if output.is_empty() => line.to_string(),
        Some(line) => format!("{line}\n{output}"),
        None => output.to_string(),
    }
}

/// Ids name files and stored file descriptors: 1 to 64 letters, digits,
/// dashes and underscores.
pub fn valid_id(id: &str) -> bool {
    (1..=64).contains(&id.len()) && id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

/// An id nothing else has.
pub fn new_id() -> String {
    let mut bytes = [0u8; 8];
    let random = std::fs::File::open("/dev/urandom").and_then(|mut f| f.read_exact(&mut bytes));
    if random.is_err() {
        use std::hash::{BuildHasher, Hasher};
        let mut h = std::collections::hash_map::RandomState::new().build_hasher();
        h.write_u128(std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_nanos());
        bytes = h.finish().to_le_bytes();
    }
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

pub fn frame(kind: u8, payload: &[u8]) -> Vec<u8> {
    let mut frame = Vec::with_capacity(payload.len() + 5);
    frame.push(kind);
    frame.extend_from_slice(&(payload.len() as u32).to_le_bytes());
    frame.extend_from_slice(payload);
    frame
}

/// A [`RESIZE`] frame, saying the terminal is now `size`.
pub fn resize_frame(size: Size) -> Vec<u8> {
    frame(RESIZE, &size.to_bytes())
}

/// An [`EXIT`] frame, saying the program ended with wait status `status`.
pub fn exit_frame(status: i32) -> Vec<u8> {
    frame(EXIT, &status.to_le_bytes())
}

/// A [`SIZED`] frame, saying `sizing`.
pub fn sized_frame(sizing: &Sizing) -> Vec<u8> {
    frame(SIZED, &serde_json::to_vec(sizing).unwrap_or_default())
}

/// The wait status an `EXIT` frame carries.
pub fn status_in(payload: &[u8]) -> Option<i32> {
    Some(i32::from_le_bytes(payload.try_into().ok()?))
}

/// What a `SIZED` frame says.
pub fn sizing_in(payload: &[u8]) -> Option<Sizing> {
    serde_json::from_slice(payload).ok()
}

/// The length a frame's five-byte header gives, if it's one a frame can
/// have.
pub fn frame_length(header: &[u8; 5]) -> io::Result<usize> {
    let length = u32::from_le_bytes([header[1], header[2], header[3], header[4]]) as usize;
    if length > MAX_FRAME {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "frame too long"));
    }
    Ok(length)
}

/// The next frame, or `None` when the connection closed between frames.
pub fn read_frame(from: &mut impl Read) -> io::Result<Option<(u8, Vec<u8>)>> {
    let mut header = [0u8; 5];
    match from.read(&mut header[..1])? {
        0 => return Ok(None),
        _ => from.read_exact(&mut header[1..])?,
    }
    let mut payload = vec![0; frame_length(&header)?];
    from.read_exact(&mut payload)?;
    Ok(Some((header[0], payload)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_shell_is_one_that_reads_the_terminal() {
        let is = |line: &str| is_shell(&line.split(' ').map(String::from).collect::<Vec<_>>());
        for line in ["bash", "/usr/bin/zsh -l", "-bash", "sh -i", "bash --rcfile /etc/rc -i", "zsh -o vi", "fish -C ls"]
        {
            assert!(is(line), "{line}");
        }
        for line in ["sh -c ls", "bash -lc ls", "bash build.sh", "nu --commands ls", "lazygit", "sleep 5", "ssh box"] {
            assert!(!is(line), "{line}");
        }
        assert!(!is_shell(&[]));
        let process = |argv: &[&str], busy: Option<&str>| Process {
            argv: argv.iter().map(|word| word.to_string()).collect(),
            busy: busy.is_some(),
            foreground: busy.map(|name| Running { argv: vec![name.into()], ..Running::default() }),
            ..Process::default()
        };
        assert_eq!(process(&["bash"], None).running(), None);
        assert_eq!(process(&["bash"], Some("/usr/bin/make")).running().as_deref(), Some("make"));
        assert_eq!(process(&["lazygit"], None).running().as_deref(), Some("lazygit"));
        assert_eq!(process(&["lazygit"], Some("vi")).running().as_deref(), Some("vi"));
    }

    #[test]
    fn wait_statuses_read_as_a_shell_reads_them() {
        assert_eq!((shell_status(0), shell_status(2 << 8), shell_status(255 << 8)), (0, 2, 255));
        assert_eq!((shell_status(9), shell_status(15 | 0x80)), (137, 143));
    }

    #[test]
    fn a_command_line_names_its_program() {
        assert_eq!(command_name("nvim src/main.rs").as_deref(), Some("nvim"));
        assert_eq!(command_name("RUST_LOG=debug ./target/debug/app --x=1").as_deref(), Some("app"));
        assert_eq!(command_name("  /usr/bin/htop").as_deref(), Some("htop"));
        assert_eq!(command_name("=x run").as_deref(), Some("=x"));
        assert_eq!(command_name("A=1 B=2").as_deref(), None);
    }

    #[test]
    fn a_command_line_goes_before_its_output() {
        assert_eq!(with_command_line(Some("make"), "built"), "make\nbuilt");
        assert_eq!(with_command_line(Some("true"), ""), "true");
        assert_eq!(with_command_line(None, "built"), "built");
        assert_eq!(with_command_line(Some(""), "built"), "built");
    }

    #[test]
    fn an_opener_on_another_machine_sends_little_of_its_environment() {
        let env = [
            ("TERM", "xterm-256color"),
            ("COLORTERM", "truecolor"),
            ("LANG", "en_AU.UTF-8"),
            ("LC_TIME", "en_GB.UTF-8"),
            ("INSULR_PANE", "p3"),
            ("INSULR_APP_ID", "dev.insulr.Insulr"),
            ("INSULR_SOCKET", "/run/user/1000/insulr/hosts/devbox/d"),
            ("INSULR_HOST", "devbox"),
            ("INSULR_TERMINAL", "t1"),
            ("INSULR_TERMINAL_TOKEN", "5ec4e7@/run/user/1000/insulr/daemon.sock"),
            ("HOME", "/home/me"),
            ("PATH", "/usr/bin"),
            ("SSH_AUTH_SOCK", "/tmp/agent"),
            ("TERMINFO", "/usr/share/terminfo"),
        ];
        let sent = login_env(env.iter().map(|(name, value)| (name.to_string(), value.to_string())));
        let names: Vec<&str> = sent.iter().map(|(name, _)| name.as_str()).collect();
        assert_eq!(names, ["TERM", "COLORTERM", "LANG", "LC_TIME", "INSULR_PANE", "INSULR_APP_ID"]);
    }

    #[test]
    fn a_token_goes_only_to_the_insulrd_that_made_it() {
        let (own, far) = ("/run/user/1000/insulr/daemon.sock", "/run/user/1000/insulr/hosts/devbox/d");
        let token = new_token().unwrap();
        let value = token_value(&token, Path::new(own));
        assert_eq!(token_in(&value, Path::new(own)), Some(token.clone()));
        assert_eq!(token_in(&value, Path::new(far)), None);
        assert_eq!(token_in(&token, Path::new(own)), None);
        assert_eq!(token_in(&format!("@{own}"), Path::new(own)), None);
        assert!(token.len() == 64 && token != new_token().unwrap());
    }

    #[test]
    fn a_name_ending_in_a_star_names_every_variable_that_starts_so() {
        let named = ["EDITOR", "GIT_*"];
        assert!(names_variable(&named, "EDITOR") && names_variable(&named, "GIT_AUTHOR_NAME"));
        assert!(!names_variable(&named, "EDITOR2") && !names_variable(&named, "GIT"));
        assert!(!names_variable(&Vec::<String>::new(), "EDITOR"));
    }

    #[test]
    fn an_open_from_before_logins_still_reads() {
        let open: Open = serde_json::from_str(r#"{"argv":["sh"],"cwd":"/tmp","env":[["A","1"]]}"#).unwrap();
        assert!(!open.login && open.take.is_empty());
        assert!(!serde_json::to_string(&open).unwrap().contains("login"));
        let login: Open = serde_json::from_str(r#"{"login":true,"take":["EDITOR"]}"#).unwrap();
        assert!(login.login && login.argv.is_empty() && login.take == ["EDITOR"]);
    }

    #[test]
    fn what_runs_in_a_terminal_has_a_name() {
        let vim = Running { pid: 7, argv: vec!["/usr/bin/vim".into(), "notes".into()], cwd: None };
        let process =
            Process { pid: 3, argv: vec!["-zsh".into()], busy: true, foreground: Some(vim), ..Process::default() };
        assert_eq!((process.name().as_deref(), process.busy_with().as_deref()), (Some("-zsh"), Some("vim")));
        assert_eq!(Process { busy: true, ..Process::default() }.busy_with().as_deref(), Some(""));
        assert_eq!(Process::default().busy_with(), None);
    }

    #[test]
    fn frames_round_trip() {
        let size = Size { rows: 40, cols: 132, xpixel: 1320, ypixel: 800 };
        let mut bytes = frame(OUTPUT, b"hello");
        bytes.extend(frame(RESIZE, &size.to_bytes()));
        bytes.extend(frame(EXIT, &256i32.to_le_bytes()));
        let mut from = &bytes[..];
        assert_eq!(read_frame(&mut from).unwrap(), Some((OUTPUT, b"hello".to_vec())));
        let (kind, payload) = read_frame(&mut from).unwrap().unwrap();
        assert_eq!((kind, Size::from_bytes(&payload)), (RESIZE, Some(size)));
        let (kind, payload) = read_frame(&mut from).unwrap().unwrap();
        assert_eq!((kind, status_in(&payload)), (EXIT, Some(256)));
        assert_eq!(read_frame(&mut from).unwrap(), None);
    }

    /// Every kind of frame, by the end that sends it.
    const CLIENT_KINDS: [(&str, u8); 2] = [("input", INPUT), ("resize", RESIZE)];
    const INSULRD_KINDS: [(&str, u8); 3] = [("output", OUTPUT), ("exit", EXIT), ("sized", SIZED)];

    /// The frames each file in `formats/frames` pins, by the end that
    /// sends them.
    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Pinned {
        #[serde(default)]
        client: Vec<PinnedFrame>,
        #[serde(default)]
        insulrd: Vec<PinnedFrame>,
    }

    /// A frame as released, `bytes` in hex, and what it says: as `text`,
    /// `size`, `status` or `sizing`, as its kind has.
    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct PinnedFrame {
        kind: String,
        bytes: String,
        text: Option<String>,
        size: Option<Size>,
        status: Option<i32>,
        sizing: Option<Sizing>,
    }

    fn hex(text: &str) -> Vec<u8> {
        let digits: Vec<char> = text.chars().filter(|c| !c.is_whitespace()).collect();
        digits.chunks(2).map(|pair| u8::from_str_radix(&pair.iter().collect::<String>(), 16).unwrap()).collect()
    }

    /// Each frame released is read as what it said, and what it said is
    /// written as it was, byte for byte, with a fixture for every kind.
    #[test]
    fn released_frames_are_still_read_and_written() {
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("formats/frames");
        let mut pinned = std::collections::BTreeSet::new();
        for file in std::fs::read_dir(&dir).unwrap() {
            let path = file.unwrap().path();
            let frames: Pinned = toml::from_str(&std::fs::read_to_string(&path).unwrap())
                .unwrap_or_else(|e| panic!("{}: {e}", path.display()));
            let ends =
                [("client", &frames.client, &CLIENT_KINDS[..]), ("insulrd", &frames.insulrd, &INSULRD_KINDS[..])];
            for (end, frames, kinds) in ends {
                for pinned_frame in frames {
                    let PinnedFrame { kind: name, bytes, text, size, status, sizing } = pinned_frame;
                    let at = format!("{}: {end}'s {name} {bytes}", path.display());
                    let kind = kinds.iter().find(|(k, _)| k == name).unwrap_or_else(|| panic!("{at}: no such kind")).1;
                    let bytes = hex(bytes);
                    let (read, payload) = read_frame(&mut &bytes[..]).unwrap().unwrap();
                    assert_eq!(read, kind, "{at}");
                    let written = match name.as_str() {
                        "input" | "output" => {
                            let text = text.as_ref().unwrap_or_else(|| panic!("{at}: no text"));
                            assert_eq!(payload, text.as_bytes(), "{at}");
                            frame(kind, text.as_bytes())
                        }
                        "resize" => {
                            let size = size.unwrap_or_else(|| panic!("{at}: no size"));
                            assert_eq!(Size::from_bytes(&payload), Some(size), "{at}");
                            resize_frame(size)
                        }
                        "exit" => {
                            let status = status.unwrap_or_else(|| panic!("{at}: no status"));
                            assert_eq!(status_in(&payload), Some(status), "{at}");
                            exit_frame(status)
                        }
                        "sized" => {
                            let sizing = sizing.as_ref().unwrap_or_else(|| panic!("{at}: no sizing"));
                            assert_eq!(sizing_in(&payload).as_ref(), Some(sizing), "{at}");
                            sized_frame(sizing)
                        }
                        _ => panic!("{at}: a new kind needs reading and writing here"),
                    };
                    assert_eq!(written, bytes, "{at}: written differently now");
                    pinned.insert((end, name.clone()));
                }
            }
        }
        let every = CLIENT_KINDS.map(|(name, _)| ("client", name)).into_iter();
        for (end, name) in every.chain(INSULRD_KINDS.map(|(name, _)| ("insulrd", name))) {
            assert!(pinned.contains(&(end, name.to_string())), "no file in formats/frames pins {end}'s {name} frames");
        }
    }

    #[test]
    fn frames_have_a_longest() {
        let mut header = vec![OUTPUT];
        header.extend_from_slice(&(MAX_FRAME as u32 + 1).to_le_bytes());
        assert!(read_frame(&mut &header[..]).is_err());
        // cut off inside a frame
        assert!(read_frame(&mut &frame(OUTPUT, b"hello")[..7]).is_err());
    }

    #[test]
    fn ids_name_files() {
        assert!(valid_id(&new_id()));
        assert_ne!(new_id(), new_id());
        for bad in ["", "a/b", "..", "a b", &"x".repeat(65)] {
            assert!(!valid_id(bad), "{bad:?}");
        }
    }

    #[test]
    fn a_choice_is_read_once() {
        let dir = std::env::temp_dir().join(format!("insulr-choices-test-{}", std::process::id()));
        let id = new_id();
        assert_eq!(take_choice_in(&dir, &id), None);
        write_choice_in(&dir, &id, Choice::Back).unwrap();
        assert_eq!(take_choice_in(&dir, &id), Some(Choice::Back));
        assert_eq!(take_choice_in(&dir, &id), None);
        write_choice_in(&dir, &id, Choice::Again).unwrap();
        assert_eq!(take_choice_in(&dir, &id), Some(Choice::Again));
        assert!(write_choice_in(&dir, "../x", Choice::Back).is_err());
        assert_eq!(take_choice_in(&dir, "../x"), None);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
