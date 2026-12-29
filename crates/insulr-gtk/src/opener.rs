//! What programs in a workspace's terminals open web pages and edit files
//! with. While the profile says (`Settings::browse_in_workspace`, on by
//! default), `BROWSER` names a script that runs `insulr open browser
//! --reuse`: `gh auth
//! login`, `vite --open` and OAuth sign-ins then open in the workspace's
//! browser, with its cookies. While it says
//! (`Settings::xdg_open_in_workspace`, on by default), an `xdg-open` first
//! on `PATH` hands web addresses to it too, and everything
//! else to the real one; the first time, a note says so (see
//! `window::notes`). Ghostty, Kitty and Alacritty run that `xdg-open` for a
//! link clicked in them, which then opens as in a built-in terminal (see
//! `window::open_link`). While it says (`Settings::edit_in_workspace`, off by
//! default, since people who edit in the terminal expect `git commit` to
//! stay there), `EDITOR` and `VISUAL` name one that runs `insulr open
//! editor --reuse --wait`.
//!
//! The scripts are in `$XDG_RUNTIME_DIR/insulr/bin/<application id>`,
//! written as Insulr starts, so a debug build's terminals reach that build.
//! That directory is on `PATH` once at most, and only while the `xdg-open`
//! there is wanted: an Insulr started in one of its own terminals has it
//! there already.

use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

use gtk::gio;
use gtk::prelude::*;
use insulr_core::paths;

use crate::settings::Settings;

/// The scripts' directory, for the application running.
pub fn dir() -> PathBuf {
    let id = gio::Application::default().and_then(|a| a.application_id()).map(|id| id.to_string());
    paths::runtime_dir().join("bin").join(id.unwrap_or_else(|| crate::APP_ID.into()))
}

/// Writes the scripts, which run `insulr` where this one is.
pub fn install() -> std::io::Result<()> {
    let insulr = std::path::PathBuf::from(crate::terminal::insulr_path());
    let dir = dir();
    paths::private_runtime_dir().map_err(std::io::Error::other)?;
    std::fs::create_dir_all(&dir)?;
    for (name, script) in scripts(&insulr, &dir) {
        let path = dir.join(name);
        // Written whole, then put in place, as a terminal may be running
        // the old one.
        let new = dir.join(format!(".{name}.new"));
        std::fs::write(&new, script)?;
        std::fs::set_permissions(&new, std::fs::Permissions::from_mode(0o755))?;
        std::fs::rename(&new, &path)?;
    }
    Ok(())
}

/// Each script's name and text, running `insulr` from `dir`.
fn scripts(insulr: &Path, dir: &Path) -> [(&'static str, String); 3] {
    let insulr = quoted(insulr);
    let dir = quoted(dir);
    // A web address goes to `insulr open browser`, else, or when that fails, to the
    // xdg-open after this one on PATH.
    let opener = |about: &str, first: &str, browse: &str| {
        format!(
            "#!/bin/sh\n\
             # Written by Insulr as it starts: {about}\n\
             {first}\
             case \"$1\" in\n\
             http://* | https://*)\n\
             \t[ $# -eq 1 ] && {browse} \"$1\" && exit 0 ;;\n\
             esac\n\
             rest=\n\
             set -f\n\
             IFS=:\n\
             for d in $PATH; do\n\
             \t[ \"$d\" = {dir} ] || rest=\"${{rest:+$rest:}}$d\"\n\
             done\n\
             unset IFS\n\
             PATH=$rest exec xdg-open \"$@\"\n"
        )
    };
    [
        (
            "xdg-open",
            // It names the program that ran it, for the note said the
            // first time (see `window::notes`). The shared Kitty and
            // Ghostty have it on their own PATH, so one run in no pane is
            // for a click, or leaves the address to the real one. The
            // terminal's activation token is for its pane's display. What the
            // real one starts can outlive Ghostty, and gets the session bus's
            // own address in place of that of Ghostty's relay to it (see
            // `ghostty_bus`).
            opener(
                "web addresses open in the browser of\n\
                 # the workspace this runs in, and everything else with the xdg-open\n\
                 # after this one on PATH. A terminal that runs this itself, not in one\n\
                 # of its windows, had a link clicked, and Insulr finds in which pane.",
                &format!(
                    "case \"$DBUS_SESSION_BUS_ADDRESS\" in\n\
                     */bus-insulr-wayland-*\\;*) DBUS_SESSION_BUS_ADDRESS=${{DBUS_SESSION_BUS_ADDRESS#*;}} ;;\n\
                     esac\n\
                     by=$(cat /proc/$PPID/comm 2>/dev/null)\n\
                     case \"$by\" in\n\
                     *kitty*) click=${{KITTY_WINDOW_ID:-yes}} ;;\n\
                     *ghostty*) click=${{GHOSTTY_SURFACE_ID:-yes}} ;;\n\
                     *) click=${{ALACRITTY_LOG:+${{ALACRITTY_WINDOW_ID:-yes}}}} ;;\n\
                     esac\n\
                     if [ $# -eq 1 ] && [ \"$click\" = yes ]; then\n\
                     \tXDG_ACTIVATION_TOKEN= {insulr} open link --clicked-in=$PPID -- \"$1\" 2>/dev/null && exit 0\n\
                     fi\n"
                ),
                &format!("[ -n \"$INSULR_PANE\" ] && {insulr} open browser --reuse --xdg-open=\"$by\""),
            ),
        ),
        (
            "insulr-browse",
            opener(
                "what $BROWSER names in a workspace's\n\
                 # terminals. Pages open in the workspace's browser, else as xdg-open\n\
                 # opens them.",
                "",
                &format!("{insulr} open browser --reuse"),
            ),
        ),
        (
            "insulr-edit",
            format!(
                "#!/bin/sh\n\
                 # Written by Insulr as it starts: what $EDITOR and $VISUAL name in a\n\
                 # workspace's terminals while its profile says. The file opens in an\n\
                 # editor pane beside the terminal, and this waits until it's closed.\n\
                 exec {insulr} open editor --reuse --wait \"$@\"\n"
            ),
        ),
    ]
}

/// The script `name`, once it's there. None in a runtime directory that
/// isn't the user's alone, where someone else could have put it.
fn script(name: &str) -> Option<PathBuf> {
    paths::check_runtime_dir().ok()?;
    Some(dir().join(name)).filter(|script| script.exists())
}

/// `path` quoted for sh.
fn quoted(path: &Path) -> String {
    format!("'{}'", path.to_string_lossy().replace('\'', r"'\''"))
}

/// What a workspace's terminals and the programs in its application panes
/// get in their environment, as `settings` says, once the scripts are
/// there. Outside a workspace, only a `PATH` without the scripts'
/// directory, when Insulr's own has it.
pub fn env(settings: &Settings, workspace: bool) -> Vec<(String, String)> {
    let dir = dir();
    let mut env = Vec::new();
    let path = std::env::var("PATH").unwrap_or_default();
    let rest = without(&path, &dir.to_string_lossy());
    if workspace && settings.xdg_open_in_workspace && script("xdg-open").is_some() {
        let path = if rest.is_empty() { dir.display().to_string() } else { format!("{}:{rest}", dir.display()) };
        env.push(("PATH".into(), path));
    } else if rest != path {
        env.push(("PATH".into(), rest));
    }
    if !workspace {
        return env;
    }
    if settings.browse_in_workspace
        && let Some(browse) = script("insulr-browse")
    {
        env.push(("BROWSER".into(), browse.to_string_lossy().into_owned()));
    }
    if settings.edit_in_workspace
        && let Some(edit) = script("insulr-edit")
    {
        let edit = edit.to_string_lossy().into_owned();
        env.push(("EDITOR".into(), edit.clone()));
        env.push(("VISUAL".into(), edit));
    }
    env
}

/// The `PATH` of the Kitty or Ghostty a profile's panes share, with the
/// scripts' directory first, so links clicked there come to the `xdg-open`
/// there, and the `PATH` for what it runs, without it. `None` when the
/// script isn't there.
pub fn terminal_paths() -> Option<(String, String)> {
    let dir = dir();
    let rest = without(&std::env::var("PATH").unwrap_or_default(), &dir.to_string_lossy());
    (script("xdg-open").is_some() && !rest.is_empty()).then(|| (format!("{}:{rest}", dir.display()), rest))
}

/// `path`, a `PATH`, without `dir` in it.
fn without(path: &str, dir: &str) -> String {
    path.split(':').filter(|d| *d != dir).collect::<Vec<_>>().join(":")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_directory_comes_off_path() {
        assert_eq!(without("/run/bin:/usr/bin:/run/bin:/bin", "/run/bin"), "/usr/bin:/bin");
        assert_eq!(without("/usr/bin:/bin", "/run/bin"), "/usr/bin:/bin");
        assert_eq!(without("/run/bin", "/run/bin"), "");
    }

    #[test]
    fn web_addresses_go_to_insulr_and_the_rest_on() {
        let scratch = std::env::temp_dir().join(format!("insulr-opener-{}", std::process::id()));
        let bin = scratch.join("bin dir");
        let real = scratch.join("real");
        std::fs::create_dir_all(&bin).unwrap();
        std::fs::create_dir_all(&real).unwrap();
        // Written by another process, as one started meanwhile by another
        // test would hold it open for writing, and it couldn't be run.
        let write = |path: &Path, script: &str| {
            let command = "printf %s \"$1\" > \"$0\" && chmod +x \"$0\"";
            let mut sh = std::process::Command::new("sh");
            assert!(sh.args(["-c", command]).arg(path).arg(script).status().unwrap().success());
        };
        // `insulr` and the real xdg-open say what they were given.
        let insulr = scratch.join("insulr");
        write(&insulr, "#!/bin/sh\necho \"insulr $*\"\n");
        write(&real.join("xdg-open"), "#!/bin/sh\necho \"real $*\"\n");
        for (name, script) in scripts(&insulr, &bin) {
            write(&bin.join(name), &script);
        }
        let path = std::env::var("PATH").unwrap();
        let sh = std::env::split_paths(&path).map(|dir| dir.join("sh")).find(|sh| sh.exists()).unwrap();
        let path = format!("{}:{}:{path}", bin.display(), real.display());
        let said = |command: &mut std::process::Command, vars: &[(&str, &str)]| {
            for var in ["ALACRITTY_LOG", "ALACRITTY_WINDOW_ID", "KITTY_WINDOW_ID", "INSULR_PANE"] {
                command.env_remove(var);
            }
            let out = command.env("PATH", &path).envs(vars.iter().copied()).output().unwrap();
            String::from_utf8(out.stdout).unwrap()
        };
        let run_with = |script: &str, arg: &str, vars: &[(&str, &str)]| {
            said(std::process::Command::new(bin.join(script)).arg(arg), vars)
        };
        let run = |script: &str, arg: &str| run_with(script, arg, &[("INSULR_PANE", "3")]);
        // xdg-open names what ran it, which is this test
        let me = std::fs::read_to_string("/proc/self/comm").unwrap();
        let browsed = format!("insulr open browser --reuse --xdg-open={} https://example.com/a\n", me.trim());
        assert_eq!(run("xdg-open", "https://example.com/a"), browsed);
        assert_eq!(run("xdg-open", "notes.pdf"), "real notes.pdf\n");
        assert_eq!(
            run("insulr-browse", "http://localhost:5173/"),
            "insulr open browser --reuse http://localhost:5173/\n"
        );
        assert_eq!(run("insulr-browse", "notes.pdf"), "real notes.pdf\n");
        // from no pane, as in a tab the shared Kitty opened by itself
        assert_eq!(run_with("xdg-open", "https://example.com/", &[]), "real https://example.com/\n");
        // A terminal that runs it itself had a link clicked. One run in a
        // window of that terminal is a program's.
        let kitty = scratch.join("kitty");
        std::os::unix::fs::symlink(sh, &kitty).unwrap();
        let from_kitty = |arg: &str, vars: &[(&str, &str)]| {
            said(std::process::Command::new(&kitty).args(["-c", "xdg-open \"$1\"; :", "kitty", arg]), vars)
        };
        for link in ["https://example.com/a", "./notes.md"] {
            let clicked = from_kitty(link, &[]);
            assert!(clicked.starts_with("insulr open link --clicked-in="), "{clicked}");
            assert!(clicked.ends_with(&format!(" -- {link}\n")), "{clicked}");
        }
        assert_eq!(from_kitty("notes.md", &[("KITTY_WINDOW_ID", "1")]), "real notes.md\n");
        // Alacritty's isn't its child, and has its variables but no window's.
        let alacritty = [("INSULR_PANE", "3"), ("ALACRITTY_LOG", "/tmp/a.log")];
        assert!(run_with("xdg-open", "notes.md", &alacritty).starts_with("insulr open link"));
        let inside = [alacritty[0], alacritty[1], ("ALACRITTY_WINDOW_ID", "7")];
        assert_eq!(run_with("xdg-open", "notes.md", &inside), "real notes.md\n");
        // What Ghostty starts gets the session bus itself, not its relay.
        write(&real.join("xdg-open"), "#!/bin/sh\necho \"$DBUS_SESSION_BUS_ADDRESS\"\n");
        let bus = "unix:path=/run/user/7/bus,guid=1;unix:abstract=b";
        let relay = format!("unix:path=/run/user/7/insulr/bus-insulr-wayland-7-1;{bus}");
        for address in [bus, &relay] {
            let said = run_with("xdg-open", "notes.md", &[("DBUS_SESSION_BUS_ADDRESS", address)]);
            assert_eq!(said, format!("{bus}\n"));
        }
        write(&real.join("xdg-open"), "#!/bin/sh\necho \"real $*\"\n");
        // Insulr not there: the real one opens it.
        write(&insulr, "#!/bin/sh\nexit 1\n");
        assert_eq!(run("xdg-open", "https://example.com/"), "real https://example.com/\n");
        assert_eq!(from_kitty("./blob.bin", &[]), "real ./blob.bin\n");
        let _ = std::fs::remove_dir_all(&scratch);
    }
}
