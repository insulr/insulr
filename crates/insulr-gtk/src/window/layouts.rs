//! Layouts (see `crate::layouts`) in a window: a named one built as new
//! tabs, by New Tab from Layout or `insulr layout apply`, and a
//! workspace's own as the tabs it opens with when it has no panes kept,
//! unless Shift is held, or by New Tab from Startup Layout. Save as Layout
//! and `insulr layout save` write one from a tab, and Save Tabs as Startup
//! Layout a workspace's from its tabs.

use super::opening::{last_window, pane_from};
use super::*;
use crate::i18n::{Said, gettext, pgettext, pgettext_noop, said};
use crate::layouts::{self, Layout, PaneKind, Under};

/// Whether `view` is what a startup layout's path can be made from: a
/// workspace's key, or a Host view. Anything else could make a path
/// outside the layouts.
fn is_view_name(view: &str) -> bool {
    match view.strip_prefix(HOST) {
        Some(rest) => {
            rest.is_empty()
                || rest.strip_prefix(':').is_some_and(|id| insulr_core::config::Profile::validate_id(id).is_ok())
        }
        None => Workspace::validate_key(view).is_ok(),
    }
}

/// Where view `view`'s startup layout is: a workspace's, or a profile's
/// Host view's.
pub(super) fn startup_path(view: &str) -> PathBuf {
    match view.strip_prefix(HOST).and_then(|rest| rest.strip_prefix(':')) {
        Some(profile) => paths::host_startup_layout(profile),
        None => paths::startup_layout(view),
    }
}

/// What messages call view `view`.
fn called(view: &str) -> &str {
    if is_host(view) { "Host" } else { Workspace::short(view) }
}

/// Whether Shift alone is held, which opens a workspace without its
/// startup layout. A shortcut that has Shift among other keys, as the
/// next profile's has, opens it as usual.
fn shift_held() -> bool {
    let keyboard = gdk::Display::default().and_then(|d| d.default_seat()).and_then(|s| s.keyboard());
    keyboard.is_some_and(|k| shift_alone(k.modifier_state()))
}

fn shift_alone(state: gdk::ModifierType) -> bool {
    let others = gdk::ModifierType::CONTROL_MASK
        | gdk::ModifierType::ALT_MASK
        | gdk::ModifierType::SUPER_MASK
        | gdk::ModifierType::HYPER_MASK
        | gdk::ModifierType::META_MASK;
    state.contains(gdk::ModifierType::SHIFT_MASK) && !state.intersects(others)
}

/// Where a layout's tab goes in the tab tree.
enum Parent {
    Top,
    /// Under the layout's tab at this place.
    Layout(usize),
    /// Under one the view had.
    Page(adw::TabPage),
}

impl App {
    /// Builds the startup layout of `view`, a workspace or Host, in its new
    /// view, as it opens with no panes kept. False when it has none, Shift
    /// is held or it can't be built, which says why.
    pub(super) fn build_startup(self: &Rc<Self>, view: &str) -> bool {
        if shift_held() {
            return false;
        }
        let built = match layouts::startup(&startup_path(view)) {
            None => return false,
            Some(layout) => layout.and_then(|layout| self.apply_layout(view, &layout)),
        };
        match built {
            Ok(made) => !made.is_empty(),
            Err(e) => {
                self.toast(&gettext!(
                    "The startup layout of {workspace}: {error}",
                    workspace = called(view),
                    error = e
                ));
                false
            }
        }
    }

    /// Builds `layout`'s tabs after `view`'s, never closing what's there,
    /// and shows the first. A tab under one by name is under the layout's
    /// tab of that name before it, else the view's. The panes made.
    pub(super) fn apply_layout(self: &Rc<Self>, view: &str, layout: &Layout) -> Result<Vec<gtk::Widget>, String> {
        self.lay_out(view, layout, false)
    }

    /// `apply_layout`, for `insulr layout apply`: the panes it makes say
    /// which terminal opened them, as it's asked (see `panes::Opening`).
    fn apply_opened_layout(self: &Rc<Self>, view: &str, layout: &Layout) -> Result<Vec<gtk::Widget>, String> {
        self.lay_out(view, layout, true)
    }

    /// `apply_layout`, the panes it makes marked as opened with `opened`.
    fn lay_out(self: &Rc<Self>, view: &str, layout: &Layout, opened: bool) -> Result<Vec<gtk::Widget>, String> {
        let tabs = self.tabs_of(view);
        let pages: Vec<adw::TabPage> = (0..tabs.n_pages()).map(|i| tabs.nth_page(i)).collect();
        let profile = self.view_profile_of(view);
        let types = profile.settings.borrow().pane_types.clone();
        let stacks = self.window_layout.borrow().stack_tabs;
        let width = strip::new_width(&self.window);
        // All that can go wrong, before anything is made.
        let mut plans = Vec::new();
        for (i, tab) in layout.tabs.iter().enumerate() {
            let called = match &tab.name {
                Some(name) => format!("tab {name:?}"),
                None => format!("tab {}", i + 1),
            };
            let width = tab.scroll_columns.map_or(width, |columns| 1.0 / f64::from(columns.max(1)));
            let shape = tab.shape(stacks, width).map_err(|e| format!("{called}, {e}"))?;
            if let Some(name) = tab
                .panes
                .iter()
                .filter_map(|p| p.pane_type.as_ref())
                .find(|name| !types.iter().any(|t| &t.name == *name))
            {
                return Err(format!("{called}: there's no pane type called {name} in this profile's preferences"));
            }
            let parent = match &tab.under {
                None => Parent::Top,
                Some(Under::Number(n)) => Parent::Layout(n.saturating_sub(1)),
                Some(Under::Name(name)) => {
                    let ours = layout.tabs[..i].iter().rposition(|t| t.name.as_ref() == Some(name));
                    let theirs = pages.iter().find(|page| tab_name(page).as_ref() == Some(name));
                    match (ours, theirs) {
                        (Some(at), _) => Parent::Layout(at),
                        (None, Some(page)) => Parent::Page(page.clone()),
                        (None, None) => {
                            return Err(format!("{called} is under {name:?}, which no tab before it is called"));
                        }
                    }
                }
            };
            plans.push((tab, shape, parent));
        }
        let base = self.source_folder(view).map(PathBuf::from).unwrap_or_else(glib::home_dir);
        let mut made_pages: Vec<Option<adw::TabPage>> = Vec::new();
        let mut made_panes = Vec::new();
        for (tab, shape, parent) in plans {
            let mut made: Vec<(usize, gtk::Widget)> = Vec::new();
            let tree = panes::build(&shape, &mut |leaf| {
                let Shape::Planned(i) = leaf else { return None };
                let pane = self.layout_pane(view, &tab.panes[*i], &base, &types);
                // Before it's shown, which tells of it.
                if opened {
                    panes::mark_opened(&pane);
                }
                made.push((*i, pane.clone()));
                Some(pane)
            });
            made.sort_by_key(|(i, _)| *i);
            let (Some(tree), Some((_, first))) = (tree, made.first()) else {
                made_pages.push(None);
                continue;
            };
            let leaf = panes::front_of(first);
            let place = {
                let views = self.views.borrow();
                let shown = &views[view];
                match parent {
                    Parent::Top => Place::End,
                    Parent::Layout(at) => {
                        made_pages.get(at).and_then(Option::as_ref).map_or(Place::End, |page| shown.tree.child_of(page))
                    }
                    Parent::Page(page) => shown.tree.child_of(&page),
                }
            };
            let page = self.add_tab_of(view, &tree, &leaf, place, true);
            panes::mark_active(&leaf);
            // Its arrangement places its panes, in the order they're listed.
            let root = page.child();
            crate::strip::set_across(&root, tab.scroll_columns);
            if let Some(how) = tab.arranged(panes::arrange_defaults(&root)).filter(|how| how.arrangement.places()) {
                let order: Vec<gtk::Widget> = made.iter().map(|(_, pane)| pane.clone()).collect();
                panes::arrange_in_order(&root, how, &order);
            }
            if let Some(name) = &tab.name {
                self.rename_tab(&page, name);
            }
            if tab.color.is_some() {
                self.color_tab(&page, tab.color.as_deref());
            }
            for (i, pane) in &made {
                if let Some(text) = &tab.panes[*i].type_in {
                    self.type_in(pane, text);
                }
            }
            made_pages.push(Some(page));
            made_panes.extend(made.into_iter().map(|(_, pane)| pane));
        }
        if let Some(page) = made_pages.iter().flatten().next().filter(|_| !panes::keeps_focus()) {
            tabs.set_selected_page(page);
            if let Some(leaf) = active_of(&page.child()) {
                glib::idle_add_local_once(move || panes::focus(&leaf));
            }
        }
        Ok(made_panes)
    }

    /// The pane `pane` says to make in `view`, its directory and file from
    /// `base`.
    fn layout_pane(self: &Rc<Self>, view: &str, pane: &layouts::Pane, base: &Path, types: &[PaneType]) -> gtk::Widget {
        let dir_path = pane.directory.as_deref().map(|dir| layouts::resolve(dir, base));
        let dir = dir_path.as_deref().and_then(Path::to_str).map(String::from);
        let file = pane.file.as_deref().map(|file| layouts::resolve(file, dir_path.as_deref().unwrap_or(base)));
        if let Some(typed) = pane.pane_type.as_ref().and_then(|name| types.iter().find(|t| &t.name == name)) {
            return self.typed_pane(view, typed, dir);
        }
        match pane.kind() {
            PaneKind::Terminal => self.command_pane(view, dir, pane.command.clone()),
            PaneKind::App => {
                let command = pane.command.as_deref().map(editor::command_line);
                let leaf = app::new(&self.app_env(view), Kind::App, command.as_deref(), dir);
                app::set_there(&leaf, pane.connection.as_deref().map(|asked| self.layout_connection(view, asked)));
                if command.is_some() {
                    app::run(&leaf, None);
                }
                leaf
            }
            PaneKind::Browser => {
                let url = pane.url.as_deref().and_then(|target| {
                    let settings = self.view_profile_of(view).settings.clone();
                    let settings = settings.borrow();
                    let search = settings.search_engine.template(&settings.custom_search);
                    browser::address(target, base, &search).map_err(|e| self.toast(&i18n::labeled(target, &e))).ok()
                });
                self.new_pane(view, Kind::Browser, url.as_deref())
            }
            PaneKind::Viewer => match file {
                Some(file) => {
                    let folder = dir.or_else(|| file.parent().and_then(Path::to_str).map(String::from));
                    self.new_viewer(view, folder, Some(&file))
                }
                None => self.new_viewer(view, dir, None),
            },
            PaneKind::Editor => self.new_editor(view, dir, file.as_deref(), None),
            PaneKind::Connection => {
                let launch = pane.connection.as_deref().map(|asked| self.layout_connection(view, asked));
                let connect = launch.is_some();
                self.new_connection(view, dir, launch, connect)
            }
        }
    }

    /// The connection a layout's pane names in `view`: one saved or used
    /// lately there, by its name or its command, else `asked` as a
    /// command.
    fn layout_connection(&self, view: &str, asked: &str) -> connection::Launch {
        let profile = self.view_profile_of(view).id.clone();
        let workspace = (!is_host(view)).then_some(view);
        connection::named(&profile, workspace, asked).unwrap_or_else(|| connection::Launch {
            name: asked.to_string(),
            command: asked.to_string(),
            ..connection::Launch::default()
        })
    }

    /// Types `text` into the shell of the terminal pane at `leaf` once it's
    /// ready: the built-in terminal's once its shell has prompted, another
    /// terminal's through insulrd a moment after it starts.
    fn type_in(&self, leaf: &gtk::Widget, text: &str) {
        if terminal::type_when_ready(leaf, text) {
            return;
        }
        let Some(id) = app::kept(leaf) else {
            self.toast(&gettext!(
                // Translators: {text} is what the layout says to type, in
                // quotes.
                "Couldn't type {text}: only a terminal Insulr keeps takes what a layout types",
                text = format!("{text:?}")
            ));
            return;
        };
        let (text, shared) = (format!("{text}\n"), self.shared.clone());
        glib::timeout_add_local_once(std::time::Duration::from_millis(1500), move || {
            glib::spawn_future_local(async move {
                let sent = daemon::call(Request::Send {
                    id,
                    text,
                    paste: false,
                    when_idle: false,
                    wait_ms: 0,
                    confirm_ms: None,
                })
                .await;
                if let Err(e) = sent {
                    shared.toast(&gettext!("Couldn't type into the terminal: {error}", error = e));
                }
            });
        });
    }

    /// The tab `page` of `view` as a layout's tab: what each of its panes
    /// starts, and how they're laid out.
    fn layout_tab(&self, view: &str, page: &adw::TabPage) -> Option<layouts::Tab> {
        let base = self.source_folder(view).map(PathBuf::from).unwrap_or_else(glib::home_dir);
        // One whose arrangement places its panes: the panes, in its order.
        let root = page.child();
        if panes::is_arranged(&root) {
            let places: Vec<(Vec<layouts::Pane>, usize)> = panes::arranged_places(&root)
                .iter()
                .map(|stacked| {
                    let panes = stacked.iter().map(|leaf| layouts::Pane {
                        name: panes::name(leaf),
                        color: panes::color(leaf),
                        ..self.layout_pane_of(leaf, &base)
                    });
                    let front = stacked.first().map(panes::front_of);
                    (panes.collect(), stacked.iter().position(|leaf| Some(leaf) == front.as_ref()).unwrap_or(0))
                })
                .collect();
            if places.is_empty() {
                return None;
            }
            let mut tab = layouts::arranged_tab(panes::arranged(&root), &places);
            tab.name = tab_name(page);
            tab.color = panes::tab_color(&root);
            return Some(tab);
        }
        let made = RefCell::new(Vec::new());
        let shape = panes::shape(&page.child(), &|leaf| {
            let mut made = made.borrow_mut();
            made.push(self.layout_pane_of(leaf, &base));
            Some(Shape::Planned(made.len() - 1))
        })?;
        let mut tab = layouts::tab_of(&shape, &made.into_inner());
        tab.name = tab_name(page);
        tab.color = panes::tab_color(&root);
        tab.scroll_columns =
            panes::scroll_columns(&root).filter(|_| tab.arrange == Some(crate::settings::Arrangement::Scroll));
        Some(tab)
    }

    /// What a layout says to make the pane at `leaf` again: what it runs,
    /// shows or opens, and where, from `base`. Never its secrets.
    fn layout_pane_of(&self, leaf: &gtk::Widget, base: &Path) -> layouts::Pane {
        let relative = |path: &Path| layouts::relative(path, base);
        // A program in a terminal says nothing of where it is, as a shell
        // does, so where its process is, or once it has ended, where it
        // started.
        let running = || {
            let pid = terminal::pids(leaf).into_iter().next()?;
            std::fs::read_link(format!("/proc/{pid}/cwd")).ok()
        };
        let directory = directory(leaf).map(PathBuf::from).or_else(running).or_else(|| panes::started_in(leaf));
        let directory = directory.as_deref().and_then(relative);
        if let Some(name) = panes::remembered_type(leaf) {
            return layouts::Pane { pane_type: Some(name), directory, ..layouts::Pane::default() };
        }
        let kind = panes::kind_of(leaf).unwrap_or(Kind::Terminal);
        let pane =
            layouts::Pane { kind: Some(PaneKind::of(kind)).filter(|k| *k != PaneKind::Terminal), ..Default::default() };
        match kind {
            Kind::Terminal => {
                let program = terminal::program(leaf).filter(|p| p.kind == Kind::Terminal).map(|p| p.words);
                let agent = crate::events::terminal_of(leaf).is_some_and(|id| crate::agents::has_reported(&id));
                let command =
                    program.or_else(|| panes::remembered_command(leaf)).map(|words| layouts::sanitized(&words, agent));
                layouts::Pane { command: command.filter(|c| !c.is_empty()), directory, ..pane }
            }
            Kind::App => {
                let line = app::command(leaf).filter(|line| !line.trim().is_empty());
                let words = line.and_then(|line| glib::shell_parse_argv(line.trim()).ok());
                let command =
                    words.map(|words| words.iter().map(|w| w.to_string_lossy().into_owned()).collect::<Vec<_>>());
                // Where its programs run, when a connection reaches it.
                let connection = app::there(leaf).map(|launch| launch.command).filter(|c| !c.is_empty());
                layouts::Pane {
                    command: command.map(|words| layouts::sanitized(&words, false)),
                    directory,
                    connection,
                    ..pane
                }
            }
            Kind::Browser => {
                let url = browser::uri(leaf).filter(|uri| !uri.is_empty());
                layouts::Pane { url: url.map(|url| layouts::without_sign_in(&url)), ..pane }
            }
            Kind::Viewer => match viewer::shown_path(leaf) {
                Some(path) if path.is_dir() => layouts::Pane { directory: layouts::relative(&path, base), ..pane },
                Some(path) => layouts::Pane { file: layouts::relative(&path, base), ..pane },
                None => layouts::Pane { directory, ..pane },
            },
            Kind::Editor => match edited_file(leaf) {
                Some(file) => layouts::Pane { file: layouts::relative(&file, base), ..pane },
                None => layouts::Pane { directory, ..pane },
            },
            Kind::Connection => {
                let command = connection::launch(leaf).map(|launch| launch.command).filter(|c| !c.is_empty());
                layouts::Pane { connection: command, directory, ..pane }
            }
        }
    }

    /// Every tab of `view` in this window as a layout, each under the tab
    /// it's under by that tab's name when that names it alone, else by its
    /// place.
    fn layout_of_view(&self, view: &str) -> Layout {
        let (pages, parents) = {
            let views = self.views.borrow();
            let Some(shown) = views.get(view) else { return Layout::default() };
            let pages: Vec<adw::TabPage> = (0..shown.tabs.n_pages()).map(|i| shown.tabs.nth_page(i)).collect();
            (pages, shown.tree.parents())
        };
        let mut tabs: Vec<Option<layouts::Tab>> = pages.iter().map(|page| self.layout_tab(view, page)).collect();
        // Where each tab that's kept is among those kept.
        let places: Vec<Option<usize>> = tabs
            .iter()
            .scan(0, |next, tab| {
                let place = tab.as_ref().map(|_| *next);
                *next += usize::from(tab.is_some());
                Some(place)
            })
            .collect();
        let names: Vec<Option<String>> = tabs.iter().map(|tab| tab.as_ref().and_then(|t| t.name.clone())).collect();
        for (i, tab) in tabs.iter_mut().enumerate() {
            let (Some(tab), Some(Some(parent))) = (tab, parents.get(i)) else { continue };
            let Some(place) = places.get(*parent).copied().flatten() else { continue };
            let alone =
                names[*parent].as_ref().filter(|name| names.iter().filter(|n| n.as_ref() == Some(name)).count() == 1);
            tab.under = Some(match alone {
                Some(name) => Under::Name(name.clone()),
                None => Under::Number(place + 1),
            });
        }
        Layout { tabs: tabs.into_iter().flatten().collect() }
    }

    /// Asks for a name to save the tab `page` as a layout by, and saves it.
    pub(super) fn ask_save_layout(self: &Rc<Self>, page: &adw::TabPage) {
        let Some(view) = panes::view_of(&page.child()) else { return };
        let entry = gtk::Entry::builder()
            .text(tab_name(page).unwrap_or_else(|| called(&view).to_string()))
            .activates_default(true)
            .build();
        crate::a11y::name(&entry, &gettext("Layout name"));
        let note = gtk::Label::builder().xalign(0.0).wrap(true).css_classes(["caption", "dim-label"]).build();
        let body = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(6).build();
        body.append(&entry);
        body.append(&note);
        let about = said!(
            "Its panes, what each runs and where, to apply to any tab from its menu or the palette. It goes in \
             {directory}, to edit as you like. Secrets are never saved.",
            directory = tilde(&paths::layouts_dir())
        );
        let answers = [("cancel", said!("Cancel")), ("save", said!("Save"))];
        let dialog = asking::alert(said!("Save Tab as Layout"), about, &answers);
        dialog.set_extra_child(Some(&body));
        dialog.set_response_appearance("save", adw::ResponseAppearance::Suggested);
        dialog.set_default_response(Some("save"));
        dialog.set_close_response("cancel");
        let check = glib::clone!(
            #[weak]
            dialog,
            #[weak]
            note,
            move |entry: &gtk::Entry| {
                let name = entry.text().trim().to_string();
                let problem = layouts::check_name(&name).err();
                dialog.set_response_enabled("save", problem.is_none());
                let replaces = problem.is_none() && layouts::path_of(&name).is_file();
                dialog.set_response_label(
                    "save",
                    &if replaces { pgettext("an action", "Replace") } else { gettext("Save") },
                );
                let said = match (problem, replaces) {
                    (Some(_), _) if name.is_empty() => String::new(),
                    (Some(problem), _) => problem.shown(),
                    (None, true) => gettext!("Replaces the layout called {name}.", name),
                    (None, false) => String::new(),
                };
                note.set_visible(!said.is_empty());
                note.set_label(&said);
            }
        );
        check(&entry);
        entry.connect_changed(check);
        let (this, page, typed) = (self.clone(), page.clone(), entry.clone());
        dialogs::choose(&dialog, Some(&self.window_in_use()), move |response| {
            if response != "save" {
                return;
            }
            let name = typed.text().trim().to_string();
            match this.save_tab_layout(&page, &name) {
                Ok(path) => this.toast(&gettext!("Saved the layout {name} in {file}", name, file = tilde(&path))),
                Err(e) => this.toast(&gettext!("Couldn't save the layout: {error}", error = e)),
            }
        });
        glib::idle_add_local_once(move || {
            entry.grab_focus();
            entry.select_region(0, -1);
        });
    }

    /// Saves the tab `page` as the layout called `name`. Where it is.
    fn save_tab_layout(&self, page: &adw::TabPage, name: &str) -> Result<PathBuf, String> {
        layouts::check_name(name).map_err(Said::english)?;
        let view = panes::view_of(&page.child()).ok_or("the tab isn't in a workspace")?;
        let tab = self.layout_tab(&view, page).ok_or("the tab has no panes")?;
        let path = layouts::path_of(name);
        layouts::save(&path, &Layout { tabs: vec![layouts::Tab { under: None, ..tab }] })?;
        Ok(path)
    }

    /// Saves the tabs workspace `view` has in this window as its startup
    /// layout, asking first when that replaces one.
    pub(super) fn save_startup_layout(self: &Rc<Self>, view: &str) {
        if !is_view_name(view) {
            return;
        }
        let save = {
            let (this, view) = (self.clone(), view.to_string());
            move || {
                let layout = this.layout_of_view(&view);
                let short = called(&view);
                if layout.tabs.is_empty() {
                    this.toast(&gettext!("{workspace} has no tabs open here to save", workspace = short));
                    return;
                }
                let path = startup_path(&view);
                match layouts::save(&path, &layout) {
                    Ok(()) => this.toast(&gettext!(
                        // Translators: {file} is where Insulr keeps them.
                        "{workspace} opens with these tabs from now on: {file}",
                        workspace = short,
                        file = tilde(&path)
                    )),
                    Err(e) => this.toast(&gettext!("Couldn't save the startup layout: {error}", error = e)),
                }
            }
        };
        if !startup_path(view).is_file() {
            save();
            return;
        }
        let dialog = asking::alert(
            said!("Replace the startup layout of {workspace}?", workspace = called(view)),
            // Translators: It is a workspace, and one a layout.
            said!("It has one already, which these tabs take the place of."),
            &[("cancel", said!("Cancel")), ("replace", pgettext_noop("an action", "Replace").said())],
        );
        dialog.set_response_appearance("replace", adw::ResponseAppearance::Destructive);
        dialog.set_close_response("cancel");
        dialogs::choose(&dialog, Some(&self.window_in_use()), move |response| {
            if response == "replace" {
                save();
            }
        });
    }

    /// Forgets workspace `view`'s startup layout, so it opens on a terminal
    /// again.
    pub(super) fn remove_startup_layout(&self, view: &str) {
        if !is_view_name(view) {
            return;
        }
        let path = startup_path(view);
        match std::fs::remove_file(&path) {
            Ok(()) => {
                self.toast(&gettext!("{workspace} opens on a terminal from now on", workspace = called(view)));
            }
            Err(e) => self.toast(&gettext!("Couldn't remove {file}: {error}", file = tilde(&path), error = e)),
        }
    }

    /// Builds the layout called `name` as new tabs of the view shown.
    pub(super) fn apply_named_layout(self: &Rc<Self>, name: &str) {
        let Some(view) = self.current_view() else { return };
        if let Err(e) = layouts::named(name).and_then(|layout| self.apply_layout(&view, &layout)) {
            self.toast(&gettext!("The layout {name}: {error}", name, error = e));
        }
    }

    /// The menus' parts for layouts, made again as one opens when the
    /// layouts there are have changed: in the tab menu and the new tab
    /// menus, New Tab from Layout with each one, and in the tab menu, Save
    /// as Layout.
    pub(super) fn fill_layout_menus(&self) {
        let names = layouts::names();
        if self.layout_names.borrow().as_ref() == Some(&names) {
            return;
        }
        let submenu = (!names.is_empty()).then(|| {
            let submenu = gio::Menu::new();
            for name in &names {
                // Menus take an underscore as a mnemonic.
                let item = gio::MenuItem::new(Some(&name.replace('_', "__")), None);
                item.set_action_and_target_value(Some("win.new-layout-tab"), Some(&name.to_variant()));
                submenu.append_item(&item);
            }
            submenu
        });
        self.layouts_menu.remove_all();
        self.new_tab_layouts.remove_all();
        if let Some(submenu) = &submenu {
            let label = gettext("New Tab from Layout");
            self.layouts_menu.append_submenu(Some(&label), submenu);
            self.new_tab_layouts.append_submenu(Some(&label), submenu);
        }
        let save = gio::MenuItem::new(Some(&gettext("Save as Layout…")), Some("win.save-tab-layout"));
        if let Some(accel) = shortcuts::menu_accel("win.save-tab-layout", None) {
            save.set_attribute_value("accel", Some(&accel.to_variant()));
        }
        self.layouts_menu.append_item(&save);
        *self.layout_names.borrow_mut() = Some(names);
    }

    /// Refills the layouts in `popover`'s menu each time it opens.
    pub(super) fn fill_layouts_on_show(self: &Rc<Self>, popover: &impl IsA<gtk::Widget>) {
        popover.connect_show(glib::clone!(
            #[weak(rename_to = this)]
            self,
            move |_| this.fill_layout_menus()
        ));
    }

    /// What a sidebar row named `name` shows: workspace `name`, or with
    /// `HOST` the Host view of the profile this window shows.
    pub(super) fn view_key(&self, name: &str) -> String {
        if name == HOST { host_key(&self.profile_id()) } else { name.to_string() }
    }

    /// Builds the startup layout of `view`, a workspace or Host, as new
    /// tabs there, and shows it. One this window hasn't shown yet opens on
    /// it anyway.
    pub(super) fn open_startup_layout(self: &Rc<Self>, view: &str) {
        if !self.views.borrow().contains_key(view) {
            self.select(view);
            return;
        }
        let short = called(view);
        let built = match layouts::startup(&startup_path(view)) {
            None => Err(gettext!("{workspace} has no startup layout", workspace = short)),
            Some(layout) => layout.and_then(|layout| self.apply_layout(view, &layout)),
        };
        match built {
            Ok(_) => self.select(view),
            Err(e) => {
                self.toast(&gettext!("The startup layout of {workspace}: {error}", workspace = short, error = e));
            }
        }
    }

    /// Double-clicking the sidebar row `row` of workspace `view`, or of
    /// Host with `HOST`, opens new tabs from its startup layout, when it has
    /// one and this window has shown it before the first click (which
    /// otherwise opened it on them).
    pub(super) fn startup_on_double_click(self: &Rc<Self>, row: &gtk::ListBoxRow, view: &str) {
        let click = gtk::GestureClick::builder().button(gdk::BUTTON_PRIMARY).build();
        // When the first click was, and whether the view had been shown
        // then. The list's own gesture takes the first click from this one
        // once the view has tabs, so it counts the second as a first.
        let first: Rc<Cell<Option<(u32, bool)>>> = Rc::default();
        let view = view.to_string();
        click.connect_pressed(glib::clone!(
            #[weak(rename_to = this)]
            self,
            move |gesture, presses, _, _| {
                let view = this.view_key(&view);
                let time = gesture.current_event_time();
                let within = gtk::Settings::default().map_or(400, |s| s.gtk_double_click_time()).max(0) as u32;
                let earlier = first.take().filter(|(at, _)| presses == 2 || time.wrapping_sub(*at) <= within);
                let Some((_, shown_before)) = earlier else {
                    first.set(Some((time, this.views.borrow().contains_key(&view))));
                    return;
                };
                if shown_before && startup_path(&view).is_file() {
                    let this = this.clone();
                    glib::idle_add_local_once(move || this.open_startup_layout(&view));
                }
            }
        ));
        row.add_controller(click);
    }

    /// The palette's items for layouts: a new tab from each there is.
    pub(super) fn layout_items(&self) -> Vec<palette::Item> {
        if self.current_tabs().is_none() {
            return Vec::new();
        }
        layouts::names()
            .into_iter()
            .map(|name| palette::Item {
                shortcut: None,
                preview: None,
                pane: None,
                title: gettext!("New tab from layout {name}", name),
                group: gettext("Layouts"),
                keys: None,
                run: Box::new(move |app| app.apply_named_layout(&name)),
            })
            .collect()
    }
}

/// `path` with your home directory as `~`.
fn tilde(path: &Path) -> String {
    match path.strip_prefix(glib::home_dir()) {
        Ok(inside) => format!("~/{}", inside.display()),
        Err(_) => path.display().to_string(),
    }
}

/// `insulr layout apply NAME` and `save NAME`, run from the pane `from`
/// names: applies the layout as new tabs of the workspace asked for, else
/// that pane's, in its window, else the window used last; or saves that
/// pane's tab, else the active tab of the window used last. What to print:
/// the ids of the terminals it opened, which insulrd keeps, or where it
/// saved the layout.
pub fn layout_from_command_line(
    application: &adw::Application,
    from: From,
    asked: cli::LayoutAsk,
) -> Result<String, String> {
    let found = match &asked.pane {
        Some(pane) => Some(control::find(pane).ok_or_else(|| control::not_found(pane))?),
        None => pane_from(&from),
    };
    let shared = Shared::get();
    // The workspace asked for, else that of the pane it's run from, else
    // the view the window used last shows.
    let view_of = |app: &Rc<App>, leaf: Option<&gtk::Widget>| -> Result<String, String> {
        Ok(match &asked.workspace {
            Some(workspace) if workspace.eq_ignore_ascii_case("host") => host_key(&app.profile_id()),
            Some(workspace) => shared.workspace_key(workspace)?,
            None => leaf
                .and_then(panes::view_of)
                .or_else(|| app.current_view())
                .unwrap_or_else(|| host_key(&app.profile_id())),
        })
    };
    match asked.verb {
        cli::LayoutVerb::StartupSave | cli::LayoutVerb::StartupRemove | cli::LayoutVerb::StartupOpen => {
            let (app, leaf) = match found {
                Some((app, leaf)) => (app, Some(leaf)),
                None => (last_window(application)?, None),
            };
            let view = view_of(&app, leaf.as_ref())?;
            let path = startup_path(&view);
            match asked.verb {
                cli::LayoutVerb::StartupSave => {
                    let layout = app.layout_of_view(&view);
                    if layout.tabs.is_empty() {
                        return Err(format!("{} has no tabs open in this window to save", called(&view)));
                    }
                    layouts::save(&path, &layout)?;
                    Ok(format!("{}\n", path.display()))
                }
                cli::LayoutVerb::StartupRemove => match std::fs::remove_file(&path) {
                    Ok(()) => Ok(String::new()),
                    Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                        Err(format!("{} has no startup layout", called(&view)))
                    }
                    Err(e) => Err(format!("couldn't remove {}: {e}", path.display())),
                },
                _ => {
                    if !app.views.borrow().contains_key(&view) {
                        // Shown for the first time, it opens on it.
                        app.select(&view);
                    } else {
                        let layout = layouts::startup(&path)
                            .ok_or_else(|| format!("{} has no startup layout", called(&view)))??;
                        app.apply_layout(&view, &layout)?;
                        app.select(&view);
                    }
                    app.window.present();
                    Ok(String::new())
                }
            }
        }
        cli::LayoutVerb::Apply => {
            let layout = layouts::named(&asked.name).map_err(|e| match layouts::names() {
                names if names.is_empty() || layouts::path_of(&asked.name).is_file() => e,
                names => format!("{e}; there are {}", names.join(", ")),
            })?;
            let (app, leaf) = match found {
                Some((app, leaf)) => (app, Some(leaf)),
                None => (last_window(application)?, None),
            };
            let view = view_of(&app, leaf.as_ref())?;
            let made = app.apply_opened_layout(&view, &layout)?;
            if !panes::keeps_focus() {
                app.select(&view);
                app.window.present();
            }
            let ids: Vec<String> = made.iter().filter_map(crate::events::terminal_of).collect();
            Ok(ids.iter().map(|id| format!("{id}\n")).collect())
        }
        cli::LayoutVerb::Save => {
            let (app, page) = match found {
                Some((app, leaf)) => {
                    let page = panes::root_of(&leaf).and_then(|root| page_of_root(&root)).map(|(_, page)| page);
                    (app, page)
                }
                None => {
                    let app = shared.last().ok_or("Insulr has no window, so there's no tab to save")?;
                    let page = app.current_tabs().and_then(|tabs| tabs.selected_page());
                    (app, page)
                }
            };
            let page = page.ok_or("there's no tab to save")?;
            let path = app.save_tab_layout(&page, &asked.name)?;
            Ok(format!("{}\n", path.display()))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_views_make_a_startup_layouts_path() {
        for view in ["work", "client/work", HOST, &format!("{HOST}:client")] {
            assert!(is_view_name(view), "{view}");
        }
        for view in ["../../.bashrc", "/home/me/app/Cargo", "a/b/c", &format!("{HOST}:../x"), "", ".hidden"] {
            assert!(!is_view_name(view), "{view}");
        }
    }

    #[test]
    fn only_shift_alone_skips_the_startup_layout() {
        use gdk::ModifierType as M;
        assert!(shift_alone(M::SHIFT_MASK));
        assert!(shift_alone(M::SHIFT_MASK | M::LOCK_MASK));
        // the next and previous profile's keys
        assert!(!shift_alone(M::CONTROL_MASK | M::ALT_MASK | M::SHIFT_MASK));
        assert!(!shift_alone(M::SUPER_MASK | M::SHIFT_MASK));
        assert!(!shift_alone(M::empty()));
    }
}
