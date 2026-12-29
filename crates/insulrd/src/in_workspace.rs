//! What's open in a workspace, which closes as the workspace is renamed,
//! moved to another profile or deleted: the programs in it run under its
//! old name. So does what's open in the Host view of a profile that's
//! deleted. insulrd knows the terminals and the application panes'
//! programs it keeps for the view. What else is open, the Insulr
//! windows that are open say, and the windows kept for those that aren't
//! have their viewers and the panes of other machines' terminals.

use std::collections::HashSet;
use std::sync::Arc;
use std::time::Duration;

use insulr_core::api::Said;
use insulr_core::asked::{self, Asked};
use insulr_core::windows::{Shape, Windows};
use insulr_core::{apps, paths, terminals};
use serde_json::Value;
use tokio::sync::mpsc;
use tokio::time::Instant;

use crate::events;
use crate::state::Daemon;
use crate::windows::Asking;

/// How long the windows are given to say what they have open. What's kept
/// of one that doesn't stands for it.
const SAYS_WITHIN: Duration = Duration::from_secs(2);
/// How much of what's open is listed, and how much of each, in characters.
const LISTED: usize = 5;
const LONGEST: usize = 60;
/// What the key of a Host view starts with, before its profile's id.
const HOST: &str = "@host:";

pub struct InWorkspace {
    /// What's open, each as `a viewer of notes.md`.
    what: Vec<String>,
    /// The terminals and programs kept that no window shows, by id, which
    /// no window closes either.
    terminals: Vec<String>,
    apps: Vec<apps::Info>,
    /// The application ids of the Insulrs that are open and said what they
    /// have, which take what goes out of their windows themselves.
    answered: HashSet<String>,
}

/// The key of the Host view of profile `id`, which no workspace's is.
pub fn host_view(id: &str) -> String {
    format!("{HOST}{id}")
}

impl InWorkspace {
    /// What's open in the view with key `name`: a workspace's, or a
    /// profile's Host view (see `host_view`).
    pub async fn of(daemon: &Arc<Daemon>, name: &str) -> InWorkspace {
        let mut what = Vec::new();
        let mut kept = HashSet::new();
        for info in daemon.terminals.list() {
            // One that ended is only there to be read.
            if !opened_in(&info, name) || info.ended.is_some() {
                continue;
            }
            let Some(terminal) = daemon.terminals.get(&info.id) else { continue };
            let Some(process) = terminal.process().await else { continue };
            what.push(asked::terminal_running(process.running().as_deref()));
            kept.insert(info.id);
        }
        let mut terminals: Vec<String> = kept.iter().cloned().collect();
        let mut apps: Vec<apps::Info> = apps::list().into_iter().filter(|app| is_in(app, name)).collect();
        for app in &apps {
            what.push(app_as(app));
            kept.insert(app.id.clone());
        }

        let (answered, said) = asked_of_windows(daemon, name).await;
        let shown: HashSet<&str> = said.iter().flatten().filter_map(|pane| pane.kept.as_deref()).collect();
        terminals.retain(|id| !shown.contains(id.as_str()));
        apps.retain(|app| !shown.contains(app.id.as_str()));
        let known = |pane: &asked::InWorkspace| pane.kept.as_ref().is_some_and(|id| kept.contains(id));
        let mut others: Vec<Vec<String>> = said
            .iter()
            .map(|panes| panes.iter().filter(|pane| !known(pane)).map(|pane| pane.what.clone()).collect())
            .collect();
        others.extend(kept_in_windows(daemon, name, &answered));
        what.extend(once_each(others));
        InWorkspace { what, terminals, apps, answered }
    }

    /// What's open, as a refusal lists it. `None` when nothing is.
    pub fn listed(&self) -> Option<String> {
        let mut listed: Vec<String> = self.what.iter().take(LISTED).map(|what| short(what)).collect();
        if self.what.len() > LISTED {
            listed.push(format!("{} more", self.what.len() - LISTED));
        }
        (!listed.is_empty()).then(|| listed.join(", "))
    }

    /// Closes what no window closes as the view, whose key was `name`, goes:
    /// what's kept there, and its place in the windows kept for the Insulrs
    /// that aren't open. Left there, its viewers would be in the next
    /// workspace or profile with that key.
    pub fn close(self, daemon: &Daemon, name: &str) {
        for id in &self.terminals {
            // It may have ended meanwhile.
            let _ = daemon.terminals.close(id);
        }
        for app in &self.apps {
            if let Err(e) = apps::close(app) {
                tracing::warn!("closing application {}: {e:#}", app.id);
            }
        }
        for (app, _) in daemon.shown.every() {
            if !self.answered.contains(&app)
                && let Err(e) = daemon.shown.forget_view(&app, name)
            {
                tracing::warn!("taking {name} out of the windows of {app}: {e:#}");
            }
        }
    }
}

/// What's in `lists`, with what's in more than one of them once: two
/// Insulrs that show the same windows both say what's in them.
fn once_each(lists: Vec<Vec<String>>) -> Vec<String> {
    let mut all: Vec<String> = Vec::new();
    for list in lists {
        let mut had = all.clone();
        for what in list {
            match had.iter().position(|had| *had == what) {
                Some(at) => {
                    had.swap_remove(at);
                }
                None => all.push(what),
            }
        }
    }
    all
}

/// The program `app` was kept for, as a refusal lists it.
fn app_as(app: &apps::Info) -> String {
    let program = terminals::program_name(&app.argv);
    format!("an application running {}", program.as_deref().unwrap_or("a program"))
}

/// `what` on one line, cut to `LONGEST` characters: a program or a page
/// chose the names in it.
fn short(what: &str) -> String {
    let what = events::text(what);
    match what.char_indices().nth(LONGEST) {
        Some((end, _)) => format!("{}…", what[..end].trim_end()),
        None => what,
    }
}

/// Whether terminal `info` was opened in view `name`. In a Host view, that's
/// as the Insulr that opened it wrote down, unless it's one of another
/// machine, whose profiles aren't the ones here.
fn opened_in(info: &terminals::Info, name: &str) -> bool {
    if !name.starts_with(HOST) {
        return info.workspace.as_deref() == Some(name);
    }
    let meta: Value = serde_json::from_str(&info.meta).unwrap_or_default();
    let of_here = meta["app"].as_str().is_some_and(|app| !app.contains('@'));
    info.workspace.is_none() && of_here && meta["view"] == name
}

/// Whether `app` was started for a pane of view `name`, as the Insulr that
/// started it wrote down.
fn is_in(app: &apps::Info, name: &str) -> bool {
    let meta: Value = serde_json::from_str(&app.meta).unwrap_or_default();
    match name.strip_prefix(HOST) {
        Some(profile) => meta["workspace"].is_null() && meta["profile"] == profile,
        None => meta["workspace"] == name,
    }
}

/// The application ids of the Insulrs that are open and say what they have
/// in view `name`, and what each said.
async fn asked_of_windows(daemon: &Daemon, name: &str) -> (HashSet<String>, Vec<Vec<asked::InWorkspace>>) {
    let Ok(question) = serde_json::to_value(Asked::InWorkspace(name.to_string())) else { return Default::default() };
    let asked: Vec<_> = daemon
        .windows
        .every()
        .into_iter()
        .filter_map(|(app, window)| {
            let (answers, said) = mpsc::unbounded_channel();
            window.send(Asking { asked: question.clone(), caller: Value::Null, answers }).ok().map(|()| (app, said))
        })
        .collect();
    let until = Instant::now() + SAYS_WITHIN;
    let (mut answered, mut panes) = (HashSet::new(), Vec::new());
    for (app, said) in asked {
        if let Ok(Some(said)) = tokio::time::timeout_at(until, answer(said)).await {
            answered.insert(app);
            panes.push(said);
        }
    }
    (answered, panes)
}

/// What a window says to `Asked::InWorkspace`. `None` from one that passes
/// it on, as an Insulr of another machine does, or can't say.
async fn answer(mut said: mpsc::UnboundedReceiver<Said>) -> Option<Vec<asked::InWorkspace>> {
    let mut text = String::new();
    while let Some(answer) = said.recv().await {
        if answer.pass {
            return None;
        }
        text.push_str(&answer.text);
        if let Some(code) = answer.code {
            return (code == 0).then(|| serde_json::from_str(&text).ok()).flatten();
        }
    }
    None
}

/// What the windows kept for each Insulr have in view `name` that no
/// process here stands for, but for those that `answered`.
fn kept_in_windows(daemon: &Daemon, name: &str, answered: &HashSet<String>) -> Vec<Vec<String>> {
    let every = daemon.shown.every().into_iter().filter(|(app, _)| !answered.contains(app));
    every
        .filter_map(|(_, document)| Windows::of(document.windows.clone()).ok())
        .map(|windows| {
            let views = windows.windows.iter().flat_map(|window| &window.views).filter(|view| view.name == name);
            let shapes = views.flat_map(|view| {
                view.tabs.iter().map(|tab| &tab.shape).chain(view.peeks.iter().map(|peek| &peek.shape))
            });
            shapes.flat_map(Shape::panes).filter_map(pane_as).collect()
        })
        .collect()
}

/// A pane kept in the windows, as a refusal lists it. `None` for one whose
/// process is known here, or has ended.
fn pane_as(pane: &Shape) -> Option<String> {
    match pane {
        // An Insulr on another machine that shows this one's windows keeps
        // its programs there. One without a machine is shown by none.
        Shape::App { machine: Some(machine), .. } if *machine != paths::machine() => {
            Some(format!("an application on {machine}"))
        }
        Shape::Viewer(path) => {
            let name = path.file_name().map_or_else(|| path.to_string_lossy(), |name| name.to_string_lossy());
            Some(format!("a viewer of {name}"))
        }
        Shape::Far { host, .. } => Some(format!("a terminal on {host}")),
        Shape::Other(_) => Some("a pane of a newer Insulr".into()),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn list(what: &[&str]) -> Vec<String> {
        what.iter().map(|what| what.to_string()).collect()
    }

    #[test]
    fn what_two_insulrs_show_is_listed_once() {
        let one = list(&["a viewer of a.md", "a terminal", "a terminal"]);
        let other = list(&["a terminal", "a viewer of a.md", "a browser showing Docs"]);
        assert_eq!(
            once_each(vec![one, other]),
            ["a viewer of a.md", "a terminal", "a terminal", "a browser showing Docs"]
        );
    }

    #[test]
    fn a_host_view_has_its_own_profiles_panes() {
        let info = |workspace: Option<&str>, meta: Value| -> terminals::Info {
            let size = serde_json::to_value(terminals::Size::default()).unwrap();
            let (id, meta) = ("1a", meta.to_string());
            let info = json!({"id": id, "pid": 1, "argv": [], "size": size, "workspace": workspace, "meta": meta});
            serde_json::from_value(info).unwrap()
        };
        let terminal = |workspace, app: &str| info(workspace, json!({"app": app, "view": "@host:work"}));
        assert!(opened_in(&terminal(None, "dev.insulr.Insulr"), &host_view("work")));
        assert!(!opened_in(&terminal(None, "dev.insulr.Insulr"), &host_view("play")));
        // From the profile called that on another machine.
        assert!(!opened_in(&terminal(None, "dev.insulr.Insulr@elsewhere"), &host_view("work")));
        assert!(opened_in(&terminal(Some("work/app1"), "dev.insulr.Insulr"), "work/app1"));
        assert!(!opened_in(&info(None, Value::Null), &host_view("work")));

        let app = |workspace: Option<&str>| apps::Info {
            meta: json!({"profile": "work", "workspace": workspace}).to_string(),
            ..apps::Info::default()
        };
        assert!(is_in(&app(None), &host_view("work")) && !is_in(&app(None), &host_view("play")));
        assert!(is_in(&app(Some("work/app1")), "work/app1") && !is_in(&app(Some("work/app1")), &host_view("work")));
        assert!(!is_in(&apps::Info::default(), "app1"));
    }

    #[test]
    fn a_program_kept_on_another_machine_is_listed() {
        let app = |machine: Option<String>| Shape::App { app: "3e59".into(), view: 1, machine };
        assert_eq!(pane_as(&app(Some("-elsewhere".into()))).unwrap(), "an application on -elsewhere");
        // Here, its keeper stands for it, or has gone.
        assert_eq!(pane_as(&app(Some(paths::machine()))), None);
        assert_eq!(pane_as(&app(None)), None);
    }

    #[test]
    fn a_long_list_is_cut() {
        let open =
            |what: Vec<String>| InWorkspace { what, terminals: Vec::new(), apps: Vec::new(), answered: HashSet::new() };
        assert_eq!(open(Vec::new()).listed(), None);
        assert_eq!(open(list(&["a", "b", "c", "d", "e"])).listed().unwrap(), "a, b, c, d, e");
        assert_eq!(open(list(&["a", "b", "c", "d", "e", "f", "g"])).listed().unwrap(), "a, b, c, d, e, 2 more");
        let long = open(vec!["é".repeat(LONGEST + 1)]).listed().unwrap();
        assert_eq!(long, format!("{}…", "é".repeat(LONGEST)));
    }
}
