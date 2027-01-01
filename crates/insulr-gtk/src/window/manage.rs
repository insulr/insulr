//! What `insulr` asks of the windows beyond opening and reading panes (see
//! `cli`): listing the tabs and windows, opening a pane of any kind
//! anywhere, renaming, coloring and moving panes and tabs, showing a
//! workspace or a profile, pasting files into a terminal, and reading and
//! changing the preferences. Each does what the window's own menus and
//! dialogs do, by the same functions.

use insulr_core::printed::{Stdout, Table};
use serde_json::{Value, json};

use super::*;
use crate::dropped;
use crate::i18n::Said;

/// The pane `pane` names, by its terminal's id or its number, else the one
/// `from` names, else the active pane of the window used last, and the
/// window it's in.
pub(super) fn target(from: &From, pane: Option<&str>) -> Result<(Rc<App>, gtk::Widget), String> {
    if let Some(pane) = pane {
        let found = control::find(pane).ok_or_else(|| control::not_found(pane))?;
        panes::named_by_opener(&found.1);
        return Ok(found);
    }
    if let Some(found) = opening::pane_from(from) {
        return Ok(found);
    }
    let app = Shared::get().last().ok_or("Insulr has no window")?;
    let leaf = app.active_leaf().ok_or("there's no pane here; name one with --pane")?;
    Ok((app, leaf))
}

/// The tab the pane at `leaf` is in.
pub(super) fn page_of(leaf: &gtk::Widget) -> Result<adw::TabPage, String> {
    panes::root_of(leaf)
        .and_then(|root| page_of_root(&root))
        .map(|(_, page)| page)
        .ok_or("that pane is in no tab".into())
}

/// What a view is called in a listing: its workspace's key, or `None`
/// for a Host view.
pub(super) fn workspace_of(view: &str) -> Option<&str> {
    (!is_host(view)).then_some(view)
}

/// Every tab of every window, as `insulr tab list --json` has them: the
/// window used last first, then its views in the sidebar's order.
pub fn tabs() -> Vec<Value> {
    let mut all = Vec::new();
    for app in Shared::get().windows() {
        for view in control::views_of(&app) {
            let (tabs, pages): (adw::TabView, Vec<adw::TabPage>) = match app.views.borrow().get(&view) {
                Some(v) => (v.tabs.clone(), (0..v.tabs.n_pages()).map(|i| v.tabs.nth_page(i)).collect()),
                None => continue,
            };
            for (t, page) in pages.iter().enumerate() {
                let root = page.child();
                let panes: Vec<u64> = numbered(&root).iter().filter_map(|(_, leaf)| panes::id(leaf)).collect();
                let arranged = arranged_as(&root);
                all.push(json!({
                    "window": app.id,
                    "workspace": workspace_of(&view),
                    "profile": app.view_profile(&view),
                    "tab": t + 1,
                    "id": crate::events::tab_number(&root),
                    "title": tabtitle::of(page).english,
                    "name": tab_name(page),
                    "color": panes::tab_color(&root),
                    "maximized": root.has_css_class(panes::MAXIMIZED),
                    "arrangement": arranged["arrangement"],
                    "main": arranged["main"],
                    "main_share": arranged["share"],
                    "mains": arranged["mains"],
                    "grid_columns": arranged["grid_columns"],
                    "scroll_columns": arranged["scroll_columns"],
                    "panes": panes,
                    "active": active_of(&root).and_then(|leaf| panes::id(&leaf)),
                    "selected": tabs.selected_page().as_ref() == Some(page),
                    "visible": root.is_mapped(),
                }));
            }
        }
    }
    all
}

/// `insulr tab list` without `--json`, printed for where `stdout` goes.
pub fn tabs_text(stdout: Stdout) -> String {
    listed_tabs_text(&tabs(), stdout)
}

/// `listed` as `insulr tab list` prints it.
pub fn listed_tabs_text(listed: &[Value], stdout: Stdout) -> String {
    let mut table = Table::new(&["WINDOW", "WORKSPACE", "TAB", "PANES", "TITLE"]);
    for tab in listed {
        let panes: Vec<String> = tab["panes"].as_array().into_iter().flatten().map(|p| p.to_string()).collect();
        table.row([
            tab["window"].to_string(),
            tab["workspace"].as_str().unwrap_or("Host").to_string(),
            tab["tab"].to_string(),
            panes.join(","),
            tab["title"].as_str().unwrap_or_default().to_string(),
        ]);
    }
    stdout.table(&table)
}

/// Every window, the one used last first, as `insulr window list --json` has
/// them.
pub fn windows() -> Vec<Value> {
    Shared::get()
        .windows()
        .iter()
        .map(|app| {
            let view = app.current_view();
            let tabs = view.as_ref().and_then(|v| app.views.borrow().get(v).map(|v| v.tabs.n_pages())).unwrap_or(0);
            json!({
                "window": app.id,
                "profile": app.profile_id(),
                "workspace": view.as_deref().and_then(workspace_of),
                "tabs": tabs,
                "active": app.window.is_active(),
                "width": app.window.width(),
                "height": app.window.height(),
            })
        })
        .collect()
}

/// `insulr window list` without `--json`, printed for where `stdout` goes.
pub fn windows_text(stdout: Stdout) -> String {
    let mut table = Table::new(&["WINDOW", "PROFILE", "WORKSPACE", "TABS"]);
    for window in windows() {
        table.row([
            window["window"].to_string(),
            window["profile"].as_str().unwrap_or_default().to_string(),
            window["workspace"].as_str().unwrap_or("Host").to_string(),
            window["tabs"].to_string(),
        ]);
    }
    stdout.table(&table)
}

/// `insulr pane rename` and `insulr tab rename`: names the pane, or its tab, as their rename boxes do.
pub fn rename(from: &From, naming: cli::Naming) -> Result<(), String> {
    let (app, leaf) = target(from, naming.pane.as_deref())?;
    let name = naming.value.as_deref().unwrap_or_default();
    if naming.tab {
        app.rename_tab(&page_of(&leaf)?, name);
    } else {
        panes::set_name(&leaf, Some(name), &app.host());
    }
    Ok(())
}

/// `insulr pane label`: gives the pane the labels `set`, in place of any
/// with their keys, and takes those keyed `remove` away. It gives what to
/// print: with neither, the pane's labels, one `KEY=VALUE` a line.
pub fn label(
    from: &From,
    pane: Option<&str>,
    set: insulr_core::windows::Labels,
    remove: Vec<String>,
) -> Result<String, String> {
    let (_, leaf) = target(from, pane)?;
    let mut labels = panes::labels(&leaf);
    if set.is_empty() && remove.is_empty() {
        return Ok(labels.iter().map(|(key, value)| format!("{key}={value}\n")).collect());
    }
    // What a program on another machine sends is read as typed here.
    for (key, value) in &set {
        insulr_core::windows::label(&format!("{key}={value}"))?;
    }
    for key in &remove {
        labels.remove(key);
    }
    labels.extend(set);
    if labels.len() > insulr_core::windows::MOST_LABELS {
        return Err(format!("a pane has at most {} labels", insulr_core::windows::MOST_LABELS));
    }
    panes::set_labels(&leaf, labels);
    Ok(String::new())
}

/// `insulr pane color` and `insulr tab color`: give the pane, or its tab, one of the accent colors,
/// or a color of its own as `#rrggbb`, or none.
pub fn color(from: &From, naming: cli::Naming) -> Result<(), String> {
    let (app, leaf) = target(from, naming.pane.as_deref())?;
    let color = naming.value.filter(|c| !c.is_empty());
    if let Some(color) = &color
        && !crate::profiles::COLORS.iter().any(|(name, ..)| name == color)
        && !(color.starts_with('#') && gdk::RGBA::parse(color.as_str()).is_ok())
    {
        let names: Vec<&str> = crate::profiles::COLORS.iter().map(|(name, ..)| *name).collect();
        return Err(format!("{color} isn't a color: give {}, or #rrggbb", names.join(", ")));
    }
    if naming.tab {
        app.color_tab(&page_of(&leaf)?, color.as_deref());
    } else if leaf.activate_action("pane.color", Some(&color.unwrap_or_default().to_variant())).is_err() {
        return Err("that pane can't have a color".into());
    }
    Ok(())
}

/// `insulr pane move` and `insulr tab move`: move the pane, its stack or its tab, as dragging it does.
pub fn move_pane(from: &From, moving: cli::Moving) -> Result<(), String> {
    let (app, leaf) = target(from, moving.pane.as_deref())?;
    if moving.tab {
        let page = page_of(&leaf)?;
        let to = match moving.to {
            cli::MoveTo::Window(Some(n)) => Some(
                Shared::get()
                    .windows()
                    .into_iter()
                    .find(|w| w.id == n)
                    .ok_or_else(|| format!("there's no window {n}; insulr window list shows them"))?,
            ),
            _ => None,
        };
        if to.as_ref().is_some_and(|to| Rc::ptr_eq(to, &app)) {
            return Err("the tab is in that window already".into());
        }
        app.send_tab(&page, to);
        return Ok(());
    }
    let whole = moving.whole;
    let other = |pane: &str| -> Result<gtk::Widget, String> {
        let (_, other) = control::find(pane).ok_or_else(|| control::not_found(pane))?;
        if other == leaf {
            return Err("a pane can't move beside itself".into());
        }
        if panes::view_of(&other) != panes::view_of(&leaf) {
            return Err("a pane moves only among its own workspace's panes, as it runs there".into());
        }
        Ok(other)
    };
    let moved = match moving.to {
        cli::MoveTo::Tab(None) => app.move_to_tab_with(&leaf, None, whole),
        cli::MoveTo::Tab(Some(pane)) => {
            let page = page_of(&other(&pane)?)?;
            if page_of(&leaf)? == page {
                return Err("it's in that tab already".into());
            }
            app.move_to_tab_with(&leaf, Some(&page), whole)
        }
        cli::MoveTo::Window(_) => app.to_new_window(&leaf, whole),
        cli::MoveTo::Beside(dir, pane) => {
            app.drop_pane(&leaf, &other(&pane)?, Zone::Edge(dir), whole);
            true
        }
        cli::MoveTo::Stack(pane) => {
            app.drop_pane(&leaf, &other(&pane)?, Zone::Stack, whole);
            true
        }
        cli::MoveTo::Swap(pane) => {
            app.drop_pane(&leaf, &other(&pane)?, Zone::Center, whole);
            true
        }
    };
    if moved { Ok(()) } else { Err("it can't move there".into()) }
}

/// What `insulr tab list` and `insulr tab arrange` say of how the tab whose
/// root is `root` arranges its panes: which arrangement, and with a main
/// pane, its side, its share of the tab in percent, and how many are main,
/// or in a grid, how many columns it was given (0 for as many as rows).
fn arranged_as(root: &gtk::Widget) -> Value {
    let how = panes::arranged(root);
    let main = how.arrangement.has_main();
    let grid = how.arrangement == crate::settings::Arrangement::Grid;
    let scrolls = how.arrangement == crate::settings::Arrangement::Scroll;
    json!({
        "arrangement": how.arrangement.name(),
        "main": main.then(|| how.side.name()),
        "share": main.then(|| (how.share * 100.0).round() as u32),
        "mains": main.then_some(how.mains),
        "grid_columns": grid.then_some(how.columns),
        "scroll_columns": scrolls.then(|| panes::scroll_columns(root).unwrap_or(0)),
    })
}

/// `insulr tab arrange`: arranges the panes of the pane's tab, as its menu
/// does, or with nothing to change says how they're arranged.
pub fn arrange(from: &From, arranging: cli::Arranging) -> Result<String, String> {
    use crate::settings::{Arrangement, MainSide};
    let (_, leaf) = target(from, arranging.pane.as_deref())?;
    let root = page_of(&leaf)?.child();
    let now = panes::arranged(&root);
    let cli::Arranging { name, main, share, mains, columns, .. } = arranging;
    if name.is_none() && main.is_none() && share.is_none() && mains.is_none() && columns.is_none() {
        let said = arranged_as(&root);
        let mut words = vec![said["arrangement"].as_str().unwrap_or_default().replace('_', "-")];
        if let Some(side) = said["main"].as_str() {
            words.push(format!("main {side}, {}%, {} main", said["share"], said["mains"]));
        }
        match said["grid_columns"].as_u64() {
            Some(0) => words.push("columns as many as rows".into()),
            Some(n) => words.push(format!("{n} columns")),
            None => {}
        }
        match said["scroll_columns"].as_u64() {
            Some(0) => words.push("as many columns across as the window has".into()),
            Some(n) => words.push(format!("{n} columns across")),
            None => {}
        }
        return Ok(format!("{}\n", words.join(": ")));
    }
    let arrangement = match &name {
        Some(name) => Arrangement::named(name).ok_or_else(|| {
            let names: Vec<String> = Arrangement::ALL.iter().map(|a| a.name().replace('_', "-")).collect();
            format!("{name} isn't an arrangement: give {}", names.join(", "))
        })?,
        None => now.arrangement,
    };
    if !arrangement.has_main() && (main.is_some() || share.is_some() || mains.is_some()) {
        return Err("--main, --share, and --mains are for a tab arranged as main-stack or deck".into());
    }
    let scrolls = arrangement == Arrangement::Scroll;
    if !scrolls && arrangement != Arrangement::Grid && columns.is_some() {
        return Err("--columns is for a tab arranged as grid or scroll".into());
    }
    let most = crate::strip::MOST_COLUMNS as usize;
    if scrolls && let Some(columns) = columns.filter(|columns| *columns > most) {
        return Err(format!("{columns} columns don't fit across a tab: give from 1 to {most}, or 0 for the window's"));
    }
    let side = match &main {
        Some(side) => {
            MainSide::named(side).ok_or_else(|| format!("{side} isn't a side: give left, top, right, or bottom"))?
        }
        None => now.side,
    };
    let how = panes::Arranged {
        arrangement,
        side,
        share: share.map_or(now.share, |percent| f64::from(percent) / 100.0),
        mains: mains.unwrap_or(now.mains),
        columns: columns.filter(|_| !scrolls).unwrap_or(now.columns),
    };
    // The focus stays where it is: with the pane that had it, or wherever
    // else in the window someone is typing.
    panes::arrange_tab(&root, how);
    if scrolls && let Some(columns) = columns {
        panes::set_scroll_columns(&root, Some(columns as u32).filter(|columns| *columns > 0));
    }
    Ok(String::new())
}

/// The kinds `insulr open` takes besides pane types.
const KINDS: [&str; 7] = ["terminal", "local", "browser", "viewer", "editor", "app", "connection"];

/// `insulr open`: a pane of any kind, beside the pane it's run from or
/// `--pane`, or where `open.place` says. `shown` gets the new pane, once a
/// connection named has been found, and a terminal once insulrd has it,
/// and then `answer` answers.
pub fn open_pane(
    application: &adw::Application,
    from: &From,
    open: cli::OpenPane,
    cwd: &Path,
    shown: opening::Shown,
    answer: opening::Answer,
) -> Result<(), String> {
    let shared = Shared::get();
    let dir = match &open.dir {
        Some(dir) => {
            let dir = cwd.join(dir);
            if !dir.is_dir() {
                return Err(format!("there's no directory {}", dir.display()));
            }
            dir
        }
        None => cwd.to_path_buf(),
    };
    let workspace = match &open.workspace {
        Some(workspace) => Some(shared.workspace_key(workspace)?),
        None => None,
    };
    let (app, anchor) = match &open.pane {
        Some(pane) => {
            let (app, leaf) = control::find(pane).ok_or_else(|| control::not_found(pane))?;
            (app, Some(leaf))
        }
        None => match opening::pane_from(from) {
            Some((app, leaf)) => (app, Some(leaf)),
            None => {
                let app = opening::last_window(application)?;
                let active = app.active_leaf();
                (app, active)
            }
        },
    };
    let view = workspace
        .or_else(|| anchor.as_ref().and_then(panes::view_of))
        .or_else(|| app.current_view())
        .unwrap_or_else(|| host_key(&app.profile_id()));
    // Asked from outside the workspace, it starts where the workspace's
    // panes do, and otherwise where it was asked from.
    let from_outside =
        open.workspace.is_some() && anchor.as_ref().and_then(panes::view_of).as_deref() != Some(view.as_str());
    let dir = (open.dir.is_some() || !from_outside).then_some(dir);
    ensure_view_for(&app, &view, open.place);
    // A pane goes beside one of its own workspace's.
    let anchor = anchor.filter(|leaf| panes::view_of(leaf).as_deref() == Some(view.as_str()));
    let kind = open.kind.clone();
    match (kind.as_str(), open.arg.as_deref()) {
        ("type", Some(name)) if app.pane_type(&view, name).is_none() => {
            return Err(format!("there's no pane type {name}: a profile's Apps page in Preferences lists them"));
        }
        ("type", _) => {}
        (kind, _) if !KINDS.contains(&kind) => {
            return Err(format!("there's no kind of pane {kind}: give {}", KINDS.join(", ")));
        }
        _ => {}
    }
    let made = Made {
        application: application.clone(),
        view,
        kind,
        arg: open.arg.clone(),
        dir: dir.and_then(|dir| dir.to_str().map(String::from)),
        cwd: cwd.to_path_buf(),
        title: open.title.clone(),
        place: open.place,
    };
    if let (Some(name), "connection") = (open.arg.clone(), open.kind.as_str()) {
        let keep = open.keep;
        let profile = app.view_profile_of(&made.view).id.clone();
        let place = insulr_core::connections::Place {
            workspace: workspace_of(&made.view).map(String::from),
            dir: made.dir.clone(),
        };
        // Put in place once the connection is found, as it would be now.
        let opening = panes::opening();
        glib::spawn_future_local(async move {
            let opened = match connection_named(profile, place, name).await {
                Ok(launch) => panes::opening_as(opening, || {
                    let (app, anchor) = opening::still_there(&made.application, app, anchor)?;
                    ensure_view_for(&app, &made.view, made.place);
                    let launch = insulr_core::connections::Launch { keep: keep.unwrap_or(launch.keep), ..launch };
                    made.open(&app, anchor.as_ref(), Some(launch))
                }),
                Err(e) => Err(e),
            };
            answer(opened.map(|leaf| shown(&leaf)).map(|()| String::new()));
        });
        return Ok(());
    }
    let leaf = made.open(&app, anchor.as_ref(), None)?;
    match matches!(open.kind.as_str(), "terminal" | "local") {
        true => super::once_kept(&leaf.clone(), move |kept| answer(kept.map(|_| shown(&leaf)).map(|()| String::new()))),
        false => {
            shown(&leaf);
            answer(Ok(String::new()));
        }
    }
    Ok(())
}

/// Has `app` have the view `view` for a pane that goes at `place`. A pane
/// in a tab of its own has no shell beside it in a workspace that wasn't
/// open, which a peek needs to be over. A new window makes its own.
fn ensure_view_for(app: &Rc<App>, view: &str, place: Option<cli::PanePlace>) {
    match place {
        Some(cli::PanePlace::Peek) => app.ensure_view(view),
        Some(cli::PanePlace::Open(cli::Place::Window)) => {}
        _ => app.ensure_view_for_tab(view),
    }
}

/// A pane `insulr open` makes, and where.
struct Made {
    application: adw::Application,
    view: String,
    kind: String,
    arg: Option<String>,
    dir: Option<String>,
    cwd: PathBuf,
    title: Option<String>,
    place: Option<cli::PanePlace>,
}

impl Made {
    /// Makes the pane and puts it in place, beside `anchor` when it's
    /// given and the place is beside it: in a split, to its right unless
    /// asked otherwise, or stacked on it. Gives it.
    fn open(
        &self,
        app: &Rc<App>,
        anchor: Option<&gtk::Widget>,
        launch: Option<connection::Launch>,
    ) -> Result<gtk::Widget, String> {
        let view = &self.view;
        let leaf = match self.place {
            Some(cli::PanePlace::Peek) => {
                app.ensure_view(view);
                app.select(view);
                let leaf = self.make(app, launch)?;
                app.peek_new(&leaf, anchor, view);
                app.window.present();
                leaf
            }
            Some(cli::PanePlace::Open(cli::Place::Window)) => {
                let new = App::new(&self.application, &app.profile_id(), app.layout_for(&app.profile_id()));
                if !new.views.borrow().contains_key(view) {
                    new.make_view(view);
                }
                let leaf = self.make(&new, launch)?;
                new.add_tab(view, &leaf);
                new.present_new(view);
                leaf
            }
            place => {
                let leaf = self.make(app, launch)?;
                match (place, anchor) {
                    (None, Some(anchor)) => panes::split(anchor, &leaf, Direction::Right),
                    (Some(cli::PanePlace::Open(cli::Place::Split(dir))), Some(anchor)) => {
                        panes::split(anchor, &leaf, dir);
                    }
                    (Some(cli::PanePlace::Open(cli::Place::SplitAuto)), Some(anchor)) => {
                        panes::split(anchor, &leaf, panes::longer_side(anchor));
                    }
                    (Some(cli::PanePlace::Stack), Some(anchor)) => panes::stack(anchor, &leaf),
                    (Some(place @ (cli::PanePlace::Child | cli::PanePlace::Sibling)), Some(anchor)) => {
                        let page = page_of(anchor)?;
                        let at = {
                            let views = app.views.borrow();
                            let tree = &views.get(view).ok_or("that workspace isn't open here")?.tree;
                            if place == cli::PanePlace::Child { tree.child_of(&page) } else { tree.sibling_of(&page) }
                        };
                        app.add_tab_at(view, &leaf, at);
                    }
                    _ => {
                        app.add_tab(view, &leaf);
                        if !panes::keeps_focus() {
                            app.select(view);
                        }
                    }
                }
                app.show_pane(&leaf);
                leaf
            }
        };
        if let Some(title) = &self.title {
            panes::set_name(&leaf, Some(title), &app.host());
        }
        panes::id(&leaf).map(|_| leaf).ok_or("the pane went as it opened".into())
    }

    /// The pane, made in `app`'s windows.
    fn make(&self, app: &Rc<App>, launch: Option<connection::Launch>) -> Result<gtk::Widget, String> {
        let leaf = self.make_bare(app, launch)?;
        // Before it's put in place, where it's shown and told of.
        panes::mark_opened(&leaf);
        Ok(leaf)
    }

    /// `make`, but for saying which terminal opened it.
    fn make_bare(&self, app: &Rc<App>, launch: Option<connection::Launch>) -> Result<gtk::Widget, String> {
        let (view, dir, arg) = (&self.view, self.dir.clone(), self.arg.as_deref());
        Ok(match self.kind.as_str() {
            "terminal" => app.new_terminal(view, dir),
            "local" => app.local_terminal(view, dir),
            "app" => app.new_pane(view, Kind::App, None),
            "browser" => {
                let url = match arg {
                    Some(target) => {
                        let settings = app.view_profile_of(view).settings.clone();
                        let settings = settings.borrow();
                        let search = settings.search_engine.template(&settings.custom_search);
                        Some(browser::address(target, &self.cwd, &search)?)
                    }
                    None => None,
                };
                app.new_pane(view, Kind::Browser, url.as_deref())
            }
            "viewer" => {
                let path = arg.map(|file| self.cwd.join(file));
                if let Some(path) = path.as_ref().filter(|p| !p.exists()) {
                    return Err(format!("there's nothing at {}", path.display()));
                }
                app.new_viewer(view, dir, path.as_deref())
            }
            "editor" => {
                let (file, line) = match arg {
                    Some(file) => {
                        let (file, line) = cli::file_and_line(file, |f| self.cwd.join(f).exists());
                        (Some(self.cwd.join(file)), line)
                    }
                    None => (None, None),
                };
                app.new_editor(view, dir, file.as_deref(), line)
            }
            "connection" => {
                let connect = launch.is_some();
                app.new_connection(view, dir, launch, connect)
            }
            "type" => match arg.and_then(|name| app.pane_type(view, name)) {
                Some(typed) => app.typed_pane(view, &typed, dir),
                None => return Err(format!("there's no pane type {}", arg.unwrap_or_default())),
            },
            other => return Err(format!("there's no kind of pane {other}")),
        })
    }
}

/// The connection called `name`, or whose command is `name`: one saved in
/// `profile` or used lately, else one a source lists, its commands run
/// where `place` is.
pub(super) async fn connection_named(
    profile: String,
    place: insulr_core::connections::Place,
    name: String,
) -> Result<connection::Launch, String> {
    if let Some(launch) = connection::named(&profile, place.workspace.as_deref(), &name) {
        return Ok(launch);
    }
    let sources = insulr_core::connections::File::load(&profile).unwrap_or_default().sources();
    let ctl = terminal::insulr_path();
    let wanted = name.clone();
    let listed = gio::spawn_blocking(move || {
        sources.iter().filter(|source| source.enabled).find_map(|source| {
            match insulr_core::connections::list(source, &place, &ctl, source.list_timeout()) {
                insulr_core::connections::Listing::Items(items, _) => {
                    let mut launches: Vec<_> = items.iter().map(|item| item.launch()).collect();
                    let at = launches.iter().position(|l| l.name == wanted);
                    let at = at.or_else(|| launches.iter().position(|l| l.shown() == wanted));
                    at.map(|at| launches.swap_remove(at))
                }
                _ => None,
            }
        })
    })
    .await
    .ok()
    .flatten();
    listed.ok_or_else(|| format!("there's no connection called {name}; insulr connection list shows them"))
}

/// `insulr pane change-to`: changes the pane to another kind, as Change To does,
/// back to the pane it was changed from when there's one.
pub fn change_kind(from: &From, pane: Option<&str>, kind: &str) -> Result<(), String> {
    let (app, leaf) = target(from, pane)?;
    let to = app
        .new_pane_named(kind)
        .or_else(|| app.pane_type(&panes::view_of(&leaf)?, kind).map(NewPane::Typed))
        .ok_or_else(|| format!("there's no kind of pane {kind}: give {}, or a pane type's name", KINDS.join(", ")))?;
    if app.switch_kind(&leaf, &to) { Ok(()) } else { Err(format!("that pane is a {kind} already")) }
}

/// `insulr pane resize`: moves the divider on `side` of the pane `steps`
/// times, as the arrows do while resizing from the keyboard, or in a tab
/// that scrolls sideways, widens or narrows its column.
pub fn resize(from: &From, pane: Option<&str>, side: Direction, steps: u32) -> Result<(), String> {
    let (_, leaf) = target(from, pane)?;
    if panes::is_maximized(&leaf) {
        return Err("that pane is maximized".into());
    }
    for _ in 0..steps.max(1) {
        if panes::nudge_column(&leaf, side) {
            continue;
        }
        let paned = panes::divider_toward(&leaf, side)
            .ok_or_else(|| format!("that pane has no divider on its {} side", side.name()))?;
        panes::nudge(&paned, side);
    }
    Ok(())
}

/// `insulr workspace show`: shows a workspace, `host` for the Host view, or a
/// profile, in the window used last.
pub fn show(application: &adw::Application, view: Option<String>, profile: Option<String>) -> Result<(), String> {
    let app = opening::last_window(application)?;
    let profile = match profile {
        Some(asked) => {
            let status = app.status.borrow();
            let found = status
                .profiles
                .iter()
                .find(|p| p.id == asked)
                .or_else(|| status.profiles.iter().find(|p| p.name.eq_ignore_ascii_case(&asked)));
            Some(
                found
                    .map(|p| p.id.clone())
                    .ok_or_else(|| format!("there's no profile {asked}; insulr profile list shows them"))?,
            )
        }
        None => None,
    };
    match view {
        Some(view) if view.eq_ignore_ascii_case("host") => {
            app.select(&host_key(profile.as_deref().unwrap_or(&app.profile_id())));
        }
        Some(view) => {
            let shared = Shared::get();
            let key = match &profile {
                Some(profile) => {
                    let key = Workspace::key(profile, Workspace::short(&view));
                    let key = shared
                        .key_of(&key)
                        .or_else(|| shared.key_of(&view).filter(|k| app.view_profile(k).as_deref() == Some(profile)));
                    shared.workspace_key(&key.ok_or_else(|| format!("there's no workspace called {view}"))?)?
                }
                None => shared.workspace_key(&view)?,
            };
            app.select(&key);
        }
        None => app.set_profile(profile.as_deref().unwrap_or(DEFAULT_PROFILE), None),
    }
    app.leave_over();
    app.window.present();
    Ok(())
}

/// `insulr workspace archive` and `unarchive`: archives `workspace`, or
/// with `archived` false puts it back, without showing it.
pub fn archive(application: &adw::Application, workspace: &str, archived: bool) -> Result<(), String> {
    let app = opening::last_window(application)?;
    let key = Shared::get().workspace_key(workspace)?;
    app.set_archived(&key, archived).map_err(Said::english)
}

/// `insulr daemon restart` without the service, as Restart insulrd in the
/// main menu does: it asks the person first.
pub fn restart_daemon(application: &adw::Application) -> Result<(), String> {
    opening::last_window(application)?.restart_daemon();
    Ok(())
}

/// Refuses what a command run in view `here` types in a terminal of view
/// `there` when that's another workspace, as insulrd does with what goes
/// through it.
fn types_in_its_own(here: Option<String>, there: Option<String>) -> Result<(), String> {
    let (here, there) = (here.as_deref().and_then(workspace_of), there.as_deref().and_then(workspace_of));
    let named = |workspace: Option<&str>| workspace.map_or("the Host view".into(), |w| format!("workspace {w}"));
    if here == there {
        return Ok(());
    }
    Err(format!("that pane is in {}, and this runs in {}: it types only in its own", named(there), named(here)))
}

/// `insulr terminal paste`: pastes `files` into a terminal pane as their paths, as
/// dropping them on it does, copied first to where its program is.
/// `answer` hears once they're pasted, or what went wrong.
pub fn paste(
    from: &From,
    pane: Option<&str>,
    files: Vec<String>,
    cwd: &Path,
    answer: opening::Answer,
) -> Result<(), String> {
    let (_, leaf) = target(from, pane)?;
    if let Some((_, caller)) = opening::pane_from(from) {
        types_in_its_own(panes::view_of(&caller), panes::view_of(&leaf))?;
    }
    let term = panes::find::<vte::Terminal>(&leaf).ok_or("that pane isn't a terminal")?;
    let (place, _) = terminal::place_of(&term).ok_or("that pane isn't a terminal")?;
    let mut items = Vec::with_capacity(files.len());
    for file in files {
        let path = cwd.join(&file);
        if !path.exists() {
            return Err(format!("there's nothing at {}", path.display()));
        }
        items.push(dropped::Item::File(path));
    }
    glib::spawn_future_local(async move {
        answer(dropped::paste_paths(&term, place, items).await.map(|_| String::new()).map_err(Said::english));
    });
    Ok(())
}

/// `insulr preferences`: shows, reads or changes the preferences of a
/// profile, or with `app` those every profile shares, and has what
/// changed take effect.
pub fn settings(application: &adw::Application, asked: cli::SettingsAsk) -> Result<String, String> {
    super::access::refuse_person_only(&asked.verb)?;
    let app = opening::last_window(application)?;
    if let cli::SettingsVerb::Keys(set) = &asked.verb {
        return keys(&app, set.as_deref());
    }
    if let cli::SettingsVerb::Get(key) | cli::SettingsVerb::Set(key, _) | cli::SettingsVerb::Reset(key) = &asked.verb
        && let Some(elsewhere) = elsewhere(key, asked.app)
    {
        return Err(elsewhere);
    }
    if asked.app {
        return app_settings(&app, asked.verb).map_err(Said::english);
    }
    let id = match &asked.profile {
        Some(asked) => {
            let status = app.status.borrow();
            let found = status
                .profiles
                .iter()
                .find(|p| p.id == *asked)
                .or_else(|| status.profiles.iter().find(|p| p.name.eq_ignore_ascii_case(asked)));
            found
                .map(|p| p.id.clone())
                .ok_or_else(|| format!("there's no profile {asked}; insulr profile list shows them"))?
        }
        None => app.profile_id(),
    };
    profile_settings(&app, &id, asked.verb).map_err(Said::english)
}

/// `insulr preferences keys`: the set of keys the shortcuts have, or with
/// `set` named, gives them that set.
fn keys(app: &Rc<App>, set: Option<&str>) -> Result<String, String> {
    use super::presets::{self, KeyPreset};
    let Some(name) = set else {
        return Ok(format!("{}\n", presets::current().map_or("custom", |p| p.name())));
    };
    let preset = KeyPreset::ALL
        .iter()
        .find(|p| p.name() == name)
        .ok_or_else(|| format!("there's no set of keys {name}: it's full, compact, or prefix"))?;
    let changed = app.set_key_preset(*preset);
    Ok(changed
        .iter()
        .map(|c| match c.after.is_empty() {
            true => format!("{} lost {}\n", c.id, c.before),
            false => format!("{} went from {} to {}\n", c.id, c.before, c.after),
        })
        .collect())
}

/// `insulr preferences` of profile `id`.
pub(super) fn profile_settings(app: &Rc<App>, id: &str, verb: cli::SettingsVerb) -> Result<String, Said> {
    let profile = app.profile(id);
    let current = profile_values(&profile)?;
    let changed =
        match change(&current, &verb, &serde_json::to_value(crate::settings::Settings::default()).unwrap_or_default())?
        {
            Changed::Said(said) => return Ok(said),
            Changed::To(value) => value,
        };
    let mut new: crate::settings::Settings =
        serde_json::from_value(changed.clone()).map_err(|e| format!("that isn't a value it takes: {e}"))?;
    kept(&serde_json::to_value(&new).map_err(|e| e.to_string())?, &verb, &changed)?;
    named(&new, &verb)?;
    new.profile = profile.settings.borrow().profile.clone();
    // Saved first: what can't be saved isn't changed either.
    new.save_or_say_why()?;
    *profile.settings.borrow_mut() = new;
    app.profile_settings_changed(id);
    Ok(String::new())
}

/// A profile's preferences, by the keys `insulr preferences` takes.
pub(super) fn profile_values(profile: &crate::profiles::Profile) -> Result<Value, String> {
    serde_json::to_value(&*profile.settings.borrow()).map_err(|e| e.to_string())
}

/// The keys of `gui.toml` that every profile shares, which `--app` reads
/// and changes; the rest are what the last window left: its profile and
/// size.
pub(super) const APP_KEYS: [&str; 17] = [
    "profile_order",
    "pass_shortcuts",
    "shortcuts",
    "shortcuts_left",
    "prefix_keys",
    "peek_escape",
    "peek_width",
    "peek_height",
    "shell_search",
    "icon_count",
    "tray_icon",
    "show_hide_key",
    "toured",
    "notes_shown",
    "ask_before_quit",
    "ask_before_palette_changes",
    "usage_seconds",
];

/// `insulr preferences --app`.
pub(super) fn app_settings(app: &Rc<App>, verb: cli::SettingsVerb) -> Result<String, Said> {
    let shared = app.shared.clone();
    let only_shared = |value: Value| -> Value {
        match value {
            Value::Object(map) => {
                Value::Object(map.into_iter().filter(|(k, _)| APP_KEYS.contains(&k.as_str())).collect())
            }
            other => other,
        }
    };
    let current = only_shared(serde_json::to_value(&*shared.settings.borrow()).map_err(|e| e.to_string())?);
    let defaults = only_shared(serde_json::to_value(crate::settings::WindowSettings::default()).unwrap_or_default());
    if let cli::SettingsVerb::Set(key, _) | cli::SettingsVerb::Reset(key) = &verb
        && !APP_KEYS.contains(&key.split('.').next().unwrap_or_default())
    {
        return Err(no_key(key).into());
    }
    let changed = match change(&current, &verb, &defaults)? {
        Changed::Said(said) => return Ok(said),
        Changed::To(value) => value,
    };
    let order = shared.settings.borrow().profile_order.clone();
    let result = {
        let mut settings = shared.settings.borrow_mut();
        let mut whole = serde_json::to_value(&*settings).map_err(|e| e.to_string())?;
        if let (Value::Object(whole), Value::Object(changed)) = (&mut whole, changed) {
            whole.extend(changed);
        }
        let new: crate::settings::WindowSettings =
            serde_json::from_value(whole.clone()).map_err(|e| format!("that isn't a value it takes: {e}"))?;
        kept(&serde_json::to_value(&new).map_err(|e| e.to_string())?, &verb, &whole)?;
        // Saved first: what can't be saved isn't changed either.
        new.save_or_say_why().map(|()| {
            *settings = new;
            shortcuts::set_chosen(&settings.shortcuts);
            shortcuts::set_left(&settings.shortcuts_left);
            shortcuts::set_after_prefix(&settings.prefix_keys);
        })
    };
    result?;
    let every = shared.settings.borrow().usage_seconds;
    shared.set_usage_seconds(every);
    for app in shared.windows() {
        app.fill_shortcuts();
        app.show_pass_shortcuts();
        app.apply_sidebar();
        app.update_profile_menu();
    }
    if shared.settings.borrow().profile_order != order {
        shared.reorder_profiles();
    }
    super::tray::follow();
    super::hotkey::follow();
    crate::queue::changed();
    Ok(String::new())
}

/// What `change` makes of the settings.
enum Changed {
    /// What to print, having changed nothing.
    Said(String),
    /// The settings as they are to be.
    To(Value),
}

/// `verb` on the settings `current`, whose defaults are `defaults`: them
/// as TOML, a key's value, or them with a key set or back to its default.
fn change(current: &Value, verb: &cli::SettingsVerb, defaults: &Value) -> Result<Changed, String> {
    match verb {
        cli::SettingsVerb::Show => Ok(Changed::Said(as_toml(current)?)),
        cli::SettingsVerb::Get(key) => {
            let value = at(current, key).ok_or_else(|| no_key(key))?;
            Ok(Changed::Said(match value {
                Value::String(text) => format!("{text}\n"),
                Value::Object(_) => as_toml(value)?,
                other => format!("{}\n", toml_value(other)?),
            }))
        }
        cli::SettingsVerb::Set(key, given) => {
            let mut new = current.clone();
            // A list or table that's empty isn't written, and a table keyed
            // by workspace has no entry for one with nothing set, so what
            // the key goes through can be missing; `kept` checks it's a
            // setting after all.
            let parts: Vec<&str> = key.split('.').collect();
            let mut slot = &mut new;
            for (i, part) in parts.iter().enumerate() {
                let table = slot.as_object_mut().ok_or_else(|| no_key(key))?;
                let through = i + 1 < parts.len();
                let missing = if through { Value::Object(Default::default()) } else { Value::Null };
                slot = table.entry(part.to_string()).or_insert(missing);
            }
            // A string where one is wanted needs no quotes; anything else is
            // read as TOML.
            *slot = match (&*slot, parse_toml(given)) {
                (Value::Null, Some(value)) => value,
                (Value::Null, None) => Value::String(given.clone()),
                (Value::String(_), Some(Value::String(text))) => Value::String(text),
                (Value::String(_), _) => Value::String(given.clone()),
                (_, Some(value)) => value,
                (_, None) => Value::String(given.clone()),
            };
            Ok(Changed::To(new))
        }
        cli::SettingsVerb::Keys(_) => Err("the set of keys is every profile's, so it takes no --profile".into()),
        cli::SettingsVerb::Reset(key) => {
            let mut new = current.clone();
            let default = at(defaults, key).cloned();
            let slot = at_mut(&mut new, key).ok_or_else(|| no_key(key))?;
            match default {
                Some(default) => *slot = default,
                // What has no default, such as a shortcut's keys, goes, and
                // so takes what it has by default.
                None => match key.rsplit_once('.').and_then(|(table, entry)| Some((at_mut(&mut new, table)?, entry))) {
                    Some((Value::Object(table), entry)) => drop(table.remove(entry)),
                    _ => *at_mut(&mut new, key).ok_or_else(|| no_key(key))? = Value::Null,
                },
            }
            Ok(Changed::To(new))
        }
    }
}

/// Whether a scheme or color `verb` sets in `settings` is one there is.
fn named(settings: &crate::settings::Settings, verb: &cli::SettingsVerb) -> Result<(), String> {
    let cli::SettingsVerb::Set(key, _) = verb else { return Ok(()) };
    let color = |name: &str| name.is_empty() || crate::profiles::color(name).is_some();
    let colors = || {
        let names: Vec<&str> = crate::profiles::COLORS.iter().map(|(name, _, _)| *name).collect();
        format!("{}, or #rrggbb", names.join(", "))
    };
    match key.as_str() {
        "terminal_scheme" => {
            let choices = crate::schemes::choices(&settings.custom_schemes);
            match settings.terminal_scheme.is_empty() || choices.iter().any(|(id, _)| *id == settings.terminal_scheme) {
                true => Ok(()),
                false => {
                    let ids: Vec<&str> = choices.iter().map(|(id, _)| id.as_str()).collect();
                    Err(format!("there's no scheme {}; the schemes are {}", settings.terminal_scheme, ids.join(", ")))
                }
            }
        }
        "color" if !color(&settings.color) => Err(format!("{} isn't a color; give {}", settings.color, colors())),
        "accent" if settings.accent != crate::profiles::DESKTOP_ACCENT && !color(&settings.accent) => Err(format!(
            "{} isn't an accent; give {}, or {}",
            settings.accent,
            colors(),
            crate::profiles::DESKTOP_ACCENT
        )),
        _ => Ok(()),
    }
}

/// What to say of `key` when it's a preference of the other kind than
/// `app` asks for: one every profile shares, or a profile's own.
fn elsewhere(key: &str, app: bool) -> Option<String> {
    let first = key.split('.').next().unwrap_or_default();
    let shared = APP_KEYS.contains(&first);
    let own = serde_json::to_value(crate::settings::Settings::default()).unwrap_or_default().get(first).is_some();
    match (app, shared, own) {
        (false, true, false) => Some(format!("{key} is a preference every profile shares: give --app too")),
        (true, false, true) => Some(format!("{key} is a profile's own preference: leave out --app")),
        _ => None,
    }
}

fn no_key(key: &str) -> String {
    format!("there's no preference {key}, or it has nothing in it yet; insulr preferences list shows those that have")
}

/// Whether the settings `after` they were read back still have what
/// `verb` set, as they won't when its key isn't a setting. An empty list or
/// table isn't written, so it can't be told apart and counts as kept.
fn kept(after: &Value, verb: &cli::SettingsVerb, set: &Value) -> Result<(), String> {
    let cli::SettingsVerb::Set(key, _) = verb else { return Ok(()) };
    let empty = |v: &Value| match v {
        Value::Array(a) => a.is_empty(),
        Value::Object(o) => o.is_empty(),
        Value::Null => true,
        _ => false,
    };
    match (at(after, key), at(set, key)) {
        (Some(_), _) => Ok(()),
        (None, Some(value)) if empty(value) => Ok(()),
        _ => Err(no_key(key)),
    }
}

/// The value at the dotted `key`, such as `layout.sidebar`.
pub(super) fn at<'a>(value: &'a Value, key: &str) -> Option<&'a Value> {
    key.split('.').try_fold(value, |value, part| value.get(part))
}

fn at_mut<'a>(value: &'a mut Value, key: &str) -> Option<&'a mut Value> {
    key.split('.').try_fold(value, |value, part| value.get_mut(part))
}

/// `given` read as a TOML value, such as `true`, `14`, `"text"` or
/// `["a", "b"]`.
fn parse_toml(given: &str) -> Option<Value> {
    let table: toml::Table = toml::from_str(&format!("value = {given}")).ok()?;
    serde_json::to_value(table.get("value")?).ok()
}

/// A table of settings as TOML.
fn as_toml(value: &Value) -> Result<String, String> {
    let value: toml::Value = serde_json::from_value(strip_nulls(value.clone())).map_err(|e| e.to_string())?;
    toml::to_string_pretty(&value).map_err(|e| e.to_string())
}

/// One value as TOML writes it.
fn toml_value(value: &Value) -> Result<String, String> {
    let value: toml::Value = serde_json::from_value(strip_nulls(value.clone())).map_err(|e| e.to_string())?;
    Ok(value.to_string())
}

/// `value` without the nulls TOML has no way to write.
fn strip_nulls(value: Value) -> Value {
    match value {
        Value::Object(map) => {
            Value::Object(map.into_iter().filter(|(_, v)| !v.is_null()).map(|(k, v)| (k, strip_nulls(v))).collect())
        }
        Value::Array(items) => Value::Array(items.into_iter().filter(|v| !v.is_null()).map(strip_nulls).collect()),
        other => other,
    }
}

impl App {
    /// After profile `id`'s preferences changed from outside Preferences:
    /// every window and pane of the profile shows them as Preferences
    /// would have.
    pub(super) fn profile_settings_changed(self: &Rc<Self>, id: &str) {
        let profile = self.profile(id);
        if *self.shared.styled.borrow() == id {
            profile.apply();
        }
        let theme = profile.settings.borrow().theme;
        for app in self.shared.windows().iter().filter(|app| app.profile_id() == id) {
            app.show_theme(theme);
        }
        self.restyle_profile(id);
        self.profile_layout_changed(id);
        // A background image that spans the window is the window's.
        self.shared.apply_look();
        viewer::apply_all();
        self.shared.show_workspaces();
        self.sync_hosts();
        self.pane_types_changed();
        app::refresh_launchers();
        crate::reconnecting::preference_changed();
        crate::queue::changed();
        crate::history::keeping_changed();
    }
}

/// `insulr queue`, printing its list for where `stdout` goes.
pub fn queue(from: &From, asked: cli::QueueAsk, stdout: Stdout) -> Result<String, String> {
    let put = |pane: Option<String>, aside: bool| -> Result<String, String> {
        super::queue::put(target(from, pane.as_deref())?, aside).map(|_| String::new())
    };
    match asked {
        cli::QueueAsk::List { json } => super::queue::listed(json, stdout),
        cli::QueueAsk::Later(pane) => put(pane, false),
        cli::QueueAsk::Aside(pane) => put(pane, true),
    }
}

/// `insulr notification`, printing its list for where `stdout` goes.
pub fn history(asked: cli::HistoryAsk, stdout: Stdout) -> Result<String, String> {
    match asked {
        cli::HistoryAsk::List { json } => Ok(super::history::listed(json, stdout)),
        cli::HistoryAsk::Read(id) => super::history::read(id).map(|_| String::new()),
        cli::HistoryAsk::Remove(id) => super::history::remove(id).map(|_| String::new()),
    }
}

/// `insulr open viewer --reuse=PANE`: shows a file in the viewer pane
/// `pane`, which it gives.
pub fn show_in(pane: &str, path: &Path) -> Result<gtk::Widget, String> {
    let (_, leaf) = control::find(pane).ok_or_else(|| control::not_found(pane))?;
    if !path.exists() {
        return Err(format!("there's nothing at {}", path.display()));
    }
    if panes::kind_of(&leaf) != Some(Kind::Viewer) || !viewer::open(&leaf, path) {
        return Err(format!("pane {pane} isn't a viewer"));
    }
    Ok(leaf)
}

/// `insulr open browser --reuse=PANE`: shows a page in a new tab of the
/// browser pane `pane`, a built-in one or Firefox or Chromium in an
/// application pane, or with `replace` in place of the page a built-in one
/// shows. It gives the pane.
pub fn browse_in(pane: &str, target: &str, replace: bool, cwd: &Path) -> Result<gtk::Widget, String> {
    let (app, leaf) = control::find(pane).ok_or_else(|| control::not_found(pane))?;
    let view = panes::view_of(&leaf).unwrap_or_default();
    let url = {
        let settings = app.view_profile_of(&view).settings.clone();
        let settings = settings.borrow();
        browser::address(target, cwd, &settings.search_engine.template(&settings.custom_search))?
    };
    match replace {
        true if browser::replace_page(&leaf, &url) => Ok(leaf),
        true => Err(format!("pane {pane} isn't a built-in browser pane, which --replace needs")),
        false if browser::open_tab(&leaf, &url) || app::open_url(&leaf, &url) => Ok(leaf),
        false => Err(format!("pane {pane} isn't a browser")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn verb(line: &str) -> cli::SettingsVerb {
        let words: Vec<String> = line.split_whitespace().map(String::from).collect();
        match words.as_slice() {
            [get, key] if get == "get" => cli::SettingsVerb::Get(key.clone()),
            [set, key, value @ ..] if set == "set" => cli::SettingsVerb::Set(key.clone(), value.join(" ")),
            [reset, key] if reset == "reset" => cli::SettingsVerb::Reset(key.clone()),
            _ => cli::SettingsVerb::Show,
        }
    }

    fn changed(current: &Value, line: &str, defaults: &Value) -> Value {
        match change(current, &verb(line), defaults).unwrap() {
            Changed::To(value) => value,
            Changed::Said(said) => panic!("{said}"),
        }
    }

    #[test]
    fn a_command_pastes_only_in_its_own_workspace() {
        let types = |here: &str, there: &str| types_in_its_own(Some(here.into()), Some(there.into()));
        let (host, other_host) = (host_key("default"), host_key("work"));
        for (here, there) in [("work/app1", "work/app1"), (&host, &host), (&host, &other_host)] {
            assert_eq!(types(here, there), Ok(()));
        }
        assert_eq!(
            types("work/app1", &host).unwrap_err(),
            "that pane is in the Host view, and this runs in workspace work/app1: it types only in its own"
        );
        assert!(types("app1", "app2").is_err() && types(&host, "app1").is_err());
    }

    #[test]
    fn settings_are_set_by_dotted_keys() {
        let current = json!({"font": "Sans 11", "scrollback": 1000, "layout": {"sidebar": "full", "dim": 0}});
        let defaults = json!({"font": "", "scrollback": 10000, "layout": {"sidebar": "full", "dim": 0}});
        assert_eq!(changed(&current, "set font Monospace 12", &defaults)["font"], "Monospace 12");
        assert_eq!(changed(&current, "set font \"Serif\"", &defaults)["font"], "Serif");
        assert_eq!(changed(&current, "set scrollback 500", &defaults)["scrollback"], 500);
        assert_eq!(changed(&current, "set layout.sidebar compact", &defaults)["layout"]["sidebar"], "compact");
        assert_eq!(changed(&current, "reset scrollback", &defaults)["scrollback"], 10000);
        // A key that isn't a setting goes as the settings are read back.
        let typo = changed(&current, "set nothing 1", &defaults);
        assert!(kept(&current, &verb("set nothing 1"), &typo).is_err());
        assert!(kept(&typo, &verb("set nothing 1"), &typo).is_ok());
        assert!(kept(&current, &verb("set workspace_order []"), &json!({"workspace_order": []})).is_ok());
        assert!(change(&current, &verb("set font.deeper 1"), &defaults).is_err());
        let looks = changed(&current, "set workspace_looks.app1.color teal", &defaults);
        assert_eq!(looks["workspace_looks"]["app1"]["color"], "teal");
        assert!(change(&current, &verb("get layout.nothing"), &defaults).is_err());
        let said = |line: &str| match change(&current, &verb(line), &defaults).unwrap() {
            Changed::Said(said) => said,
            Changed::To(_) => panic!(),
        };
        assert_eq!(said("get font"), "Sans 11\n");
        assert_eq!(said("get scrollback"), "1000\n");
        assert!(said("get layout").contains("sidebar = \"full\""));
    }
}
