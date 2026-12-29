//! What Copy Debug Info, in the main menu, copies and `insulr debug info`
//! prints, for a bug report: the versions of Insulr, insulrd and the
//! libraries it runs on, the system and the desktop, how insulrd runs, and
//! the choices of a profile that change how its panes run. Nothing in it
//! names a person, a workspace, a file or a secret.

use insulr_core::printed::Stdout;
use serde_json::{Map, Value};

use crate::settings::Settings;

/// One line of it: its key in the JSON, its name in the text, its value.
type Line = (&'static str, &'static str, String);

/// Its lines, with the choices of profile `profile`.
pub fn gather(profile: &str) -> Vec<Line> {
    let settings = Settings::load(profile);
    let version = |major: u32, minor: u32, micro: u32| format!("{major}.{minor}.{micro}");
    // SAFETY: each reads numbers its library was built with, which needs
    // no display, so they work before GTK starts too.
    let (gtk, adw, vte, webkit) = unsafe {
        (
            version(
                gtk::ffi::gtk_get_major_version(),
                gtk::ffi::gtk_get_minor_version(),
                gtk::ffi::gtk_get_micro_version(),
            ),
            version(
                adw::ffi::adw_get_major_version(),
                adw::ffi::adw_get_minor_version(),
                adw::ffi::adw_get_micro_version(),
            ),
            version(
                vte::ffi::vte_get_major_version(),
                vte::ffi::vte_get_minor_version(),
                vte::ffi::vte_get_micro_version(),
            ),
            version(
                webkit::ffi::webkit_get_major_version(),
                webkit::ffi::webkit_get_minor_version(),
                webkit::ffi::webkit_get_micro_version(),
            ),
        )
    };
    let build = if cfg!(debug_assertions) { "debug build" } else { "release build" };
    let editor =
        crate::editor::chosen(&settings).map_or_else(|| "none".to_string(), |c| c.editor.text().english().into());
    let term_program = settings.term_program.trim();
    vec![
        ("insulr", "Insulr", format!("{} ({build})", env!("CARGO_PKG_VERSION"))),
        ("insulrd", "insulrd", insulrd()),
        ("insulrd_runs", "insulrd runs", runs()),
        ("gtk", "GTK", gtk),
        ("libadwaita", "libadwaita", adw),
        ("vte", "VTE", vte),
        ("webkitgtk", "WebKitGTK", webkit),
        ("system", "System", system()),
        ("kernel", "Kernel", read_trimmed("/proc/sys/kernel/osrelease").unwrap_or_else(unknown)),
        ("desktop", "Desktop", var("XDG_CURRENT_DESKTOP")),
        ("session", "Session", var("XDG_SESSION_TYPE")),
        ("systemd", "systemd", systemd()),
        ("lingering", "Lingering", lingering()),
        (
            "shell",
            "Shell",
            std::env::var("SHELL").ok().and_then(|s| s.rsplit('/').next().map(String::from)).unwrap_or_else(unknown),
        ),
        ("terminal", "Terminal", settings.terminal.text().english().into()),
        ("browser", "Browser", settings.browser.text().english().into()),
        ("editor", "Editor", editor),
        ("keep_panes", "Keep panes", on_off(settings.keep_panes)),
        ("shell_integration", "Shell integration", on_off(settings.shell_integration)),
        ("programs_in_panes", "Programs in panes", on_off(settings.programs_in_panes)),
        ("term_program", "TERM_PROGRAM", if term_program.is_empty() { "unset".into() } else { term_program.into() }),
    ]
}

/// The lines as text, a `Name: value` each.
pub fn text(lines: &[Line]) -> String {
    lines.iter().map(|(_, name, value)| format!("{name}: {value}\n")).collect()
}

/// The lines as one JSON object, printed for where `stdout` goes.
pub fn json(lines: &[Line], stdout: Stdout) -> String {
    let object: Map<String, Value> =
        lines.iter().map(|(key, _, value)| (key.to_string(), Value::from(value.as_str()))).collect();
    stdout.json(&object)
}

fn unknown() -> String {
    "unknown".into()
}

fn var(name: &str) -> String {
    std::env::var(name).ok().filter(|v| !v.is_empty()).unwrap_or_else(unknown)
}

fn read_trimmed(path: &str) -> Option<String> {
    std::fs::read_to_string(path).ok().map(|text| text.trim().to_string())
}

/// insulrd's version, whether it's older than this Insulr, and where it
/// panicked, if it carried on from that.
fn insulrd() -> String {
    let Some(hello) = crate::daemon::hello() else { return "not reachable".into() };
    let said = match hello.lacking.len() {
        0 => hello.version,
        n => format!("{}, without {n} of this Insulr's requests", hello.version),
    };
    let Some(mut panicked) = hello.panicked else { return said };
    // Its report is said from the home directory, whose path names the
    // user, and isn't said when it's elsewhere.
    let home = std::env::var_os("HOME").map(std::path::PathBuf::from);
    panicked.report = panicked.report.and_then(|report| {
        let under = report.strip_prefix(home.as_deref()?).ok()?;
        Some(std::path::Path::new("~").join(under))
    });
    format!("{said}; {}", panicked.said_of_insulrd())
}

fn runs() -> String {
    if let Some(unit) = insulr_core::units::service() {
        return format!("as the service, from {unit}");
    }
    let without = match insulr_core::units::unbussed() {
        true => "without the service, which is installed and can't run without the session bus",
        false => "without the service",
    };
    match crate::daemon::is_sidecar() {
        true => format!("{without}, as Insulr's own process"),
        false => without.into(),
    }
}

/// The distribution's name and version, as os-release has it.
fn system() -> String {
    let text = std::fs::read_to_string("/etc/os-release").or_else(|_| std::fs::read_to_string("/usr/lib/os-release"));
    let pretty = text.ok().and_then(|text| {
        text.lines()
            .find_map(|line| line.strip_prefix("PRETTY_NAME="))
            .map(|value| value.trim_matches(['"', '\'']).to_string())
    });
    pretty.unwrap_or_else(unknown)
}

fn systemd() -> String {
    let out = std::process::Command::new("systemctl").arg("--version").output().ok().filter(|o| o.status.success());
    let first = out.map(|out| String::from_utf8_lossy(&out.stdout).lines().next().unwrap_or_default().to_string());
    first.and_then(|line| line.split_whitespace().nth(1).map(String::from)).unwrap_or_else(|| "not found".into())
}

/// Whether the user's service manager outlives their last session, which
/// the service's terminals need to outlive logging out.
fn lingering() -> String {
    let Some(user) = std::env::var("USER").ok().filter(|u| !u.is_empty() && !u.contains('/')) else { return unknown() };
    on_off(std::path::Path::new("/var/lib/systemd/linger").join(user).exists())
}

fn on_off(on: bool) -> String {
    if on { "on" } else { "off" }.into()
}
