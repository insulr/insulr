//! Other machines whose insulrd this one's Insulr and `insulr` use: each
//! reached over the user's own ssh, through one connection that forwards
//! that insulrd's socket to a socket here.
//!
//! A host is a machine named by what ssh calls it. Its link is one ssh
//! connection of Insulr's own, with a control socket in the link's
//! directory, never the one the user's `ControlMaster` shares. Over it run
//! one session, `insulr script link` on the host, which keeps that insulrd
//! told of the link, and a forward of that insulrd's socket to a socket in
//! the link's directory. Everything a pane needs then goes through the
//! forwarded socket, as it goes through insulrd's socket on this machine:
//! the host's sshd counts sessions against `MaxSessions`, and doesn't count
//! what a forward carries. Nothing listens on the network, and nothing but
//! ssh authenticates.
//!
//! No file lists the hosts. One is what was connected to: the link's
//! directory says what's linked now, and the state directory remembers the
//! hosts linked before, so that a name given with `--name` still finds its
//! destination once the link is down.

use std::fs::{self, File};
use std::io::{BufReader, Seek, SeekFrom};
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};

use crate::api::{self, Client};
use crate::child::Starts;
use crate::{agents, limited, paths, whole};

/// The variable that names the host `insulr` talks to when `--host`
/// doesn't.
pub const HOST_VAR: &str = "INSULR_HOST";

/// The names of a link's files, short so that their paths fit a socket's
/// address: ssh's control socket, the forwarded socket of the insulrd
/// there, what's written down of the link, what the session on the host
/// said, and what ssh logged of the connection.
const CONTROL: &str = "ctl";
const SOCKET: &str = "sock";
const RECORD: &str = "link.json";
const LOG: &str = "link.log";
const SSH_LOG: &str = "ssh.log";

/// The longest path a unix socket can have, with the byte that ends it.
const SOCKET_PATH: usize = 108;
/// ssh makes its control socket under its name with a dot and 16
/// characters after it, and renames it once it listens.
const CONTROL_SUFFIX: usize = 17;

/// How often ssh asks a quiet host whether it's there, and how many
/// unanswered times end the link: a dead one is noticed within 45 seconds.
const ALIVE_INTERVAL: u32 = 15;
const ALIVE_COUNT: u32 = 3;
/// How long ssh waits for the host to answer at all, as it connects, when
/// the user's configuration doesn't say: a host that's there answers at
/// once, and one that isn't would keep a pane that links again waiting
/// with nothing to show.
const CONNECTS_WITHIN: u32 = 20;

/// The most ssh writes to either of a link's logs. The host's end says one
/// line, after whatever the account's profile there prints, and ssh one for
/// each thing that goes wrong. They're in memory, as all of the runtime
/// directory is, and the host can send as much as it likes: past this ssh
/// logs no more of the connection, and closes the output of the host's
/// end, which ends it. It holds for all that ssh writes, so there has to be
/// room for a long `known_hosts`, which ssh writes anew as hosts change
/// their keys.
const LOG_MOST: u64 = 64 << 20;

/// How long the host's end of the link has to say it's ready, which
/// includes starting insulrd there.
const READY_WITHIN: Duration = Duration::from_secs(30);
/// How long the insulrd at the other end of a link has to answer.
const ANSWERS_WITHIN: Duration = Duration::from_secs(5);
/// How long a login the host dropped before it began waits before each
/// further try.
const DROPPED_WAITS: [Duration; 3] = [Duration::from_secs(1), Duration::from_secs(2), Duration::from_secs(4)];

/// The most characters an error has of what ssh or a host said.
const LONGEST_SAID: usize = 2000;

/// What the host's login shell runs for its end of the link: `insulr script
/// link`, with `insulr` from the `PATH` of the session, from `~/.local/bin`,
/// where `insulr host install` puts it, or from the `PATH` of a login
/// shell. It's one word for whichever shell the account has, and ends with
/// status 127 where there's no `insulr`.
const FAR_LINK: &str = concat!(
    "sh -c '",
    "p=$(command -v insulr 2>/dev/null); ",
    "if [ -z \"$p\" ] && [ -x \"$HOME/.local/bin/insulr\" ]; then p=$HOME/.local/bin/insulr; fi; ",
    "if [ -z \"$p\" ]; then p=$(\"${SHELL:-sh}\" -lc \"command -v insulr\" 2>/dev/null | tail -n 1); fi; ",
    "[ -n \"$p\" ] && [ -x \"$p\" ] || { echo \"no insulr here\" >&2; exit 127; }; ",
    "exec \"$p\" script link'"
);

/// A machine whose insulrd this one uses.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Host {
    /// Its name here: what it's shown as, and its link's directory.
    pub name: String,
    /// What ssh calls it: a `Host` of the user's configuration, or
    /// `user@machine`.
    pub destination: String,
}

/// Whether ssh may ask what it needs to log in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Asks {
    /// On the terminal this runs in, as ssh asks there for a password, a
    /// passphrase, a second factor or a new host's key.
    Here,
    /// Not at all: a login that needs an answer fails.
    Never,
}

/// What `insulr script link` prints on the host once the insulrd there has
/// the link, as one line of JSON.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Ready {
    /// The version of the insulrd there.
    pub version: String,
    /// The requests it knows.
    #[serde(default)]
    pub requests: Vec<String>,
    /// Its socket there.
    pub socket: PathBuf,
    /// The machine's own name for itself.
    #[serde(default)]
    pub host: String,
    /// Whether the link's login came with an ssh agent.
    #[serde(default)]
    pub agent: bool,
}

/// The longest name of a machine that's taken from it, in bytes: as long as
/// Linux has them.
pub const LONGEST_HOST: usize = 64;

impl Ready {
    /// What `line` says, if it's this, with a name for the machine that can
    /// be shown.
    fn read(line: &[u8]) -> Option<Ready> {
        let ready: Ready = serde_json::from_slice(line).ok()?;
        Some(Ready { host: agents::one_line(&ready.host, LONGEST_HOST).unwrap_or_default(), ..ready })
    }
}

/// What's written down of a link, in its directory while it's there and in
/// the state directory afterwards.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Record {
    pub name: String,
    pub destination: String,
    /// The machine's own name for itself, once its end of the link said.
    #[serde(default)]
    pub host: String,
    /// The version of the insulrd there.
    #[serde(default)]
    pub version: String,
    /// That insulrd's socket there, which the link forwards.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub socket: Option<PathBuf>,
    /// Whether the link's login came with an ssh agent, which the
    /// terminals there then use.
    #[serde(default)]
    pub agent: bool,
    /// When the link came up, in seconds since 1970.
    #[serde(default)]
    pub since: u64,
}

/// How much of a link is there.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum State {
    /// The ssh connection is up, the host's end of the link runs, and the
    /// insulrd there answers through the forwarded socket.
    Up,
    /// The ssh connection is up and the rest isn't: the host has no
    /// `insulr`, or the insulrd there has gone.
    Ssh,
    /// No ssh connection.
    Down,
}

impl State {
    pub fn name(self) -> &'static str {
        match self {
            State::Up => "up",
            State::Ssh => "ssh only",
            State::Down => "down",
        }
    }
}

/// A host that was connected to, and how much of its link is there now.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Listed {
    pub record: Record,
    pub state: State,
}

/// A step of bringing a link up, which `say` is told of as it's taken.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Step {
    pub text: String,
    /// It waits on something other than ssh: another insulr linking to the
    /// host, or the time before trying again. What says nothing of the
    /// other steps, such as a pane, says these, or it would show nothing
    /// for as long as it waits.
    pub waits: bool,
}

impl Step {
    fn doing(text: String) -> Step {
        Step { text, waits: false }
    }

    fn waiting(text: String) -> Step {
        Step { text, waits: true }
    }
}

impl std::fmt::Display for Step {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.text)
    }
}

/// A link that's up.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Link {
    pub record: Record,
    /// It was up already.
    pub already: bool,
    /// The requests this build knows that the insulrd there doesn't.
    pub lacking: Vec<String>,
}

/// Held while a host's link is made or taken down, so that several asking
/// at once make one ssh connection.
pub struct Lock(#[allow(dead_code)] File);

/// A host where ssh finds no `insulr` to start the far end of a link with:
/// `insulr host install` puts it there.
#[derive(Debug)]
pub struct NoInsulr {
    pub destination: String,
}

impl std::fmt::Display for NoInsulr {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{} has no insulr; `insulr host install {}` puts it there", self.destination, self.destination)
    }
}

impl std::error::Error for NoInsulr {}

/// Whether `e` is, or was caused by, a host having no `insulr`.
pub fn no_insulr(e: &anyhow::Error) -> bool {
    e.chain().any(|cause| cause.is::<NoInsulr>())
}

/// `destination` as a name here: with what a file's name can't have
/// replaced, as `paths::machine_name` does.
pub fn name_of(destination: &str) -> String {
    paths::machine_name(destination)
}

/// Fails unless `destination` is something ssh could take for a machine,
/// and never for an option.
pub fn check_destination(destination: &str) -> Result<()> {
    if destination.is_empty() {
        bail!("a host needs what ssh calls it, such as devbox or me@build.example.org");
    }
    if destination.starts_with('-') {
        bail!("{destination:?} can't name a host: it starts with a dash, as an option does");
    }
    if destination.chars().any(|c| c.is_whitespace() || c.is_control()) {
        bail!("{destination:?} can't name a host: it has a space in it");
    }
    Ok(())
}

/// Fails unless `name` can be a host's name here: a file's name, of 64
/// characters at most.
pub fn check_name(name: &str) -> Result<()> {
    if name.is_empty() || name.len() > 64 || name.starts_with('-') || name != paths::machine_name(name) {
        bail!(
            "{name:?} can't name a host: 1 to 64 letters, digits, dots, dashes, and underscores, not starting with a dash or a dot"
        );
    }
    Ok(())
}

impl Host {
    /// The host ssh calls `destination`, named `name` here, or after its
    /// destination.
    pub fn new(destination: &str, name: Option<&str>) -> Result<Host> {
        check_destination(destination)?;
        let name = match name {
            Some(name) => {
                check_name(name)?;
                name.to_string()
            }
            None => name_of(destination),
        };
        Ok(Host { name, destination: destination.to_string() })
    }

    /// The host `word` stands for, as `--host` gives it: one that was
    /// connected to, by its name here or by what ssh calls it, else the
    /// machine ssh calls `word`.
    pub fn named(word: &str) -> Result<Host> {
        let known = known();
        let found = known
            .iter()
            .find(|record| record.name == word)
            .or_else(|| known.iter().find(|record| record.destination == word));
        match found {
            Some(record) => Ok(Host { name: record.name.clone(), destination: record.destination.clone() }),
            None => Host::new(word, None),
        }
    }

    /// The machine's own name for itself, as its end of a link last said.
    pub fn machine(&self) -> Option<String> {
        known().into_iter().find(|record| record.name == self.name).map(|record| record.host).filter(|h| !h.is_empty())
    }

    /// The link's directory.
    pub fn dir(&self) -> PathBuf {
        dir_in(&links_dir(), &self.name)
    }

    /// The socket here that reaches the insulrd there while the link is
    /// up: what `INSULR_SOCKET` names for it.
    pub fn socket(&self) -> PathBuf {
        self.dir().join(SOCKET)
    }

    /// What the host's end of the link and ssh said as the link came up.
    pub fn log(&self) -> PathBuf {
        self.dir().join(LOG)
    }

    fn control(&self) -> PathBuf {
        self.dir().join(CONTROL)
    }

    /// What's written down of the link, while its directory is there.
    pub fn record(&self) -> Option<Record> {
        read_record(&self.dir().join(RECORD))
    }

    /// The insulrd there, through the link.
    pub fn client(&self) -> Result<Client> {
        Client::connect_at(&self.socket()).map_err(|_| self.no_link())
    }

    /// What says there's no link, and how to make one.
    pub fn no_link(&self) -> anyhow::Error {
        anyhow::anyhow!("no link to {}; `insulr host connect {}` makes one", self.name, self.destination)
    }

    /// The version of the insulrd there and the requests it knows, when it
    /// answers through the link.
    pub fn answers(&self) -> Option<(String, Vec<String>)> {
        let mut client = Client::connect_at(&self.socket()).ok()?;
        client.set_timeout(ANSWERS_WITHIN).ok()?;
        client.hello().ok()
    }

    /// How much of the link is there: whether ssh's control socket
    /// answers, the host's end runs, and the insulrd there answers.
    pub fn state(&self) -> State {
        if !self.master_answers() {
            State::Down
        } else if self.session_runs() && self.answers().is_some() {
            State::Up
        } else {
            State::Ssh
        }
    }

    /// ssh with the link's control socket, and without what the user's
    /// configuration would add to a connection that's Insulr's own: a
    /// command of its own to run, or a terminal to run it in. It stays
    /// after what starts it, and ends when told to, whatever signals that
    /// one blocks.
    fn ssh(&self) -> Command {
        let mut ssh = Command::new("ssh");
        ssh.takes_signals();
        ssh.arg("-o").arg(format!("ControlPath={}", self.control().display()));
        ssh.args(["-o", "RemoteCommand=none", "-o", "RequestTTY=no"]);
        ssh
    }

    /// A command for the host's login shell, run over the link's ssh
    /// connection, which must be up. It asks nothing: the connection has
    /// logged in.
    pub fn over_ssh(&self, command: &str) -> Command {
        let mut ssh = self.ssh();
        ssh.args(["-o", "ControlMaster=no", "-o", "BatchMode=yes", "-T", "--", &self.destination, command]);
        ssh
    }

    /// Asks the ssh connection's own process something (`-O`), quietly.
    fn asks_master(&self, what: &[&str]) -> std::io::Result<std::process::Output> {
        self.ssh().arg("-O").args(what).arg("--").arg(&self.destination).stdin(Stdio::null()).output()
    }

    fn master_answers(&self) -> bool {
        fs::symlink_metadata(self.control()).is_ok()
            && self.asks_master(&["check"]).is_ok_and(|said| said.status.success())
    }

    /// Whether the session that is the host's end of the link runs: it
    /// holds a lock on what it writes to, for as long as it lasts.
    fn session_runs(&self) -> bool {
        let Ok(log) = File::open(self.log()) else { return false };
        log.try_lock().is_err()
    }

    /// Waits for whatever else is making or taking down this host's link,
    /// saying so when it has to wait.
    pub fn lock(&self, say: &mut dyn FnMut(&Step)) -> Result<Lock> {
        paths::private_runtime_dir()?;
        let dir = self.dir();
        if !fits(&dir) {
            bail!(
                "{} is too long for a socket's path; a shorter XDG_RUNTIME_DIR would fit the link's sockets",
                dir.display()
            );
        }
        let links = links_dir();
        fs::DirBuilder::new().recursive(true).mode(0o700).create(&links)?;
        let name = format!("{}.lock", dir.file_name().unwrap_or_default().to_string_lossy());
        let lock =
            fs::OpenOptions::new().create(true).truncate(false).write(true).mode(0o600).open(links.join(name))?;
        if lock.try_lock().is_err() {
            say(&Step::waiting(format!("Waiting for another insulr that's connecting to {}", self.name)));
            lock.lock().context("waiting for the host's lock")?;
        }
        Ok(Lock(lock))
    }

    /// Brings up the ssh connection the link runs over, unless it's up:
    /// one of Insulr's own, that stays after this returns, that looks for a
    /// dead host every 15 seconds, and is the user's configuration
    /// otherwise. A login the host dropped before it began, as sshd does
    /// with more logins at once than `MaxStartups` allows, is tried again a
    /// few times. One that failed or was given up isn't.
    pub fn master(&self, asks: Asks, say: &mut dyn FnMut(&Step)) -> Result<()> {
        if self.master_answers() {
            return Ok(());
        }
        let dir = self.dir();
        fs::DirBuilder::new().recursive(true).mode(0o700).create(&dir)?;
        // Left by a connection that died without tidying up.
        let _ = fs::remove_file(self.control());
        let log = dir.join(SSH_LOG);
        let _ = fs::remove_file(&log);
        say(&Step::doing(format!("Connecting to {} over ssh", self.destination)));
        let timeout = self.connect_timeout();
        let mut waits = DROPPED_WAITS.iter();
        loop {
            let mut ssh = self.ssh();
            ssh.args(["-o", "ControlMaster=yes", "-o", "ControlPersist=yes"])
                .arg("-o")
                .arg(format!("ServerAliveInterval={ALIVE_INTERVAL}"))
                .arg("-o")
                .arg(format!("ServerAliveCountMax={ALIVE_COUNT}"))
                .args(["-o", "ClearAllForwardings=yes", "-o", "StreamLocalBindUnlink=yes"]);
            if let Some(seconds) = timeout {
                ssh.arg("-o").arg(format!("ConnectTimeout={seconds}"));
            }
            if asks == Asks::Never {
                ssh.args(["-o", "BatchMode=yes"]);
            }
            // What ssh asks, it asks on the terminal itself, and it says
            // there what it waits for, such as a key to be touched, while
            // that's its standard error. What it logs, why a login failed
            // included, goes to the link's directory, for the line that
            // says so. Its input is none, or it would take what's typed
            // ahead for the host.
            let before = fs::metadata(&log).map_or(0, |log| log.len());
            ssh.arg("-E").arg(&log).args(["--", &self.destination, "true"]);
            ssh.stdin(Stdio::null()).stdout(Stdio::null());
            // This one writes what the sessions over it print, too.
            ssh.limits_written(LOG_MOST);
            if asks == Asks::Never {
                ssh.stderr(Stdio::null());
            }
            let status = ssh.status().context("running ssh")?;
            if status.success() && self.master_answers() {
                break;
            }
            let said = end_of(&log, before);
            let Some(wait) = waits.next().filter(|_| dropped_before_login(&said)) else {
                let said = last_lines(&said, 3);
                let why = if said.is_empty() { format!("ssh ended with {status}") } else { said };
                bail!("couldn't connect to {}: {why}", self.destination);
            };
            let seconds = wait.as_secs();
            say(&Step::waiting(format!(
                "{} closed the connection before the login; trying again in {seconds} s",
                self.destination
            )));
            std::thread::sleep(*wait);
        }
        if self.record().is_none_or(|record| record.destination != self.destination) {
            let record = Record { name: self.name.clone(), destination: self.destination.clone(), ..Record::default() };
            write_private(&dir.join(RECORD), &serde_json::to_vec(&record)?)?;
        }
        Ok(())
    }

    /// The `ConnectTimeout` the link's connection gets: none when the
    /// user's configuration has one for the host, or when ssh can't say.
    fn connect_timeout(&self) -> Option<u32> {
        let said = Command::new("ssh").args(["-G", "--", &self.destination]).stdin(Stdio::null()).output().ok()?;
        let config = String::from_utf8_lossy(&said.stdout);
        let set = config.lines().find_map(|line| line.strip_prefix("connecttimeout "))?;
        (said.status.success() && set.trim() == "none").then_some(CONNECTS_WITHIN)
    }

    /// Starts the host's end of the link over the ssh connection: one
    /// session that stays, belongs to no terminal here, and writes to the
    /// link's log. Returns what it says once the insulrd there has the
    /// link.
    fn session(&self) -> Result<Ready> {
        let path = self.log();
        // A new file each time: one still held belongs to a session that's
        // on its way out.
        let _ = fs::remove_file(&path);
        let log = fs::OpenOptions::new().create_new(true).append(true).mode(0o600).open(&path)?;
        log.try_lock().context("locking the link's log")?;
        let mut ssh = self.over_ssh(FAR_LINK);
        ssh.stdin(Stdio::null()).stdout(log.try_clone()?).stderr(log);
        // A session of its own, which the terminal this runs in closing
        // doesn't hang up.
        ssh.own_session().limits_written(LOG_MOST);
        let mut said = BufReader::new(File::open(&path)?);
        let mut line = Vec::new();
        let mut session = ssh.spawn().context("starting ssh")?;
        let until = Instant::now() + READY_WITHIN;
        loop {
            let ended = session.try_wait()?;
            // One that has no end yet is read on once there's more of it.
            while limited::line(&mut said, &mut line)? > 0 {
                if let Some(ready) = Ready::read(&line) {
                    std::thread::spawn(move || session.wait());
                    return Ok(ready);
                }
                if line.ends_with(b"\n") || line.len() >= limited::LONGEST_LINE {
                    line.clear();
                }
            }
            if let Some(status) = ended {
                if status.code() == Some(127) {
                    return Err(NoInsulr { destination: self.destination.clone() }.into());
                }
                let said = last_lines(&end_of(&path, 0), 5);
                let why = if said.is_empty() { format!("ssh ended with {status}") } else { said };
                bail!("insulr on {} couldn't start its end of the link: {why}", self.destination);
            }
            if Instant::now() >= until {
                let _ = session.kill();
                let _ = session.wait();
                let waited = READY_WITHIN.as_secs();
                bail!("insulr on {} wasn't ready within {waited} s; see {}", self.destination, path.display());
            }
            std::thread::sleep(Duration::from_millis(30));
        }
    }

    /// Forwards the socket at `far` on the host to the link's socket
    /// here, in place of what the connection forwarded there before.
    fn forward(&self, far: &Path, before: Option<&Path>) -> Result<()> {
        let socket = self.socket();
        let spec = |far: &Path| format!("{}:{}", socket.display(), far.display());
        if spec(far).matches(':').count() != 1 {
            bail!("ssh can't forward {} to {}: one of them has a colon in it", far.display(), socket.display());
        }
        if let Some(before) = before {
            let _ = self.asks_master(&["cancel", "-L", &spec(before)]);
        }
        let _ = fs::remove_file(&socket);
        let said = self.asks_master(&["forward", "-L", &spec(far)]).context("running ssh")?;
        if !said.status.success() {
            let why = String::from_utf8_lossy(&said.stderr);
            bail!("ssh couldn't forward insulrd's socket from {}: {}", self.destination, last_lines(&why, 3));
        }
        Ok(())
    }

    /// Brings the link up, in the steps `say` is told of, each as a line:
    /// waits for whatever else connects to this host, and when the link
    /// isn't up already, brings up the ssh connection, starts the host's
    /// end over it, forwards the socket of the insulrd there, asks that
    /// insulrd which it is, and writes the link down. What's there of an
    /// earlier link is kept: an ssh connection that's up isn't logged in
    /// again.
    pub fn connect(&self, asks: Asks, say: &mut dyn FnMut(&Step)) -> Result<Link> {
        let _lock = self.lock(say)?;
        let known = self.record();
        if let Some(other) = known.as_ref().filter(|record| record.destination != self.destination)
            && self.master_answers()
        {
            bail!(
                "{} is the name of the link to {}; `insulr host disconnect {}` ends that one, or --name gives this one another",
                self.name,
                other.destination,
                self.name
            );
        }
        let was = self.state();
        if was == State::Up
            && let Some((version, requests)) = self.answers()
        {
            let record = known.unwrap_or_else(|| Record {
                name: self.name.clone(),
                destination: self.destination.clone(),
                version,
                ..Record::default()
            });
            return Ok(Link { record, already: true, lacking: api::unknown_to(&requests) });
        }
        self.master(asks, say)?;
        if was != State::Down {
            say(&Step::doing(format!("The ssh connection to {} is up already", self.destination)));
        }
        // A session that still runs has the insulrd there, or is starting
        // it again: what it said holds.
        let running = known.as_ref().filter(|record| self.session_runs() && record.socket.is_some());
        let before = known.as_ref().and_then(|record| record.socket.clone());
        let (host, far, agent) = match running {
            Some(record) => (record.host.clone(), record.socket.clone().unwrap_or_default(), record.agent),
            None => {
                say(&Step::doing(format!("Starting insulr's end of the link on {}", self.destination)));
                let ready = self.session()?;
                (ready.host, ready.socket, ready.agent)
            }
        };
        say(&Step::doing(format!("Forwarding insulrd's socket there, {}", far.display())));
        self.forward(&far, before.as_deref())?;
        let until = Instant::now() + ANSWERS_WITHIN;
        let (version, requests) = loop {
            match self.answers() {
                Some(hello) => break hello,
                None if Instant::now() < until => std::thread::sleep(Duration::from_millis(100)),
                None => bail!(
                    "the insulrd on {} doesn't answer through the link; `insulr host disconnect {}` ends it to start over",
                    self.destination,
                    self.name
                ),
            }
        };
        let since = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |since| since.as_secs());
        let record = Record {
            name: self.name.clone(),
            destination: self.destination.clone(),
            host,
            version,
            socket: Some(far),
            agent,
            since,
        };
        let line = serde_json::to_vec(&record)?;
        write_private(&self.dir().join(RECORD), &line)?;
        // For the next time, when the link is down and only the name is
        // given.
        let _ = write_private(&remembered_dir().join(format!("{}.json", self.name)), &line);
        Ok(Link { record, already: false, lacking: api::unknown_to(&requests) })
    }

    /// Takes the link down: ends the ssh connection, and with it the
    /// host's end and the forward, and removes the link's files. The
    /// terminals there keep running. Says whether there was anything to
    /// take down.
    pub fn disconnect(&self, say: &mut dyn FnMut(&Step)) -> Result<bool> {
        let _lock = self.lock(say)?;
        let dir = self.dir();
        let was = self.master_answers();
        if was {
            let _ = self.asks_master(&["exit"]);
            // ssh removes its socket as it goes.
            let until = Instant::now() + Duration::from_secs(3);
            while fs::symlink_metadata(self.control()).is_ok() && Instant::now() < until {
                std::thread::sleep(Duration::from_millis(20));
            }
        }
        let had = fs::symlink_metadata(&dir).is_ok();
        for file in [CONTROL, SOCKET, RECORD, LOG, SSH_LOG] {
            let _ = fs::remove_file(dir.join(file));
        }
        let _ = fs::remove_dir(&dir);
        Ok(was || had)
    }

    /// Forgets the host: what the state directory remembers of it. Says
    /// whether it remembered any.
    pub fn forget(&self) -> bool {
        fs::remove_file(remembered_dir().join(format!("{}.json", self.name))).is_ok()
    }
}

/// Where the links' directories are: `hosts` in the runtime directory.
fn links_dir() -> PathBuf {
    paths::runtime_dir().join("hosts")
}

/// Where the hosts connected to before are remembered: `hosts` in the
/// state directory, a file for each.
fn remembered_dir() -> PathBuf {
    paths::state_dir().join("hosts")
}

/// Whether the sockets of a link in `dir` have paths short enough.
fn fits(dir: &Path) -> bool {
    dir.as_os_str().len() + 1 + CONTROL.len() + CONTROL_SUFFIX < SOCKET_PATH
}

/// The directory in `links` of the link to the host named `name`: its
/// name, or a hash of it where the name would make its sockets' paths too
/// long.
fn dir_in(links: &Path, name: &str) -> PathBuf {
    let plain = links.join(name);
    if fits(&plain) {
        return plain;
    }
    // FNV-1a, which needs nothing but arithmetic.
    let hash =
        name.bytes().fold(0xcbf2_9ce4_8422_2325u64, |hash, b| (hash ^ u64::from(b)).wrapping_mul(0x100_0000_01b3));
    links.join(format!("h{hash:016x}"))
}

fn read_record(path: &Path) -> Option<Record> {
    serde_json::from_slice(&fs::read(path).ok()?).ok()
}

fn write_private(path: &Path, contents: &[u8]) -> Result<()> {
    whole::write_private(path, contents).with_context(|| format!("writing {}", path.display()))
}

/// What's written down of the hosts: those with a link's directory, then
/// those only remembered, each once.
fn known() -> Vec<Record> {
    let read = |dir: PathBuf, file: fn(PathBuf) -> PathBuf| -> Vec<Record> {
        let Ok(entries) = fs::read_dir(dir) else { return Vec::new() };
        // Not one that's being written (see `whole`), or was when its
        // writer was stopped.
        let entries = entries.flatten().filter(|entry| !entry.file_name().as_encoded_bytes().starts_with(b"."));
        entries.filter_map(|entry| read_record(&file(entry.path()))).collect()
    };
    let mut known = read(links_dir(), |dir| dir.join(RECORD));
    for record in read(remembered_dir(), |file| file) {
        if !known.iter().any(|linked| linked.name == record.name) {
            known.push(record);
        }
    }
    known.retain(|record| check_name(&record.name).is_ok() && check_destination(&record.destination).is_ok());
    known
}

/// Whether a host was connected to as `name`, by its name here: one a pane
/// can link to again without being told what ssh calls it. Nothing is
/// asked of ssh or the host.
pub fn is_known(name: &str) -> bool {
    known().iter().any(|record| record.name == name)
}

/// The hosts that were connected to, by name, each with how much of its
/// link is there.
pub fn list() -> Vec<Listed> {
    let mut hosts: Vec<Listed> = known()
        .into_iter()
        .map(|record| {
            let host = Host { name: record.name.clone(), destination: record.destination.clone() };
            Listed { state: host.state(), record }
        })
        .collect();
    hosts.sort_by(|a, b| a.record.name.cmp(&b.record.name));
    hosts
}

/// Whether what ssh said is of a login the host dropped before it began:
/// the connection closed before the host said which sshd it is, as it does
/// past `MaxStartups`. Nothing was asked and nothing refused, so trying
/// again is safe.
fn dropped_before_login(said: &str) -> bool {
    said.lines().any(|line| {
        line.contains("_exchange_identification:")
            && (line.contains("Connection closed") || line.contains("Connection reset"))
    })
}

/// The last `count` lines of `said` that say something, as one line: its
/// end, when it's longer than an error can be read at.
fn last_lines(said: &str, count: usize) -> String {
    let lines: Vec<&str> = said.lines().map(str::trim).filter(|line| !line.is_empty()).collect();
    let last = lines[lines.len().saturating_sub(count)..].join("; ");
    match last.char_indices().rev().nth(LONGEST_SAID) {
        Some((at, before)) => format!("…{}", &last[at + before.len_utf8()..]),
        None => last,
    }
}

/// The end of what a link's log at `path` has after its first `before`
/// bytes.
fn end_of(path: &Path, before: u64) -> String {
    let Ok(mut log) = File::open(path) else { return String::new() };
    let _ = log.seek(SeekFrom::Start(before));
    String::from_utf8_lossy(&limited::end(log)).into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::child::tests::write_script;
    use crate::signals::{self, Signal};

    #[test]
    fn a_machine_names_itself_in_plain_text() {
        let host = |host: &str| {
            let line = serde_json::json!({ "version": "1.2.3", "socket": "/run/insulr.sock", "host": host });
            Ready::read(line.to_string().as_bytes()).unwrap().host
        };
        assert_eq!(host("devbox"), "devbox");
        assert_eq!(host("\u{202e}dev\x1b\u{9b}box\u{200b}"), "devbox");
        assert_eq!(host(&"x".repeat(1000)), "x".repeat(LONGEST_HOST));
        assert_eq!(Ready::read(b"Welcome to devbox"), None);
    }

    #[test]
    fn a_destination_names_a_host_and_its_directory() {
        assert_eq!(name_of("devbox"), "devbox");
        assert_eq!(name_of("me@build.example.org"), "me_build.example.org");
        assert_eq!(name_of("ssh://me@build.example.org:2222"), "ssh___me_build.example.org_2222");
        let host = Host::new("me@build.example.org", None).unwrap();
        assert_eq!((host.name.as_str(), host.destination.as_str()), ("me_build.example.org", "me@build.example.org"));
        let host = Host::new("me@build.example.org", Some("build")).unwrap();
        assert_eq!(host.name, "build");
        for bad in ["", "-oProxyCommand=sh", "two words", "a\tb", "a\nb"] {
            assert!(Host::new(bad, None).is_err(), "{bad:?}");
        }
        for bad in ["", "-x", "a/b", "..", ".hidden", "a b", &"n".repeat(65)] {
            assert!(Host::new("devbox", Some(bad)).is_err(), "{bad:?}");
        }
    }

    // One made again under a terminal is started with the signals that the
    // terminal's `insulr` reads blocked.
    #[test]
    fn ssh_takes_the_signals_its_starter_blocks() {
        let bin = std::env::temp_dir().join(format!("insulr-ssh-signals-test-{}", std::process::id()));
        fs::create_dir_all(&bin).unwrap();
        write_script(&bin.join("ssh"), "#!/bin/sh\ngrep SigBlk /proc/self/status\n");
        let path = format!("{}:{}", bin.display(), std::env::var("PATH").unwrap());
        signals::block(&[Signal::TERM]);
        let out = Host::new("devbox", None).unwrap().ssh().env("PATH", path).output().unwrap();
        assert_eq!(String::from_utf8_lossy(&out.stdout).split_whitespace().last(), Some("0000000000000000"));
        fs::remove_dir_all(&bin).unwrap();
    }

    #[test]
    fn a_links_sockets_always_fit_a_sockets_path() {
        let links = Path::new("/run/user/1000/insulr/hosts");
        assert_eq!(dir_in(links, "devbox"), links.join("devbox"));
        // ssh's own temporary name for the control socket is the longest.
        let longest = |dir: &Path| dir.as_os_str().len() + 1 + CONTROL.len() + CONTROL_SUFFIX;
        let long = "me_a-rather-long-machine-name.with.a.long.domain.example.org";
        let hashed = dir_in(links, long);
        assert_ne!(hashed, links.join(long));
        assert!(longest(&hashed) < SOCKET_PATH, "{}", hashed.display());
        assert_eq!(hashed, dir_in(links, long));
        assert_ne!(hashed, dir_in(links, &format!("{long}2")));
        let name = hashed.file_name().unwrap().to_str().unwrap();
        assert!(name.len() == 17 && name.starts_with('h'), "{name}");
        // The longest name that fits keeps its own.
        let room = SOCKET_PATH - 1 - (links.as_os_str().len() + 1) - (1 + CONTROL.len() + CONTROL_SUFFIX);
        assert_eq!(dir_in(links, &"n".repeat(room)), links.join("n".repeat(room)));
        assert_ne!(dir_in(links, &"n".repeat(room + 1)), links.join("n".repeat(room + 1)));
        // A runtime directory too deep for any name says so.
        let deep = PathBuf::from(format!("/tmp/{}/insulr/hosts", "d".repeat(80)));
        assert!(!fits(&dir_in(&deep, "devbox")));
    }

    #[test]
    fn only_a_login_dropped_before_it_began_is_tried_again() {
        let dropped = [
            "kex_exchange_identification: Connection closed by remote host\nConnection closed by 10.0.0.9 port 22",
            "kex_exchange_identification: read: Connection reset by peer\nConnection reset by 10.0.0.9 port 22",
            "ssh_exchange_identification: Connection closed by remote host",
        ];
        for said in dropped {
            assert!(dropped_before_login(said), "{said}");
        }
        let not = [
            "me@devbox: Permission denied (publickey,password).",
            "Received disconnect from 10.0.0.9 port 22:2: Too many authentication failures",
            "Connection closed by 10.0.0.9 port 22",
            "ssh: connect to host devbox port 22: Connection refused",
            "ssh: Could not resolve hostname devbox: Name or service not known",
            "Host key verification failed.",
            "",
        ];
        for said in not {
            assert!(!dropped_before_login(said), "{said}");
        }
    }

    #[test]
    fn what_ssh_said_last_is_the_reason() {
        let said = "Warning: Permanently added 'devbox' (ED25519) to the list of known hosts.\r\n\n me@devbox: Permission denied (publickey).\n";
        assert_eq!(last_lines(said, 1), "me@devbox: Permission denied (publickey).");
        assert_eq!(last_lines("", 3), "");
        assert_eq!(last_lines("a\nb\nc", 2), "b; c");
        assert_eq!(last_lines(&"é".repeat(LONGEST_SAID), 1), "é".repeat(LONGEST_SAID));
        assert_eq!(last_lines(&"é".repeat(LONGEST_SAID + 1), 1), format!("…{}", "é".repeat(LONGEST_SAID)));
    }

    #[test]
    fn the_ready_line_and_the_record_are_json() {
        let line = r#"{"version":"0.3.0","requests":["hello","link"],"socket":"/run/user/1001/insulr/daemon.sock","host":"devbox","agent":true}"#;
        let ready: Ready = serde_json::from_str(line).unwrap();
        assert_eq!((ready.host.as_str(), ready.agent), ("devbox", true));
        assert_eq!(serde_json::to_string(&ready).unwrap(), line);
        // A newer insulr's, with what this one doesn't know.
        let newer = r#"{"version":"9.0.0","socket":"/run/user/1001/insulr/daemon.sock","relay":{"port":1}}"#;
        assert_eq!(serde_json::from_str::<Ready>(newer).unwrap().version, "9.0.0");
        // What a login shell prints around it isn't one.
        for noise in ["Last login: Sat Dec  5", "{}", r#"{"motd":"hi"}"#, "[1] 42"] {
            assert!(serde_json::from_str::<Ready>(noise).is_err(), "{noise}");
        }
        // One written as only the ssh connection was up.
        let early: Record = serde_json::from_str(r#"{"name":"devbox","destination":"me@devbox"}"#).unwrap();
        assert_eq!((early.socket, early.since, early.host.as_str()), (None, 0, ""));
    }

    #[test]
    fn the_far_command_is_one_word_for_any_shell() {
        // Inside single quotes, with none of its own, and nothing csh
        // would take for history.
        let inner = FAR_LINK.strip_prefix("sh -c '").and_then(|rest| rest.strip_suffix('\'')).unwrap();
        assert!(!inner.contains('\'') && !inner.contains('!'), "{inner}");
    }
}
