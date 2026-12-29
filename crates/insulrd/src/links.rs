//! The links an Insulr on another machine reaches this insulrd through
//! (see `insulr_core::hosts`), and what a terminal opened through one gets
//! of this machine in place of its opener's.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};

use insulr_core::terminals::{self, Open};

use crate::state::Locked;

/// The `PATH` of a terminal opened as a login when insulrd has none of its
/// own to give it.
const PATH: &str = "/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin";

/// What insulrd's environment has that a terminal opened as a login
/// doesn't get: what describes the login or the display insulrd was started
/// from, the terminal it was started in, and what the service manager gave
/// insulrd for itself. A name ending in `*` stands for every variable that
/// starts so.
const NOT_A_LOGINS: [&str; 20] = [
    "SSH_*",
    "DISPLAY",
    "WAYLAND_DISPLAY",
    "XDG_SESSION_*",
    "INSULR_*",
    "TERM",
    "PWD",
    "OLDPWD",
    "SHLVL",
    "_",
    "NOTIFY_SOCKET",
    "LISTEN_*",
    "FDSTORE",
    "JOURNAL_STREAM",
    "INVOCATION_ID",
    "MANAGERPID",
    "SYSTEMD_EXEC_PID",
    "MEMORY_PRESSURE_*",
    "WATCHDOG_*",
    "CREDENTIALS_DIRECTORY",
];

/// The links open now, oldest first.
pub struct Links {
    known: Mutex<Vec<Link>>,
    next: AtomicU64,
    /// Where a terminal opened as a login finds an ssh agent, whichever
    /// link is open: a link to the socket of the newest link's agent, which
    /// isn't there while no link has one.
    agent: PathBuf,
}

struct Link {
    number: u64,
    agent: Option<PathBuf>,
    env: Vec<(String, String)>,
}

impl Links {
    /// With `agent` as what the terminals' `SSH_AUTH_SOCK` names. One an
    /// insulrd before this one left there goes: its links went with it.
    pub fn new(agent: PathBuf) -> Links {
        let _ = fs::remove_file(&agent);
        Links { known: Mutex::default(), next: AtomicU64::new(1), agent }
    }

    /// Takes a link whose login has the ssh agent at `agent` and the
    /// environment `env`. The number is for `remove`.
    pub fn add(&self, agent: Option<PathBuf>, env: Vec<(String, String)>) -> u64 {
        let number = self.next.fetch_add(1, Ordering::Relaxed);
        let mut known = self.known.locked();
        known.push(Link { number, agent, env });
        self.point(&known);
        number
    }

    /// The link `number` has closed.
    pub fn remove(&self, number: u64) {
        let mut known = self.known.locked();
        known.retain(|link| link.number != number);
        self.point(&known);
    }

    /// How many are open.
    pub fn count(&self) -> usize {
        self.known.locked().len()
    }

    #[cfg(test)]
    pub fn agent(&self) -> &Path {
        &self.agent
    }

    /// Points the terminals' `SSH_AUTH_SOCK` at the agent of the newest
    /// link that has one, or at nothing.
    fn point(&self, known: &[Link]) {
        let agent = known.iter().rev().find_map(|link| link.agent.as_deref());
        if fs::read_link(&self.agent).ok().as_deref() == agent {
            return;
        }
        let Some(agent) = agent else {
            let _ = fs::remove_file(&self.agent);
            return;
        };
        // Made beside it and moved over it, so that the name always leads
        // somewhere.
        let new = self.agent.with_extension("new");
        let _ = fs::remove_file(&new);
        let pointed = self
            .agent
            .parent()
            .map_or(Ok(()), fs::create_dir_all)
            .and_then(|()| std::os::unix::fs::symlink(agent, &new))
            .and_then(|()| fs::rename(&new, &self.agent));
        if let Err(e) = pointed {
            tracing::warn!("pointing {} at {}: {e}", self.agent.display(), agent.display());
        }
    }

    /// `open`, which asks for a login (see `Open::login`), with the
    /// environment and the command insulrd gives one here.
    pub fn login(&self, mut open: Open) -> Open {
        // A language this machine hasn't got would have each program say
        // so as it starts. Its own stands then.
        if let Some(locales) = locales() {
            open.env.retain(|(name, value)| !is_locale(name) || has_locale(&locales, value));
        }
        let link = self.known.locked().last().map(|link| link.env.clone()).unwrap_or_default();
        let mut open = login(open, std::env::vars_os().filter_map(both), Account::own().as_ref(), &link, &self.agent);
        // The `insulr` beside insulrd, as `insulr host install` puts them,
        // for what Insulr runs there and the commands its panes' programs
        // run, where the login's `PATH` doesn't have it.
        let beside = std::env::current_exe().ok().and_then(|exe| exe.parent().map(Path::to_path_buf));
        if let Some(dir) = beside.filter(|dir| dir.join("insulr").is_file()) {
            with_path(&mut open.env, &dir);
        }
        open
    }
}

/// The locales this machine has, as `locale -a` lists them, when it can
/// say. Without it, as with musl, which takes any name, there's nothing
/// to leave out.
fn locales() -> Option<Vec<String>> {
    let listed = std::process::Command::new("locale")
        .arg("-a")
        .stdin(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .output()
        .ok()
        .filter(|listed| listed.status.success())?;
    Some(String::from_utf8_lossy(&listed.stdout).lines().map(normal_locale).collect())
}

/// Whether the variable `name` names a locale: `LANG` or one of the `LC_`
/// variables.
fn is_locale(name: &str) -> bool {
    name == "LANG" || name.starts_with("LC_")
}

/// Whether `value`, a locale variable's, names one of `locales`, or one
/// every C library has.
fn has_locale(locales: &[String], value: &str) -> bool {
    let value = normal_locale(value.trim());
    value.is_empty() || value == "C" || value == "POSIX" || locales.contains(&value)
}

/// The locale `name` with its codeset written as the C library compares
/// it, and as `locale -a` lists it: `en_US.UTF-8` is `en_US.utf8`.
fn normal_locale(name: &str) -> String {
    let (name, modifier) = name.split_once('@').map_or((name, None), |(name, modifier)| (name, Some(modifier)));
    let mut normal = match name.split_once('.') {
        Some((base, codeset)) => {
            let codeset: String =
                codeset.chars().filter(char::is_ascii_alphanumeric).map(|c| c.to_ascii_lowercase()).collect();
            format!("{base}.{codeset}")
        }
        None => name.to_string(),
    };
    if let Some(modifier) = modifier {
        normal = format!("{normal}@{modifier}");
    }
    normal
}

/// `env` with `dir` at the end of its `PATH`, unless it's there already.
fn with_path(env: &mut Vec<(String, String)>, dir: &Path) {
    let dir = dir.to_string_lossy();
    match env.iter_mut().find(|(name, _)| name == "PATH") {
        Some((_, path)) if path.split(':').any(|part| part == dir) => {}
        Some((_, path)) if path.is_empty() => *path = dir.into_owned(),
        Some((_, path)) => *path = format!("{path}:{dir}"),
        None => env.push(("PATH".into(), dir.into_owned())),
    }
}

fn both((name, value): (std::ffi::OsString, std::ffi::OsString)) -> Option<(String, String)> {
    Some((name.into_string().ok()?, value.into_string().ok()?))
}

/// The account insulrd runs as, as the user database has it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Account {
    pub name: String,
    pub home: String,
    pub shell: String,
}

impl Account {
    /// The account insulrd runs as. A static insulrd's C library, musl,
    /// reads `/etc/passwd` alone, so one that comes from elsewhere, such as
    /// LDAP, is asked of `getent`, which goes through the system's own.
    pub fn own() -> Option<Account> {
        // SAFETY: pointers and numbers, for which zero is a value.
        let mut entry: libc::passwd = unsafe { std::mem::zeroed() };
        let mut found: *mut libc::passwd = std::ptr::null_mut();
        let mut text = vec![0 as libc::c_char; 16 * 1024];
        let uid = rustix::process::geteuid().as_raw();
        // SAFETY: each of what it writes to is there and of its size, as
        // `text` says of itself.
        let read = unsafe { libc::getpwuid_r(uid, &mut entry, text.as_mut_ptr(), text.len(), &mut found) };
        if read != 0 || found.is_null() {
            let said = std::process::Command::new("getent")
                .args(["passwd", &uid.to_string()])
                .stdin(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .output()
                .ok()?;
            return said.status.success().then(|| Account::of_line(&String::from_utf8_lossy(&said.stdout))).flatten();
        }
        let field = |field: *const libc::c_char| {
            // SAFETY: the account was found, so what isn't null is a string
            // in `text`, which is there until the end of this.
            (!field.is_null()).then(|| unsafe { std::ffi::CStr::from_ptr(field) }.to_string_lossy().into_owned())
        };
        Some(Account { name: field(entry.pw_name)?, home: field(entry.pw_dir)?, shell: field(entry.pw_shell)? })
    }

    /// The account a line of `/etc/passwd`'s form describes, as `getent
    /// passwd` prints it: name, password, uid, gid, comment, home, shell.
    fn of_line(line: &str) -> Option<Account> {
        let fields: Vec<&str> = line.trim_end_matches(['\n', '\r']).split(':').collect();
        let [name, _, _, _, _, home, shell] = fields.as_slice() else { return None };
        Some(Account { name: name.to_string(), home: home.to_string(), shell: shell.to_string() })
    }
}

/// `open` as a login of `account` on this machine: its environment is
/// `own`, insulrd's, without what describes where insulrd itself was
/// started; then the account's `HOME`, `USER`, `LOGNAME` and `SHELL`; then
/// what `open` takes of `link`, the environment of the login the newest
/// link came in on; then what the opener sent of its own, as far as an
/// opener on another machine has anything to say (see
/// `terminals::LOGIN_ENV`); and `agent` as `SSH_AUTH_SOCK`. With no command
/// it runs the account's shell as a login shell.
pub fn login(
    mut open: Open,
    own: impl Iterator<Item = (String, String)>,
    account: Option<&Account>,
    link: &[(String, String)],
    agent: &Path,
) -> Open {
    let mut env: Vec<(String, String)> = Vec::new();
    let mut set = |name: &str, value: &str| {
        env.retain(|(known, _)| known != name);
        env.push((name.to_string(), value.to_string()));
    };
    let own: Vec<(String, String)> = own.collect();
    let runtime = own.iter().find(|(name, _)| name == "XDG_RUNTIME_DIR").map(|(_, dir)| dir.as_str());
    // The user's own bus, which outlives every login, is the one a
    // terminal can use. Any other belongs to the session insulrd was
    // started from.
    let own_bus = runtime.map(|dir| format!("unix:path={dir}/bus"));
    for (name, value) in &own {
        let kept = match name.as_str() {
            "DBUS_SESSION_BUS_ADDRESS" => Some(value) == own_bus.as_ref(),
            name => !terminals::names_variable(&NOT_A_LOGINS, name),
        };
        if kept {
            set(name, value);
        }
    }
    if let Some(account) = account {
        set("HOME", &account.home);
        set("USER", &account.name);
        set("LOGNAME", &account.name);
        set("SHELL", &account.shell);
    }
    if !own.iter().any(|(name, value)| name == "PATH" && !value.is_empty()) {
        set("PATH", PATH);
    }
    for (name, value) in link.iter().filter(|(name, _)| terminals::names_variable(&open.take, name)) {
        set(name, value);
    }
    for (name, value) in terminals::login_env(std::mem::take(&mut open.env)) {
        set(&name, &value);
    }
    set("SSH_AUTH_SOCK", &agent.to_string_lossy());
    open.env = env;
    if open.argv.is_empty() {
        let shell = account.map(|account| account.shell.as_str()).filter(|shell| !shell.is_empty());
        open.argv = vec![shell.unwrap_or("/bin/sh").to_string(), "-l".into()];
    }
    open
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_language_is_kept_where_the_machine_has_it() {
        let locales: Vec<String> =
            ["C", "C.utf8", "en_GB.utf8", "POSIX", "de_DE.utf8@euro"].into_iter().map(super::normal_locale).collect();
        let has = |value| super::has_locale(&locales, value);
        assert!(has("en_GB.UTF-8"));
        assert!(has("en_GB.utf8"));
        assert!(has("C.UTF-8"));
        assert!(has("de_DE.UTF-8@euro"));
        assert!(has("C"));
        assert!(has("POSIX"));
        assert!(has(""));
        assert!(!has("en_US.UTF-8"));
        assert!(!has("en_GB"));
        assert!(super::is_locale("LANG") && super::is_locale("LC_CTYPE"));
        assert!(!super::is_locale("LANGUAGE") && !super::is_locale("TERM"));
    }

    #[test]
    fn an_account_is_read_from_a_line_as_getent_prints_it() {
        let line = "dev:x:1000:1000:A Developer,,,:/home/dev:/bin/bash\n";
        let account = super::Account::of_line(line).unwrap();
        assert_eq!(
            (account.name.as_str(), account.home.as_str(), account.shell.as_str()),
            ("dev", "/home/dev", "/bin/bash")
        );
        assert_eq!(super::Account::of_line("dev:x:1000\n"), None);
    }

    use super::*;

    #[test]
    fn insulr_beside_insulrd_is_on_a_logins_path() {
        let mut env = pairs(&[("PATH", "/usr/bin")]);
        with_path(&mut env, Path::new("/home/dev/.local/bin"));
        assert_eq!(env, pairs(&[("PATH", "/usr/bin:/home/dev/.local/bin")]));
        with_path(&mut env, Path::new("/home/dev/.local/bin"));
        assert_eq!(env, pairs(&[("PATH", "/usr/bin:/home/dev/.local/bin")]));
        let mut env = Vec::new();
        with_path(&mut env, Path::new("/opt/insulr"));
        assert_eq!(env, pairs(&[("PATH", "/opt/insulr")]));
    }

    fn pairs(env: &[(&str, &str)]) -> Vec<(String, String)> {
        env.iter().map(|(name, value)| (name.to_string(), value.to_string())).collect()
    }

    fn asked(env: &[(&str, &str)], take: &[&str]) -> Open {
        Open {
            argv: Vec::new(),
            cwd: None,
            env: pairs(env),
            meta: String::new(),
            history: None,
            workspace: None,
            leave_running: false,
            login: true,
            take: take.iter().map(|name| name.to_string()).collect(),
        }
    }

    fn value<'a>(open: &'a Open, name: &str) -> Option<&'a str> {
        let mut found = open.env.iter().filter(|(known, _)| known == name);
        let value = found.next().map(|(_, value)| value.as_str());
        assert!(found.next().is_none(), "{name} is there twice");
        value
    }

    fn account() -> Account {
        Account { name: "dev".into(), home: "/home/dev".into(), shell: "/usr/bin/zsh".into() }
    }

    #[test]
    fn a_login_gets_this_machines_environment_and_little_of_the_openers() {
        let own = pairs(&[
            ("PATH", "/home/dev/.local/bin:/usr/bin"),
            ("HOME", "/root"),
            ("XDG_RUNTIME_DIR", "/run/user/1001"),
            ("DBUS_SESSION_BUS_ADDRESS", "unix:path=/run/user/1001/bus"),
            ("LANG", "C.UTF-8"),
            ("SSH_CONNECTION", "10.0.0.2 50022 10.0.0.9 22"),
            ("SSH_AUTH_SOCK", "/tmp/ssh-old/agent.1"),
            ("DISPLAY", ":0"),
            ("WAYLAND_DISPLAY", "wayland-0"),
            ("XDG_SESSION_ID", "12"),
            ("INSULR_LOG", "debug"),
            ("TERM", "dumb"),
            ("NOTIFY_SOCKET", "/run/user/1001/systemd/notify"),
            ("LISTEN_FDNAMES", "daemon.sock"),
            ("SHLVL", "3"),
        ]);
        let sent = [
            ("TERM", "xterm-256color"),
            ("COLORTERM", "truecolor"),
            ("LANG", "en_AU.UTF-8"),
            ("LC_TIME", "en_GB.UTF-8"),
            ("INSULR_PANE", "p4"),
            ("INSULR_TERMINAL", "other"),
            ("INSULR_SOCKET", "/run/user/1000/insulr/hosts/devbox/sock"),
            ("HOME", "/home/me"),
            ("PATH", "/home/me/bin"),
            ("SHELL", "/bin/fish"),
            ("SSH_AUTH_SOCK", "/run/user/1000/keyring/ssh"),
        ];
        let agent = Path::new("/run/user/1001/insulr/agent.sock");
        let open = login(asked(&sent, &[]), own.into_iter(), Some(&account()), &[], agent);

        assert_eq!(open.argv, ["/usr/bin/zsh", "-l"]);
        assert_eq!(value(&open, "HOME"), Some("/home/dev"));
        assert_eq!((value(&open, "USER"), value(&open, "LOGNAME")), (Some("dev"), Some("dev")));
        assert_eq!(value(&open, "SHELL"), Some("/usr/bin/zsh"));
        assert_eq!(value(&open, "PATH"), Some("/home/dev/.local/bin:/usr/bin"));
        assert_eq!(value(&open, "SSH_AUTH_SOCK"), Some("/run/user/1001/insulr/agent.sock"));
        assert_eq!(value(&open, "DBUS_SESSION_BUS_ADDRESS"), Some("unix:path=/run/user/1001/bus"));
        assert_eq!((value(&open, "TERM"), value(&open, "COLORTERM")), (Some("xterm-256color"), Some("truecolor")));
        assert_eq!((value(&open, "LANG"), value(&open, "LC_TIME")), (Some("en_AU.UTF-8"), Some("en_GB.UTF-8")));
        assert_eq!(value(&open, "INSULR_PANE"), Some("p4"));
        let gone = [
            "SSH_CONNECTION",
            "DISPLAY",
            "WAYLAND_DISPLAY",
            "XDG_SESSION_ID",
            "INSULR_LOG",
            "INSULR_TERMINAL",
            "INSULR_SOCKET",
            "NOTIFY_SOCKET",
            "LISTEN_FDNAMES",
            "SHLVL",
        ];
        for name in gone {
            assert_eq!(value(&open, name), None, "{name}");
        }
    }

    #[test]
    fn a_login_takes_what_it_names_from_the_links_login() {
        let link = pairs(&[
            ("EDITOR", "nvim"),
            ("GIT_AUTHOR_NAME", "Dev"),
            ("GIT_AUTHOR_EMAIL", "dev@example.org"),
            ("SSH_AUTH_SOCK", "/tmp/ssh-XXXX/agent.7"),
            ("LANG", "de_DE.UTF-8"),
            ("SECRET", "s3"),
        ]);
        let agent = Path::new("/tmp/insulr-1001/agent.sock");
        let own = || pairs(&[("LANG", "C")]).into_iter();

        let nothing = login(asked(&[], &[]), own(), Some(&account()), &link, agent);
        assert_eq!((value(&nothing, "EDITOR"), value(&nothing, "SECRET")), (None, None));
        assert_eq!(value(&nothing, "LANG"), Some("C"));
        assert_eq!(value(&nothing, "PATH"), Some(PATH));

        let take = ["EDITOR", "GIT_*", "SSH_AUTH_SOCK", "LANG"];
        let taken = login(asked(&[("LANG", "en_AU.UTF-8")], &take), own(), Some(&account()), &link, agent);
        assert_eq!(value(&taken, "EDITOR"), Some("nvim"));
        assert_eq!(value(&taken, "GIT_AUTHOR_NAME"), Some("Dev"));
        assert_eq!(value(&taken, "GIT_AUTHOR_EMAIL"), Some("dev@example.org"));
        assert_eq!(value(&taken, "SECRET"), None);
        // What the opener sends comes after what's taken, and the agent is
        // always insulrd's own name for it.
        assert_eq!(value(&taken, "LANG"), Some("en_AU.UTF-8"));
        assert_eq!(value(&taken, "SSH_AUTH_SOCK"), Some("/tmp/insulr-1001/agent.sock"));
    }

    #[test]
    fn a_login_with_a_command_runs_it_and_another_bus_is_left_behind() {
        let own = pairs(&[
            ("XDG_RUNTIME_DIR", "/run/user/1001"),
            ("DBUS_SESSION_BUS_ADDRESS", "unix:path=/tmp/dbus-AbCd,guid=1"),
        ]);
        let mut ask = asked(&[], &[]);
        ask.argv = vec!["htop".into()];
        let open = login(ask, own.into_iter(), None, &[], Path::new("/a"));
        assert_eq!(open.argv, ["htop"]);
        assert_eq!(value(&open, "DBUS_SESSION_BUS_ADDRESS"), None);
        assert_eq!(value(&open, "HOME"), None);
        let shell = login(asked(&[], &[]), std::iter::empty(), None, &[], Path::new("/a"));
        assert_eq!(shell.argv, ["/bin/sh", "-l"]);
    }

    #[test]
    fn the_agents_name_follows_the_links_as_they_come_and_go() {
        let dir = std::env::temp_dir().join(format!("insulrd-links-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let name = dir.join("agent.sock");
        std::os::unix::fs::symlink("/left/by/an/insulrd/before", &name).unwrap();
        let links = Links::new(name.clone());
        let points_at = || fs::read_link(&name).ok();
        assert_eq!(points_at(), None);

        let first = links.add(Some("/tmp/ssh-a/agent.1".into()), Vec::new());
        assert_eq!(points_at(), Some("/tmp/ssh-a/agent.1".into()));
        let second = links.add(Some("/tmp/ssh-b/agent.2".into()), Vec::new());
        assert_eq!(points_at(), Some("/tmp/ssh-b/agent.2".into()));
        // One without an agent leaves the newest that has one.
        let third = links.add(None, pairs(&[("EDITOR", "vi")]));
        assert_eq!((points_at(), links.count()), (Some("/tmp/ssh-b/agent.2".into()), 3));

        links.remove(second);
        assert_eq!(points_at(), Some("/tmp/ssh-a/agent.1".into()));
        links.remove(first);
        assert_eq!(points_at(), None);
        assert!(fs::symlink_metadata(&name).is_err());
        let fourth = links.add(Some("/tmp/ssh-c/agent.4".into()), Vec::new());
        assert_eq!(points_at(), Some("/tmp/ssh-c/agent.4".into()));
        links.remove(third);
        links.remove(fourth);
        assert_eq!((points_at(), links.count()), (None, 0));
        fs::remove_dir(&dir).unwrap();
    }
}
