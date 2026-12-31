//! What hovering over a tab's row, a workspace's row or a pane's title
//! shows: more than the row or header has room for, and in full what they
//! cut short. Each is built as the pointer comes to rest, so it's as things
//! are then: a tab lists its panes, each with its mark, where it runs and
//! what its agent said; a workspace says where it is, what its terminals
//! run in, how many tabs and panes it has and in what states; a pane says
//! all of that of itself.

use insulr_core::agents as states;

use super::*;
use crate::agents;
use crate::cue::{self, Cue};
use crate::i18n::{self, gettext, ngettext};

/// How many characters a tooltip's line runs to before it wraps.
const WIDE: i32 = 60;
/// The most panes a tab's tooltip lists before it counts the rest.
const LISTED: usize = 10;

/// Has `widget` show what `build` makes while the pointer rests on it, and
/// nothing while that's `None`. It's built once as the pointer comes to
/// rest, or the focus comes to it, and kept until either leaves: GTK asks
/// again at every move.
pub(crate) fn rich(widget: &impl IsA<gtk::Widget>, build: impl Fn() -> Option<gtk::Widget> + 'static) {
    let widget = widget.as_ref();
    widget.set_has_tooltip(true);
    let built: Rc<RefCell<Option<Option<gtk::Widget>>>> = Rc::default();
    let pointer = gtk::EventControllerMotion::new();
    let forget = built.clone();
    pointer.connect_leave(move |_| drop(forget.borrow_mut().take()));
    widget.add_controller(pointer);
    let focus = gtk::EventControllerFocus::new();
    let forget = built.clone();
    focus.connect_leave(move |_| drop(forget.borrow_mut().take()));
    widget.add_controller(focus);
    widget.connect_query_tooltip(move |_, _, _, _, tooltip| {
        let content = built.borrow_mut().get_or_insert_with(&build).clone();
        match content {
            Some(content) => {
                tooltip.set_custom(Some(&content));
                true
            }
            None => false,
        }
    });
}

/// A line of a tooltip, wrapped once it's `WIDE`. It's at least as wide as
/// it is up to that, as a tooltip measures its height at its narrowest.
fn label(text: &str, classes: &[&str]) -> gtk::Label {
    let label = gtk::Label::builder()
        .label(text)
        .xalign(0.0)
        .wrap(true)
        .wrap_mode(gtk::pango::WrapMode::WordChar)
        .width_chars(text.chars().count().min(WIDE as usize) as i32)
        .max_width_chars(WIDE)
        .build();
    for class in classes {
        label.add_css_class(class);
    }
    label
}

fn column() -> gtk::Box {
    gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(4).build()
}

/// What the pane `leaf` shows of itself: what its header calls it, and
/// where it runs or its own title when that's other than what the header
/// shows.
fn names(leaf: &gtk::Widget) -> (String, String) {
    let text = |class: &str| panes::header_widget::<gtk::Label>(leaf, class).map(|l| l.label().to_string());
    let shown = text("pane-title").filter(|s| !s.is_empty()).unwrap_or_else(|| panes::title(leaf).shown);
    let title = panes::title(leaf).shown;
    let under = match text("pane-subtitle").filter(|s| !s.is_empty()) {
        Some(directory) => directory,
        None if title != shown => title,
        None => String::new(),
    };
    (shown, under)
}

/// What the pane `leaf` is doing, in words, and the class that colors
/// them, at `now`: what its agent said, how long it has waited, its new
/// output out of sight or the progress its program reports.
fn doing(leaf: &gtk::Widget, now: u64) -> Option<(String, Option<&'static str>)> {
    if let Some(state) = agents::shown_of(leaf) {
        let mut words = agents::describe(&state);
        if let Some(since) = cue::waiting_since(leaf).and_then(|since| cue::long_wait(since, now)) {
            // Translators: {words} is such as "Claude Code needs your
            // permission", and {age} such as "5m".
            words = gettext!("{words} (waiting {age})", words, age = crate::queue::age(since, now));
        }
        let class = match state.state.as_str() {
            states::BLOCKED => Some("said-blocked"),
            states::ERROR => Some("said-error"),
            _ => None,
        };
        return Some((words, class));
    }
    match cue::of_pane(leaf, true)? {
        Cue::New => {
            let since = panes::unseen_since(leaf).map(|since| crate::queue::age(since, now));
            Some((
                since.map_or_else(|| gettext("New output"), |since| gettext!("New output, {age} ago", age = since)),
                None,
            ))
        }
        Cue::Progress(..) => crate::panes::progress(leaf).map(|p| match Cue::of_progress(&p) {
            Cue::Progress(Some(fraction), _) => {
                (gettext!("The program reports {percent}% done", percent = (fraction * 100.0).round()), None)
            }
            _ => (gettext("The program reports progress"), None),
        }),
        _ => None,
    }
}

/// The mark the pane `leaf` shows, else its kind's icon, as wide as a
/// mark.
fn face(leaf: &gtk::Widget) -> gtk::Widget {
    match cue::of_pane(leaf, true) {
        Some(shown) => {
            let mark = cue::StateMark::new();
            mark.set_cue(Some(shown));
            mark.set_valign(gtk::Align::Start);
            mark.upcast()
        }
        None => gtk::Image::builder()
            .icon_name(search::icon_of(panes::kind_of(leaf)))
            .valign(gtk::Align::Start)
            .css_classes(["dim-label"])
            .build()
            .upcast(),
    }
}

/// The panes of the tab whose root is `root`, a line each, with what each
/// is doing under it.
fn pane_list(root: &gtk::Widget) -> gtk::Grid {
    let grid = gtk::Grid::builder().column_spacing(8).row_spacing(2).build();
    let now = crate::queue::now();
    let leaves = panes::every(root);
    let mut row = 0;
    for leaf in leaves.iter().take(LISTED) {
        let number = panes::number(leaf).map(|n| n.to_string()).unwrap_or_default();
        let (shown, under) = names(leaf);
        let words = gtk::Box::builder().orientation(gtk::Orientation::Vertical).build();
        let line = gtk::Box::builder().spacing(6).build();
        let name = label(&shown, &[]);
        name.set_wrap(false);
        name.set_ellipsize(gtk::pango::EllipsizeMode::End);
        name.set_width_chars(name.width_chars().min(WIDE / 2));
        line.append(&name);
        if !under.is_empty() {
            let under = label(&under, &["dim-label"]);
            under.set_wrap(false);
            under.set_ellipsize(gtk::pango::EllipsizeMode::Start);
            under.set_width_chars(under.width_chars().min(WIDE / 2));
            line.append(&under);
        }
        words.append(&line);
        if let Some((said, class)) = doing(leaf, now) {
            words.append(&label(&said, &["caption"].into_iter().chain(class).collect::<Vec<_>>()));
        }
        grid.attach(&face(leaf), 0, row, 1, 1);
        let number = label(&number, &["dim-label", "numeric"]);
        number.set_valign(gtk::Align::Start);
        grid.attach(&number, 1, row, 1, 1);
        grid.attach(&words, 2, row, 1, 1);
        row += 1;
    }
    if leaves.len() > LISTED {
        let more = leaves.len() - LISTED;
        // Translators: Under a list of panes, how many it leaves out.
        grid.attach(&label(&ngettext!("and {n} more", "and {n} more", more), &["dim-label"]), 2, row, 1, 1);
    }
    grid
}

/// What view `view` is called where its tabs are named with it.
fn called(view: &str) -> String {
    if is_host(view) { "Host".into() } else { Workspace::short(view).to_string() }
}

/// What hovering over a row of the tab `page` shows: its whole name, its
/// workspace and how many panes it has, and a line for each pane.
pub(crate) fn tab(page: &adw::TabPage) -> Option<gtk::Widget> {
    let root = page.child();
    let card = column();
    card.append(&label(&tabtitle::shown(page), &["heading"]));
    let leaves = panes::every(&root);
    let mut about: Vec<String> = Vec::new();
    if let Some(view) = panes::view_of(&root) {
        about.push(called(&view));
    }
    about.push(ngettext!("{n} pane", "{n} panes", leaves.len()));
    if panes::scrolls(&root) {
        // Translators: Said of a tab, after how many panes it has.
        about.push(gettext("scrolls sideways"));
    }
    card.append(&label(&i18n::facts(&about), &["dim-label", "caption"]));
    match leaves.as_slice() {
        [] => {}
        // A pane the tab's named after needs no line of its own: where it
        // runs and what it's doing are enough.
        [leaf] if names(leaf).0 == tabtitle::shown(page) => {
            let (_, under) = names(leaf);
            if !under.is_empty() {
                card.append(&label(&under, &["dim-label"]));
            }
            if let Some((said, class)) = doing(leaf, crate::queue::now()) {
                let line = gtk::Box::builder().spacing(6).build();
                line.append(&face(leaf));
                line.append(&label(&said, &[class].into_iter().flatten().collect::<Vec<_>>()));
                card.append(&line);
            }
        }
        _ => card.append(&pane_list(&root)),
    }
    Some(card.upcast())
}

/// What the tab bar shows while the pointer is on the tab `page`, which it
/// takes as markup set beforehand: its whole name, its workspace, how many
/// panes it has, `summary` of their states and what an agent among them
/// `said`.
pub(crate) fn tab_markup(page: &adw::TabPage, summary: &cue::Summary, said: &marks::TabSaid) -> String {
    let root = page.child();
    let mut about: Vec<String> = panes::view_of(&root).map(|view| called(&view)).into_iter().collect();
    about.push(ngettext!("{n} pane", "{n} panes", panes::every(&root).len()));
    let mut lines = vec![
        format!("<b>{}</b>", glib::markup_escape_text(&tabtitle::shown(page))),
        glib::markup_escape_text(&i18n::facts(&about)).to_string(),
    ];
    let states = summary.describe(false);
    if !states.is_empty() {
        lines.push(glib::markup_escape_text(&states).to_string());
    }
    if !said.described.is_empty() {
        lines.push(glib::markup_escape_text(&said.described).to_string());
    }
    lines.join("\n")
}

/// What hovering over the title in the pane `leaf`'s header, or after it,
/// shows: all of what the header shows and cuts short, its own title,
/// which pane it is, the pane that opened it and what it's doing.
pub(crate) fn pane(leaf: &gtk::Widget) -> Option<gtk::Widget> {
    let card = column();
    let (shown, under) = names(leaf);
    card.append(&label(&shown, &["heading"]));
    if !under.is_empty() {
        card.append(&label(&under, &["dim-label"]));
    }
    let title = panes::title(leaf).shown;
    if !title.is_empty() && title != shown && title != under {
        card.append(&label(&title, &["dim-label"]));
    }
    let mut about: Vec<String> = Vec::new();
    if let Some(number) = panes::number(leaf) {
        about.push(gettext!("Pane {number}", number));
    }
    if let Some(kind) = panes::kind_of(leaf) {
        about.push(kind.label());
    }
    if !about.is_empty() {
        card.append(&label(&i18n::facts(&about), &["dim-label", "caption"]));
    }
    if let Some(opened) = control::opened_from(leaf) {
        card.append(&label(&opened, &["dim-label", "caption"]));
    }
    if let Some((said, class)) = doing(leaf, crate::queue::now()) {
        let line = gtk::Box::builder().spacing(6).build();
        line.append(&face(leaf));
        line.append(&label(&said, &[class].into_iter().flatten().collect::<Vec<_>>()));
        card.append(&line);
    }
    Some(card.upcast())
}

impl App {
    /// What hovering over view `view`'s row in the sidebar shows: its name,
    /// where it is, what its terminals run in, its tabs and panes and their
    /// states, and the names of its variables.
    pub(super) fn view_tooltip(&self, view: &str) -> Option<gtk::Widget> {
        let card = column();
        card.append(&label(&called(view), &["heading"]));
        let status = self.status.borrow();
        let workspace = status.workspaces.iter().find(|w| w.name == view);
        match workspace {
            Some(w) => {
                if let Some(source) = &w.directory {
                    card.append(&label(&panes::tilde(&source.display().to_string()), &["dim-label"]));
                }
                if let Some(launch) = &w.connection {
                    card.append(&label(&gettext!("Terminals run {command}", command = launch.shown()), &["dim-label"]));
                    let there = launch.keep == insulr_core::connections::Keep::There;
                    if let Some(host) = there.then(|| crate::connection::host(&w.profile, launch)).flatten() {
                        // Translators: They are a workspace's terminals.
                        let kept = gettext!("They keep running on {host} when the connection drops", host);
                        card.append(&label(&kept, &["dim-label"]));
                    }
                }
            }
            None if is_host(view) => {
                card.append(&label(&gettext("This computer, outside any workspace"), &["dim-label"]));
            }
            None => {}
        }
        let tabs = self.views.borrow().get(view).map(|v| v.tabs.n_pages() as usize);
        let leaves = self.view_leaves(view);
        match tabs {
            Some(tabs) => {
                let panes = ngettext!("{n} pane", "{n} panes", leaves.len());
                // Translators: What a workspace has. {panes} is such as "3
                // panes".
                let counted = ngettext!("{n} tab, {panes}", "{n} tabs, {panes}", tabs, panes);
                card.append(&label(&counted, &["caption"]));
            }
            None => card.append(&label(&gettext("Not open in this window"), &["caption", "dim-label"])),
        }
        let look = self.view_profile_of(view).settings.borrow().agents.clone();
        let summary = self.view_summary(view, &look);
        if summary.busy() > 0 || summary.count(cue::Kind::Idle) > 0 {
            card.append(&cue::tally_tooltip(&summary, crate::queue::now()));
        }
        // What the line under its name says, in full, else what the agent
        // that most needs a person said.
        let line =
            self.workspace_rows.borrow().iter().find(|row| row.name == view).and_then(|r| marks::row_line(&r.cues));
        match (line, self.view_agent(view)) {
            (Some(line), _) => card.append(&label(&line, &["caption"])),
            (None, Some((leaf, most))) => card.append(&label(&marks::from_pane(&leaf, &most), &["caption"])),
            (None, None) => {}
        }
        if let Some(w) = workspace.filter(|w| !w.environment.is_empty()) {
            let names: Vec<String> = w
                .environment
                .iter()
                .map(|env| match env.def.source {
                    // Translators: {name} is an environment variable whose
                    // value is a secret.
                    insulr_core::config::EnvSource::Secret => gettext!("{name} (secret)", name = env.def.name),
                    _ => env.def.name.clone(),
                })
                .collect();
            card.append(&label(
                &gettext!("Environment: {names}", names = i18n::list(&names)),
                &["caption", "dim-label"],
            ));
        }
        Some(card.upcast())
    }
}
