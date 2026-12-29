//! What `insulr window list`, `tab list` and `pane list` print while no
//! window is open: the windows insulrd keeps for the next Insulr to show
//! (see `insulr_core::windows`), with what insulrd knows of their
//! terminals. What only a window knows, such as the numbers of panes and
//! windows, or which pane has the focus, is left out.

use std::collections::HashMap;
use std::path::Path;

use insulr_core::Workspace;
use insulr_core::api::{Client, Status};
use insulr_core::asked::Asked;
use insulr_core::events;
use insulr_core::printed::{Stdout, Table};
use insulr_core::terminals::Info;
use insulr_core::windows::{Arrangement, Shape, Tab, View, Window, Windows};
use serde_json::{Value, json};

/// The key of a profile's Host view: this, `:` and the profile's id.
const HOST: &str = "@host";

/// What insulrd keeps of the windows of one application id.
struct Kept {
    windows: Windows,
    status: Status,
    /// Its terminals insulrd still keeps, by id.
    terminals: HashMap<String, Info>,
}

/// What `asked` prints from the windows insulrd keeps for the Insulr with
/// application id `app`, for where `stdout` goes: `None` when it's not a
/// list, or insulrd keeps none.
pub fn listed(app: &str, asked: &Asked, stdout: Stdout) -> Option<String> {
    let listed = match asked {
        Asked::Panes { json, usage, cursor } => {
            let panes = kept(app)?.panes();
            match json {
                true => stdout.json(&events::listed_after(cursor.as_deref(), "panes", Value::from(panes))),
                false => panes_text(&panes, *usage, stdout),
            }
        }
        Asked::Tabs { json } => {
            let tabs = kept(app)?.tabs();
            if *json { stdout.json(&tabs) } else { tabs_text(&tabs, stdout) }
        }
        Asked::Windows { json } => {
            let windows = kept(app)?.windows();
            if *json { stdout.json(&windows) } else { windows_text(&windows, stdout) }
        }
        _ => return None,
    };
    Some(listed)
}

/// The windows insulrd keeps for `app`, as the next Insulr shows them:
/// without the views of workspaces and profiles deleted since, and the
/// terminals that have ended.
fn kept(app: &str) -> Option<Kept> {
    let mut client = Client::connect().ok()?;
    let (revision, document) = client.windows(app).ok()?;
    if revision == 0 {
        return None;
    }
    let windows = Windows::of(document).ok()?;
    let status = client.status().ok()?;
    let own = |info: &Info| serde_json::from_str::<Value>(&info.meta).is_ok_and(|meta| meta["app"] == app);
    let terminals: HashMap<String, Info> =
        client.terminals().ok()?.into_iter().filter(own).map(|info| (info.id.clone(), info)).collect();
    let windows = windows.pruned(&|view| profile_of(&status, view).is_some(), &|pane| match pane.bare() {
        Shape::Terminal(id) => terminals.contains_key(id),
        _ => true,
    });
    Some(Kept { windows, status, terminals })
}

/// The profile `view` belongs to: a workspace's, or the one whose Host
/// view it is. `None` for one that's gone. That of a workspace this insulr
/// can't read is in its key.
fn profile_of(status: &Status, view: &str) -> Option<String> {
    match view.strip_prefix(HOST).and_then(|rest| rest.strip_prefix(':')) {
        Some(profile) => status.profile(profile).map(|profile| profile.id.clone()),
        None => {
            status.workspaces.iter().find(|workspace| workspace.name == view).map(|w| w.profile.clone()).or_else(|| {
                status.unreadable.iter().any(|key| key == view).then(|| Workspace::parse_key(view).0.to_string())
            })
        }
    }
}

/// What a view is called in a listing: its workspace's key, or `None` for
/// a Host view.
fn workspace_of(view: &str) -> Option<&str> {
    (!view.starts_with(HOST)).then_some(view)
}

/// A tab's panes in their order, each with its name and color.
fn leaves(shape: &Shape) -> Vec<&Shape> {
    match shape {
        Shape::Split { first, second, .. } => [leaves(first), leaves(second)].concat(),
        Shape::Columns(columns) => columns.iter().flat_map(|(_, column)| leaves(column)).collect(),
        Shape::Stack { panes, .. } => panes.iter().flat_map(leaves).collect(),
        pane => vec![pane],
    }
}

/// How a viewer's header names the file or directory at `path`.
fn file_title(path: &Path) -> String {
    match path.file_name() {
        Some(name) if path.is_dir() => format!("{}/", name.to_string_lossy()),
        Some(name) => name.to_string_lossy().into_owned(),
        None => path.display().to_string(),
    }
}

/// The view a window shows.
fn shown_view(window: &Window) -> Option<&View> {
    let named = window.view.as_deref().and_then(|name| window.views.iter().find(|view| view.name == name));
    named.or(window.views.first())
}

impl Kept {
    /// What a pane's header shows: its name, else its own title.
    fn title(&self, pane: &Shape) -> Option<String> {
        if let Some(name) = pane.name() {
            return Some(name.to_string());
        }
        match pane.bare() {
            Shape::Terminal(id) => self.terminals.get(id).map(|info| info.title.clone()).filter(|t| !t.is_empty()),
            Shape::Viewer(path) => Some(file_title(path)),
            bare => bare.unshown().map(|what| what.to_string()),
        }
    }

    /// What a tab is called: its name, else its active pane's title.
    fn tab_title(&self, tab: &Tab) -> Option<String> {
        let panes = leaves(&tab.shape);
        let active = tab.active.and_then(|at| panes.get(at)).or(panes.first());
        tab.title.clone().or_else(|| self.title(active?))
    }

    /// The panes as `insulr pane list --json` has them, those of each tab
    /// in its order.
    fn panes(&self) -> Vec<Value> {
        let mut all = Vec::new();
        for window in &self.windows.windows {
            for view in &window.views {
                let profile = profile_of(&self.status, &view.name);
                for (t, tab) in view.tabs.iter().enumerate() {
                    let tab_title = self.tab_title(tab);
                    for pane in leaves(&tab.shape) {
                        let mut listed = json!({
                            "kind": null,
                            "title": self.title(pane),
                            "terminal": null,
                            "workspace": workspace_of(&view.name),
                            "profile": profile,
                            "tab": t + 1,
                            "tab_title": tab_title,
                            "directory": null,
                            "opened_by": pane.opener(),
                            "labels": pane.labels().cloned().unwrap_or_default(),
                        });
                        match pane.bare() {
                            Shape::Terminal(id) => {
                                listed["kind"] = "terminal".into();
                                listed["terminal"] = id.as_str().into();
                                if let Some(info) = self.terminals.get(id) {
                                    if let Some(cwd) = &info.cwd {
                                        listed["directory"] = cwd.to_string_lossy().into_owned().into();
                                    }
                                    if let Some(state) = &info.state {
                                        listed["agent"] = serde_json::to_value(state).unwrap_or(Value::Null);
                                    }
                                }
                            }
                            Shape::Viewer(path) => {
                                listed["kind"] = "viewer".into();
                                let directory = if path.is_dir() { Some(path.as_path()) } else { path.parent() };
                                listed["directory"] = directory.map(|dir| dir.to_string_lossy().into_owned()).into();
                                listed["file"] = path.to_string_lossy().into_owned().into();
                            }
                            Shape::App { .. } => listed["kind"] = "app".into(),
                            Shape::Far { .. } => listed["kind"] = "terminal".into(),
                            _ => {}
                        }
                        all.push(listed);
                    }
                }
            }
        }
        all
    }

    /// The tabs as `insulr tab list --json` has them.
    fn tabs(&self) -> Vec<Value> {
        let mut all = Vec::new();
        for window in &self.windows.windows {
            for view in &window.views {
                let profile = profile_of(&self.status, &view.name);
                for (t, tab) in view.tabs.iter().enumerate() {
                    let scrolls = matches!(tab.shape, Shape::Columns(_));
                    let arrangement = tab
                        .arranged
                        .map_or(if scrolls { Arrangement::Scroll } else { Arrangement::Manual }, |arranged| {
                            arranged.arrangement
                        });
                    let main = tab.arranged.filter(|arranged| arranged.arrangement.has_main());
                    all.push(json!({
                        "workspace": workspace_of(&view.name),
                        "profile": profile,
                        "tab": t + 1,
                        "title": self.tab_title(tab),
                        "name": tab.title,
                        "color": tab.color,
                        "arrangement": arrangement.name(),
                        "main": main.map(|main| main.side.name()),
                        "main_share": main.map(|main| (main.share * 100.0).round() as u32),
                        "mains": main.map(|main| main.mains),
                    }));
                }
            }
        }
        all
    }

    /// The windows as `insulr window list --json` has them.
    fn windows(&self) -> Vec<Value> {
        self.windows
            .windows
            .iter()
            .map(|window| {
                let view = shown_view(window);
                json!({
                    "profile": window.profile,
                    "workspace": view.and_then(|view| workspace_of(&view.name)),
                    "tabs": view.map_or(0, |view| view.tabs.len()),
                })
            })
            .collect()
    }
}

/// A field of what's listed, as a table has it.
fn field(listed: &Value, name: &str) -> String {
    match &listed[name] {
        Value::Null => "-".to_string(),
        Value::String(text) => text.clone(),
        other => other.to_string(),
    }
}

/// `insulr pane list` without `--json`, with `usage` its columns for what
/// the panes use, which only a window measures.
fn panes_text(panes: &[Value], usage: bool, stdout: Stdout) -> String {
    let mut table = match usage {
        true => {
            Table::new(&["PANE", "TERMINAL", "KIND", "WORKSPACE", "TAB", "AGENT", "CPU", "MEMORY", "PORTS", "TITLE"])
        }
        false => Table::new(&["PANE", "TERMINAL", "KIND", "WORKSPACE", "TAB", "AGENT", "TITLE"]),
    };
    for pane in panes {
        let mut row = vec![
            "-".to_string(),
            field(pane, "terminal"),
            field(pane, "kind"),
            pane["workspace"].as_str().unwrap_or("Host").to_string(),
            field(pane, "tab"),
            pane["agent"]["state"].as_str().unwrap_or("-").to_string(),
        ];
        if usage {
            row.extend(["-", "-", "-"].map(String::from));
        }
        row.push(field(pane, "title"));
        table.row(row);
    }
    stdout.table(&table)
}

/// `insulr tab list` without `--json`.
fn tabs_text(tabs: &[Value], stdout: Stdout) -> String {
    let mut table = Table::new(&["WINDOW", "WORKSPACE", "TAB", "PANES", "TITLE"]);
    for tab in tabs {
        table.row([
            "-".to_string(),
            tab["workspace"].as_str().unwrap_or("Host").to_string(),
            tab["tab"].to_string(),
            "-".to_string(),
            tab["title"].as_str().unwrap_or_default().to_string(),
        ]);
    }
    stdout.table(&table)
}

/// `insulr window list` without `--json`.
fn windows_text(windows: &[Value], stdout: Stdout) -> String {
    let mut table = Table::new(&["WINDOW", "PROFILE", "WORKSPACE", "TABS"]);
    for window in windows {
        table.row([
            "-".to_string(),
            window["profile"].as_str().unwrap_or_default().to_string(),
            window["workspace"].as_str().unwrap_or("Host").to_string(),
            window["tabs"].to_string(),
        ]);
    }
    stdout.table(&table)
}

#[cfg(test)]
mod tests {
    use insulr_core::api::{ProfileStatus, WorkspaceStatus};
    use insulr_core::terminals::Size;

    use super::*;

    fn kept() -> Kept {
        let document = json!({
            "version": 1,
            "windows": [{
                "id": "w1",
                "profile": "default",
                "view": "@host:default",
                "views": [
                    {"name": "@host:default", "selected": 0, "tabs": [
                        {"id": "t1", "active": 1, "shape": {"split": {"down": false, "share": 0.5,
                            "first": {"named": {"name": "build", "pane": {"terminal": "aaaa"}}},
                            "second": {"stack": {"front": 0, "panes": [
                                {"opened": {"by": "aaaa", "pane": {"terminal": "bbbb"}}},
                                {"labeled": {"labels": {"role": "docs"}, "pane": {"viewer": "/"}}}]}}}}},
                        {"id": "t2", "title": "Ended", "shape": {"terminal": "gone"}},
                        {"id": "t3", "title": "Far", "color": "blue",
                            "arranged": {"arrangement": "main_stack", "side": "right", "share": 0.6, "mains": 1},
                            "shape": {"columns": [[0.5, {"far": {"host": "box", "terminal": "cccc", "saved": {}}}],
                                [0.5, {"hologram": {}}]]}},
                    ], "peeks": [{"id": "p1", "tab": "t1", "shape": {"terminal": "ffff"}}]},
                    {"name": "app1", "tabs": [{"id": "t4", "shape": {"columns": [[1.0, {"terminal": "dddd"}]]}}]},
                    {"name": "deleted", "tabs": [{"id": "t5", "shape": {"terminal": "eeee"}}]},
                ],
            }],
        });
        let status = Status {
            workspaces: vec![WorkspaceStatus {
                name: "app1".into(),
                profile: "default".into(),
                directory: None,
                environment: Vec::new(),
                connection: None,
            }],
            profiles: vec![ProfileStatus { id: "default".into(), ..Default::default() }],
            ..Status::default()
        };
        let info = |id: &str, title: &str, cwd: &str| Info {
            id: id.into(),
            pid: 1,
            argv: Vec::new(),
            cwd: Some(cwd.into()),
            meta: r#"{"app": "dev.insulr.Insulr.Devel", "view": "@host:default"}"#.into(),
            size: Size { cols: 80, rows: 24, ..Size::default() },
            title: title.into(),
            attached: 0,
            ended: None,
            created: 0,
            workspace: None,
            state: None,
            log: None,
            leave_running: false,
            hidden_input: false,
            bracketed_paste: false,
            login: false,
        };
        let terminals: HashMap<String, Info> = [
            info("aaaa", "make", "/src"),
            info("bbbb", "", "/tmp"),
            info("dddd", "vim", "/"),
            info("ffff", "top", "/"),
        ]
        .into_iter()
        .map(|info| (info.id.clone(), info))
        .collect();
        let windows =
            Windows::of(document).unwrap().pruned(
                &|view| profile_of(&status, view).is_some(),
                &|pane| match pane.bare() {
                    Shape::Terminal(id) => terminals.contains_key(id),
                    _ => true,
                },
            );
        Kept { windows, status, terminals }
    }

    #[test]
    fn panes_are_listed_with_what_insulrd_knows_of_them() {
        let panes = kept().panes();
        let got: Vec<(Value, Value, Value, Value, Value)> = panes
            .iter()
            .map(|p| {
                (p["kind"].clone(), p["terminal"].clone(), p["workspace"].clone(), p["tab"].clone(), p["title"].clone())
            })
            .collect();
        let want = [
            (json!("terminal"), json!("aaaa"), json!(null), json!(1), json!("build")),
            (json!("terminal"), json!("bbbb"), json!(null), json!(1), json!(null)),
            (json!("viewer"), json!(null), json!(null), json!(1), json!("/")),
            (json!("terminal"), json!(null), json!(null), json!(2), json!("Terminal cccc on box")),
            (
                json!(null),
                json!(null),
                json!(null),
                json!(2),
                json!("A pane of a kind this Insulr doesn't know (hologram)"),
            ),
            (json!("terminal"), json!("dddd"), json!("app1"), json!(1), json!("vim")),
        ];
        assert_eq!(got, want);
        // The tab whose terminal ended and the deleted workspace's are gone,
        // and a peek's pane is in no tab.
        assert_eq!(panes[0]["directory"], "/src");
        assert_eq!(panes[0]["profile"], "default");
        assert_eq!(panes[2]["file"], "/");
        assert_eq!(panes[2]["directory"], "/");
        // The terminal that opened a pane, where one did.
        assert_eq!(panes[1]["opened_by"], "aaaa");
        assert_eq!(panes[0]["opened_by"], Value::Null);
        // Its labels, which are none for most.
        assert_eq!(panes[2]["labels"], json!({"role": "docs"}));
        assert_eq!(panes[0]["labels"], json!({}));
        // Its active pane, the second, has no title of its own.
        assert_eq!(panes[0]["tab_title"], Value::Null);
        // What only a window knows isn't there.
        for unknown in ["pane", "number", "window", "focused", "visible", "x", "neighbors"] {
            assert!(panes.iter().all(|pane| pane.get(unknown).is_none()), "{unknown}");
        }
        let text = panes_text(&panes, false, Stdout::Piped);
        assert_eq!(text.lines().next(), Some("-\taaaa\tterminal\tHost\t1\t-\tbuild"));
        let text = panes_text(&panes, true, Stdout::Piped);
        assert_eq!(text.lines().last(), Some("-\tdddd\tterminal\tapp1\t1\t-\t-\t-\t-\tvim"));
    }

    #[test]
    fn workspaces_this_insulr_cant_read_are_kept() {
        let status = Status { unreadable: vec!["work/app2".into(), "app3".into()], ..kept().status };
        assert_eq!(profile_of(&status, "work/app2").as_deref(), Some("work"));
        assert_eq!(profile_of(&status, "app3").as_deref(), Some("default"));
        assert_eq!(profile_of(&status, "app1").as_deref(), Some("default"));
        assert_eq!(profile_of(&status, "deleted"), None);
    }

    #[test]
    fn tabs_and_windows_are_listed_as_kept() {
        let kept = kept();
        let tabs = kept.tabs();
        assert_eq!(tabs.len(), 3);
        assert_eq!(tabs[0]["arrangement"], "manual");
        assert_eq!(tabs[0]["main"], Value::Null);
        assert_eq!(
            tabs[1],
            json!({"workspace": null, "profile": "default", "tab": 2, "title": "Far", "name": "Far", "color": "blue",
                "arrangement": "main_stack", "main": "right", "main_share": 60, "mains": 1})
        );
        assert_eq!(tabs[2]["arrangement"], "scroll");
        assert_eq!(tabs[2]["title"], "vim");
        assert_eq!(tabs[2]["workspace"], "app1");
        assert_eq!(tabs_text(&tabs, Stdout::Piped).lines().nth(1), Some("-\tHost\t2\t-\tFar"));
        let windows = kept.windows();
        assert_eq!(windows, vec![json!({"profile": "default", "workspace": null, "tabs": 2})]);
        assert_eq!(windows_text(&windows, Stdout::Piped), "-\tdefault\tHost\t2\n");
    }
}
