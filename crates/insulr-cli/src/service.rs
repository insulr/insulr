//! `insulr daemon install`: insulrd as a systemd user service, which
//! `insulrd.socket` starts as something connects to it.
//!
//! A package or `make install` puts the units in a unit directory of the
//! system or of a prefix, and this only enables them. Otherwise they go in
//! `$XDG_DATA_HOME/systemd/user`, leaving `$XDG_CONFIG_HOME/systemd/user`
//! for your own overrides.

use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};
use insulr_core::api::Client;
use insulr_core::child::Starts;
use insulr_core::{paths, units};

/// The units, with `@BINDIR@` for where insulrd is.
const SERVICE: &str = include_str!("../data/insulrd.service.in");
const SOCKET: &str = include_str!("../data/insulrd.socket");

/// Where the units go, and what they're called.
pub(crate) struct Layout {
    /// Their name, without `.service` or `.socket`.
    pub name: String,
    /// Where a per-user install puts them.
    pub units: PathBuf,
    /// Where your own go, which the service manager takes in their place.
    pub overrides: PathBuf,
}

impl Layout {
    fn user() -> Layout {
        let parent = |dir: PathBuf| dir.parent().map(Path::to_path_buf).unwrap_or(dir);
        Layout {
            name: "insulrd".into(),
            units: parent(paths::data_dir()).join("systemd/user"),
            overrides: parent(paths::config_dir()).join("systemd/user"),
        }
    }

    fn unit(&self, suffix: &str) -> String {
        format!("{}.{suffix}", self.name)
    }
}

/// The units' text.
pub(crate) struct Units {
    pub service: String,
    pub socket: String,
}

impl Units {
    /// For insulrd in `bindir`.
    pub fn new(bindir: &Path) -> Units {
        let daemon = word(&bindir.join("insulrd"));
        Units { service: SERVICE.replace("@BINDIR@/insulrd", &daemon), socket: SOCKET.to_string() }
    }
}

/// The program at `path`, as a unit has it: with spaces it's quoted, and
/// a `%` would stand for something.
fn word(path: &Path) -> String {
    let path = path.to_string_lossy().replace('%', "%%");
    if path.contains(char::is_whitespace) { format!("\"{path}\"") } else { path }
}

pub fn install() -> Result<()> {
    let daemon = std::env::current_exe()?.with_file_name("insulrd");
    if !daemon.exists() {
        bail!("{} not found next to insulr", daemon.display());
    }
    if !units::managed() {
        if !Command::new("systemctl")
            .args(["--user", "show-environment"])
            .output()
            .is_ok_and(|out| out.status.success())
        {
            bail!("systemd's user manager isn't running; the app starts insulrd itself while it's open");
        }
        let socket = Layout::user().unit("socket");
        let until = match enabled(&socket) || active(&socket) {
            // It takes what connects, for a service that can't open terminals.
            true => format!(
                "Until then, {socket}, which is enabled here, starts a service that opens no terminal: systemctl --user disable --now {socket} turns it off, and the app then starts insulrd itself while it's open"
            ),
            false => "Until then the app starts insulrd itself while it's open".into(),
        };
        bail!(
            "systemd's user manager isn't on the session bus, where insulrd.service would ask it for each terminal's scope. To have the service, {}. {until}",
            units::BUS_WANTED
        );
    }
    let bindir = daemon.parent().context("insulrd is in no directory")?;
    install_with(&Layout::user(), &daemon, &Units::new(bindir))
}

/// `insulr daemon restart`: the service, its terminals running on. Without
/// it, insulrd is the app's, so the app is asked, which asks the person,
/// as the terminals end with it.
pub fn restart() -> Result<ExitCode> {
    if units::service().is_none() {
        return crate::app::ask(&insulr_core::asked::Asked::RestartDaemon, false, &crate::app::Open::default());
    }
    systemctl(&["restart", &Layout::user().unit("service")])?;
    println!("insulrd restarted; its terminals kept running");
    Ok(ExitCode::SUCCESS)
}

/// How long an insulrd that was only just started has to answer.
const STARTS_WITHIN: Duration = Duration::from_secs(15);

/// How insulrd came to run.
pub enum Started {
    /// It ran already.
    Already,
    /// The service manager runs it: this unit was started.
    Service(&'static str),
    /// It runs on its own, and writes its log here.
    Detached(PathBuf),
}

/// Whether the insulrd of this machine answers, whatever `INSULR_SOCKET`
/// names.
fn answers() -> bool {
    Client::connect_at(&paths::own_daemon_socket())
        .and_then(|mut client| {
            client.set_timeout(Duration::from_secs(5))?;
            client.hello()
        })
        .is_ok()
}

fn answers_within(within: Duration) -> bool {
    let until = Instant::now() + within;
    while !answers() {
        if Instant::now() >= until {
            return false;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    true
}

/// `insulr daemon start`: starts the insulrd of this machine unless it
/// runs, and returns once it answers. Where the service can run
/// (`units::service`) that's its socket, as the app starts it. Elsewhere,
/// its units installed or not, insulrd starts on its own
/// (`insulrd --detached`), in a session apart from this terminal
/// and this login, with its log in the state directory: it stays while it
/// keeps a terminal or something is connected, and goes a minute after.
pub fn start() -> Result<Started> {
    use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
    let runtime = paths::private_runtime_dir()?;
    if answers() {
        return Ok(Started::Already);
    }
    // One at a time: each insulrd started takes the socket for itself.
    let lock =
        fs::OpenOptions::new().create(true).truncate(false).write(true).mode(0o600).open(runtime.join("start.lock"))?;
    lock.lock().context("waiting for another insulr that's starting insulrd")?;
    if answers() {
        return Ok(Started::Already);
    }
    if let Some(unit) = units::service() {
        let started =
            Command::new("systemctl").args(["--user", "start", unit]).status().context("running systemctl")?;
        if !started.success() {
            bail!("systemctl --user start {unit} failed ({started})");
        }
        if !answers_within(STARTS_WITHIN) {
            bail!("{unit} started, and insulrd doesn't answer; journalctl --user -u insulrd says why");
        }
        return Ok(Started::Service(unit));
    }
    let beside = std::env::current_exe().ok().and_then(|insulr| Some(insulr.parent()?.join("insulrd")));
    let insulrd = beside.filter(|path| path.is_file()).unwrap_or_else(|| PathBuf::from("insulrd"));
    let log_path = paths::machine_state_file("insulrd.log");
    if let Some(dir) = log_path.parent() {
        fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(dir)
            .with_context(|| format!("making {}", dir.display()))?;
    }
    let log = fs::OpenOptions::new()
        .create(true)
        .append(true)
        .mode(0o600)
        .open(&log_path)
        .with_context(|| format!("opening {}", log_path.display()))?;
    let mut command = Command::new(&insulrd);
    command.arg("--detached").stdin(std::process::Stdio::null()).stdout(log.try_clone()?).stderr(log);
    // A session of its own, which this terminal or login ending doesn't
    // hang up, and with no signal held back that whatever runs this holds
    // back for itself.
    command.own_session().takes_signals();
    let mut child = command.spawn().with_context(|| format!("couldn't start {}", insulrd.display()))?;
    std::thread::spawn(move || child.wait());
    if !answers_within(STARTS_WITHIN) {
        bail!("insulrd was started and doesn't answer; {} says why", log_path.display());
    }
    Ok(Started::Detached(log_path))
}

pub(crate) fn install_with(layout: &Layout, daemon: &Path, units: &Units) -> Result<()> {
    let (service, socket) = (layout.unit("service"), layout.unit("socket"));
    let own = layout.overrides.join(&service);
    if own.exists() {
        println!("{} is your own, and overrides the service installed here", own.display());
    }
    match packaged(layout, daemon, &show("UnitPath")) {
        Some(dir) => {
            println!("insulrd's units are in {}", dir.display());
            for copy in remove_copies(layout)? {
                println!("Removed {}", copy.display());
            }
        }
        None => {
            fs::create_dir_all(&layout.units).with_context(|| format!("making {}", layout.units.display()))?;
            for (unit, text) in [(&service, &units.service), (&socket, &units.socket)] {
                let path = layout.units.join(unit);
                fs::write(&path, text).with_context(|| format!("writing {}", path.display()))?;
            }
            println!("Installed {} and {} in {}", service, socket, layout.units.display());
        }
    }
    systemctl(&["daemon-reload"])?;
    systemctl(&["enable", &socket])?;
    if active(&service) {
        // The service manager won't start a socket while its service runs.
        // What connects meanwhile waits on the socket, and the terminals'
        // descriptors wait in the store.
        systemctl(&["stop", &service])?;
        systemctl(&["start", &socket])?;
        systemctl(&["start", &service])?;
        println!("insulrd restarted; its terminals kept running");
    } else if !active(&socket) && Client::connect().is_ok() {
        println!(
            "An insulrd outside the service answers on its socket, the app's while it keeps terminals. \
             {socket} starts at your next login, or start it once that insulrd has gone: \
             systemctl --user start {socket}"
        );
    } else {
        systemctl(&["start", &socket])?;
        println!("{socket} listening; insulrd starts as the app connects");
    }
    println!("Logs: journalctl --user -u {service}");
    Ok(())
}

/// Removes the units that an install without a package put in your home,
/// which the service manager would use in place of a package's, and says
/// which were there. They can be an older version's, and run an insulrd
/// that's gone.
fn remove_copies(layout: &Layout) -> Result<Vec<PathBuf>> {
    let mut removed = Vec::new();
    for suffix in ["service", "socket"] {
        let copy = layout.units.join(layout.unit(suffix));
        match fs::remove_file(&copy) {
            Ok(()) => removed.push(copy),
            Err(e) if e.kind() == ErrorKind::NotFound => {}
            Err(e) => return Err(e).with_context(|| format!("removing {}", copy.display())),
        }
    }
    Ok(removed)
}

/// The unit directory outside your home's where the service manager finds
/// both units, with insulrd's own path in the service. `search` has the
/// directories it looks in, where your home's can go by another path.
fn packaged(layout: &Layout, daemon: &Path, search: &str) -> Option<PathBuf> {
    let (service, socket) = (layout.unit("service"), layout.unit("socket"));
    let exec = format!("ExecStart={}", word(daemon));
    let own = layout.units.canonicalize().ok();
    search.split_whitespace().map(PathBuf::from).filter(|dir| dir.canonicalize().ok() != own).find(|dir| {
        dir.join(&socket).exists()
            && fs::read_to_string(dir.join(&service)).is_ok_and(|text| text.lines().any(|l| l == exec))
    })
}

fn systemctl(args: &[&str]) -> Result<()> {
    let status = Command::new("systemctl").arg("--user").args(args).status().context("running systemctl")?;
    if !status.success() {
        bail!("systemctl --user {} failed", args.join(" "));
    }
    Ok(())
}

fn active(unit: &str) -> bool {
    Command::new("systemctl").args(["--user", "is-active", "--quiet", unit]).status().is_ok_and(|s| s.success())
}

fn enabled(unit: &str) -> bool {
    let mut command = Command::new("systemctl");
    command.args(["--user", "is-enabled", "--quiet", unit]).stderr(std::process::Stdio::null());
    command.status().is_ok_and(|s| s.success())
}

/// A property of the service manager.
fn show(property: &str) -> String {
    let out = Command::new("systemctl")
        .args(["--user", "show", "--value", &format!("--property={property}")])
        .output()
        .map(|out| out.stdout)
        .unwrap_or_default();
    String::from_utf8_lossy(&out).trim().to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_package_s_units_are_used_over_an_earlier_install_s() {
        let dir = std::env::temp_dir().join(format!("insulr-units-{}", std::process::id()));
        let layout = Layout { name: "insulrd".into(), units: dir.join("units"), overrides: dir.join("own") };
        fs::create_dir_all(&layout.units).unwrap();
        fs::create_dir_all(&layout.overrides).unwrap();
        // An older version's service, for an insulrd that's gone.
        fs::write(layout.units.join("insulrd.service"), "[Service]\nExecStart=/gone/insulrd\n").unwrap();
        fs::write(layout.units.join("insulrd.socket"), SOCKET).unwrap();
        fs::write(layout.overrides.join("insulrd.service"), "[Service]\nExecStart=/mine\n").unwrap();
        assert_eq!(
            remove_copies(&layout).unwrap(),
            [layout.units.join("insulrd.service"), layout.units.join("insulrd.socket")]
        );
        assert_eq!(remove_copies(&layout).unwrap(), Vec::<PathBuf>::new());
        assert!(layout.overrides.join("insulrd.service").exists());
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn insulrd_can_be_in_a_directory_with_a_space() {
        let line = |bindir: &str| {
            let service = Units::new(Path::new(bindir)).service;
            service.lines().find(|line| line.starts_with("ExecStart=")).unwrap().to_string()
        };
        assert_eq!(line("/usr/bin"), "ExecStart=/usr/bin/insulrd");
        assert_eq!(line("/home/me/My things/bin"), "ExecStart=\"/home/me/My things/bin/insulrd\"");
        assert_eq!(line("/home/me/100%/bin"), "ExecStart=/home/me/100%%/bin/insulrd");
    }

    #[test]
    fn your_own_units_by_another_path_are_no_package_s() {
        let dir = std::env::temp_dir().join(format!("insulr-units-link-{}", std::process::id()));
        let (home, link, system) = (dir.join("home"), dir.join("link"), dir.join("system"));
        let layout = Layout { name: "insulrd".into(), units: link.join("units"), overrides: link.join("own") };
        let units = Units::new(Path::new("/opt/insulr/bin"));
        for at in [home.join("units"), system.clone()] {
            fs::create_dir_all(&at).unwrap();
            fs::write(at.join("insulrd.service"), &units.service).unwrap();
            fs::write(at.join("insulrd.socket"), &units.socket).unwrap();
        }
        std::os::unix::fs::symlink(&home, &link).unwrap();
        let daemon = Path::new("/opt/insulr/bin/insulrd");
        let search = format!("{} {} {}", dir.join("none").display(), home.join("units").display(), link.display());
        assert_eq!(packaged(&layout, daemon, &search), None);
        assert_eq!(packaged(&layout, daemon, &format!("{search} {}", system.display())), Some(system));
        fs::remove_dir_all(&dir).unwrap();
    }
}
