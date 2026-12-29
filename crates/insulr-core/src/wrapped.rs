//! The environment insulr-app was started in, where a wrapper has changed
//! it. A package whose GTK, GStreamer and WebKitGTK aren't where they look
//! for their modules starts insulr-app from a script that says where those
//! are, in variables such as `GIO_EXTRA_MODULES` and `XDG_DATA_DIRS`, as
//! the Nix package does. WebKit's processes need the variables as much as
//! insulr-app does, so it keeps them. A shell or a program it starts for
//! you is to run as it does outside Insulr, and with them would load
//! modules built for other libraries than its own.
//!
//! The wrapper names the variables it changes in `INSULR_WRAPPED`, with
//! spaces between them, and puts what each held in
//! `INSULR_UNWRAPPED_<name>`, unless it wasn't set.

use std::ffi::OsString;
use std::process::Command;

const NAMES: &str = "INSULR_WRAPPED";
const HELD: &str = "INSULR_UNWRAPPED_";

/// What undoes the wrapper's changes: variables with what to set each to,
/// or `None` for one to remove. There are none without a wrapper.
pub fn undoing() -> Vec<(String, Option<OsString>)> {
    undoing_in(|name| std::env::var_os(name))
}

fn undoing_in(var: impl Fn(&str) -> Option<OsString>) -> Vec<(String, Option<OsString>)> {
    let Some(names) = var(NAMES).and_then(|names| names.into_string().ok()) else { return Vec::new() };
    let mut undoing = vec![(NAMES.to_string(), None)];
    for name in names.split_whitespace() {
        let held = format!("{HELD}{name}");
        undoing.push((name.to_string(), var(&held)));
        undoing.push((held, None));
    }
    undoing
}

/// Has `command` run in the environment insulr-app was started in.
pub fn undo(command: &mut Command) -> &mut Command {
    for (name, value) in undoing() {
        match value {
            Some(value) => command.env(name, value),
            None => command.env_remove(name),
        };
    }
    command
}

/// The words to put before a command line for it to run in the environment
/// insulr-app was started in, for what can only add variables, as VTE does.
/// There are none without a wrapper.
pub fn words() -> Vec<String> {
    words_for(undoing())
}

fn words_for(undoing: Vec<(String, Option<OsString>)>) -> Vec<String> {
    if undoing.is_empty() {
        return Vec::new();
    }
    let mut words = vec!["env".to_string()];
    let (set, removed): (Vec<_>, Vec<_>) = undoing.into_iter().partition(|(_, value)| value.is_some());
    words.extend(removed.into_iter().flat_map(|(name, _)| ["-u".to_string(), name]));
    words
        .extend(set.into_iter().map(|(name, value)| format!("{name}={}", value.unwrap_or_default().to_string_lossy())));
    words
}

#[cfg(test)]
mod tests {
    use super::*;

    fn undoing_of(env: &[(&str, &str)]) -> Vec<(String, Option<OsString>)> {
        undoing_in(|name| env.iter().find(|(known, _)| *known == name).map(|(_, value)| value.into()))
    }

    #[test]
    fn programs_get_what_was_there_before_the_wrapper() {
        let undoing = undoing_of(&[
            ("INSULR_WRAPPED", "GIO_EXTRA_MODULES XDG_DATA_DIRS"),
            ("INSULR_UNWRAPPED_XDG_DATA_DIRS", "/usr/share:/a b"),
            ("GIO_EXTRA_MODULES", "/store/modules"),
            ("XDG_DATA_DIRS", "/store/share:/usr/share:/a b"),
            ("HOME", "/home/me"),
        ]);
        let mut command = Command::new("sh");
        command.args([
            "-c",
            "echo ${GIO_EXTRA_MODULES-none}; echo $XDG_DATA_DIRS; echo $HOME; env | grep -cE '^INSULR_(UN)?WRAPPED'",
        ]);
        command.env("GIO_EXTRA_MODULES", "/store/modules").env("XDG_DATA_DIRS", "/store/share").env("HOME", "/home/me");
        command.env("INSULR_WRAPPED", "x").env("INSULR_UNWRAPPED_XDG_DATA_DIRS", "/usr/share:/a b");
        let words = words_for(undoing);
        let mut through = Command::new(&words[0]);
        through.args(&words[1..]).arg(command.get_program()).args(command.get_args());
        through.envs(command.get_envs().filter_map(|(name, value)| Some((name, value?))));
        let said = String::from_utf8(through.output().unwrap().stdout).unwrap();
        assert_eq!(said, "none\n/usr/share:/a b\n/home/me\n0\n");
    }

    #[test]
    fn nothing_is_undone_without_a_wrapper() {
        assert_eq!(undoing_of(&[("XDG_DATA_DIRS", "/usr/share")]), []);
        assert!(words_for(Vec::new()).is_empty());
    }
}
