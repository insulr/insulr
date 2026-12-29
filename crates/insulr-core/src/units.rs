//! Insulr's units in the user's service manager, named as
//! <https://systemd.io/DESKTOP_ENVIRONMENTS/> has them. What runs in a
//! terminal insulrd keeps is in a scope of its own,
//! `app-dev.insulr.Insulr-<id>.scope`, in `app-dev.insulr.Insulr.slice`
//! beside insulrd.service. A program an application pane starts is in
//! `app-insulr-<program>-<pid>.scope` in `app.slice`, as a program the
//! desktop's launcher starts is.

/// Insulr's application id, and the name of its desktop entry.
pub const APP_ID: &str = "dev.insulr.Insulr";

/// The slice of insulrd.service and the terminals it keeps, under
/// `app.slice`.
pub const SLICE: &str = "app-dev.insulr.Insulr.slice";

/// The unit that starts insulrd.
const SOCKET: &str = "insulrd.socket";

/// What succeeds, run with `sh`, where systemd's user manager is on the bus
/// insulrd.service would have, where insulrd asks it for each terminal's
/// scope: the bus the manager's environment names, else the one in its
/// runtime directory, as insulrd finds it. A bus of the shell's own, such
/// as `dbus-run-session` starts, isn't the service's. Written without `'`,
/// to run on a host as `sh -c '...'`. scripts/install.sh and
/// scripts/test-profiles.sh have copies.
pub const MANAGED: &str = "env=$(systemctl --user show-environment 2>/dev/null) \
    && bus=$(printf \"%s\\n\" \"$env\" | sed -n \"s/^DBUS_SESSION_BUS_ADDRESS=//p\") \
    && run=$(printf \"%s\\n\" \"$env\" | sed -n \"s/^XDG_RUNTIME_DIR=//p\") \
    && busctl --address=\"${bus:-unix:path=${run:-/run/user/$(id -u)}/bus}\" status org.freedesktop.systemd1 \
    >/dev/null 2>&1";

/// What to do where the service can't run for want of the session bus.
pub const BUS_WANTED: &str = "install the session bus, such as dbus-user-session on Debian and Ubuntu";

/// The unit that starts insulrd, `insulrd.socket`, where the service can
/// run: a running user manager has a unit file for it, and is on the bus
/// the service would have (`MANAGED`). Without that bus insulrd.service
/// would open no terminal, so where there's none insulrd runs as it does
/// without the units: the app's sidecar, or `insulrd --detached`.
pub fn service() -> Option<&'static str> {
    (installed() && managed()).then_some(SOCKET)
}

/// Whether insulrd's units are installed where the service can't run, for
/// want of systemd's user manager on the session bus (`BUS_WANTED`).
pub fn unbussed() -> bool {
    installed() && !managed()
}

/// Whether systemd's user manager is on the bus insulrd.service would have
/// (`MANAGED`).
pub fn managed() -> bool {
    std::process::Command::new("sh").args(["-c", MANAGED]).status().is_ok_and(|status| status.success())
}

/// Whether a running user manager has a unit file for `insulrd.socket`.
/// With no user manager running, `systemctl cat` reads the unit files
/// itself and exits with 0 for any name when a drop-in applies to every
/// service, as Fedora's 10-timeout-abort.conf does.
fn installed() -> bool {
    std::process::Command::new("systemctl")
        .args(["--user", "show", "--property=FragmentPath", "--value", SOCKET])
        .stderr(std::process::Stdio::null())
        .output()
        .is_ok_and(|out| out.status.success() && !String::from_utf8_lossy(&out.stdout).trim().is_empty())
}

/// The scope what runs in terminal `id` goes in.
pub fn terminal_scope(id: &str) -> String {
    format!("app-{APP_ID}-{}.scope", escape(id))
}

/// What a terminal's scope says it is.
pub fn terminal_description(id: &str) -> String {
    format!("Insulr terminal {id}")
}

/// The scope of process `pid`, which runs `program` for an application
/// pane.
pub fn app_scope(program: &str, pid: u32) -> String {
    format!("app-insulr-{}-{pid}.scope", escape(program))
}

/// `name` as a part of a unit's name, as `systemd-escape` writes it, but
/// with `/` escaped too: the application's id is what's between the
/// prefix and the last `-`, so it can't hold one.
pub fn escape(name: &str) -> String {
    let mut escaped = String::with_capacity(name.len());
    for (i, b) in name.bytes().enumerate() {
        match b {
            b'a'..=b'z' | b'A'..=b'Z' | b'0'..=b'9' | b':' | b'_' => escaped.push(b as char),
            b'.' if i > 0 => escaped.push('.'),
            _ => escaped.push_str(&format!("\\x{b:02x}")),
        }
    }
    escaped
}

/// The session process `pid` is in.
pub fn session_of(pid: i32) -> Option<i32> {
    let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    // After the name, which can hold anything: the state, the parent, the
    // process group, then the session.
    stat.rsplit_once(')')?.1.split_whitespace().nth(3)?.parse().ok()
}

/// The control group process `pid` is in, as `/proc/<pid>/cgroup` has it
/// on the unified hierarchy.
pub fn cgroup_of(pid: i32) -> Option<String> {
    let groups = std::fs::read_to_string(format!("/proc/{pid}/cgroup")).ok()?;
    groups.lines().find_map(|line| line.strip_prefix("0::")).map(str::to_string)
}

/// Whether process `pid` is in unit `unit`'s own control group.
pub fn is_in(pid: i32, unit: &str) -> bool {
    cgroup_of(pid).is_some_and(|group| group.rsplit('/').next() == Some(unit))
}

/// Whether process `pid` is in a terminal's scope (see `terminal_scope`).
pub fn in_terminal_scope(pid: i32) -> bool {
    let prefix = format!("app-{APP_ID}-");
    cgroup_of(pid).is_some_and(|group| {
        group.rsplit('/').next().is_some_and(|unit| unit.starts_with(&prefix) && unit.ends_with(".scope"))
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::child::tests::write_script;

    #[test]
    fn names_as_desktops_do() {
        assert_eq!(terminal_scope("0a1b2c3d4e5f6789"), "app-dev.insulr.Insulr-0a1b2c3d4e5f6789.scope");
        assert_eq!(terminal_scope("my-term_2"), "app-dev.insulr.Insulr-my\\x2dterm_2.scope");
        assert_eq!(app_scope("gnome-text-editor", 42), "app-insulr-gnome\\x2dtext\\x2deditor-42.scope");
        assert_eq!(app_scope("firefox", 7), "app-insulr-firefox-7.scope");
        assert_eq!(escape(".hidden/x y"), "\\x2ehidden\\x2fx\\x20y");
    }

    #[test]
    fn asks_for_systemd_on_the_bus_the_service_would_have() {
        let dir = std::env::temp_dir().join(format!("insulr-units-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let (asked, environment) = (dir.join("asked"), dir.join("environment"));
        let fake = |name: &str, body: &str| {
            write_script(&dir.join(name), &format!("#!/bin/sh\n{body}\n"));
        };
        // the user manager's environment, when there's one
        fake("systemctl", &format!("cat {}", environment.display()));
        // systemd is on the bus in /run/user/7 alone
        fake("busctl", &format!("echo \"$@\" > {}\n[ \"$1\" = --address=unix:path=/run/user/7/bus ]", asked.display()));
        let managed = |given: Option<&str>| {
            let _ = std::fs::remove_file(&asked);
            match given {
                Some(text) => std::fs::write(&environment, format!("{text}\n")).unwrap(),
                None => {
                    let _ = std::fs::remove_file(&environment);
                }
            }
            let path = format!("{}:{}", dir.display(), std::env::var("PATH").unwrap_or_default());
            let ran = std::process::Command::new("sh")
                .args(["-c", MANAGED])
                .env("PATH", path)
                // the caller's own bus isn't the service's
                .env("DBUS_SESSION_BUS_ADDRESS", "unix:path=/run/user/7/bus")
                .env("XDG_RUNTIME_DIR", "/run/user/7")
                .status()
                .unwrap();
            (ran.success(), std::fs::read_to_string(&asked).ok())
        };
        let asked_at = |address: &str| Some(format!("--address={address} status org.freedesktop.systemd1\n"));

        let named = "DBUS_SESSION_BUS_ADDRESS=unix:path=/run/user/7/bus\nXDG_RUNTIME_DIR=/run/user/8";
        assert_eq!(managed(Some(named)), (true, asked_at("unix:path=/run/user/7/bus")));
        assert_eq!(
            managed(Some("HOME=/home/me\nXDG_RUNTIME_DIR=/run/user/7")),
            (true, asked_at("unix:path=/run/user/7/bus"))
        );
        let elsewhere = "DBUS_SESSION_BUS_ADDRESS=unix:path=/tmp/dbus-x\nXDG_RUNTIME_DIR=/run/user/7";
        assert_eq!(managed(Some(elsewhere)), (false, asked_at("unix:path=/tmp/dbus-x")));
        let uid = rustix::process::geteuid().as_raw();
        assert_eq!(managed(Some("HOME=/home/me")).1, asked_at(&format!("unix:path=/run/user/{uid}/bus")));
        // no user manager
        assert_eq!(managed(None), (false, None));
        for file in ["asked", "environment", "busctl", "systemctl"] {
            let _ = std::fs::remove_file(dir.join(file));
        }
        let _ = std::fs::remove_dir(&dir);
    }

    #[test]
    fn reads_its_own_session_and_cgroup() {
        let me = std::process::id() as i32;
        let session = session_of(me).unwrap();
        assert!(session > 0);
        if let Some(group) = cgroup_of(me) {
            assert!(is_in(me, group.rsplit('/').next().unwrap()));
        }
    }
}
