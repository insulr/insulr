//! What a screen reader is told of what a widget only shows: names for
//! rows, buttons and entries whose own GTK can't work out, what's picked
//! in a list while the focus is in the entry over it, and the focus when it
//! moves to something that isn't shown yet.
//!
//! GTK names a widget by its label, or for a button by what's in it, or by
//! its tooltip where it has one. A row of a list, an entry and a tooltip
//! made as it's asked for name nothing, so those are named here.

use std::cell::{OnceCell, RefCell};
use std::collections::BTreeMap;
use std::rc::Rc;
use std::time::{Duration, Instant};

use gtk::accessible::{Property, Relation};
use gtk::prelude::*;
use gtk::{gio, glib};

use crate::cue::StateMark;
use crate::data::Key;
use crate::i18n;
use crate::shortcuts::Keycaps;

/// Calls `widget` `name`, where nothing it shows says what it's for.
pub fn name(widget: &impl IsA<gtk::Widget>, name: &str) {
    widget.as_ref().update_property(&[Property::Label(name)]);
}

/// Describes `widget` as `text`, which is read after its name.
pub fn describe(widget: &impl IsA<gtk::Widget>, text: &str) {
    widget.as_ref().update_property(&[Property::Description(text)]);
}

/// Keeps the title a program gives the terminal `term` in `scrolled` from
/// being said each time it changes, which a spinner in it does many times a
/// second. VTE describes the terminal as that title, and a screen reader
/// says the new description of what has the focus. What another widget says
/// goes before it, and a scrollbar says nothing.
pub fn leave_out_titles(term: &impl IsA<gtk::Widget>, scrolled: &gtk::ScrolledWindow) {
    term.as_ref().update_relation(&[Relation::DescribedBy(&[scrolled.vscrollbar().upcast_ref()])]);
}

thread_local! {
    /// Whether what `say` says goes anywhere (see `is_heard`).
    static HEARD: OnceCell<bool> = const { OnceCell::new() };
}

/// Whether GTK can reach a screen reader. Where it can't, for want of the
/// accessibility bus, it gives every widget the object its own tests use,
/// and before GTK's commit 209d46ff to announce through that is a crash.
fn is_heard(widget: &gtk::Widget) -> bool {
    gtk::ATContext::create(gtk::AccessibleRole::Generic, widget, &widget.display())
        .is_some_and(|context| context.type_().name() != "GtkTestATContext")
}

/// Has a screen reader say `text` once it's done with what it's saying, for
/// what changes away from the focus and shows only as a mark. Its window
/// says it, as one a screen reader knows: GTK says nothing for a widget
/// that has just come to show. Of several said at once, only the first is
/// heard, so what goes together is one text.
pub fn say(widget: &impl IsA<gtk::Widget>, text: &str) {
    let widget = widget.as_ref();
    if !HEARD.with(|heard| *heard.get_or_init(|| is_heard(widget))) {
        return;
    }
    let priority = gtk::AccessibleAnnouncementPriority::Medium;
    match widget.root().and_downcast::<gtk::Window>() {
        Some(window) => window.announce(text, priority),
        None => widget.announce(text, priority),
    }
}

/// Has what `label` says said as it comes to say it, and each time that
/// changes: how many matches a search has, or that nothing matches.
pub fn say_changes(label: &gtk::Label) {
    let said = Rc::new(RefCell::new(String::new()));
    let look = move |label: &gtk::Label| {
        // Once it's as it stays: it may be shown before it says so.
        let (label, said) = (label.downgrade(), said.clone());
        glib::idle_add_local_once(move || {
            let Some(label) = label.upgrade() else { return };
            let text = if label.is_mapped() { label.text().to_string() } else { String::new() };
            if said.replace(text.clone()) != text && !text.is_empty() {
                say(&label, &text);
            }
        });
    };
    let shown = look.clone();
    label.connect_visible_notify(move |label| shown(label));
    label.connect_label_notify(move |label| look(label));
}

/// How long a card shows before it's read, so that a tap of its keys, which
/// only flashes it, says nothing.
const READ_AFTER: Duration = Duration::from_millis(400);

thread_local! {
    /// What the last card read out said, and when it went, once it has.
    static CARD: RefCell<(Vec<String>, Option<Instant>)> = RefCell::default();
}

/// Has `card`, which shows over the panes while keys are held or waited
/// for, and never takes the focus, read out line by line. Of one that takes
/// the place of another as a key is pressed, only what the other didn't say.
pub fn read_card(card: &impl IsA<gtk::Widget>) {
    let card = card.as_ref();
    let follows = CARD.with_borrow_mut(|(said, gone)| {
        let follows = gone.is_none_or(|gone| gone.elapsed() < Duration::from_millis(50)) && !said.is_empty();
        if !follows {
            said.clear();
        }
        *gone = None;
        follows
    });
    card.connect_unmap(|_| CARD.with_borrow_mut(|(_, gone)| *gone = Some(Instant::now())));
    let weak = card.downgrade();
    glib::timeout_add_local_once(if follows { Duration::ZERO } else { READ_AFTER }, move || {
        let Some(card) = weak.upgrade().filter(|card| card.is_mapped()) else { return };
        let lines = lines_of(&card);
        let was = CARD.with_borrow_mut(|(said, _)| std::mem::replace(said, lines.clone()));
        let new: Vec<String> = lines.into_iter().filter(|line| !was.iter().any(|was| was.starts_with(line))).collect();
        if !new.is_empty() {
            say(&card, &new.join("\n"));
        }
    });
}

/// What `widget` says, a line for each row of a grid and of keys with what
/// they do, with the tooltip of what has one.
fn lines_of(widget: &gtk::Widget) -> Vec<String> {
    let children = || std::iter::successors(widget.first_child(), |child| child.next_sibling());
    let words = |widgets: &mut dyn Iterator<Item = gtk::Widget>| widgets.flat_map(|w| lines_of(&w)).collect::<Vec<_>>();
    let across = widget.downcast_ref::<gtk::Box>().is_some_and(|b| b.orientation() == gtk::Orientation::Horizontal);
    let lines = if widget.is::<gtk::Label>() || widget.accessible_role() == gtk::AccessibleRole::Img {
        vec![words_of(widget)]
    } else if let Some(grid) = widget.downcast_ref::<gtk::Grid>() {
        let mut rows: BTreeMap<i32, Vec<gtk::Widget>> = BTreeMap::new();
        for child in children() {
            rows.entry(grid.query_child(&child).1).or_default().push(child);
        }
        rows.into_values().map(|row| i18n::list(&words(&mut row.into_iter()))).collect()
    } else if widget.is::<Keycaps>() || across && children().all(|child| child.is::<gtk::Label>()) {
        vec![words(&mut children()).join(" ")]
    } else {
        children().flat_map(|child| lines_of(&child)).collect()
    };
    let mut lines: Vec<String> = lines.into_iter().filter(|line| !line.is_empty()).collect();
    if let (Some(line), Some(tip)) = (lines.last_mut(), widget.tooltip_text())
        && *line != tip
    {
        *line = i18n::list(&[line.as_str(), &tip]);
    }
    lines
}

/// Calls each list of tabs in `bar`, one of libadwaita's, `name`.
pub fn name_tab_lists(bar: &impl IsA<gtk::Widget>, called: &str) {
    let bar = bar.as_ref();
    if bar.accessible_role() == gtk::AccessibleRole::TabList {
        name(bar, called);
    }
    std::iter::successors(bar.first_child(), |child| child.next_sibling())
        .for_each(|child| name_tab_lists(&child, called));
}

/// On a widget: what it's called by (see `name_by`).
const PARTS: Key<Vec<glib::WeakRef<gtk::Widget>>> = Key::new("insulr-named-by");
/// On a widget: those it's part of the name of.
const NAMES: Key<Vec<glib::WeakRef<gtk::Widget>>> = Key::new("insulr-names");

/// On a widget: its number among those listed with it.
const NUMBER: Key<usize> = Key::new("insulr-a11y-number");

/// Has `widget`, named by `name_by`, be called by its number `n` first.
pub fn number(widget: &impl IsA<gtk::Widget>, n: usize) {
    let widget = widget.as_ref();
    if NUMBER.get(widget) != Some(n) {
        NUMBER.set(widget, n);
        name_anew(widget);
    }
}

/// Has `widget` be called what those of `parts` that show say, one after
/// the other, and again as that changes. GTK's relation for it reads parts
/// that are hidden too, and GTK says nothing as what one says changes, which
/// leaves a screen reader with the name it read first.
pub fn name_by(widget: &impl IsA<gtk::Widget>, parts: &[&gtk::Widget]) {
    let widget = widget.as_ref();
    PARTS.set(widget, parts.iter().map(|part| part.downgrade()).collect());
    for part in parts {
        let mut names = NAMES.get(*part).unwrap_or_default();
        if names.is_empty() {
            part.connect_visible_notify(said_anew);
            if let Some(label) = part.downcast_ref::<gtk::Label>() {
                label.connect_label_notify(said_anew);
            }
        }
        names.retain(|named| named.upgrade().is_some_and(|named| named != *widget));
        names.push(widget.downgrade());
        NAMES.set(*part, names);
    }
    name_anew(widget);
}

/// Names afresh what `part` is part of the name of, as what it says has
/// changed.
pub fn said_anew(part: &impl IsA<gtk::Widget>) {
    for named in NAMES.get(part.as_ref()).unwrap_or_default() {
        if let Some(named) = named.upgrade() {
            name_anew(&named);
        }
    }
}

fn name_anew(widget: &gtk::Widget) {
    let parts = PARTS.get(widget).unwrap_or_default();
    let said: Vec<String> =
        parts.iter().filter_map(|part| part.upgrade()).map(|part| words_of(&part)).filter(|w| !w.is_empty()).collect();
    let said = i18n::list(&said);
    match NUMBER.get(widget) {
        Some(n) => name(widget, &format!("{n}: {said}")),
        None => name(widget, &said),
    }
}

/// What `part` says while it shows: a label its text, and a mark, a tally or
/// a picture what it's of.
fn words_of(part: &gtk::Widget) -> String {
    if !part.get_visible() {
        return String::new();
    }
    if let Some(label) = part.downcast_ref::<gtk::Label>() {
        return label.text().into();
    }
    if let Some(cue) = part.downcast_ref::<StateMark>().and_then(StateMark::cue) {
        return cue.words();
    }
    match part.downcast_ref::<gtk::Box>().and_then(crate::cue::summary_of) {
        Some(summary) => summary.describe(true),
        None => part.tooltip_text().unwrap_or_default().into(),
    }
}

/// Has `row` be called what's written in it, and what its pictures with a
/// name or a tooltip are of, but not what its buttons say. Those aren't
/// read themselves then: some screen readers read all that's in a row after
/// its name.
pub fn name_row(row: &gtk::ListBoxRow) {
    fn said(w: &gtk::Widget, out: &mut Vec<gtk::Widget>) {
        if w.is::<gtk::Button>() || w.is::<gtk::MenuButton>() {
            return;
        }
        let pictured = w.accessible_role() == gtk::AccessibleRole::Img;
        if w.is::<gtk::Label>() || pictured {
            return out.push(w.clone());
        }
        std::iter::successors(w.first_child(), |c| c.next_sibling()).for_each(|c| said(&c, out));
    }
    let mut parts = Vec::new();
    if let Some(child) = row.child() {
        said(&child, &mut parts);
    }
    // Only before one is shown can it have another role.
    let unread = |part: &&gtk::Widget| part.accessible_role() == gtk::AccessibleRole::Label;
    parts.iter().filter(unread).for_each(|part| part.set_accessible_role(gtk::AccessibleRole::Presentation));
    name_by(row, &parts.iter().collect::<Vec<_>>());
}

/// Calls `entry` what its placeholder says, which GTK doesn't.
pub fn name_entry(entry: &impl IsA<gtk::Editable>) {
    if let Some(said) = entry.property::<Option<String>>("placeholder-text") {
        name(entry.upcast_ref::<gtk::Editable>(), &said);
    }
}

/// Has what's picked in `list` read out while the focus stays in `entry`,
/// as the arrows and what's typed pick.
pub fn picks_from(entry: &impl IsA<gtk::Editable>, list: &gtk::ListBox) {
    name_entry(entry);
    entry.upcast_ref::<gtk::Editable>().update_relation(&[Relation::Controls(&[list.upcast_ref()])]);
    tell_selection(list);
}

/// Has a screen reader told when another row of `list` is picked, and which.
/// GTK says so only of a list, and names only a row, that one has looked at
/// or that has told it of a change of its own, as `make_known` has it do.
pub fn tell_selection(list: &gtk::ListBox) {
    list.connect_map(make_known);
    list.connect_row_selected(|list, row| {
        if let Some(row) = row.filter(|_| list.is_mapped()) {
            make_known(row);
        }
    });
}

fn make_known(widget: &impl IsA<gtk::Widget>) {
    widget.as_ref().update_platform_state(gtk::AccessiblePlatformState::Focusable);
}

/// Puts `widget`, which takes the focus itself, at `at` in `grid`, or with
/// -1 last. The grid wraps it in a child of its own, which would be a stop
/// for Tab too, before the one that does anything.
pub fn put_in(grid: &gtk::FlowBox, widget: &impl IsA<gtk::Widget>, at: i32) {
    grid.insert(widget, at);
    if let Some(child) = widget.as_ref().parent() {
        child.set_focusable(false);
    }
}

/// Has Tab go on from the last link or button of a page to what's after the
/// page. WebKit keeps a text view nobody sees in its own, to work out the
/// keys for editing, which took the focus there and kept every Tab.
pub fn let_tab_leave(view: &webkit::WebView) {
    let mut child = view.first_child();
    while let Some(widget) = child {
        child = widget.next_sibling();
        if widget.is::<gtk::TextView>() {
            widget.set_can_focus(false);
            widget.update_state(&[gtk::accessible::State::Hidden(true)]);
        }
    }
}

/// Has the focus of every window told to a screen reader when it moves to
/// a widget that isn't shown yet: a dialog's entry or a new terminal gets
/// it as it's made. GTK says nothing of a widget it hasn't realized, and
/// nothing once it has.
pub fn follow_focus() {
    fn follow(windows: &gio::ListModel, from: u32, to: u32) {
        for window in (from..to).filter_map(|at| windows.item(at).and_downcast::<gtk::Window>()) {
            window.connect_focus_widget_notify(|window| {
                if let Some(widget) = GtkWindowExt::focus(window).filter(|w| !w.is_mapped()) {
                    tell_once_shown(&widget);
                }
            });
        }
    }
    let windows = gtk::Window::toplevels();
    follow(&windows, 0, windows.n_items());
    windows.connect_items_changed(|windows, at, _, added| follow(windows, at, at + added));
}

fn tell_once_shown(widget: &gtk::Widget) {
    let handler = std::rc::Rc::new(std::cell::Cell::new(None));
    let held = handler.clone();
    handler.set(Some(widget.connect_map(move |widget| {
        if let Some(handler) = held.take() {
            widget.disconnect(handler);
        }
        // Once what it's in is shown too.
        let widget = widget.downgrade();
        glib::idle_add_local_once(move || {
            if let Some(widget) = widget.upgrade().filter(|w| w.has_focus()) {
                widget.update_platform_state(gtk::AccessiblePlatformState::Focused);
            }
        });
    })));
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::closed::{alone, started};

    #[test]
    fn nothing_is_said_where_gtk_cannot_say_it() {
        alone("a11y::tests::nothing_is_said_where_gtk_cannot_say_it", || {
            // As it is by itself without an accessibility bus.
            // SAFETY: no other thread of this process reads or sets it now.
            unsafe { std::env::set_var("GTK_A11Y", "test") };
            if started() {
                let label = gtk::Label::new(None);
                let window = gtk::Window::builder().child(&label).build();
                window.present();
                say(&label, "Copied");
                assert!(!is_heard(label.upcast_ref()));
            }
        });
    }
}
