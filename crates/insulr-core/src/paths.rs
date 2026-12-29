use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use rustix::fs::OFlags;
use rustix::process::geteuid;

/// The home directory: `HOME`, else the account's, and for one that has
/// none, `/`, where login puts it.
fn home() -> PathBuf {
    std::env::home_dir().unwrap_or_else(|| "/".into())
}

fn xdg(var: &str, fallback: &str) -> PathBuf {
    std::env::var_os(var).map(PathBuf::from).filter(|p| p.is_absolute()).unwrap_or_else(|| home().join(fallback))
}

/// `~/.config/insulr`: config.toml, profiles/ and workspaces/*.toml
pub fn config_dir() -> PathBuf {
    xdg("XDG_CONFIG_HOME", ".config").join("insulr")
}

/// `~/.config/insulr/workspaces`: one `<name>.toml` for each.
pub fn workspaces_dir() -> PathBuf {
    config_dir().join("workspaces")
}

/// `~/.config/insulr/layouts`: a `<name>.toml` for each layout to apply
/// to a tab, and the workspaces' startup layouts under `workspaces/`.
pub fn layouts_dir() -> PathBuf {
    config_dir().join("layouts")
}

/// The layout the workspace with key `workspace` (see `Workspace::key`)
/// opens with when it has no panes kept: `layouts/workspaces/<key>.toml`,
/// as its own file is `workspaces/<key>.toml`.
pub fn startup_layout(workspace: &str) -> PathBuf {
    layouts_dir().join("workspaces").join(format!("{workspace}.toml"))
}

/// The layout profile `profile`'s Host view opens with when it has no
/// panes kept: `@host` where its workspaces' are, as its browser data is
/// `@host` beside theirs. No workspace's name starts with '@'.
pub fn host_startup_layout(profile: &str) -> PathBuf {
    startup_layout(&crate::config::Workspace::key(profile, "@host"))
}

/// `~/.config/insulr/profiles/<id>`: a profile's settings, the daemon's
/// `profile.toml` and the app's `gui.toml`.
pub fn profile_dir(id: &str) -> PathBuf {
    config_dir().join("profiles").join(id)
}

/// `~/.local/share/insulr`: browser profiles and stored secrets
pub fn data_dir() -> PathBuf {
    xdg("XDG_DATA_HOME", ".local/share").join("insulr")
}

/// Where the app keeps a profile's own browser data: its Host view's and
/// shared browser profiles, and Firefox and Chromium profiles that aren't a
/// workspace's. The default profile's is the data directory itself, as its
/// workspaces' files and layouts are at the top of theirs.
pub fn profile_data_dir(id: &str) -> PathBuf {
    if id == crate::config::DEFAULT_PROFILE { data_dir() } else { data_dir().join("profiles").join(id) }
}

/// `~/.cache/insulr`: what Insulr can make again, such as blurred copies
/// of background images.
pub fn cache_dir() -> PathBuf {
    xdg("XDG_CACHE_HOME", ".cache").join("insulr")
}

/// `~/.local/state/insulr`: what Insulr remembers between runs that isn't
/// a setting, such as the connections used last.
pub fn state_dir() -> PathBuf {
    xdg("XDG_STATE_HOME", ".local/state").join("insulr")
}

/// A profile's part of `state_dir`.
pub fn profile_state_dir(id: &str) -> PathBuf {
    state_dir().join("profiles").join(id)
}

/// The file called `name` in this machine's part of `state_dir`, or the
/// part of the machine `set_machine_name` names,
/// `machines/<host name>`: what describes the terminals and events of the
/// insulrd here, which another machine sharing the home directory, as a
/// cluster's login nodes do, has its own of.
pub fn machine_state_file(name: &str) -> PathBuf {
    let machine = MACHINE.get().map_or_else(machine, |name| machine_name(name));
    state_dir().join("machines").join(machine).join(name)
}

/// This machine, by its name as a directory's: what a program kept running
/// here is written down with in the windows (see `windows::Shape::App`), and
/// what [`machine_state_file`] files under unless [`set_machine_name`] names
/// another.
pub fn machine() -> String {
    machine_name(&host_name())
}

/// The machine whose part of `state_dir` `machine_state_file` names, when
/// it isn't this one (see `set_machine_name`).
static MACHINE: std::sync::OnceLock<String> = std::sync::OnceLock::new();

/// Has `machine_state_file` name the files of the machine called `name`
/// from now on, as an Insulr that shows the terminals of another machine
/// keeps what describes them under that machine's name. Only the first
/// call counts.
pub fn set_machine_name(name: &str) {
    let _ = MACHINE.set(name.to_string());
}

/// This machine's name, as the kernel has it.
pub fn host_name() -> String {
    rustix::system::uname().nodename().to_string_lossy().into_owned()
}

/// `host`, as a directory's name: what isn't a letter, a digit, `-`, `_`
/// or a `.` past the first character becomes `_`, and no name at all is
/// `localhost`.
pub fn machine_name(host: &str) -> String {
    if host.is_empty() {
        return "localhost".into();
    }
    host.char_indices()
        .map(|(i, c)| if c.is_ascii_alphanumeric() || c == '-' || c == '_' || (c == '.' && i > 0) { c } else { '_' })
        .collect()
}

/// Secrets staged for one terminal session.
pub fn sessions_dir() -> PathBuf {
    runtime_dir().join("sessions")
}

/// What insulrd writes down of the terminals it keeps, for the insulrd
/// that takes over from it.
pub fn terminals_dir() -> PathBuf {
    runtime_dir().join("terminals")
}

/// Where the data the app keeps for the workspace with key `workspace` is
/// (see `Workspace::key`), and its name there: its profile's data
/// directory, where its browser data is `browser/<name>` and its
/// application profiles `apps/<program>/<name>`.
pub fn workspace_data(workspace: &str) -> (PathBuf, &str) {
    let (profile, name) = crate::config::Workspace::parse_key(workspace);
    (profile_data_dir(profile), name)
}

/// The built-in browser's data for the workspace with key `workspace`.
pub fn browser_dir(workspace: &str) -> PathBuf {
    let (base, name) = workspace_data(workspace);
    base.join("browser").join(name)
}

/// `$XDG_RUNTIME_DIR/insulr`: insulrd's socket, staged secrets and what it
/// writes down of its terminals. Without `XDG_RUNTIME_DIR`, `insulr-<uid>`
/// in the temporary directory, which [`private_runtime_dir`] and
/// [`check_runtime_dir`] make sure nobody else can reach.
pub fn runtime_dir() -> PathBuf {
    match std::env::var_os("XDG_RUNTIME_DIR").map(PathBuf::from).filter(|p| p.is_absolute()) {
        Some(dir) => dir.join("insulr"),
        None => shared_runtime_dir(),
    }
}

/// Where `runtime_dir` is without `XDG_RUNTIME_DIR`: somewhere anyone can
/// make it first.
fn shared_runtime_dir() -> PathBuf {
    std::env::temp_dir().join(format!("insulr-{}", geteuid().as_raw()))
}

/// [`runtime_dir`], made so that only you can open it when it isn't there
/// yet, and checked as [`check_runtime_dir`] does.
pub fn private_runtime_dir() -> Result<PathBuf> {
    use std::os::unix::fs::DirBuilderExt;
    let dir = runtime_dir();
    std::fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(&dir)
        .with_context(|| format!("making {}", dir.display()))?;
    check_runtime_dir()?;
    Ok(dir)
}

/// Fails when [`runtime_dir`] is in the temporary directory and isn't
/// yours alone: a directory someone else made, or can reach into, could
/// hold their socket in place of insulrd's.
pub fn check_runtime_dir() -> Result<()> {
    let dir = runtime_dir();
    if dir != shared_runtime_dir() {
        return Ok(());
    }
    match check_private(&dir) {
        Err(e) if e.downcast_ref::<std::io::Error>().is_some_and(|e| e.kind() == std::io::ErrorKind::NotFound) => {
            Ok(())
        }
        checked => checked,
    }
}

/// Fails when `dir` isn't a directory of yours that's closed to everyone
/// else, as one in the temporary directory that someone else made first
/// isn't, nor a link to one.
pub fn check_private(dir: &Path) -> Result<()> {
    use std::os::unix::fs::MetadataExt;
    let meta = std::fs::symlink_metadata(dir).with_context(|| format!("looking at {}", dir.display()))?;
    if !meta.is_dir() || meta.uid() != geteuid().as_raw() || meta.mode() & 0o077 != 0 {
        bail!("{} isn't yours alone: it must be your directory, closed to everyone else", dir.display());
    }
    Ok(())
}

/// Has [`data_dir`] and [`state_dir`] closed to everyone else, making the
/// ones that aren't there: programs keep files with modes of their own
/// below them, as WebKit does the browsers' storage. insulrd and the app
/// do this as they start.
pub fn close_own_dirs() -> Result<()> {
    let closed = [data_dir(), state_dir()]
        .map(|dir| close(&dir).with_context(|| format!("closing {} to other accounts", dir.display())));
    closed.into_iter().collect()
}

/// Has `dir`, made when it isn't there, closed to everyone else. A link is
/// left alone, and so is a directory of someone else's: what others may do
/// there was set for more than Insulr.
fn close(dir: &Path) -> std::io::Result<()> {
    use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt, PermissionsExt};
    if std::fs::symlink_metadata(dir).is_ok_and(|meta| meta.is_symlink()) {
        return Ok(());
    }
    std::fs::DirBuilder::new().recursive(true).mode(0o700).create(dir)?;
    // The one that's looked at is the one that's changed.
    let flags = OFlags::DIRECTORY | OFlags::NOFOLLOW;
    let opened = std::fs::OpenOptions::new().read(true).custom_flags(flags.bits() as i32).open(dir)?;
    let meta = opened.metadata()?;
    let mode = meta.mode() & 0o7777;
    if meta.uid() == geteuid().as_raw() && mode & 0o077 != 0 {
        opened.set_permissions(std::fs::Permissions::from_mode(mode & !0o077))?;
    }
    Ok(())
}

/// What `SSH_AUTH_SOCK` names in a terminal opened from another machine:
/// `agent.sock` in [`runtime_dir`], which insulrd makes a link to the ssh
/// agent of the newest link that forwards one (see `crate::hosts`), so
/// that a terminal kept through one login finds the agent of the next.
pub fn agent_socket() -> PathBuf {
    runtime_dir().join("agent.sock")
}

/// The variable that names insulrd's socket when it isn't this machine's
/// own: one an ssh connection forwards from another machine (see
/// `crate::hosts`), which `insulr` and the app then talk to in its place.
pub const SOCKET_VAR: &str = "INSULR_SOCKET";

/// The socket `insulr` and the app reach insulrd at: the one
/// [`SOCKET_VAR`] names, when it names a full path, else this machine's
/// own.
pub fn daemon_socket() -> PathBuf {
    named_daemon_socket().unwrap_or_else(own_daemon_socket)
}

/// The socket [`SOCKET_VAR`] names, when it names one.
pub fn named_daemon_socket() -> Option<PathBuf> {
    std::env::var_os(SOCKET_VAR).map(PathBuf::from).filter(|path| path.is_absolute())
}

/// The socket the insulrd of this machine listens on, whatever
/// [`SOCKET_VAR`] says: `daemon.sock` in [`runtime_dir`].
pub fn own_daemon_socket() -> PathBuf {
    runtime_dir().join("daemon.sock")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn without_a_home_in_the_environment_the_accounts_is_used() {
        const HERE: &str = "INSULR_HOMELESS_TEST";
        let absolute = || [config_dir(), data_dir(), cache_dir(), state_dir()].iter().all(|dir| dir.is_absolute());
        if std::env::var_os(HERE).is_some() {
            assert!(absolute());
            return;
        }
        for home in [None, Some("")] {
            let mut again = std::process::Command::new(std::env::current_exe().unwrap());
            again.args(["--exact", "paths::tests::without_a_home_in_the_environment_the_accounts_is_used"]);
            again.env_clear().env(HERE, "1").envs(home.map(|home| ("HOME", home)));
            let ended = again.output().unwrap();
            assert!(ended.status.success(), "{home:?}: {}", String::from_utf8_lossy(&ended.stdout));
        }
    }

    #[test]
    fn a_host_name_makes_a_directory_name() {
        assert_eq!(machine_name("login1.cluster.example"), "login1.cluster.example");
        assert_eq!(machine_name("my laptop"), "my_laptop");
        assert_eq!((machine_name(".."), machine_name("a/b")), ("_.".to_string(), "a_b".to_string()));
        assert_eq!(machine_name(""), "localhost");
    }

    #[test]
    fn only_a_directory_closed_to_everyone_else_is_private() {
        use std::os::unix::fs::{PermissionsExt, symlink};
        let base = std::env::temp_dir().join(format!("insulr-private-test-{}", std::process::id()));
        let (dir, link, file) = (base.join("dir"), base.join("link"), base.join("file"));
        std::fs::create_dir_all(&dir).unwrap();
        symlink(&dir, &link).unwrap();
        std::fs::write(&file, "").unwrap();
        let mode = |path: &Path, mode| std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode)).unwrap();
        mode(&dir, 0o700);
        mode(&file, 0o600);
        assert!(check_private(&dir).is_ok());
        assert!(check_private(&link).is_err());
        assert!(check_private(&file).is_err());
        assert!(check_private(&base.join("none")).is_err());
        for open in [0o710, 0o701, 0o777] {
            mode(&dir, open);
            assert!(check_private(&dir).is_err(), "{open:o}");
        }
        // Someone else's, unless root runs this.
        if !geteuid().is_root() {
            assert!(check_private(Path::new("/root")).is_err());
        }
        std::fs::remove_dir_all(&base).unwrap();
    }

    #[test]
    fn your_own_directories_are_closed_to_everyone_else() {
        use std::os::unix::fs::{PermissionsExt, symlink};
        let base = std::env::temp_dir().join(format!("insulr-close-test-{}", std::process::id()));
        let (new, wide, link) = (base.join("share/insulr"), base.join("wide"), base.join("link"));
        std::fs::create_dir_all(&wide).unwrap();
        symlink(&wide, &link).unwrap();
        let mode = |path: &Path| std::fs::metadata(path).unwrap().permissions().mode() & 0o7777;
        let set = |path: &Path, mode| std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode)).unwrap();
        close(&new).unwrap();
        assert_eq!(mode(&new), 0o700);
        // What a link leads to stays as it is.
        set(&wide, 0o755);
        close(&link).unwrap();
        assert_eq!(mode(&wide), 0o755);
        close(&wide).unwrap();
        assert_eq!(mode(&wide), 0o700);
        // What you can do there yourself is left as you set it.
        set(&wide, 0o570);
        close(&wide).unwrap();
        assert_eq!(mode(&wide), 0o500);
        // Someone else's, unless root runs this.
        if !geteuid().is_root() {
            close(Path::new("/usr")).unwrap();
        }
        set(&wide, 0o700);
        std::fs::remove_dir_all(&base).unwrap();
    }
}
