//! What `insulr pane list`, `focus` and `close`, `insulr action` and
//! `insulr browser` ask of the Insulr that's running (see `cli`): the
//! layout lives here, so the app answers them, where insulrd answers
//! `insulr terminal read` and `send`.

use std::time::Duration;

use insulr_core::asked::{InWorkspace, terminal_running};
use insulr_core::printed::{Stdout, Table};
use serde_json::{Value, json};

use super::*;
use crate::i18n::gettext;
use crate::{agents, browser, events};

/// A pane as `insulr pane list --json` has it.
fn described(app: &App, view: &str, tab: u32, page: &adw::TabPage, number: usize, leaf: &gtk::Widget) -> Value {
    let kind = panes::kind_of(leaf);
    let directory = match kind {
        Some(Kind::Viewer) => viewer::directory(leaf),
        _ => terminal::directory(leaf).or_else(|| terminal::opened_in(leaf)).or_else(|| crate::app::start_dir(leaf)),
    };
    let active = app.window.is_active() && app.active_leaf().as_ref() == Some(leaf);
    let mut pane = json!({
        "pane": panes::id(leaf),
        "number": number,
        "kind": kind.map(Kind::name),
        "title": panes::title(leaf).english,
        "terminal": events::terminal_of(leaf),
        "workspace": (!is_host(view)).then_some(view),
        "profile": app.view_profile(view),
        "tab": tab,
        "tab_title": tabtitle::of(page).english,
        "window": app.id,
        "directory": directory,
        "focused": active,
        "visible": leaf.is_mapped(),
        "color": panes::color(leaf),
        "maximized": leaf.has_css_class(panes::MAXIMIZED),
        "opened_by": panes::opener(leaf),
        "labels": panes::labels(leaf),
    });
    if let Some(url) = browser::uri(leaf) {
        pane["url"] = url.into();
    }
    if let Some(tabs) = browser::tabs(leaf) {
        pane["tabs"] = serde_json::to_value(tabs).unwrap_or(Value::Null);
    }
    if super::access::lets_agents(leaf) {
        pane["agents"] = true.into();
    }
    if let Some(file) = viewer::shown_path(leaf) {
        pane["file"] = file.to_string_lossy().into_owned().into();
    }
    if let Some(state) = agents::of_pane(leaf) {
        pane["agent"] = serde_json::to_value(state).unwrap_or(Value::Null);
    }
    match panes::program_keys(leaf) {
        panes::ProgramKeys::Asks => pane["program_keys"] = "asks".into(),
        panes::ProgramKeys::Has => pane["program_keys"] = "has".into(),
        panes::ProgramKeys::None => {}
    }
    if let Some(sandbox) = crate::app::sandbox(leaf) {
        pane["sandbox"] = json!({ "engine": sandbox.engine, "app_id": sandbox.app_id });
    }
    // The connection whose machine its shell, or its programs, run on.
    if let Some(launch) = connection::launch(leaf).or_else(|| crate::app::there(leaf)) {
        pane["connection"] = launch.name.into();
    }
    if let Some(down) = crate::reconnecting::described(leaf) {
        pane["reconnecting"] = down;
    }
    // The machine whose insulrd keeps its terminal, and where it is there.
    if let Some((host, _, _)) = terminal::far_saved(leaf) {
        pane["host"] = host.into();
        pane["directory"] = terminal::far_dir(leaf).into();
    } else if let Some((host, _, _)) = crate::app::far_saved(leaf) {
        pane["host"] = host.into();
        pane["directory"] = crate::app::far(leaf).and_then(|far| far.directory(false)).into();
    }
    pane
}

/// Where `pane` sits in its tab, in shares of the tab, and the numbers of
/// the panes beside it, for `insulr pane list --json`.
fn place(pane: &mut Value, rect: &panes::Rect, beside: [Option<u64>; 4]) {
    let share = |share: f64| (share * 1e4).round() / 1e4;
    pane["x"] = share(rect.x).into();
    pane["y"] = share(rect.y).into();
    pane["width"] = share(rect.w).into();
    pane["height"] = share(rect.h).into();
    let mut neighbors = serde_json::Map::new();
    for (dir, pane) in Direction::ALL.into_iter().zip(beside) {
        neighbors.insert(dir.name().into(), pane.into());
    }
    pane["neighbors"] = neighbors.into();
}

/// Each window's views, in its sidebar's order.
pub(super) fn views_of(app: &App) -> Vec<String> {
    let mut order = app.view_order();
    let mut rest: Vec<String> = app.views.borrow().keys().filter(|v| !order.contains(v)).cloned().collect();
    rest.sort();
    order.extend(rest);
    order
}

/// Every pane of every window: in the window used last first, then its
/// views in order, each tab's panes in reading order, those behind others
/// in a stack too.
pub fn panes() -> Vec<Value> {
    let mut all = Vec::new();
    for app in Shared::get().windows() {
        for view in views_of(&app) {
            let pages: Vec<adw::TabPage> = match app.views.borrow().get(&view) {
                Some(v) => (0..v.tabs.n_pages()).map(|i| v.tabs.nth_page(i)).collect(),
                None => continue,
            };
            for (t, page) in pages.iter().enumerate() {
                let places = panes::places(&page.child());
                let rects: Vec<panes::Rect> = places.iter().map(|(_, rect)| *rect).collect();
                for (number, leaf) in numbered(&page.child()) {
                    let mut pane = described(&app, &view, t as u32 + 1, page, number, &leaf);
                    // Those behind a stack's front pane have its place.
                    let front = panes::front_of(&leaf);
                    if let Some(i) = places.iter().position(|(placed, _)| *placed == front) {
                        let beside = Direction::ALL
                            .map(|dir| panes::beside_in(&rects, i, dir).and_then(|j| panes::id(&places[j].0)));
                        place(&mut pane, &rects[i], beside);
                    }
                    all.push(pane);
                }
            }
        }
    }
    all
}

/// Every pane open in view `name`, a workspace's or a Host view, in any
/// window, in a tab or a peek, for insulrd (see `Asked::InWorkspace`).
pub fn in_workspace(name: &str) -> Vec<InWorkspace> {
    let mut leaves = Vec::new();
    for app in Shared::get().windows() {
        if let Some(view) = app.views.borrow().get(name) {
            leaves.extend((0..view.tabs.n_pages()).flat_map(|i| panes::every(&view.tabs.nth_page(i).child())));
        }
        leaves.extend(app.peeks().iter().filter(|peek| peek.view == name).flat_map(|peek| panes::every(&peek.holder)));
    }
    leaves
        .iter()
        .map(|leaf| {
            let program = crate::app::kept_view(leaf).map(|(app, _)| app);
            let kept = terminal::kept(leaf).or_else(|| crate::app::kept(leaf)).or(program);
            InWorkspace { what: in_words(leaf), kept }
        })
        .collect()
}

/// What the pane `leaf` is and shows, in a few words.
fn in_words(leaf: &gtk::Widget) -> String {
    match panes::kind_of(leaf) {
        Some(Kind::Terminal | Kind::Connection) => match terminal::far_saved(leaf) {
            Some((host, _, _)) => format!("a terminal on {host}"),
            None => terminal_running(terminal::busy(leaf).or_else(|| crate::app::busy(leaf)).as_deref()),
        },
        Some(Kind::Viewer) => match viewer::shown_path(leaf).as_deref().and_then(|path| path.file_name()) {
            Some(name) => format!("a viewer of {}", name.to_string_lossy()),
            None => "a viewer".into(),
        },
        Some(Kind::Browser) => format!("a browser showing {}", panes::title(leaf).english),
        Some(Kind::Editor) => format!("an editor, {}", panes::title(leaf).english),
        Some(Kind::App) => format!("an application, {}", panes::title(leaf).english),
        None => "a pane".into(),
    }
}

/// `insulr pane list` without `--json`, printed for where `stdout` goes.
pub fn panes_text(stdout: Stdout) -> String {
    listed_text(&panes(), false, stdout)
}

/// `listed` as `insulr pane list` prints it: with `usage`, what the panes use
/// before their titles.
pub fn listed_text(listed: &[Value], usage: bool, stdout: Stdout) -> String {
    let field = |pane: &Value, name: &str| match &pane[name] {
        Value::Null => "-".to_string(),
        Value::String(text) => text.clone(),
        other => other.to_string(),
    };
    let mut table = match usage {
        true => Table::new(&[
            "PANE",
            "TERMINAL",
            "KIND",
            "WORKSPACE",
            "TAB",
            "IN TAB",
            "AGENT",
            "CPU",
            "MEMORY",
            "PORTS",
            "TITLE",
        ]),
        false => Table::new(&["PANE", "TERMINAL", "KIND", "WORKSPACE", "TAB", "IN TAB", "AGENT", "TITLE"]),
    };
    for pane in listed {
        let mut row = vec![
            field(pane, "pane"),
            field(pane, "terminal"),
            field(pane, "kind"),
            pane["workspace"].as_str().unwrap_or("Host").to_string(),
            field(pane, "tab"),
            field(pane, "number"),
            pane["agent"]["state"].as_str().unwrap_or("-").to_string(),
        ];
        match &pane["usage"] {
            _ if !usage => {}
            Value::Null => row.extend(["-", "-", "-"].map(String::from)),
            used => {
                let mut ports: Vec<String> = used["ports"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|port| port["port"].as_u64().map(|n| n.to_string()))
                    .collect();
                ports.dedup();
                row.extend([
                    crate::usage::plain_percent(used["cpu"].as_f64().unwrap_or(0.0)),
                    crate::usage::plain_size(used["memory"].as_u64().unwrap_or(0)),
                    if ports.is_empty() { "-".to_string() } else { ports.join(",") },
                ]);
            }
        }
        row.push(field(pane, "title"));
        table.row(row);
    }
    stdout.table(&table)
}

/// Answers `insulr pane list --usage`: every pane, with what its processes use
/// and the ports they listen on, once they're read, on another thread,
/// printed for where `stdout` goes.
pub fn panes_with_usage(json: bool, cursor: Option<String>, stdout: Stdout, answer: opening::Answer) {
    let mut listed = panes();
    let asked: Vec<(u64, crate::usage::Started)> = Shared::get()
        .windows()
        .iter()
        .flat_map(|app| {
            let views = app.views.borrow();
            views
                .values()
                .flat_map(|v| (0..v.tabs.n_pages()).flat_map(|i| panes::every(&v.tabs.nth_page(i).child())))
                .collect::<Vec<_>>()
        })
        .filter_map(|leaf| Some((panes::id(&leaf)?, pane_processes(leaf))))
        .collect();
    glib::spawn_future_local(async move {
        let figures = crate::usage::measure_apart(asked).await;
        for pane in &mut listed {
            if let Some(used) = pane["pane"].as_u64().and_then(|id| figures.get(&id)) {
                pane["usage"] = used.to_json();
            }
        }
        answer(Ok(match json {
            true => stdout.json(&insulr_core::events::listed_after(cursor.as_deref(), "panes", listed.into())),
            false => listed_text(&listed, true, stdout),
        }));
    });
}

/// The panes of the tabs of window `app`, and the panes of its peeks,
/// in no tab.
fn every(app: &Rc<App>) -> Vec<gtk::Widget> {
    let views = app.views.borrow();
    views
        .values()
        .flat_map(|v| (0..v.tabs.n_pages()).flat_map(|i| panes::every(&v.tabs.nth_page(i).child())))
        .chain(app.peek_panes())
        .collect()
}

/// The pane `target` names, by the id of the terminal it shows or by its
/// number (`INSULR_PANE`), and the window it's in. The id the panes it
/// opened have for it names it too (see `panes::opener_id`).
pub(super) fn find(target: &str) -> Option<(Rc<App>, gtk::Widget)> {
    let number = target.parse::<u64>().ok();
    let windows = Shared::get().windows();
    let by_terminal = windows.iter().find_map(|app| {
        let leaf = every(app).into_iter().find(|leaf| panes::opener_id(leaf, false).as_deref() == Some(target))?;
        Some((app.clone(), leaf))
    });
    by_terminal.or_else(|| {
        let number = number?;
        windows.iter().find_map(|app| {
            let leaf = every(app).into_iter().find(|leaf| panes::id(leaf) == Some(number))?;
            Some((app.clone(), leaf))
        })
    })
}

pub(super) fn not_found(target: &str) -> String {
    format!(
        "there's no pane {target}: give its number in insulr pane list's PANE column, which isn't the one its \
         header shows, or the id of the terminal it shows"
    )
}

/// What a command asked with `--pane PANE` comes from, as if it ran in
/// that pane.
pub fn from_pane(target: &str) -> Result<From, String> {
    let (_, leaf) = find(target).ok_or_else(|| not_found(target))?;
    Ok(From::Pane(panes::id(&leaf)))
}

/// The numbers of the panes a command from `from` that names none acts
/// on: with `whole`, the others of its stack too (see [`close`]).
pub fn acted_on(from: &From, whole: bool) -> Result<Vec<u64>, String> {
    let (_, leaf) = manage::target(from, None)?;
    let leaves = if whole { panes::closed_with(&leaf) } else { vec![leaf] };
    Ok(leaves.iter().filter_map(panes::id).collect())
}

/// Every pane that terminal `terminal` opened, each with its window.
pub fn opened_by(terminal: &str) -> Vec<(Rc<App>, gtk::Widget)> {
    let opened = |leaf: &gtk::Widget| {
        panes::opener(leaf).as_deref() == Some(terminal) && panes::opener_id(leaf, false).as_deref() != Some(terminal)
    };
    let windows = Shared::get().windows();
    windows.iter().flat_map(|app| every(app).into_iter().filter(opened).map(|leaf| (app.clone(), leaf))).collect()
}

/// Every pane that the terminal of pane `leaf` opened, each with its
/// window: none for a pane that shows no terminal.
pub(super) fn opened_by_pane(leaf: &gtk::Widget) -> Vec<(Rc<App>, gtk::Widget)> {
    panes::opener_id(leaf, false).map(|terminal| opened_by(&terminal)).unwrap_or_default()
}

/// What the panes opened from the pane numbered `number` say opened them
/// (see `panes::opener_id`), while it's open.
pub fn opener_of_pane(number: u64) -> Option<String> {
    let (_, leaf) = find(&number.to_string())?;
    panes::opener_id(&leaf, true)
}

/// What a pane's header says of the pane that opened it, as it is now: its
/// number, with its tab and its workspace when they're not this pane's, or
/// that it has closed. `None` for a pane nothing opened.
pub fn opened_from(leaf: &gtk::Widget) -> Option<String> {
    let by = panes::opener(leaf)?;
    let Some((app, opener)) = find(&by) else { return Some(gettext("Opened from a pane that has closed")) };
    let Some(number) = panes::number(&opener) else {
        return Some(gettext!("Opened from “{title}”", title = panes::title(&opener).shown));
    };
    let root = panes::root_of(&opener);
    if root.is_some() && root == panes::root_of(leaf) {
        return Some(gettext!("Opened from pane {number}", number));
    }
    let tab = root.and_then(|root| page_of_root(&root)).map(|(_, page)| tabtitle::shown(&page)).unwrap_or_default();
    Some(match panes::view_of(&opener).filter(|view| panes::view_of(leaf).as_ref() != Some(view)) {
        Some(view) => {
            let workspace = app.view_label(&view);
            gettext!("Opened from pane {number} of the tab “{tab}” in {workspace}", number, tab, workspace)
        }
        None => gettext!("Opened from pane {number} of the tab “{tab}”", number, tab),
    })
}

/// How `close_opened` closes what a pane opened: those the person has used
/// since too with `all`, without asking with `yes`, and waiting `within`
/// for the person's answer when it asks.
pub struct Closing {
    pub all: bool,
    pub yes: bool,
    pub within: Duration,
}

/// Closes every pane that the terminal of the pane `target` names opened,
/// or of the pane `from` names without one, in whichever tabs and windows
/// they are, as `closing` says: asking first as closing them by hand does
/// while any runs something, and leaving those the person has typed or
/// clicked in since they opened (see `panes::used`). `reply` hears how
/// the person answered. `target` can be the id of a terminal no pane shows
/// any more, while panes it opened are open. It gives what to print: which
/// it left open, or that the pane opened none, when none is open.
pub fn close_opened(
    from: &From,
    target: Option<&str>,
    closing: Closing,
    reply: asking::Reply,
) -> Result<String, String> {
    let found = match target {
        Some(target) => find(target),
        None => Some(opening::pane_from(from).ok_or("insulr wasn't run in a pane, so name one: --opened-by PANE")?),
    };
    let opened = match (&found, target) {
        (Some((_, leaf)), _) => opened_by_pane(leaf),
        (None, Some(target)) => opened_by(target),
        (None, None) => Vec::new(),
    };
    let (used, opened): (Vec<_>, Vec<_>) = opened.into_iter().partition(|(_, leaf)| !closing.all && panes::used(leaf));
    let left: String = used
        .iter()
        .filter_map(|(_, leaf)| panes::id(leaf))
        .map(|pane| {
            format!("pane {pane} is left open, as it was typed or clicked in since it opened; --all closes it too\n")
        })
        .collect();
    if opened.is_empty() {
        if !left.is_empty() {
            return Ok(left);
        }
        let named = target.unwrap_or_default();
        let (_, leaf) = found.ok_or_else(|| not_found(named))?;
        let pane = panes::id(&leaf).map_or_else(|| named.to_string(), |id| id.to_string());
        return Ok(format!("pane {pane} opened no panes that are still open\n"));
    }
    match closing.yes {
        true => {
            // Asked before, by a command that didn't say yes.
            asking::withdraw(&closing_panes(&opened.iter().map(|(_, leaf)| leaf.clone()).collect::<Vec<_>>()));
            closing::instead(&opened.iter().map(|(_, leaf)| leaf.clone()).collect::<Vec<_>>());
            close_now_anywhere(&opened);
        }
        false => {
            let app = found.map(|(app, _)| app).or_else(|| Shared::get().last()).ok_or("Insulr has no window")?;
            asking::on_behalf(false, closing.within, reply, || app.close_opened(opened));
        }
    }
    Ok(left)
}

/// Goes to the pane `target` names, or the one `from` names.
pub fn focus(from: &From, target: Option<&str>) -> Result<(), String> {
    let (app, leaf) = manage::target(from, target)?;
    app.show_pane(&leaf);
    Ok(())
}

/// Has the connection of the pane `target` names, or of the one `from`
/// names, tried now while it's down, and one that has ended made again, as
/// Enter does; or with `stop`, not made again by itself.
pub fn reconnect(from: &From, target: Option<&str>, stop: bool) -> Result<(), String> {
    let (_, leaf) = manage::target(from, target)?;
    if crate::reconnecting::tell(&leaf, stop) {
        return Ok(());
    }
    let pane = panes::id(&leaf).unwrap_or_default();
    if connection::launch(&leaf).is_none() {
        return Err(format!("pane {pane} isn't a connection's"));
    }
    if stop {
        return Err(format!("the connection of pane {pane} isn't being made again"));
    }
    match terminal::start_again(&leaf) {
        Some(true) => Ok(()),
        Some(false) => Err(format!("the connection of pane {pane} hasn't dropped")),
        None => Err(format!("the connection of pane {pane} hasn't dropped, or waits for Enter in the pane")),
    }
}

/// What the program of the application pane `target` names, or of the
/// one `from` names, wrote to its standard output and error, the last of
/// it, whether it still runs or not.
pub fn output(from: &From, target: Option<&str>) -> Result<String, String> {
    let (_, leaf) = manage::target(from, target)?;
    crate::app::output(&leaf)
}

/// Closes the pane `target` names, or the one `from` names, with `whole`
/// the others of its stack too, asking first as closing it by hand does
/// while it runs something, unless `yes`. The program that has the pane
/// it's in closed isn't asked about. `reply` hears how the person answered,
/// who has `within` to.
pub fn close(
    from: &From,
    target: Option<&str>,
    yes: bool,
    whole: bool,
    within: Duration,
    reply: asking::Reply,
) -> Result<(), String> {
    let (app, leaf) = manage::target(from, target)?;
    let leaves = if whole { panes::closed_with(&leaf) } else { vec![leaf] };
    let asker = opening::pane_from(from).map(|(_, leaf)| leaf).filter(only_asks);
    match yes {
        true => {
            asking::withdraw(&closing_panes(&leaves));
            app.close_panes_unasked(&leaves);
        }
        false => asking::on_behalf(false, within, reply, || app.close_panes_for(asker.as_ref(), &leaves)),
    }
    Ok(())
}

/// Whether the pane `leaf`, which a command was run in, runs nothing but
/// that: the program the pane was opened for has run it, or it was typed at
/// the shell there. What else has the terminal has nothing to do with it.
fn only_asks(leaf: &gtk::Widget) -> bool {
    terminal::busy_beside(leaf).or_else(|| crate::app::busy_beside(leaf)).is_none_or(|program| program == "insulr")
}

/// Does what `insulr browser` asks, in the browser pane of the caller's
/// workspace that lets agents in: pane number `asked.pane`, else the one in
/// the caller's tab, else the only one. Only the workspace's own panes are
/// looked at, and only those the person has let agents use.
pub fn browser_from_terminal(
    from: From,
    asked: cli::Browsing,
    cwd: &Path,
    answer: opening::Answer,
) -> Result<(), String> {
    let (app, caller) = opening::pane_from(&from)
        .ok_or("insulr browser works from a terminal of Insulr's, on its workspace's browser panes")?;
    let view = panes::view_of(&caller).ok_or("that pane has gone")?;
    let roots: Vec<gtk::Widget> = match app.views.borrow().get(&view) {
        Some(v) => (0..v.tabs.n_pages()).map(|i| v.tabs.nth_page(i).child()).collect(),
        None => Vec::new(),
    };
    let own = panes::root_of(&caller);
    let leaf = match &asked.pane {
        Some(number) => {
            let n: u64 =
                number.parse().map_err(|_| format!("{number} isn't a pane's number; insulr pane list shows them"))?;
            let leaf = roots.iter().flat_map(panes::every).find(|leaf| panes::id(leaf) == Some(n));
            let leaf = leaf.ok_or_else(|| format!("there's no pane {n} in this workspace"))?;
            if !browser::is_pane(&leaf) {
                return Err(format!("pane {n} isn't one of Insulr's own browser panes"));
            }
            if !browser::lets_agents(&leaf) {
                return Err(format!(
                    "pane {n} doesn't let agents in; insulr pane request-access --pane {n} asks the person to let \
                     them"
                ));
            }
            leaf
        }
        None => {
            let allowing = |root: &gtk::Widget| -> Vec<gtk::Widget> {
                panes::every(root).into_iter().filter(browser::lets_agents).collect()
            };
            let here = own.as_ref().map(allowing).unwrap_or_default();
            let all: Vec<gtk::Widget> = roots.iter().flat_map(allowing).collect();
            match (here.as_slice(), all.as_slice()) {
                ([leaf, ..], _) | ([], [leaf]) => leaf.clone(),
                ([], []) => {
                    return Err("no browser pane in this workspace lets agents in; insulr pane request-access asks \
                                the person to let them use one"
                        .into());
                }
                ([], several) => {
                    let numbers: Vec<String> =
                        several.iter().filter_map(|leaf| panes::id(leaf).map(|n| n.to_string())).collect();
                    return Err(format!("panes {} let agents in; pick one with --pane", numbers.join(", ")));
                }
            }
        }
    };
    let page = browser::page_view(&leaf).ok_or("that browser pane shows no page")?;
    crate::browser_agents::run(page, asked.verb, cwd.to_path_buf(), answer);
    Ok(())
}

/// Whether `insulr action run` can do what `shortcut` does. Those that wait for
/// their keys to be let go of, or held down, can't: the cheatsheet,
/// resizing, the going-back switchers, and keyboard splits, stacks, new
/// tabs and new peeks, which `insulr open` does instead. Nor can those that
/// work only in a peek or a preview, which a command line never has open.
/// Restarting insulrd is `insulr daemon restart`, which needs no window.
fn runnable(shortcut: &Shortcut) -> bool {
    ![
        cheatsheet::ID,
        RESIZE,
        NEW_TAB,
        NEW_CHILD_TAB,
        NEW_SIBLING_TAB,
        NEW_PEEK,
        CHANGE_KIND,
        panes::STACK_ID,
        panes::STACK_UNDER_ID,
        PREVIEW_GO_TO,
        PEEK_MOVE_HERE,
        PEEK_CLOSE,
        SPLIT_AUTO,
        RESTART_DAEMON,
    ]
    .contains(&shortcut.id)
        && !SPLIT_IDS.iter().any(|(id, _)| *id == shortcut.id)
        && !Level::ALL.iter().any(|level| level.id() == shortcut.id)
}

/// What `insulr action list` lists: each action's name, with `N` for those
/// that take a number, its keys and what it does, or with `json` all that
/// as JSON, printed for where `stdout` goes. With `all`, the shortcuts
/// `insulr action run` can't do too.
pub fn actions(json: bool, all: bool, stdout: Stdout) -> String {
    let listed: Vec<&Shortcut> = SHORTCUTS.iter().filter(|s| all || runnable(s)).collect();
    let pane_kind = |shortcut: &Shortcut| match shortcut.run {
        Run::Pane(action) => action.split('.').next().map(String::from),
        _ => None,
    };
    let labels = |accels: &[String]| accels.iter().filter_map(|a| shortcuts::english_label(a)).collect::<Vec<_>>();
    if json {
        let listed: Vec<Value> = listed
            .iter()
            .map(|shortcut| {
                let keys = shortcuts::distinct(shortcuts::accels(shortcut));
                json!({
                    "name": shortcut.id,
                    "title": shortcut.title.english(),
                    "takes_number": shortcut.digits,
                    "pane": pane_kind(shortcut),
                    "runs": runnable(shortcut),
                    "labels": labels(&keys),
                    "keys": keys,
                    "default_keys": shortcuts::distinct(shortcuts::defaults(shortcut)),
                    "changed": shortcuts::is_changed(shortcut),
                    "left_to": shortcuts::left_to(shortcut),
                })
            })
            .collect();
        return stdout.json(&listed);
    }
    let mut table = Table::new(&["ACTION", "KEYS", "DESCRIPTION"]);
    for shortcut in listed {
        let name = if shortcut.digits { format!("{} N", shortcut.id) } else { shortcut.id.to_string() };
        let shown = labels(&shortcuts::distinct(shortcuts::accels(shortcut)));
        let mut keys = match (shown.first(), shown.last()) {
            (None, _) | (_, None) => "-".to_string(),
            (Some(first), Some(last)) if shortcut.digits => format!("{first} to {last}"),
            _ => shown.join(", "),
        };
        let mut notes = Vec::new();
        if shortcuts::is_changed(shortcut) {
            notes.push("changed".to_string());
        }
        let left = shortcuts::left_to(shortcut);
        if !left.is_empty() {
            notes.push(format!("left to {} panes", and_list(&left)));
        }
        if !notes.is_empty() {
            keys = format!("{keys} ({})", notes.join(", "));
        }
        let pane = pane_kind(shortcut).map(|kind| format!(" (in a {kind} pane)")).unwrap_or_default();
        let only = if runnable(shortcut) { "" } else { " (keys only)" };
        table.row([name, keys, format!("{}{pane}{only}", shortcut.title.english())]);
    }
    stdout.table(&table)
}

/// "a", "a and b", "a, b, and c".
pub(super) fn and_list(items: &[String]) -> String {
    match items {
        [] => String::new(),
        [one] => one.clone(),
        [first, last] => format!("{first} and {last}"),
        [rest @ .., last] => format!("{}, and {last}", rest.join(", ")),
    }
}

/// Does what the shortcut `name` does, in the window used last, with the
/// `n`th of those it picks from for one that takes a number. With `pane`,
/// in that pane's window, on it: it's the active pane there first, shown
/// in its tab, for what acts on the active pane or tab. What it asks a
/// person is answered yes with `yes`, and otherwise `reply` hears how the
/// person answered, who has `within` to (see `asking`).
pub fn run(
    name: &str,
    n: Option<usize>,
    pane: Option<&str>,
    yes: bool,
    within: Duration,
    reply: asking::Reply,
) -> Result<(), String> {
    let shortcut = shortcuts::find(name)
        .filter(|s| runnable(s))
        .ok_or_else(|| format!("there's no action {name}; insulr action list shows them"))?;
    let index = match (shortcut.digits, n) {
        (true, Some(n @ 1..=9)) => n - 1,
        (true, _) => return Err(format!("{name} takes a number from 1 to 9")),
        (false, None) => 0,
        (false, Some(_)) => return Err(format!("{name} takes no number")),
    };
    let (app, leaf) = match pane {
        Some(pane) => {
            let (app, leaf) = find(pane).ok_or_else(|| not_found(pane))?;
            if !matches!(shortcut.run, Run::Pane(_)) {
                app.make_active(&leaf);
            }
            (app, Some(leaf))
        }
        None => (Shared::get().last().ok_or("Insulr has no window")?, None),
    };
    // Moving a pane from the keyboard waits for its keys to be let go of;
    // from a command line it swaps the pane, as a tap of the keys does.
    if let Some((_, dir)) = MOVE_IDS.iter().find(|(id, _)| *id == name) {
        return if app.swap_pane(*dir) { Ok(()) } else { Err(format!("{name} does nothing here now")) };
    }
    let done = asking::on_behalf(yes, within, reply, || -> Result<bool, String> {
        Ok(match shortcut.run {
            Run::Window(f) => f(&app, index),
            Run::Action(action) => app.activate(action),
            Run::Pane(action) => {
                let leaf = leaf.or_else(|| app.active_leaf()).ok_or("there's no pane to do it in")?;
                let target = shortcut.digits.then(|| (index as i32).to_variant());
                leaf.activate_action(action, target.as_ref()).is_ok()
            }
        })
    })?;
    if done { Ok(()) } else { Err(format!("{name} does nothing here now")) }
}
