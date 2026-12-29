//! Connections over ssh that come back by themselves once they drop, as
//! when a laptop sleeps or changes network.
//!
//! What runs in such a connection's terminal is `insulr terminal attach
//! --here --reconnect`, which runs ssh there and stays (see `reconnect` in
//! insulr-cli). When ssh ends, `ending` tells a connection that dropped
//! from everything else ssh ends with 255 for. A dropped one is tried
//! again for as long as it takes, waiting longer each time (`after`), by a
//! login that can't ask anything (`arguments`), whose outcome `answer`
//! reads: only once one gets in does ssh run in the terminal again. The
//! terminals whose ssh reaches the same machine the same way share those
//! tries (`Tries`), so that twenty panes knock once.
//!
//! Each writes down how it stands (`Standing`) in the runtime directory,
//! where the Insulr window finds it, beside a socket that takes what it's
//! told (`Word`): to try now, or to stop.

use std::collections::BTreeSet;
use std::fs::{self, File};
use std::io;
use std::net::IpAddr;
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
use std::os::unix::net::UnixDatagram;
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::{Deserialize, Serialize};

use crate::connections::{is_shell, shell_quote};
use crate::{paths, terminals, whole};

/// How long the wait between two tries gets at most: a machine that's off
/// for the night is there within two minutes of coming back.
const LONGEST: u64 = 120;
/// How often ssh asks a quiet machine whether it's there, and how many
/// unanswered times end the connection, for one whose configuration has it
/// never ask. The shell there ends with it, so a dead connection is given
/// five minutes to turn out to be one that was only cut off for a while.
const ALIVE_INTERVAL: u32 = 30;
const ALIVE_COUNT: u32 = 10;
/// How long a login nobody sees waits for the machine to answer, when the
/// configuration doesn't say.
const CONNECTS_WITHIN: u32 = 20;
/// ssh's exit status when it's ssh that failed, and not what it ran.
const FAILED: i32 = 255;
/// What a login nobody sees prints once it's in.
pub const IS_IN: &str = "insulr-is-in";
/// The variable that says what the ssh Insulr puts first in a connection's
/// `PATH` is run for (see `Login`).
pub const LOGIN_VAR: &str = "INSULR_SSH";
/// The variable that names the terminal whose connection that ssh tells
/// that it may come back by itself (see `Word::Repeats`).
pub const TELLS_VAR: &str = "INSULR_SSH_TELLS";

/// ssh's options that take a value, as the word after them or the rest of
/// theirs.
const WITH_VALUE: &str = "BDEFIJLOPQRSWbceilmopw";

/// What ssh says when a connection it had logged in ends without the
/// program at the other end having ended.
const DROPPED: [&str; 10] = [
    " closed by remote host.",
    "Timeout, server ",
    "client_loop: ",
    "packet_write_wait: ",
    "Read from remote host ",
    "ssh_dispatch_run_fatal: ",
    "Connection reset by ",
    "Connection closed by ",
    "Received disconnect from ",
    "Disconnected from ",
];

/// What ssh says when a login needs someone, or is refused: trying it
/// again would fail the same way, and enough failures lock an account.
const NEEDS_SOMEONE: [&str; 6] = [
    "Permission denied (",
    "Permission denied, please try again",
    "Too many authentication failures",
    "Bad configuration option",
    "Bad owner or permissions",
    "terminating, ",
];

/// How a connection's program ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Ending {
    /// By itself, or before it had logged in.
    Over,
    /// ssh lost a connection it had logged in.
    Dropped,
    /// Through a connection it shared (`ControlMaster`), where it says the
    /// same of a program that ended with 255 and of a connection that
    /// dropped. Only the first leaves the shared connection there.
    Shared,
}

/// What a login that can't ask anything came to.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "answer", content = "said", rename_all = "snake_case")]
pub enum Answer {
    In,
    /// The machine wasn't reached, or didn't get as far as a login.
    Away(String),
    /// The login needs someone, or was refused.
    Asks(String),
    /// The machine's key isn't the one ssh knows, or ssh knows none.
    HostKey(String),
}

/// What an ssh in a connection's command is run for, as `LOGIN_VAR` says.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Login {
    /// The connection, by someone who's there to answer.
    Watched,
    /// The connection again, by nobody.
    Unattended,
    /// To learn whether one by nobody gets in, which runs nothing.
    Probe,
    /// To ask whether the connection it shares is there.
    Check,
}

impl Login {
    pub const ALL: [Login; 4] = [Login::Watched, Login::Unattended, Login::Probe, Login::Check];

    pub fn name(self) -> &'static str {
        match self {
            Login::Watched => "watched",
            Login::Unattended => "unattended",
            Login::Probe => "probe",
            Login::Check => "check",
        }
    }

    pub fn named(name: &str) -> Option<Login> {
        Login::ALL.into_iter().find(|login| login.name() == name)
    }

    /// What an ssh this one starts is run for, as for a jump host: it's as
    /// attended as this one is, and has a connection to make.
    pub fn of_a_hop(self) -> Login {
        if self == Login::Watched { Login::Watched } else { Login::Unattended }
    }
}

/// How the connection of a terminal stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum State {
    /// ssh runs, and hasn't been seen to drop.
    Connected,
    /// ssh ended with 255, and what it said last is asked for.
    Ended,
    /// It dropped, and is tried again later.
    Waiting,
    /// It's being tried now.
    Trying,
}

/// What a terminal's connection has written down of itself.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Standing {
    pub state: State,
    /// What its pane calls it.
    pub name: String,
    /// Why the last try didn't get in, or what ssh said as it dropped.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub why: String,
    /// When it dropped, and when it's tried next, in seconds since 1970.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub since: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next: Option<u64>,
}

impl Standing {
    /// Whether it dropped and hasn't been given up.
    pub fn reconnecting(&self) -> bool {
        matches!(self.state, State::Waiting | State::Trying)
    }
}

/// What a terminal says after a drop, for as long as it tries.
pub const BY_ITSELF: &str = "It connects again by itself once it can. Enter tries now, and Escape stops";

/// What a terminal's connection is told.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "word", rename_all = "snake_case")]
pub enum Word {
    /// Try now.
    Now,
    /// The computer woke, or its network changed: try now, and one that's
    /// connected looks whether it still is.
    Look,
    /// Stop trying.
    Stop,
    /// What its terminal showed last, and the directory its shell last said
    /// it was in, from the window that shows it.
    Seen { last: String, directory: Option<String> },
    /// ssh's configuration has nothing against its being made again by
    /// nobody (see `repeats`), from the ssh that makes it.
    Repeats,
}

/// The options and the words after them of an ssh command line, `ssh`
/// itself left out.
struct Line<'a> {
    options: Vec<&'a str>,
    destination: &'a str,
    /// The command to run there.
    there: Vec<&'a str>,
}

/// Reads `words` as ssh does: options, the destination, more options, and
/// the command to run there.
fn line<'a>(words: &[&'a str]) -> Option<Line<'a>> {
    let mut options = Vec::new();
    let mut destination = None;
    let mut rest = words.iter().copied();
    let mut there = Vec::new();
    while let Some(word) = rest.next() {
        if word == "--" {
            destination = destination.or_else(|| rest.next());
            break;
        }
        let Some(flags) = word.strip_prefix('-').filter(|flags| !flags.is_empty()) else {
            if destination.is_some() {
                there.push(word);
                break;
            }
            destination = Some(word);
            continue;
        };
        options.push(word);
        let value_at = flags.find(|flag| WITH_VALUE.contains(flag));
        if value_at.is_some_and(|at| at + 1 == flags.len()) {
            options.push(rest.next()?);
        }
    }
    there.extend(rest);
    Some(Line { options, destination: destination?, there })
}

/// Whether a connection may be made again by nobody, by what that runs at
/// the other end: `there`, the command its own has ssh run, as it's
/// written, or none, and `config`, what `ssh -G` says of it. Only a shell
/// may: the one ssh starts of itself, and the one Insulr has it start. Any
/// other command could be one that isn't to run twice, or that the
/// connection dropped over, such as `sudo poweroff`.
pub fn repeats(there: &str, config: &str) -> bool {
    let runs = set(config, "remotecommand").is_some_and(|command| command != "none");
    // Through a jump host, ssh runs nothing there, whatever is configured.
    let runs = runs && set(config, "sessiontype") != Some("none");
    !runs && (there.is_empty() || is_shell(there))
}

/// What `config`, as `ssh -G` prints it, has for `name`.
fn set<'a>(config: &'a str, name: &str) -> Option<&'a str> {
    config.lines().find_map(|line| line.strip_prefix(name)?.strip_prefix(' ')).map(str::trim)
}

/// Which machine `command`, a connection's, reaches and how, when it's an
/// ssh command line that can be run again: its options and destination as
/// they're written, but for `-t`. `None` for anything else: one that has
/// ssh run something there (see `repeats`), and one that runs ssh among
/// other things, since running it again would run those again.
pub fn reaches(command: &str) -> Option<String> {
    let words = simple_command(command)?;
    let is_set = |word: &&str| {
        word.split_once('=').is_some_and(|(name, _)| {
            name.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_')
                && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
        })
    };
    let mut rest = words.iter().copied().skip_while(is_set).peekable();
    rest.next_if_eq(&"exec");
    if rest.next_if_eq(&"env").is_some() {
        while rest.next_if(is_set).is_some() {}
    }
    if rest.next()? != "ssh" {
        return None;
    }
    let words: Vec<&str> = rest.collect();
    let Line { mut options, destination, there } = line(&words)?;
    if !repeats(&there.join(" "), "") {
        return None;
    }
    options.retain(|word| !matches!(*word, "-t" | "-tt"));
    options.push(destination);
    Some(options.join(" "))
}

/// The words of `command` as they're written, quotes and all, when sh runs
/// it as one program and starts nothing else for it.
fn simple_command(command: &str) -> Option<Vec<&str>> {
    let mut words = Vec::new();
    let mut start: Option<usize> = None;
    let mut chars = command.char_indices().peekable();
    // The quote it's in, if any.
    let mut quote = None;
    while let Some((at, c)) = chars.next() {
        let next = chars.peek().map(|(_, c)| *c);
        if quote == Some('\'') {
            if c == '\'' {
                quote = None;
            }
            continue;
        }
        if c == '`' || (c == '$' && next == Some('(')) {
            return None;
        }
        match c {
            '\\' => {
                chars.next()?;
                start.get_or_insert(at);
            }
            '"' if quote.is_some() => quote = None,
            _ if quote.is_some() => {}
            ';' | '&' | '|' | '<' | '>' | '(' | ')' | '\n' => return None,
            '#' if start.is_none() => return None,
            _ if c.is_whitespace() => {
                if let Some(start) = start.take() {
                    words.push(&command[start..at]);
                }
            }
            _ => {
                if matches!(c, '\'' | '"') {
                    quote = Some(c);
                }
                start.get_or_insert(at);
            }
        }
    }
    if quote.is_some() {
        return None;
    }
    words.extend(start.map(|start| &command[start..]));
    Some(words)
}

/// What ssh is to be given for `login`, in place of `given`, what the
/// connection's command gives it. `config` is what `ssh -G` says of
/// `given`: what it sets, stays.
pub fn arguments(login: Login, given: &[String], config: &str) -> Vec<String> {
    let set = |name: &str| set(config, name);
    let mut options: Vec<String> = Vec::new();
    if login != Login::Check && set("serveraliveinterval") == Some("0") {
        options.push(format!("ServerAliveInterval={ALIVE_INTERVAL}"));
        options.push(format!("ServerAliveCountMax={ALIVE_COUNT}"));
    }
    if matches!(login, Login::Unattended | Login::Probe) {
        options.push("BatchMode=yes".into());
        if set("connecttimeout") == Some("none") {
            options.push(format!("ConnectTimeout={CONNECTS_WITHIN}"));
        }
        // `BatchMode` still has a security key wait to be touched, so the
        // signatures one makes are left out.
        for name in ["pubkeyacceptedalgorithms", "pubkeyacceptedkeytypes"] {
            let Some(accepted) = set(name) else { continue };
            let without: Vec<&str> = accepted.split(',').filter(|algorithm| !algorithm.contains("sk-")).collect();
            if !without.is_empty() && without.len() < accepted.split(',').count() {
                options.push(format!("{name}={}", without.join(",")));
            }
        }
    }
    if login == Login::Probe {
        options.extend(
            [
                // One of its own would stay for the next to share.
                "ControlMaster=no",
                "RemoteCommand=none",
                "ClearAllForwardings=yes",
                "Tunnel=no",
                "ForwardX11=no",
                "ForwardAgent=no",
                "PermitLocalCommand=yes",
                "LogLevel=INFO",
            ]
            .map(String::from),
        );
        // Said here too, for a machine that runs a command of its own.
        options.push(format!("LocalCommand=echo {IS_IN}"));
    }
    let mut arguments: Vec<String> = options.into_iter().flat_map(|option| ["-o".to_string(), option]).collect();
    let words: Vec<&str> = given.iter().map(String::as_str).collect();
    let (true, Some(line)) = (matches!(login, Login::Probe | Login::Check), line(&words)) else {
        arguments.extend(given.iter().cloned());
        return arguments;
    };
    arguments.extend(line.options.into_iter().map(String::from));
    let (how, there): (&[&str], &[&str]) = match login {
        Login::Check => (&["-O", "check"], &[]),
        _ => (&["-T"], &["echo", IS_IN]),
    };
    arguments.extend(how.iter().chain(&["--", line.destination]).chain(there).map(|word| word.to_string()));
    arguments
}

/// How a connection ended, whose ssh ended with wait status `status`:
/// `was_in` says whether it had a terminal at the other end by then, which
/// only one that had logged in has, and `last` is what its terminal showed
/// last, up to the cursor.
///
/// ssh ends with 255 when it fails, and with the status of what it ran
/// otherwise, which can be 255 too, as `exit` in a shell gives it after a
/// command that ended so. What ssh said tells them apart: of a program that
/// ended it says only that the connection closed.
pub fn ending(status: i32, was_in: bool, last: &str) -> Ending {
    if status != FAILED << 8 || !was_in {
        return Ending::Over;
    }
    let mut shared = false;
    for line in last.lines().rev().filter(|line| !line.trim().is_empty()) {
        if DROPPED.iter().any(|said| line.contains(said)) {
            return Ending::Dropped;
        }
        if !line.contains("onnection to ") || !line.contains(" closed.") {
            break;
        }
        shared |= line.contains("Shared connection to ");
    }
    if shared { Ending::Shared } else { Ending::Over }
}

/// The line of `last` that says best why a connection dropped, or none.
pub fn why(last: &str) -> &str {
    let said = DROPPED.iter().find_map(|said| {
        let (line, at) = last.lines().rev().find_map(|line| Some((line, line.find(said)?)))?;
        // What the shell there last wrote may come before it.
        let from = line[..at].rfind("Connection to ").unwrap_or(at);
        Some(line[from..].trim().trim_end_matches('.'))
    });
    said.unwrap_or_default()
}

/// What a login that can't ask anything came to: `out` and `err` are what
/// it printed. Only one that says it's in is.
pub fn answer(out: &str, err: &str) -> Answer {
    if out.contains(IS_IN) {
        return Answer::In;
    }
    let said: Vec<&str> = err.lines().map(str::trim_end).filter(|line| !line.trim().is_empty()).collect();
    if said.iter().any(|line| line.contains("Host key verification failed")) {
        return Answer::HostKey(said.join("\n"));
    }
    if let Some(line) = said.iter().rfind(|line| NEEDS_SOMEONE.iter().any(|needs| line.contains(needs))) {
        return Answer::Asks(line.trim().to_string());
    }
    Answer::Away(said.last().map(|line| line.trim().to_string()).unwrap_or_default())
}

/// How long to wait after `tries` that didn't get in: twice as long each
/// time, up to `LONGEST`, and a quarter less or more by `random`, from 0
/// to 1, so that machines which lost the same network don't all come back
/// at once.
pub fn after(tries: u32, random: f64) -> Duration {
    let seconds = 1u64.checked_shl(tries).unwrap_or(LONGEST).min(LONGEST) as f64;
    Duration::from_secs_f64(seconds * (0.75 + random.clamp(0.0, 1.0) / 2.0) / pace())
}

/// How many times faster than it should the clock of the tries runs: 1,
/// but for a test of a debug build, which can't wait a night.
pub fn pace() -> f64 {
    let asked = cfg!(debug_assertions).then(|| std::env::var("INSULR_RECONNECT_PACE").ok()).flatten();
    asked.and_then(|pace| pace.parse().ok()).filter(|pace: &f64| *pace >= 1.0).unwrap_or(1.0)
}

/// A number from 0 to 1, another each time.
pub fn random() -> f64 {
    use std::hash::{BuildHasher, Hasher};
    let hash = std::hash::RandomState::new().build_hasher().finish();
    hash as f64 / u64::MAX as f64
}

/// Milliseconds since the computer started, those it slept included.
pub fn clock() -> u64 {
    let now = rustix::time::clock_gettime(rustix::time::ClockId::Boottime);
    now.tv_sec as u64 * 1000 + now.tv_nsec as u64 / 1_000_000
}

/// What's in flight on a TCP connection, as the kernel has it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Flow {
    /// The address it's from.
    pub from: IpAddr,
    /// Bytes sent and not acknowledged.
    unacknowledged: u64,
    /// How many times the oldest of them have been sent again.
    resent: u64,
}

/// The connection whose socket is `inode` in `table`, the text of
/// `/proc/PID/net/tcp` or `tcp6`.
pub fn flow(table: &str, inode: u64) -> Option<Flow> {
    table.lines().skip(1).find_map(|line| {
        let fields: Vec<&str> = line.split_whitespace().collect();
        if fields.get(9)?.parse::<u64>().ok()? != inode {
            return None;
        }
        let from = table_address(fields[1].split_once(':')?.0)?;
        let unacknowledged = u64::from_str_radix(fields[4].split_once(':')?.0, 16).ok()?;
        Some(Flow { from, unacknowledged, resent: u64::from_str_radix(fields[6], 16).ok()? })
    })
}

/// An address as `/proc/PID/net/tcp` and `tcp6` have it: in words of 32
/// bits, each written as the number it is on this machine.
fn table_address(hex: &str) -> Option<IpAddr> {
    let words = (0..hex.len()).step_by(8).map(|at| u32::from_str_radix(hex.get(at..at + 8)?, 16).ok());
    let bytes: Vec<u8> = words.collect::<Option<Vec<u32>>>()?.into_iter().flat_map(u32::to_ne_bytes).collect();
    match <[u8; 4]>::try_from(&bytes[..]) {
        Ok(four) => Some(IpAddr::from(four)),
        Err(_) => Some(IpAddr::from(<[u8; 16]>::try_from(bytes).ok()?).to_canonical()),
    }
}

/// Whether `address` is one of this machine's (see `addresses`). A
/// connection from one that isn't any more can't be answered: a laptop that
/// moved to another network has it.
pub fn has_address(address: IpAddr, four: &str, six: &str) -> bool {
    let unknown = if address.is_ipv4() { four.is_empty() } else { six.is_empty() };
    unknown || address.is_loopback() || addresses(four, six).contains(&address)
}

/// This machine's addresses, `four` and `six` being the texts of
/// `/proc/PID/net/fib_trie` and `if_inet6`.
pub fn addresses(four: &str, six: &str) -> BTreeSet<IpAddr> {
    let mut all = BTreeSet::new();
    // Each address has the kinds of routes to it on the lines after.
    let mut routed: Option<IpAddr> = None;
    for line in four.lines().map(str::trim) {
        if let Some(address) = line.strip_prefix("|-- ") {
            routed = address.parse().ok();
        } else if line.starts_with("+--") {
            routed = None;
        } else if line.ends_with("host LOCAL") {
            all.extend(routed);
        }
    }
    let hex = six.lines().filter_map(|line| u128::from_str_radix(line.split_whitespace().next()?, 16).ok());
    all.extend(hex.map(|address| IpAddr::from(address.to_be_bytes())));
    all
}

impl Flow {
    /// Whether what was sent waits to be acknowledged, and has been sent
    /// more than once.
    pub fn waits(self) -> bool {
        self.unacknowledged > 0 && self.resent > 0
    }

    /// Whether the connection is dead, `self` being what it was when a new
    /// one to the same machine got in and `now` what it is: true once what
    /// it has sent twice since went unanswered, false once something was
    /// answered. One sending again only now and then, after a long time cut
    /// off, may be about to be answered.
    pub fn dead(self, now: Flow) -> Option<bool> {
        if now.unacknowledged == 0 || now.resent < self.resent {
            return Some(false);
        }
        (now.resent >= self.resent + 2).then_some(true)
    }
}

/// What `argv` runs in its terminal: itself, or for the `insulr terminal
/// attach --reconnect` that makes a connection again, the connection's
/// command.
pub fn runs(argv: &[String]) -> &[String] {
    let at = argv.iter().position(|word| word == "--").unwrap_or(argv.len());
    let attaches = argv.get(1..3).is_some_and(|verb| verb == ["terminal", "attach"]);
    match attaches && argv[..at].iter().any(|word| word.starts_with("--reconnect=")) {
        true => argv.get(at + 1..).unwrap_or_default(),
        false => argv,
    }
}

/// Where the connections write down how they stand.
pub fn dir() -> PathBuf {
    paths::runtime_dir().join("reconnects")
}

/// `dir`, made when it isn't there.
pub fn make_dir() -> anyhow::Result<PathBuf> {
    paths::private_runtime_dir()?;
    let dir = dir();
    fs::DirBuilder::new().recursive(true).mode(0o700).create(&dir)?;
    Ok(dir)
}

/// The file terminal `id`'s connection writes down how it stands in.
fn standing_file(id: &str) -> PathBuf {
    dir().join(format!("{id}.json"))
}

/// The socket terminal `id`'s connection is told things at.
pub fn socket(id: &str) -> PathBuf {
    dir().join(format!("{id}.sock"))
}

impl Standing {
    /// Writes it down for terminal `id`.
    pub fn write(&self, id: &str) -> anyhow::Result<()> {
        anyhow::ensure!(terminals::valid_id(id), "{id:?} isn't a terminal's id");
        Ok(whole::write_private(&standing_file(id), &serde_json::to_vec(self)?)?)
    }

    /// How terminal `id`'s connection stands, when it's one that comes
    /// back by itself.
    pub fn of(id: &str) -> Option<Standing> {
        if !terminals::valid_id(id) {
            return None;
        }
        serde_json::from_slice(&fs::read(standing_file(id)).ok()?).ok()
    }
}

/// Forgets terminal `id`'s connection, which has ended.
pub fn forget(id: &str) {
    if terminals::valid_id(id) {
        let _ = fs::remove_file(socket(id));
        let _ = fs::remove_file(standing_file(id));
    }
}

/// Tells terminal `id`'s connection `word`. False when nothing's there to
/// be told, and one that went without saying so is forgotten.
pub fn tell(id: &str, word: &Word) -> bool {
    if !terminals::valid_id(id) {
        return false;
    }
    let sent = UnixDatagram::unbound().and_then(|from| {
        from.set_nonblocking(true)?;
        from.send_to(&serde_json::to_vec(word)?, socket(id))
    });
    match sent {
        Ok(_) => true,
        Err(e) if e.kind() == io::ErrorKind::ConnectionRefused => {
            forget(id);
            false
        }
        // It has more to read than it has got to.
        Err(e) => e.kind() == io::ErrorKind::WouldBlock,
    }
}

/// Tells every connection `word`.
pub fn tell_all(word: &Word) {
    for entry in fs::read_dir(dir()).into_iter().flatten().flatten() {
        let path = entry.path();
        if path.extension().is_some_and(|extension| extension == "sock")
            && let Some(id) = path.file_stem().and_then(|name| name.to_str())
        {
            tell(id, word);
        }
    }
}

/// The tries of every terminal whose ssh reaches a machine the same way.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Tries {
    /// When the last ended, and when the next is due, on `clock`.
    pub at: u64,
    pub next: u64,
    /// How many in a row haven't got in.
    pub missed: u32,
    pub answer: Option<Answer>,
}

/// Where a machine's tries are written down.
pub struct Shared {
    file: PathBuf,
}

/// Held by the one terminal that's trying, or logging in.
pub struct Turn(#[allow(dead_code)] File);

impl Shared {
    /// Those of what's reached as `how` says, from where `place`, the words
    /// that run a command there, does.
    pub fn of(place: &[String], how: &str) -> io::Result<Shared> {
        let dir = dir().join("tries");
        fs::DirBuilder::new().recursive(true).mode(0o700).create(&dir)?;
        let text = place.iter().map(String::as_str).chain([how]).collect::<Vec<_>>().join("\0");
        Ok(Shared { file: dir.join(format!("{:016x}", hash(&text))) })
    }

    pub fn read(&self) -> Tries {
        fs::read(&self.file).ok().and_then(|text| serde_json::from_slice(&text).ok()).unwrap_or_default()
    }

    /// The turn to try, unless another terminal has it.
    pub fn turn(&self) -> Option<Turn> {
        let path = self.file.with_extension("lock");
        let file = fs::OpenOptions::new().create(true).truncate(false).write(true).mode(0o600).open(path).ok()?;
        file.try_lock().ok()?;
        Some(Turn(file))
    }

    /// Writes down that a try came to `answer`, for whoever has the turn.
    pub fn came_to(&self, answer: Answer) {
        let missed = if answer == Answer::In { 0 } else { self.read().missed.saturating_add(1) };
        let at = clock();
        let next = at + after(missed.saturating_sub(1), random()).as_millis() as u64;
        let tries = Tries { at, next, missed, answer: Some(answer) };
        if let Ok(text) = serde_json::to_vec(&tries) {
            let _ = whole::write_private(&self.file, &text);
        }
    }

    /// Has the wait start over, as when the network is another.
    pub fn start_over(&self) {
        let tries = Tries { missed: 0, next: 0, ..self.read() };
        if let Ok(text) = serde_json::to_vec(&tries) {
            let _ = whole::write_private(&self.file, &text);
        }
    }
}

/// FNV-1a.
fn hash(text: &str) -> u64 {
    text.bytes().fold(0xcbf2_9ce4_8422_2325, |hash, byte| (hash ^ u64::from(byte)).wrapping_mul(0x0100_0000_01b3))
}

/// The directory whose `ssh` is `insulr`, the one at that path, which by
/// that name runs yours with what `arguments` says. First in the `PATH` a
/// connection's command has, it's the ssh that command runs, and the one
/// ssh runs to go through a jump host, which its own options don't reach.
/// It's a link, as nothing written where this is may be run when that's
/// mounted `noexec`.
fn ssh_dir(insulr: &str) -> io::Result<PathBuf> {
    let dir = dir().join(format!("ssh-{:016x}", hash(insulr)));
    let path = dir.join("ssh");
    if fs::read_link(&path).is_ok_and(|to| to == Path::new(insulr)) {
        return Ok(dir);
    }
    fs::DirBuilder::new().recursive(true).mode(0o700).create(&dir)?;
    let new = path.with_extension(format!("new{}", std::process::id()));
    std::os::unix::fs::symlink(insulr, &new)?;
    fs::rename(&new, &path)?;
    Ok(dir)
}

/// What sh runs for `command`, a connection's, with its ssh run for
/// `login` by the `insulr` at that path.
pub fn script(command: &str, login: Login, insulr: &str) -> io::Result<String> {
    Ok(script_in(&ssh_dir(insulr)?, command, login))
}

/// `script`, with the ssh in `dir`. Without that one sh would run yours,
/// which makes the connection just as well, but by nobody would ask for
/// what it needs, or run what's there again to see whether it can.
fn script_in(dir: &Path, command: &str, login: Login) -> String {
    let ours = shell_quote(&dir.join("ssh").to_string_lossy());
    let dir = shell_quote(&dir.to_string_lossy());
    let only = match login {
        Login::Watched => String::new(),
        _ => format!("[ \"$(command -v ssh)\" = {ours} ] && [ -x {ours} ] || exit 255; "),
    };
    format!("PATH={dir}:$PATH {LOGIN_VAR}={}; export PATH {LOGIN_VAR}; {only}{command}", login.name())
}

#[cfg(test)]
mod tests {
    use crate::child::tests::write_script;
    use crate::connections::{ShellStart, with_directory, with_shells};

    use super::*;

    fn dropped(last: &str) -> Ending {
        ending(255 << 8, true, last)
    }

    #[test]
    fn a_drop_is_told_from_a_program_that_ended_with_255() {
        for last in [
            "$ \nConnection to devbox closed by remote host.\nConnection to devbox closed.\n",
            "Connection to devbox closed by remote host.",
            "$ \nTimeout, server devbox not responding.\n",
            "client_loop: send disconnect: Broken pipe",
            "Read from remote host devbox: Connection reset by peer\nConnection to devbox closed.\n\
             client_loop: send disconnect: Broken pipe",
            // a jump host going takes both
            "Connection to jump closed by remote host.\nConnection to devbox closed by remote host.\n\
             Connection to devbox closed.",
            // over what an editor had drawn
            "fn main() {\n    Connection to devbox closed by remote host.} else {\nConnection to devbox closed.  }",
        ] {
            assert_eq!(dropped(last), Ending::Dropped, "{last:?}");
        }
        for last in [
            "",
            "$ exit\nlogout\nConnection to devbox closed.\n",
            // one there dropped earlier, and its shell went on
            "Connection to inner closed by remote host.\nConnection to inner closed.\n$ exit\nConnection to devbox closed.",
            "Connection to inner closed by remote host.\n$ ",
        ] {
            assert_eq!(dropped(last), Ending::Over, "{last:?}");
        }
        let last = "$ Connection to devbox closed by remote host.\nConnection to devbox closed.";
        assert_eq!(why(last), "Connection to devbox closed by remote host");
        assert_eq!(why(&format!("{last}\nclient_loop: send disconnect: Broken pipe")), why(last));
        assert_eq!(why("$ Timeout, server devbox not responding."), "Timeout, server devbox not responding");
        assert_eq!(dropped("$ exit 255\nShared connection to devbox closed.\n"), Ending::Shared);
    }

    #[test]
    fn only_what_had_logged_in_and_failed_can_drop() {
        let said = "Connection to devbox closed by remote host.";
        assert_eq!(ending(255 << 8, false, said), Ending::Over);
        for status in [0, 3 << 8, 15, 129 << 8] {
            assert_eq!(ending(status, true, said), Ending::Over, "{status}");
        }
    }

    #[test]
    fn a_login_that_needs_someone_isnt_tried_again() {
        assert_eq!(answer("insulr-is-in\n", "Welcome to devbox\n"), Answer::In);
        assert_eq!(answer("", ""), Answer::Away(String::new()));
        for away in [
            "ssh: connect to host devbox port 22: Connection refused",
            "ssh: connect to host devbox port 22: Permission denied",
            "ssh: Could not resolve hostname devbox: Name or service not known",
            "Connection to devbox port 22 timed out",
            "kex_exchange_identification: Connection closed by remote host",
        ] {
            assert_eq!(answer("", &format!("{away}\r\n")), Answer::Away(away.into()));
        }
        for asks in [
            "me@devbox: Permission denied (publickey,password).",
            "Received disconnect from 10.0.0.2 port 22:2: Too many authentication failures",
            "/home/me/.ssh/config: terminating, 1 bad configuration options",
        ] {
            assert_eq!(answer("", &format!("{asks}\r\nDisconnected\r\n")), Answer::Asks(asks.into()));
        }
        let changed = "@ WARNING: REMOTE HOST IDENTIFICATION HAS CHANGED! @\nHost key verification failed.";
        assert_eq!(answer("", &format!("{changed}\n")), Answer::HostKey(changed.into()));
    }

    #[test]
    fn only_a_command_that_is_ssh_can_be_run_again() {
        let some = |how: &str| Some(how.to_string());
        assert_eq!(reaches("ssh devbox"), some("devbox"));
        assert_eq!(reaches("  ssh -t -p 2222 me@devbox"), some("-p 2222 me@devbox"));
        assert_eq!(reaches("TERM=xterm exec ssh -tt devbox"), some("devbox"));
        assert_eq!(reaches("env LANG=C ssh devbox -p 22 -i \"$HOME/a key\""), some("-p 22 -i \"$HOME/a key\" devbox"));
        assert_eq!(reaches("ssh -tp2222 -- devbox"), some("-tp2222 devbox"));
        for other in [
            "",
            "ssh",
            "ssh -p",
            "docker exec -it web sh",
            "sshpass -p x ssh devbox",
            "mosh devbox",
            "ssh devbox; notify-send done",
            "ssh devbox | tee log",
            "ssh devbox && ls",
            "ssh $(pick-a-host)",
            "ssh `pick-a-host`",
            "ssh devbox \"$(cat script)\"",
            "ssh devbox 'unfinished",
            "ssh devbox\nls",
        ] {
            assert_eq!(reaches(other), None, "{other:?}");
        }
    }

    #[test]
    fn only_a_connection_that_opens_a_shell_is_made_again() {
        // The source that lists the hosts of your ssh configuration
        let built_in = crate::connections::File::default().sources();
        let ssh = built_in.iter().find(|source| source.reads_ssh_config()).unwrap();
        let listed = crate::connections::items(ssh, "devbox\t").0[0].launch();
        let mut opens = vec![listed.command_anywhere(&["LANG".into()], ShellStart::default())];
        for report in [false, true] {
            for shells in ["", "fish login", "/opt/my-shell"] {
                for command in ["ssh -t -o SendEnv=LANG devbox {login-shell}", "ssh devbox -o SendEnv=LANG {shell}"] {
                    opens.push(with_shells(command, shells, report));
                }
            }
        }
        for command in opens {
            for command in [command.clone(), with_directory(&command, None)] {
                assert_eq!(reaches(&command).as_deref(), Some("-o SendEnv=LANG devbox"), "{command}");
                assert_eq!(reaches(&format!("{command} reboot")), None);
                for (shell, other) in [("exec sh", "reboot; exec sh"), ("for s in ", "reboot; for s in ")] {
                    assert!(command.contains(shell));
                    assert_eq!(reaches(&command.replace(shell, other)), None, "{other}");
                }
            }
        }
        for other in [
            "ssh -t devbox 'tmux new -A -s main'",
            "ssh -t devbox tmux attach",
            "ssh -t devbox sudo poweroff",
            "ssh -t devbox -- sudo poweroff",
            "ssh -t -- devbox sudo poweroff",
            "ssh -t devbox -p 22 ./deploy",
            "ssh -t devbox 'cd /src; exec $SHELL -l'",
            "ssh -t devbox bash -l",
            "ssh -t devbox \"for s in zsh; do reboot; done\"",
            "ssh -t devbox ''",
        ] {
            assert_eq!(reaches(other), None, "{other}");
        }
    }

    #[test]
    fn a_command_the_configuration_has_run_there_isnt_run_again() {
        assert!(repeats("", "hostname devbox\nsessiontype default\n"));
        assert!(repeats("", "remotecommand none\nsessiontype default\n"));
        assert!(!repeats("", "sessiontype default\nremotecommand sudo poweroff\n"));
        // One gone through runs nothing.
        assert!(repeats("", "sessiontype none\nremotecommand tmux attach\n"));
    }

    fn given(words: &str) -> Vec<String> {
        words.split(' ').map(String::from).collect()
    }

    #[test]
    fn a_login_by_nobody_asks_nothing() {
        let config = "connecttimeout none\nserveraliveinterval 0\n\
                      pubkeyacceptedalgorithms ssh-ed25519,sk-ssh-ed25519@openssh.com,webauthn-sk-ecdsa,rsa-sha2-512";
        let watched = arguments(Login::Watched, &given("devbox"), config);
        assert_eq!(watched, given("-o ServerAliveInterval=30 -o ServerAliveCountMax=10 devbox"));
        let again = arguments(Login::Unattended, &given("-t devbox"), config).join(" ");
        assert!(again.contains("-o BatchMode=yes -o ConnectTimeout=20 "), "{again}");
        assert!(again.contains("-o pubkeyacceptedalgorithms=ssh-ed25519,rsa-sha2-512 "), "{again}");
        assert!(again.ends_with(" -t devbox"), "{again}");
        let probe = arguments(Login::Probe, &given("-t devbox -p 22 sh -c x"), config).join(" ");
        assert!(probe.contains("BatchMode=yes"), "{probe}");
        assert!(probe.ends_with(" -t -p 22 -T -- devbox echo insulr-is-in"), "{probe}");
        let check = arguments(Login::Check, &given("-t devbox sh -c x"), config);
        assert_eq!(check, given("-t -O check -- devbox"));
    }

    #[test]
    fn what_the_configuration_sets_stays() {
        let config = "connecttimeout 5\nserveraliveinterval 60\npubkeyacceptedalgorithms ssh-ed25519";
        assert_eq!(arguments(Login::Watched, &given("devbox"), config), given("devbox"));
        assert_eq!(arguments(Login::Unattended, &given("devbox"), config), given("-o BatchMode=yes devbox"));
        // when ssh can't say, it isn't known to be unset
        assert_eq!(arguments(Login::Watched, &given("devbox"), ""), given("devbox"));
    }

    #[test]
    fn without_the_ssh_put_there_yours_runs_only_for_someone() {
        use std::os::unix::fs::PermissionsExt;

        let here = std::env::temp_dir().join(format!("insulr-reconnect-test-{}", std::process::id()));
        let (ours, yours) = (here.join("our's"), here.join("yours"));
        for (dir, says) in [(&ours, "ours"), (&yours, "yours")] {
            fs::create_dir_all(dir).unwrap();
            write_script(&dir.join("ssh"), &format!("#!/bin/sh\necho {says} $INSULR_SSH \"$@\"\n"));
        }
        let allow = |dir: &Path, mode| fs::set_permissions(dir.join("ssh"), fs::Permissions::from_mode(mode)).unwrap();
        let ran = |login| {
            let mut sh = std::process::Command::new("/bin/sh");
            let out = sh.arg("-c").arg(script_in(&ours, "ssh -t devbox", login)).env("PATH", &yours).output().unwrap();
            (out.status.code(), String::from_utf8(out.stdout).unwrap())
        };
        allow(&yours, 0o755);
        allow(&ours, 0o755);
        for login in Login::ALL {
            assert_eq!(ran(login), (Some(0), format!("ours {} -t devbox\n", login.name())));
        }
        // As where nothing may be run
        allow(&ours, 0o644);
        assert_eq!(ran(Login::Watched), (Some(0), "yours watched -t devbox\n".into()));
        for login in [Login::Unattended, Login::Probe, Login::Check] {
            assert_eq!(ran(login), (Some(255), String::new()));
        }
        fs::remove_dir_all(&here).unwrap();
    }

    #[test]
    fn waits_longer_each_time_up_to_a_limit() {
        let seconds = |tries, random| after(tries, random).as_secs_f64();
        assert_eq!([0, 1, 2, 3, 6].map(|tries| seconds(tries, 0.5)), [1.0, 2.0, 4.0, 8.0, 64.0]);
        for tries in [7, 20, 64, u32::MAX] {
            assert_eq!(seconds(tries, 0.5), 120.0, "{tries}");
        }
        assert_eq!((seconds(9, 0.0), seconds(9, 1.0)), (90.0, 150.0));
        // a night of it is a few hundred tries
        let (mut waited, mut tries) = (0.0, 0);
        while waited < 10.0 * 3600.0 {
            waited += seconds(tries, 0.5);
            tries += 1;
        }
        assert!(tries < 320, "{tries}");
    }

    #[test]
    fn a_connection_is_dead_once_a_new_one_gets_in_and_it_gets_no_answer() {
        let table = "  sl  local_address rem_address   st tx_queue rx_queue tr tm->when retrnsmt   uid  timeout inode\n\
            0: 0100007F:1F90 00000000:0000 0A 00000000:00000000 00:00000000 00000000  1000        0 11 1 0 100 0 0 10 0\n\
            1: 0100007F:B2C4 0100007F:5606 01 0000002C:00000000 01:00000019 00000003  1000        0 42 2 0 100 0 0 10 0\n";
        let then = flow(table, 42).unwrap();
        let from = IpAddr::from([127, 0, 0, 1]);
        assert_eq!(then, Flow { from, unacknowledged: 0x2c, resent: 3 });
        assert!(then.waits() && !flow(table, 11).unwrap().waits());
        assert_eq!(flow(table, 7), None);
        assert_eq!(then.dead(Flow { resent: 4, ..then }), None);
        assert_eq!(then.dead(Flow { resent: 5, ..then }), Some(true));
        assert_eq!(then.dead(Flow { unacknowledged: 0, resent: 0, ..then }), Some(false));
        assert_eq!(then.dead(Flow { resent: 1, ..then }), Some(false));
    }

    #[test]
    fn a_connection_is_from_an_address() {
        let table = "  sl  local_address rem_address   st tx_queue rx_queue tr tm->when retrnsmt   uid  timeout inode\n\
            0: 0200090A:A7E8 0100090A:5606 01 00000024:00000000 04:00000046 00000000  1000        2 42 3 0 20 4 16 10 -1\n";
        let from = flow(table, 42).unwrap().from;
        assert_eq!(from, "10.9.0.2".parse::<IpAddr>().unwrap());
        let four = "Main:\n  +-- 10.9.0.0/24 2 0 2\n     |-- 10.9.0.2\n        /24 link UNICAST\n     |-- 10.9.0.3\n\
                    \x20       /32 host LOCAL\n     |-- 10.9.0.4\n        /31 link UNICAST\n        /32 host LOCAL\n";
        assert!(!has_address(from, four, ""));
        assert!(has_address("10.9.0.4".parse().unwrap(), four, ""));
        // Nothing to go by isn't a sign that it's gone.
        assert!(has_address(from, "", ""));
        assert!(has_address("127.0.0.53".parse().unwrap(), four, ""));

        let six = table_address("000080FE00000000FFB225002F0CA9FE").unwrap();
        assert_eq!(six, "fe80::25:b2ff:fea9:c2f".parse::<IpAddr>().unwrap());
        assert!(has_address(six, "", "fe800000000000000025b2fffea90c2f 02 40 20 80       cl\n"));
        assert!(!has_address(six, "", "00000000000000000000000000000001 01 80 10 80       lo\n"));
        assert_eq!(table_address("0000000000000000FFFF00000200090A"), Some(from));
        let all = addresses(four, "fe800000000000000025b2fffea90c2f 02 40 20 80       cl\n");
        assert_eq!(all, ["10.9.0.3", "10.9.0.4", "fe80::25:b2ff:fea9:c2f"].map(|one| one.parse().unwrap()).into());
    }

    #[test]
    fn what_makes_a_connection_again_runs_the_connection() {
        let argv = |line: &str| -> Vec<String> { line.split(' ').map(String::from).collect() };
        let again = argv("/usr/bin/insulr terminal attach a1 --in-pane --here --reconnect=devbox -- sh -c ssh");
        assert_eq!(runs(&again), ["sh", "-c", "ssh"]);
        for other in
            ["insulr terminal attach a1 --here -- sh -c --reconnect=devbox", "insulr workspace shell app1", "ssh"]
        {
            assert_eq!(runs(&argv(other)), argv(other));
        }
    }
}
