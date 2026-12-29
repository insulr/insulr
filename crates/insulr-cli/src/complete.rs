//! What a shell completes from what there is now: panes, terminals,
//! workspaces, profiles, layouts and the window's actions. The shell asks
//! `insulr` itself, with [`VAR`] set (see `clap_complete::env`), which is
//! what the scripts `insulr generate` writes do. A completion is a
//! suggestion, so what can't be read gives none.

use clap_complete::CompletionCandidate;
use insulr_core::api::Client;
use insulr_core::asked::Asked;
use insulr_core::{Profile, Workspace};
use serde_json::Value;

/// What a shell sets to ask `insulr` what to complete, to the shell's name.
pub const VAR: &str = "INSULR_COMPLETE";

/// A value, with what it is beside it.
fn candidate(value: impl Into<String>, help: impl Into<String>) -> CompletionCandidate {
    let help: String = help.into();
    CompletionCandidate::new(value.into()).help((!help.is_empty()).then(|| help.into()))
}

/// What `--pane` takes: the panes' numbers, from the window, each with
/// its title, kind and workspace; without a window, the ids of the
/// terminals insulrd keeps.
pub fn panes() -> Vec<CompletionCandidate> {
    match window(&Asked::Panes { json: true, usage: false, cursor: None }) {
        Some(Value::Array(panes)) => panes
            .iter()
            .filter_map(|pane| {
                let number = pane["pane"].as_u64()?;
                let kind = pane["kind"].as_str().unwrap_or("pane");
                let workspace = pane["workspace"].as_str().unwrap_or("Host");
                let title = pane["title"].as_str().unwrap_or_default();
                Some(candidate(number.to_string(), format!("{title} ({kind} in {workspace})")))
            })
            .collect(),
        _ => terminals(),
    }
}

/// The terminals insulrd keeps, by id, each with its title or command.
pub fn terminals() -> Vec<CompletionCandidate> {
    let Ok(kept) = Client::connect().and_then(|mut client| client.terminals()) else { return Vec::new() };
    kept.into_iter()
        .filter(|t| t.ended.is_none())
        .map(|t| {
            let what = if t.title.is_empty() { insulr_core::reconnect::runs(&t.argv).join(" ") } else { t.title };
            candidate(t.id, what)
        })
        .collect()
}

/// The workspaces, by key, each with its directory. With a host named,
/// they're the ones its insulrd says it has: the files here are this
/// machine's.
pub fn workspaces() -> Vec<CompletionCandidate> {
    if crate::host::current().is_some() {
        let Ok(status) = Client::connect().and_then(|mut client| client.status()) else { return Vec::new() };
        let directory = |dir: Option<std::path::PathBuf>| dir.map(|dir| dir.display().to_string()).unwrap_or_default();
        return status.workspaces.into_iter().map(|w| candidate(w.name, directory(w.directory))).collect();
    }
    let Ok(workspaces) = Workspace::load_all() else { return Vec::new() };
    workspaces
        .into_iter()
        .map(|w| {
            let dir = w.directory.map(|dir| dir.display().to_string()).unwrap_or_default();
            candidate(w.name, dir)
        })
        .collect()
}

/// What `insulr workspace show` shows: the workspaces, and the Host view.
pub fn views() -> Vec<CompletionCandidate> {
    let mut views = workspaces();
    views.push(candidate("host", "the Host view"));
    views
}

/// The profiles, by id, each with its name: a host's, with one named.
pub fn profiles() -> Vec<CompletionCandidate> {
    if crate::host::current().is_some() {
        let Ok(status) = Client::connect().and_then(|mut client| client.status()) else { return Vec::new() };
        return status.profiles.into_iter().map(|p| candidate(p.id, p.name)).collect();
    }
    let Ok(profiles) = Profile::load_all() else { return Vec::new() };
    profiles.into_iter().map(|p| candidate(p.id, p.name)).collect()
}

/// The hosts that were connected to, by name, each with what ssh calls it
/// and whether its link is up.
pub fn hosts() -> Vec<CompletionCandidate> {
    insulr_core::hosts::list()
        .into_iter()
        .map(|host| candidate(host.record.name, format!("{}, {}", host.record.destination, host.state.name())))
        .collect()
}

/// The layouts, by name.
pub fn layouts() -> Vec<CompletionCandidate> {
    crate::workspaces::layout_names().into_iter().map(|name| candidate(name, "")).collect()
}

/// What `insulr action run` does, by name, each with what it does, from the
/// window.
pub fn actions() -> Vec<CompletionCandidate> {
    let Some(Value::Array(actions)) = window(&Asked::Actions { json: true, all: false }) else { return Vec::new() };
    actions
        .iter()
        .filter_map(|action| Some(candidate(action["name"].as_str()?, action["title"].as_str().unwrap_or_default())))
        .collect()
}

/// What the Insulr window answers `asked` with, as JSON, if it's open.
fn window(asked: &Asked) -> Option<Value> {
    serde_json::from_str(&crate::app::answer(asked).ok()?).ok()
}
