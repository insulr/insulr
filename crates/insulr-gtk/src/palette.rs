//! The command palette: every command the window has, and the workspaces,
//! profiles, tabs and panes to go to, found by typing a few letters of
//! them. Items that go to a pane show it beside the list while picked.
//!
//! A list can also keep its own order as what's typed narrows it, say more
//! of each item, keep some under a fold at its end and be made afresh
//! while it's open, as the queue of panes that want a person does
//! (`open_list`). Several lists can share a dialog, with a switch between
//! them along its top, as the queue and the notification history do
//! (`open_lists`).
//!
//! Shift+Enter opens a preview of the pane an item goes to (see
//! `window::peek`), and once that closes, the next item is picked.
//! Ctrl+Enter asks for new keys for the command picked, as the Shortcuts
//! page does.

use std::cell::{Cell, RefCell};
use std::rc::{Rc, Weak};

use adw::prelude::*;
use gtk::{gdk, glib};

use crate::data::keep;
use crate::i18n::{self, Said, Text, gettext, gettext_noop, pgettext};
use crate::window::{ALL_PROFILES, App, Left, asking};
use crate::{editing, panes, shortcuts};

pub type Run = Box<dyn Fn(&Rc<App>)>;
/// What a button along a list's top does, and when it does anything,
/// given the entries.
pub type Press = Rc<dyn Fn(&Rc<App>)>;
pub type When = fn(&[Entry]) -> bool;

/// What makes a list's entries.
pub type Source = Rc<dyn Fn(&Rc<App>) -> Vec<Entry>>;

pub struct Item {
    pub title: String,
    /// What kind of thing it is, shown beside it.
    pub group: String,
    /// Its keys, as they read, such as "Ctrl+Shift+T".
    pub keys: Option<String>,
    /// The shortcut it runs, by its name, whose keys Ctrl+Enter changes.
    pub shortcut: Option<&'static str>,
    pub run: Run,
    /// The pane it goes to, or that what it goes to shows, to show beside
    /// the list while it's picked.
    pub preview: Option<glib::WeakRef<gtk::Widget>>,
    /// The pane it goes to, which Shift+Enter previews instead.
    pub pane: Option<glib::WeakRef<gtk::Widget>>,
}

/// An item that says more of itself, in a list `open_list` shows.
pub struct Entry {
    pub item: Item,
    /// Which it is, to keep it picked as the list is made afresh.
    pub id: String,
    /// Before its title.
    pub mark: Option<Mark>,
    /// A line under its title.
    pub detail: Option<String>,
    /// After its group, such as how long it has waited.
    pub age: Option<String>,
    /// Kept under the fold at the end of the list, until that's opened or
    /// something is typed.
    pub folded: bool,
    /// What Delete does to it, and Shift+Delete.
    pub dismiss: Option<Run>,
    pub later: Option<Run>,
    /// Its title is bold, as what hasn't been read yet.
    pub unread: bool,
    /// It's grayed, as what goes to a pane that has closed.
    pub gone: bool,
    /// The heading it's listed under, which the first of a run of entries
    /// with the same one shows above it.
    pub section: Option<Text>,
}

/// An icon before an entry's title, the CSS classes that color it, and
/// what it says under the pointer.
pub struct Mark {
    pub icon: &'static str,
    pub classes: Vec<String>,
    pub tooltip: String,
    /// The state mark it is, drawn in place of the icon (see `cue`).
    pub cue: Option<crate::cue::Cue>,
}

impl Mark {
    /// The widget that shows it, as wide as a mark is.
    pub fn widget(&self) -> gtk::Widget {
        let widget: gtk::Widget = match self.cue {
            Some(cue) => {
                let mark = crate::cue::StateMark::new();
                mark.set_cue(Some(cue));
                mark.add_css_class(cue.class());
                mark.upcast()
            }
            None => gtk::Image::from_icon_name(self.icon).upcast(),
        };
        widget.add_css_class("palette-mark");
        for class in &self.classes {
            widget.add_css_class(class);
        }
        widget.set_tooltip_text(Some(&self.tooltip));
        widget
    }
}

impl From<Item> for Entry {
    fn from(item: Item) -> Entry {
        Entry {
            item,
            id: String::new(),
            mark: None,
            detail: None,
            age: None,
            folded: false,
            dismiss: None,
            later: None,
            unread: false,
            gone: false,
            section: None,
        }
    }
}

/// A list of panes and where they are, made afresh as what it lists
/// changes, which can list every profile's panes or only the window's
/// profile's (`App::all_profiles`), as a check button along its top and
/// a shortcut choose.
pub struct List {
    pub title: Text,
    /// What the switch between the lists of a dialog calls it.
    pub name: Text,
    pub placeholder: Text,
    /// What it says while it has nothing in it but what's folded.
    pub empty: Option<Text>,
    /// A line at its foot, such as what the keys do.
    pub hint: String,
    /// What the fold says, given how many entries are under it.
    pub fold: Option<fn(usize) -> String>,
    /// Makes its entries: as it opens, and each time it's made afresh.
    pub entries: Source,
    /// Keeps the entries' order as what's typed narrows them, rather than
    /// putting the best match first.
    pub in_order: bool,
    /// Its entries can be put aside, and a button that says this clears
    /// them all.
    pub clears: Option<Text>,
    /// Each entry that can be put aside has a button for that, which says
    /// this, while the pointer is on it or it's picked.
    pub row_clear: Option<Text>,
    /// How many lines the line under an entry's title can take.
    pub detail_lines: i32,
    /// Buttons along its top, before the one that clears it.
    pub buttons: Vec<Button>,
}

/// A button along a list's top.
pub struct Button {
    pub icon: &'static str,
    pub tooltip: String,
    pub when: When,
    pub run: Press,
    /// It goes somewhere, so the list closes first.
    pub closes: bool,
}

/// Makes a list `open_list` opened afresh.
pub struct Refill(Weak<Palette>);

impl Refill {
    /// Makes the list afresh, keeping the entry picked if it's still
    /// there. False once the list has closed.
    pub fn refill(&self) -> bool {
        match self.0.upgrade() {
            Some(palette) if palette.dialog.upgrade().is_some() => {
                palette.refill(palette.picked());
                true
            }
            _ => false,
        }
    }
}

/// How many matches the list shows.
const SHOWN: usize = 200;

/// What a row of the list is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Slot {
    Entry(usize),
    /// The fold, which opens and closes on what's under it.
    Fold,
}

/// The row picked, and where it was.
struct Picked {
    was: Was,
    index: i32,
}

/// What a row picked was, to pick it again once the list is made afresh.
enum Was {
    /// The entry with this id.
    Entry(String),
    Fold,
    /// Whatever is where it was.
    There,
}

struct Palette {
    app: Rc<App>,
    me: Weak<Palette>,
    /// Keeps the entries' order as what's typed narrows them, rather than
    /// putting the best match first.
    in_order: bool,
    source: Option<Source>,
    fold: Option<fn(usize) -> String>,
    /// What `empty` says while nothing but what's folded is listed.
    empty_text: Option<Text>,
    entries: RefCell<Vec<Entry>>,
    /// What the entries show, to make the rows afresh only when that
    /// changes.
    shows: RefCell<String>,
    rows: RefCell<Vec<Slot>>,
    /// The heading each row is under, for the first of each run to show.
    sections: RefCell<Vec<Option<String>>>,
    /// Lists its entries under their groups while nothing is typed, as the
    /// command palette does, and leaves the group to the card beside the
    /// list rather than naming it on each row.
    grouped: bool,
    unfolded: Cell<bool>,
    dialog: glib::WeakRef<adw::Dialog>,
    entry: gtk::SearchEntry,
    list: gtk::ListBox,
    scroll: gtk::ScrolledWindow,
    empty: gtk::Label,
    picture: gtk::Picture,
    caption: gtk::Label,
    /// Beside the list in place of the picture, for an entry with no pane
    /// to show: what it does, at length, and its keys.
    about: About,
    /// Clears the list, in one whose entries can be put aside.
    clear: Option<gtk::Button>,
    /// What each entry's own button that puts it aside says, if it has one.
    row_clear: Option<Text>,
    detail_lines: i32,
    /// The list's own buttons, and when each does anything.
    buttons: Vec<(gtk::Button, When)>,
    /// Lists every profile's panes, in a list of panes, while there are
    /// several profiles.
    profiles: Option<gtk::CheckButton>,
    /// The switch between the lists of its dialog, when it has others.
    pages: Option<adw::ToggleGroup>,
}

/// What the palette says of changing a command's keys.
const CHANGE_KEYS_HINT: Text = gettext_noop("Ctrl+Enter sets the keys of the command picked");

/// What clears a list, as its keys read.
// Translators: Keys, named as GTK names them in the user's language.
pub const CLEAR_KEYS: Text = gettext_noop("Ctrl+Shift+Delete");
/// What switches to a dialog's next and previous lists.
// Translators: Keys, named as GTK names them in the user's language.
pub const SWITCH_KEYS: Text = gettext_noop("Ctrl+Tab");

/// How wide the list is at least, with the preview column beside it.
const LIST_WIDTH: i32 = 580;
/// How wide the preview column is at least.
const PREVIEW_COLUMN_WIDTH: i32 = 360;

pub fn open(app: &Rc<App>, title: Said, placeholder: &str, items: Vec<Item>) {
    let previews = items.iter().any(|item| item.preview.is_some());
    let entries = items.into_iter().map(command_entry).collect();
    let dialog = new_dialog(title, previews);
    let (palette, view) = page(app, &dialog, placeholder, previews, None, entries, None);
    present(app, &dialog, view.upcast_ref(), vec![palette], 0);
}

/// Opens `list`. What it gives back makes it afresh while it's open.
pub fn open_list(app: &Rc<App>, list: List) -> Refill {
    open_lists(app, vec![list], 0).remove(0)
}

/// Opens `lists` in one dialog, the one at `first` showing, with a switch
/// between them along the top when there are several. What it gives back
/// makes each afresh while it's open.
pub fn open_lists(app: &Rc<App>, lists: Vec<List>, first: usize) -> Vec<Refill> {
    let first = first.min(lists.len().saturating_sub(1));
    let dialog = new_dialog(lists[first].title.said(), true);
    let stack = gtk::Stack::builder().transition_type(gtk::StackTransitionType::Crossfade).build();
    let mut palettes = Vec::new();
    let mut views = Vec::new();
    let mut groups: Vec<adw::ToggleGroup> = Vec::new();
    for (at, list) in lists.iter().enumerate() {
        let group = (lists.len() > 1).then(|| {
            let group = adw::ToggleGroup::builder().css_classes(["round"]).valign(gtk::Align::Center).build();
            for other in &lists {
                group.add(adw::Toggle::builder().name(other.name.english()).label(other.name.get()).build());
            }
            group.set_active(at as u32);
            group.set_tooltip_text(Some(&gettext!("Switch lists ({keys})", keys = SWITCH_KEYS.get())));
            group
        });
        let entries = (list.entries)(app);
        let (palette, view) = page(app, &dialog, &list.placeholder.get(), true, Some(list), entries, group.clone());
        palettes.push(palette);
        views.push(view);
        groups.extend(group);
    }
    if let [only] = views.as_slice() {
        let refills = vec![Refill(Rc::downgrade(&palettes[0]))];
        present(app, &dialog, only.upcast_ref(), palettes, 0);
        return refills;
    }
    for (view, list) in views.iter().zip(&lists) {
        stack.add_named(view, Some(list.name.english()));
    }
    stack.set_visible_child_name(lists[first].name.english());
    // Each list's switch shows the one picked, and the others' follow.
    let names: Rc<Vec<(&'static str, Text)>> = Rc::new(lists.iter().map(|l| (l.name.english(), l.title)).collect());
    let weak_groups: Rc<Vec<glib::WeakRef<adw::ToggleGroup>>> = Rc::new(groups.iter().map(|g| g.downgrade()).collect());
    let weak_palettes: Rc<Vec<Weak<Palette>>> = Rc::new(palettes.iter().map(Rc::downgrade).collect());
    for group in &groups {
        let (names, groups, palettes) = (names.clone(), weak_groups.clone(), weak_palettes.clone());
        let (stack, dialog) = (stack.downgrade(), dialog.downgrade());
        group.connect_active_notify(move |group| {
            let at = group.active();
            for other in groups.iter().filter_map(|other| other.upgrade()).filter(|other| other != group) {
                if other.active() != at {
                    other.set_active(at);
                }
            }
            let (Some(&(name, title)), Some(stack), Some(dialog)) =
                (names.get(at as usize), stack.upgrade(), dialog.upgrade())
            else {
                return;
            };
            if stack.visible_child_name().as_deref() == Some(name) {
                return;
            }
            stack.set_visible_child_name(name);
            asking::titled(&dialog, title.said());
            if let Some(palette) = palettes.get(at as usize).and_then(Weak::upgrade) {
                palette.entry.grab_focus();
                palette.entry.set_position(-1);
            }
        });
    }
    let refills = palettes.iter().map(|palette| Refill(Rc::downgrade(palette))).collect();
    present(app, &dialog, stack.upcast_ref(), palettes, first);
    refills
}

fn new_dialog(title: Said, previews: bool) -> adw::Dialog {
    let dialog = adw::Dialog::builder()
        .content_width(if previews { 1000 } else { 620 })
        .content_height(if previews { 540 } else { 460 })
        .css_classes(["palette"])
        .build();
    asking::titled(&dialog, title);
    dialog
}

/// Shows `dialog` with `content`, the page of each of `palettes`, over
/// `app`'s window in use, with the one at `first` taking what's typed, in
/// place of a palette shown already rather than over it.
fn present(app: &Rc<App>, dialog: &adw::Dialog, content: &gtk::Widget, palettes: Vec<Rc<Palette>>, first: usize) {
    for shown in app.dialogs_up().iter().filter(|shown| shown.has_css_class("palette")) {
        shown.force_close();
    }
    dialog.set_child(Some(content));
    close_from_outside(dialog, content);
    shortcuts::follow_keys(dialog);
    let entry = palettes.get(first).map(|palette| palette.entry.clone());
    // The dialog keeps them, and what they hold of the dialog holds it
    // weakly, so they go with the dialog.
    keep(dialog, "insulr-palette", palettes);
    dialog.present(Some(&app.window_in_use()));
    if let Some(entry) = entry {
        entry.grab_focus();
    }
}

/// A list's page of `dialog`: what's typed along its top, then the list,
/// and with `previews`, beside it the pane the item picked goes to.
/// `pages` is the switch between the dialog's lists, when it has others.
/// Over a window too narrow for both columns the list has the width to
/// itself, for as long as the dialog is up: changing that under it would
/// take the focus from what's typed.
fn page(
    app: &Rc<App>,
    dialog: &adw::Dialog,
    placeholder: &str,
    previews: bool,
    list_of: Option<&List>,
    entries: Vec<Entry>,
    pages: Option<adw::ToggleGroup>,
) -> (Rc<Palette>, adw::ToolbarView) {
    let entry = gtk::SearchEntry::builder().placeholder_text(placeholder).search_delay(0).hexpand(true).build();
    let list = gtk::ListBox::builder().css_classes(["palette-list"]).build();
    crate::a11y::picks_from(&entry, &list);
    let scroll =
        gtk::ScrolledWindow::builder().child(&list).hscrollbar_policy(gtk::PolicyType::Never).vexpand(true).build();
    let narrow = app.window_in_use().width() < LIST_WIDTH + PREVIEW_COLUMN_WIDTH;
    let column = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .width_request(if narrow { -1 } else { LIST_WIDTH })
        .hexpand(narrow)
        .build();
    let empty = gtk::Label::builder().visible(false).wrap(true).css_classes(["dim-label", "palette-empty"]).build();
    crate::a11y::say_changes(&empty);
    column.append(&empty);
    column.append(&scroll);
    let keys_hint = entries.iter().any(|entry| entry.item.shortcut.is_some()).then(|| CHANGE_KEYS_HINT.get());
    if let Some(hint) = list_of.map(|list| list.hint.clone()).filter(|hint| !hint.is_empty()).or(keys_hint) {
        let hint = gtk::Label::builder()
            .label(hint)
            .wrap(true)
            .xalign(0.0)
            .css_classes(["caption", "dim-label", "palette-hint"])
            .build();
        column.append(&hint);
    }
    // Beside the list, the pane the item picked goes to, when there are
    // such items.
    let picture = gtk::Picture::builder()
        .content_fit(gtk::ContentFit::Contain)
        .can_shrink(true)
        .hexpand(true)
        .vexpand(true)
        .build();
    let caption = gtk::Label::builder().xalign(0.0).wrap(true).css_classes(["caption", "dim-label"]).build();
    let about = About::new();
    let preview = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(8)
        .width_request(PREVIEW_COLUMN_WIDTH)
        .hexpand(true)
        .css_classes(["palette-preview"])
        .build();
    preview.append(&picture);
    preview.append(&caption);
    preview.append(&about.card);
    let body = gtk::Box::builder().build();
    body.append(&column);
    if previews && !narrow {
        body.append(&preview);
    }
    // Along the top, the switch between the dialog's lists if it has
    // others, then what's typed, all the way to the close button at the
    // dialog's corner, and the list's own buttons and in a list whose
    // entries can be put aside, the button that clears it, drawn alike. A
    // header bar would keep what's typed in its middle.
    let top = gtk::Box::builder().spacing(6).css_classes(["palette-top"]).build();
    if let Some(pages) = &pages {
        top.append(pages);
    }
    top.append(&entry);
    // In a list of panes, while there's another profile, whether it lists
    // that one's too.
    let profiles = list_of.filter(|_| app.has_other_profiles()).map(|_| {
        let check = gtk::CheckButton::builder()
            .label(gettext("All profiles"))
            .active(app.all_profiles())
            .tooltip_text(shortcuts::hinted(
                gettext("List every profile's panes, not only this profile's"),
                ALL_PROFILES,
            ))
            .build();
        top.append(&check);
        check
    });
    let mut buttons = Vec::new();
    for button in list_of.map(|list| list.buttons.as_slice()).unwrap_or_default() {
        let widget =
            gtk::Button::builder().icon_name(button.icon).tooltip_text(&button.tooltip).css_classes(["flat"]).build();
        top.append(&widget);
        buttons.push((widget, button.when, button.run.clone(), button.closes));
    }
    let clear = list_of.and_then(|list| list.clears).map(|said| {
        let clear = gtk::Button::builder()
            .icon_name("user-trash-symbolic")
            .tooltip_text(i18n::with_keys(&said.get(), &CLEAR_KEYS.get()))
            .css_classes(["flat"])
            .build();
        top.append(&clear);
        clear
    });
    let close = gtk::Button::builder()
        .icon_name("window-close-symbolic")
        .tooltip_text(pgettext("an action", "Close"))
        .css_classes(["flat"])
        .build();
    top.append(&close);
    let view = adw::ToolbarView::new();
    view.add_top_bar(&top);
    view.set_content(Some(&body));

    let palette = Rc::new_cyclic(|me| Palette {
        app: app.clone(),
        me: me.clone(),
        in_order: list_of.is_some_and(|list| list.in_order),
        source: list_of.map(|list| list.entries.clone()),
        fold: list_of.and_then(|list| list.fold),
        empty_text: list_of.and_then(|list| list.empty),
        shows: RefCell::new(shows(&entries)),
        entries: RefCell::new(entries),
        rows: RefCell::default(),
        sections: RefCell::default(),
        grouped: list_of.is_none(),
        unfolded: Cell::new(false),
        dialog: dialog.downgrade(),
        entry: entry.clone(),
        list: list.clone(),
        scroll,
        empty,
        picture,
        caption,
        about,
        clear: clear.clone(),
        row_clear: list_of.and_then(|list| list.row_clear),
        // The command palette's say all they do.
        detail_lines: list_of.map_or(0, |list| list.detail_lines.max(1)),
        buttons: buttons.iter().map(|(widget, when, ..)| (widget.clone(), *when)).collect(),
        profiles: profiles.clone(),
        pages,
    });
    let weak = Rc::downgrade(&palette);
    let with = move |f: &dyn Fn(&Palette)| {
        if let Some(palette) = weak.upgrade() {
            f(&palette);
        }
    };
    // The first of each run of rows under a heading shows it.
    let on_header = with.clone();
    list.set_header_func(move |row, before| {
        on_header(&|p| {
            let sections = p.sections.borrow();
            let of =
                |row: &gtk::ListBoxRow| usize::try_from(row.index()).ok().and_then(|i| sections.get(i).cloned()?);
            match of(row).filter(|section| before.and_then(of).as_ref() != Some(section)) {
                Some(section) => row.set_header(Some(&heading(&section))),
                None => row.set_header(None::<&gtk::Widget>),
            }
        })
    });
    let on_selected = with.clone();
    list.connect_row_selected(move |_, row| on_selected(&|p| p.show_preview(row)));
    palette.fill(None);
    let on_typed = with.clone();
    entry.connect_search_changed(move |_| on_typed(&|p| p.fill(None)));
    let on_activate = with.clone();
    entry.connect_activate(move |_| on_activate(&|p| p.activate(p.list.selected_row().map_or(0, |r| r.index()))));
    let on_row = with.clone();
    list.connect_row_activated(move |_, row| on_row(&|p| p.activate(row.index())));
    if let Some(check) = &profiles {
        let on_toggled = with.clone();
        check.connect_toggled(move |check| {
            let on = check.is_active();
            on_toggled(&|p| {
                p.app.set_all_profiles(on);
                p.refill(p.picked());
            })
        });
    }
    if let Some(clear) = &clear {
        let on_clear = with.clone();
        clear.connect_clicked(move |_| {
            on_clear(&|p| {
                p.clear();
            })
        });
    }
    for (widget, _, run, closes) in buttons {
        let on_clicked = with.clone();
        widget.connect_clicked(move |_| {
            on_clicked(&|p| {
                if closes {
                    if let Some(dialog) = p.dialog.upgrade() {
                        dialog.close();
                    }
                    // Once the focus is back where it was.
                    let (app, run) = (p.app.clone(), run.clone());
                    glib::idle_add_local_once(move || run(&app));
                } else {
                    run(&p.app);
                    p.refill(p.picked());
                }
            })
        });
    }
    entry.connect_stop_search(glib::clone!(
        #[weak]
        dialog,
        move |_| {
            dialog.close();
        }
    ));
    close.connect_clicked(glib::clone!(
        #[weak]
        dialog,
        move |_| {
            dialog.close();
        }
    ));

    // Up, Down, Ctrl+N, Ctrl+P and Page Up/Down move through the list while
    // typing, a shell's keys edit what's typed, and Delete and Shift+Delete
    // do what a list's entries do with them.
    let keys = gtk::EventControllerKey::new();
    keys.set_propagation_phase(gtk::PropagationPhase::Capture);
    let weak = Rc::downgrade(&palette);
    keys.connect_key_pressed(move |_, key, _, state| match weak.upgrade() {
        Some(palette) => palette.key(key, state),
        None => glib::Propagation::Proceed,
    });
    entry.add_controller(keys);
    (palette, view)
}

/// Has a press beside `content`, what `dialog` shows, close it. Such a
/// press goes to the dialog, which covers the window behind, and not to
/// the window.
fn close_from_outside(dialog: &adw::Dialog, content: &gtk::Widget) {
    let outside = gtk::GestureClick::new();
    // Before what's under the press, such as the handle that drags the
    // window, can take it.
    outside.set_propagation_phase(gtk::PropagationPhase::Capture);
    outside.connect_pressed(glib::clone!(
        #[weak]
        dialog,
        #[weak]
        content,
        move |gesture, _, x, y| {
            let point = gtk::graphene::Point::new(x as f32, y as f32);
            if content.compute_bounds(&dialog).is_some_and(|bounds| bounds.contains_point(&point)) {
                return;
            }
            gesture.set_state(gtk::EventSequenceState::Claimed);
            dialog.close();
        }
    ));
    dialog.add_controller(outside);
}

impl Palette {
    /// Lists the entries that match what's typed, and picks `keep` if it's
    /// still listed, else the row where it was, else the first.
    fn fill(&self, keep: Option<Picked>) {
        let query = self.entry.text();
        let typed = !query.trim().is_empty();
        let entries = self.entries.borrow();
        let open = typed || self.unfolded.get();
        let mut matches: Vec<(i32, usize)> = entries
            .iter()
            .enumerate()
            .filter(|(_, entry)| open || !entry.folded)
            .filter_map(|(i, entry)| found(&query, entry).map(|s| (s, i)))
            .collect();
        if !self.in_order {
            // Best first; ties keep the items' own order.
            matches.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(&b.1)));
        }
        let headed = self.grouped && !typed && groups(&entries).len() > 1;
        if headed {
            // Each group where its first entry is, its entries together.
            let order = groups(&entries);
            let rank = |i: usize| order.iter().position(|g| *g == entries[i].item.group).unwrap_or(usize::MAX);
            matches.sort_by_key(|(_, i)| (rank(*i), *i));
        }
        let mut rows: Vec<Slot> = Vec::new();
        for (_, i) in matches.into_iter().take(SHOWN) {
            if entries[i].folded && !typed && !rows.contains(&Slot::Fold) {
                rows.push(Slot::Fold);
            }
            rows.push(Slot::Entry(i));
        }
        let folded = entries.iter().filter(|entry| entry.folded).count();
        if self.fold.is_some() && folded > 0 && !typed && !rows.contains(&Slot::Fold) {
            rows.push(Slot::Fold);
        }
        self.list.remove_all();
        // For the rows' headings, as they're added.
        *self.sections.borrow_mut() = rows
            .iter()
            .map(|slot| match slot {
                Slot::Entry(i) if headed => Some(entries[*i].item.group.clone()),
                Slot::Entry(i) => entries[*i].section.map(Text::get),
                Slot::Fold => None,
            })
            .collect();
        for slot in &rows {
            self.list.append(&match slot {
                Slot::Entry(i) => {
                    let entry = &entries[*i];
                    let clear =
                        self.row_clear.filter(|_| entry.dismiss.is_some()).map(|said| self.clear_button(&said.get()));
                    row(entry, self.detail_lines, !self.grouped, clear)
                }
                Slot::Fold => self.fold_row(folded),
            });
        }
        if let Some(empty) = self.empty_text {
            let listed =
                |folded: bool| rows.iter().any(|s| matches!(s, Slot::Entry(i) if entries[*i].folded == folded));
            let said = match typed {
                true => (!listed(false) && !listed(true)).then_some(gettext("Nothing matches")),
                false => (!listed(false)).then_some(empty.get()),
            };
            self.empty.set_visible(said.is_some());
            self.empty.set_label(&said.unwrap_or_default());
        }
        if let Some(clear) = &self.clear {
            clear.set_sensitive(rows.iter().any(|s| matches!(s, Slot::Entry(i) if entries[*i].dismiss.is_some())));
        }
        for (button, when) in &self.buttons {
            button.set_sensitive(when(&entries));
        }
        drop(entries);
        *self.rows.borrow_mut() = rows;
        let at = keep.and_then(|keep| self.find(&keep)).unwrap_or(0);
        if let Some(row) = self.list.row_at_index(at) {
            self.list.select_row(Some(&row));
            self.keep_in_view(&row);
        }
    }

    /// The row `keep` was: its entry's or the fold's, else the one where
    /// it was.
    fn find(&self, keep: &Picked) -> Option<i32> {
        let (rows, entries) = (self.rows.borrow(), self.entries.borrow());
        let at = rows.iter().position(|slot| match (slot, &keep.was) {
            (Slot::Fold, Was::Fold) => true,
            (Slot::Entry(i), Was::Entry(id)) => !id.is_empty() && entries[*i].id == *id,
            _ => false,
        });
        let last = i32::try_from(rows.len()).ok()?.checked_sub(1)?;
        Some(at.and_then(|at| i32::try_from(at).ok()).unwrap_or(keep.index.min(last)))
    }

    /// What the selected row is.
    fn slot(&self) -> Option<Slot> {
        let index = usize::try_from(self.list.selected_row()?.index()).ok()?;
        self.rows.borrow().get(index).copied()
    }

    fn picked(&self) -> Option<Picked> {
        let index = self.list.selected_row()?.index();
        let was = match self.slot()? {
            Slot::Entry(i) => Was::Entry(self.entries.borrow().get(i)?.id.clone()),
            Slot::Fold => Was::Fold,
        };
        Some(Picked { was, index })
    }

    /// Makes the entries afresh, as the list's source has them now, and
    /// the rows when what they show has changed, picking `keep`.
    fn refill(&self, keep: Option<Picked>) {
        let Some(source) = &self.source else { return };
        let entries = source(&self.app);
        let same = *self.shows.borrow() == shows(&entries);
        *self.shows.borrow_mut() = shows(&entries);
        *self.entries.borrow_mut() = entries;
        if !same {
            self.fill(keep);
        }
    }

    /// Does what the row at `index` is for: goes where its entry goes, or
    /// opens or closes the fold.
    fn activate(&self, index: i32) {
        let slot = usize::try_from(index).ok().and_then(|i| self.rows.borrow().get(i).copied());
        match slot {
            Some(Slot::Fold) => {
                self.unfolded.set(!self.unfolded.get());
                self.fill(Some(Picked { was: Was::Fold, index }));
            }
            Some(Slot::Entry(i)) => {
                // Taken out, so nothing it does can drop it as it runs.
                let run = std::mem::replace(&mut self.entries.borrow_mut()[i].item.run, Box::new(|_| {}));
                if let Some(dialog) = self.dialog.upgrade() {
                    dialog.close();
                }
                // Once the focus is back where it was.
                let app = self.app.clone();
                glib::idle_add_local_once(move || run(&app));
            }
            None => {}
        }
    }

    /// Does to the entry picked what Delete does, or with `later`
    /// Shift+Delete, and makes the list afresh with the row where it was
    /// picked, so the next is. False when it has nothing for that.
    fn act(&self, later: bool) -> bool {
        let (Some(Slot::Entry(i)), Some(row)) = (self.slot(), self.list.selected_row()) else { return false };
        let act = {
            let mut entries = self.entries.borrow_mut();
            let entry = &mut entries[i];
            if later { entry.later.take() } else { entry.dismiss.take() }
        };
        let Some(act) = act else { return false };
        act(&self.app);
        self.refill(Some(Picked { was: Was::There, index: row.index() }));
        true
    }

    /// Does what Delete does to every entry listed, then makes the list
    /// afresh. False when none has anything for that.
    fn clear(&self) -> bool {
        let acts: Vec<Run> = {
            let rows = self.rows.borrow();
            let mut entries = self.entries.borrow_mut();
            rows.iter()
                .filter_map(|slot| match slot {
                    Slot::Entry(i) => entries.get_mut(*i)?.dismiss.take(),
                    Slot::Fold => None,
                })
                .collect()
        };
        if acts.is_empty() {
            return false;
        }
        for act in acts {
            act(&self.app);
        }
        self.refill(Some(Picked { was: Was::There, index: 0 }));
        true
    }

    /// Whether the cursor is at the end of what's typed, where Delete has
    /// nothing to delete.
    fn at_end(&self) -> bool {
        let length = i32::try_from(self.entry.text().chars().count()).unwrap_or(i32::MAX);
        self.entry.selection_bounds().is_none() && self.entry.position() >= length
    }

    /// Previews the pane the entry picked goes to, and once the preview has
    /// closed, picks the next: Shift+Enter. A pane in sight is gone to, as
    /// Enter would, and an entry that goes to none does what Enter does.
    fn preview_pane(self: &Rc<Self>) {
        let Some(row) = self.list.selected_row() else { return };
        let index = row.index();
        let previewed = match self.slot() {
            Some(Slot::Entry(i)) => {
                let entries = self.entries.borrow();
                entries[i].item.pane.as_ref().and_then(|leaf| leaf.upgrade()).map(|leaf| (leaf, entries[i].id.clone()))
            }
            _ => None,
        };
        let Some((leaf, id)) = previewed.filter(|(leaf, _)| !panes::in_sight(leaf)) else {
            return self.activate(index);
        };
        let palette = Rc::downgrade(self);
        self.app.preview_pane(
            &leaf,
            Box::new(move |left| {
                let Some(palette) = palette.upgrade() else { return };
                match left {
                    Left::Back => palette.after_preview(index, &id),
                    Left::Elsewhere => {
                        if let Some(dialog) = palette.dialog.upgrade() {
                            dialog.close();
                        }
                    }
                }
            }),
        );
    }

    /// Picks the row after the one at `index`, whose entry had `id`, which
    /// was previewed and is back, unless it has left the list, which put
    /// the next where it was.
    fn after_preview(&self, index: i32, id: &str) {
        let still = self.list.selected_row().map(|r| r.index()) == Some(index)
            && match usize::try_from(index).ok().and_then(|i| self.rows.borrow().get(i).copied()) {
                Some(Slot::Entry(i)) => self.entries.borrow().get(i).is_some_and(|entry| entry.id == id),
                _ => false,
            };
        let next = if still { index + 1 } else { index };
        let picked = self.list.selected_row();
        if let Some(row) = self.list.row_at_index(next).or_else(|| picked.clone()) {
            match picked.as_ref() == Some(&row) {
                // What it shows now: picking another shows that anyway.
                true => self.show_preview(Some(&row)),
                false => self.list.select_row(Some(&row)),
            }
            self.keep_in_view(&row);
        }
        // As it was typed, rather than all of it selected.
        self.entry.grab_focus();
        self.entry.set_position(-1);
    }

    fn key(self: &Rc<Self>, key: gdk::Key, state: gdk::ModifierType) -> glib::Propagation {
        use gdk::ModifierType as M;
        let held = state & (M::CONTROL_MASK | M::ALT_MASK | M::SHIFT_MASK | M::SUPER_MASK);
        let delete = matches!(key, gdk::Key::Delete | gdk::Key::KP_Delete);
        let step = match key {
            gdk::Key::Down | gdk::Key::KP_Down => 1,
            gdk::Key::Up | gdk::Key::KP_Up => -1,
            gdk::Key::Page_Down | gdk::Key::KP_Page_Down => 10,
            gdk::Key::Page_Up | gdk::Key::KP_Page_Up => -10,
            gdk::Key::Return | gdk::Key::KP_Enter | gdk::Key::ISO_Enter if held == M::SHIFT_MASK => {
                self.preview_pane();
                return glib::Propagation::Stop;
            }
            gdk::Key::Return | gdk::Key::KP_Enter | gdk::Key::ISO_Enter
                if held == M::CONTROL_MASK && self.change_keys() =>
            {
                return glib::Propagation::Stop;
            }
            _ if self.profiles.is_some() && shortcuts::pressed(ALL_PROFILES, key, state) => {
                if let Some(check) = &self.profiles {
                    check.set_active(!check.is_active());
                }
                return glib::Propagation::Stop;
            }
            // As in fzf and the shell's history. Ctrl+J and Ctrl+K aren't,
            // as Ctrl+K deletes to the end of what's typed.
            _ if held == M::CONTROL_MASK && key.to_lower() == gdk::Key::n => 1,
            _ if held == M::CONTROL_MASK && key.to_lower() == gdk::Key::p => -1,
            _ if delete && held.is_empty() && self.at_end() && self.act(false) => return glib::Propagation::Stop,
            _ if delete && held == M::SHIFT_MASK && self.act(true) => return glib::Propagation::Stop,
            _ if delete && held == M::CONTROL_MASK | M::SHIFT_MASK && self.clear() => return glib::Propagation::Stop,
            gdk::Key::Tab | gdk::Key::ISO_Left_Tab | gdk::Key::KP_Tab
                if held & !M::SHIFT_MASK == M::CONTROL_MASK && self.switch_page(held.contains(M::SHIFT_MASK)) =>
            {
                return glib::Propagation::Stop;
            }
            _ if editing::key(&self.entry, key, state) => return glib::Propagation::Stop,
            _ => return glib::Propagation::Proceed,
        };
        // Rows, without the headings among them.
        let count = self.rows.borrow().len() as i32;
        if count == 0 {
            return glib::Propagation::Stop;
        }
        let at = self.list.selected_row().map_or(0, |r| r.index());
        let next = (at + step).clamp(0, count - 1);
        if let Some(row) = self.list.row_at_index(next) {
            self.list.select_row(Some(&row));
            self.keep_in_view(&row);
        }
        glib::Propagation::Stop
    }

    /// Asks for new keys for the shortcut the entry picked runs, as the
    /// Shortcuts page does, then shows them, and those of any other it took
    /// them from. False when it runs none.
    fn change_keys(&self) -> bool {
        let Some(Slot::Entry(i)) = self.slot() else { return false };
        let Some(shortcut) = self.entries.borrow()[i].item.shortcut.and_then(shortcuts::find) else { return false };
        let Some(dialog) = self.dialog.upgrade() else { return false };
        let me = self.me.clone();
        let done = Rc::new(move || {
            let Some(palette) = me.upgrade() else { return };
            for entry in palette.entries.borrow_mut().iter_mut() {
                if let Some(shortcut) = entry.item.shortcut.and_then(shortcuts::find) {
                    entry.item.keys = shortcuts::accels(shortcut).first().and_then(|a| shortcuts::accel_label(a));
                }
            }
            let keep = palette.picked();
            palette.fill(keep);
        });
        crate::dialogs::ask_shortcut(&self.app, shortcut, dialog.upcast_ref(), done);
        true
    }

    fn keep_in_view(&self, row: &gtk::ListBoxRow) {
        if let Some(bounds) = row.compute_bounds(&self.list) {
            let adj = self.scroll.vadjustment();
            let (top, bottom) = (bounds.y() as f64, (bounds.y() + bounds.height()) as f64);
            if top < adj.value() {
                adj.set_value(top);
            } else if bottom > adj.value() + adj.page_size() {
                adj.set_value(bottom - adj.page_size());
            }
        }
    }

    /// Shows beside the list the pane the entry at `row` goes to.
    fn show_preview(&self, row: Option<&gtk::ListBoxRow>) {
        let slot = row.and_then(|r| usize::try_from(r.index()).ok()).and_then(|i| self.rows.borrow().get(i).copied());
        let leaf = match slot {
            Some(Slot::Entry(i)) => {
                self.entries.borrow().get(i).and_then(|entry| entry.item.preview.as_ref()?.upgrade())
            }
            _ => None,
        };
        let image = leaf.as_ref().and_then(panes::image);
        self.picture.set_paintable(image.as_ref());
        self.picture.set_visible(leaf.is_some());
        if let Some(leaf) = &leaf {
            crate::a11y::name(&self.picture, &panes::title(leaf).shown);
        }
        self.caption.set_label(&match (&leaf, &image) {
            (Some(leaf), Some(_)) => panes::title(leaf).shown,
            (Some(_), None) => gettext("Not shown since Insulr started, so there's nothing to show yet"),
            (None, _) => String::new(),
        });
        self.caption.set_visible(leaf.is_some());
        match slot.filter(|_| leaf.is_none()) {
            Some(Slot::Entry(i)) => self.about.show(&self.entries.borrow()[i]),
            _ => self.about.card.set_visible(false),
        }
        // What a terminal out of sight shows now, once insulrd says.
        let (caption, title) = (self.caption.downgrade(), leaf.as_ref().map(panes::title).unwrap_or_default().shown);
        let look = self.app.current_profile().terminals.clone();
        crate::screen::freshen(&self.picture, leaf.as_ref(), &look, move || {
            if let Some(caption) = caption.upgrade() {
                caption.set_label(&title);
            }
        });
    }

    /// The button on an entry's row that does what Delete does to it,
    /// saying `said`.
    fn clear_button(&self, said: &str) -> gtk::Button {
        let button = row_clear(said);
        let me = self.me.clone();
        button.connect_clicked(move |button| {
            let (Some(palette), Some(row)) = (me.upgrade(), button.ancestor(gtk::ListBoxRow::static_type())) else {
                return;
            };
            palette.list.select_row(row.downcast_ref::<gtk::ListBoxRow>());
            palette.act(false);
            palette.entry.grab_focus();
            palette.entry.set_position(-1);
        });
        button
    }

    /// Picks the next of its dialog's lists, or with `back` the one before.
    /// False when it has no others.
    fn switch_page(&self, back: bool) -> bool {
        let Some(pages) = &self.pages else { return false };
        let n = pages.n_toggles();
        if n < 2 {
            return false;
        }
        let at = pages.active().min(n - 1);
        pages.set_active(if back { (at + n - 1) % n } else { (at + 1) % n });
        true
    }

    /// The fold's row, with `count` entries under it.
    fn fold_row(&self, count: usize) -> gtk::ListBoxRow {
        let open = self.unfolded.get();
        let icon = gtk::Image::from_icon_name(if open { "pan-down-symbolic" } else { "pan-end-symbolic" });
        let said = self.fold.map(|fold| fold(count)).unwrap_or_default();
        let label = gtk::Label::builder().label(said).xalign(0.0).hexpand(true).css_classes(["dim-label"]).build();
        let line = gtk::Box::builder().spacing(8).css_classes(["palette-row", "palette-fold"]).build();
        line.append(&icon);
        line.append(&label);
        let row = gtk::ListBoxRow::builder().child(&line).build();
        crate::a11y::name_row(&row);
        row.update_state(&[gtk::accessible::State::Expanded(Some(open))]);
        row
    }
}

/// The heading over the first of a run of rows under it, a group's or a
/// section's.
pub fn heading(text: &str) -> gtk::Label {
    gtk::Label::builder().label(text).xalign(0.0).css_classes(["heading", "palette-heading"]).build()
}

/// The button on an entry's row that puts it aside, saying `said`.
pub fn row_clear(said: &str) -> gtk::Button {
    gtk::Button::builder()
        .icon_name("window-close-symbolic")
        .tooltip_text(said)
        .valign(gtk::Align::Center)
        .css_classes(["flat", "circular", "palette-row-clear"])
        .build()
}

/// What `entries` show, all of it.
fn shows(entries: &[Entry]) -> String {
    let mut shown = String::new();
    for entry in entries {
        let mark = entry.mark.as_ref().map(|mark| (mark.icon, &mark.classes, &mark.tooltip, format!("{:?}", mark.cue)));
        let said = (&entry.item.title, &entry.item.group, &entry.item.keys, &entry.detail, &entry.age, mark);
        let looks = (entry.folded, entry.unread, entry.gone, entry.section, entry.dismiss.is_some());
        shown.push_str(&format!("{}\0{said:?}\0{looks:?}\n", entry.id));
    }
    shown
}

/// How well `query` finds `entry`, or `None` when it doesn't: by what it
/// shows, or for a command, by its English name too, which the docs have.
fn found(query: &str, entry: &Entry) -> Option<i32> {
    let title = entry.item.shortcut.and_then(shortcuts::find).map(|shortcut| shortcut.title);
    let english = title.filter(|title| title.get() != title.english()).and_then(|title| score(query, title.english()));
    score(query, &searched(entry)).max(english)
}

/// What typing finds `entry` by, as it shows it.
fn searched(entry: &Entry) -> String {
    match &entry.detail {
        Some(detail) => format!("{} {} {detail}", entry.item.title, entry.item.group),
        None => format!("{} {}", entry.item.title, entry.item.group),
    }
}

/// The row for `entry`, the line under its title taking at most `lines`,
/// its group named with `group`, and `clear` at its end. With `lines` 0
/// its title and that line show all they say, however many lines it
/// takes; otherwise a title takes two at most.
pub fn row(entry: &Entry, lines: i32, group: bool, clear: Option<gtk::Button>) -> gtk::ListBoxRow {
    let item = &entry.item;
    // Its natural width is the whole text on one line, which would make the
    // list wider than its column.
    let title = gtk::Label::builder()
        .label(&item.title)
        .xalign(0.0)
        .hexpand(true)
        .wrap(true)
        .wrap_mode(gtk::pango::WrapMode::WordChar)
        .width_chars(1)
        .build();
    if lines != 0 {
        title.set_lines(2);
        title.set_ellipsize(gtk::pango::EllipsizeMode::End);
    }
    if entry.unread {
        title.add_css_class("palette-unread");
    }
    let line = gtk::Box::builder().spacing(12).build();
    if let Some(mark) = &entry.mark {
        line.append(&mark.widget());
    }
    line.append(&title);
    // Beside the title and the line under it, in the middle of them.
    let beside = gtk::Box::builder().spacing(12).valign(gtk::Align::Center).build();
    if group {
        beside.append(&gtk::Label::builder().label(&item.group).css_classes(["caption", "dim-label"]).build());
    }
    if let Some(age) = &entry.age {
        beside.append(&gtk::Label::builder().label(age).css_classes(["caption", "dim-label", "numeric"]).build());
    }
    if let Some(keys) = &item.keys {
        beside.append(&gtk::Label::builder().label(keys).css_classes(["caption", "keycap"]).build());
    }
    if let Some(clear) = &clear {
        beside.append(clear);
    }
    let row = gtk::ListBoxRow::new();
    if entry.gone {
        row.add_css_class("palette-gone");
    }
    match (entry.unread, entry.gone) {
        // Translators: Said of a notification: its pane is the one it was
        // about.
        (true, true) => crate::a11y::describe(&row, &gettext("Unread, and its pane has closed")),
        (true, false) => crate::a11y::describe(&row, &pgettext("a notification", "Unread")),
        // Translators: Its is the notification's: the pane it was about.
        (false, true) => crate::a11y::describe(&row, &gettext("Its pane has closed")),
        (false, false) => {}
    }
    let parts = gtk::Box::builder().spacing(12).css_classes(["palette-row"]).build();
    let Some(detail) = &entry.detail else {
        parts.append(&line);
        parts.append(&beside);
        line.set_hexpand(true);
        row.set_child(Some(&parts));
        crate::a11y::name_row(&row);
        return row;
    };
    let detail = gtk::Label::builder().label(detail).xalign(0.0).css_classes(["caption", "dim-label"]).build();
    if lines != 1 {
        detail.set_wrap(true);
        detail.set_wrap_mode(gtk::pango::WrapMode::WordChar);
        detail.set_width_chars(1);
    }
    if lines != 0 {
        detail.set_lines(lines);
        detail.set_ellipsize(gtk::pango::EllipsizeMode::End);
    }
    if entry.mark.is_some() {
        detail.add_css_class("palette-marked");
    }
    let left = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(2).hexpand(true).build();
    left.append(&line);
    left.append(&detail);
    parts.append(&left);
    parts.append(&beside);
    row.set_child(Some(&parts));
    crate::a11y::name_row(&row);
    row
}

/// The groups of `entries`, each once, in the order they come.
fn groups(entries: &[Entry]) -> Vec<String> {
    let mut groups: Vec<String> = Vec::new();
    for entry in entries {
        if !groups.contains(&entry.item.group) {
            groups.push(entry.item.group.clone());
        }
    }
    groups
}

/// The command palette's entry for `item`. A shortcut's title, which says
/// all it does, has the start of it alone, and the rest on the line under
/// it.
pub fn command_entry(item: Item) -> Entry {
    let split = item.shortcut.and_then(shortcuts::find).and_then(|shortcut| shortcut.title.split());
    let mut entry = Entry::from(item);
    if let Some((title, rest)) = split {
        entry.detail = Some(rest);
        entry.item.title = title;
    }
    entry
}

/// What the palette shows beside its list for an entry that goes to no
/// pane: its title, all it says, its group and its keys.
struct About {
    card: gtk::Box,
    title: gtk::Label,
    detail: gtk::Label,
    group: gtk::Label,
    keys: gtk::Label,
    hint: gtk::Label,
}

impl About {
    fn new() -> About {
        let card = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(8)
            .vexpand(true)
            .visible(false)
            .css_classes(["palette-about"])
            .build();
        let group = gtk::Label::builder().xalign(0.0).wrap(true).css_classes(["caption-heading", "dim-label"]).build();
        let title = gtk::Label::builder().xalign(0.0).wrap(true).css_classes(["title-4"]).build();
        let detail = gtk::Label::builder().xalign(0.0).wrap(true).build();
        let keys = gtk::Label::builder().halign(gtk::Align::Start).css_classes(["keycap"]).build();
        let hint = gtk::Label::builder().xalign(0.0).wrap(true).css_classes(["caption", "dim-label"]).build();
        for label in [&group, &title, &detail, &keys, &hint] {
            card.append(label);
        }
        About { card, title, detail, group, keys, hint }
    }

    fn show(&self, entry: &Entry) {
        let item = &entry.item;
        self.group.set_label(&item.group);
        self.title.set_label(&item.title);
        self.detail.set_label(entry.detail.as_deref().unwrap_or_default());
        self.detail.set_visible(entry.detail.is_some());
        self.keys.set_label(item.keys.as_deref().unwrap_or_default());
        self.keys.set_visible(item.keys.is_some());
        let hint = match (item.shortcut.is_some(), item.keys.is_some()) {
            (true, true) => gettext("Ctrl+Enter sets other keys for it"),
            // Translators: It is the command picked. Ctrl+Enter are keys.
            (true, false) => gettext("It has no keys yet: Ctrl+Enter sets some"),
            (false, _) => String::new(),
        };
        self.hint.set_label(&hint);
        self.hint.set_visible(!hint.is_empty());
        self.card.set_visible(true);
    }
}

/// How well `query` matches `text`, or `None` when it doesn't: each of
/// its words must appear in `text` letter by letter, in order, case aside.
/// Letters at the starts of words and in runs count for more, and a
/// shorter text wins a tie. Everything matches nothing typed equally.
pub fn score(query: &str, text: &str) -> Option<i32> {
    if query.trim().is_empty() {
        return Some(0);
    }
    let text: Vec<char> = text.to_lowercase().chars().collect();
    let mut total = 0;
    for word in query.to_lowercase().split_whitespace() {
        let chars: Vec<char> = word.chars().collect();
        total += word_score(&chars, &text)? + whole_word(word, &text);
    }
    Some(total * 100 - text.len() as i32)
}

/// How well `query` finds something with a name and more said about it,
/// such as a connection and where it goes, or `None` when it doesn't: its
/// words must be in the name or the rest, as `score` matches them. What
/// counts first is where each word is whole: a word that is the name, then
/// one the name starts with, then one in the name, then one in the rest.
/// So the thing called what's typed comes before one that only mentions
/// it, and that before one with its letters here and there. `score` ranks
/// those that have the words the same way.
pub fn rank(query: &str, name: &str, rest: &str) -> Option<(u32, i32)> {
    let score = score(query, &format!("{name} {rest}"))?;
    let (name, rest) = (name.to_lowercase(), rest.to_lowercase());
    let whole = |word: &str| match name_tier(&name, word) {
        0 => u32::from(rest.contains(word)),
        tier => tier + 1,
    };
    Some((query.to_lowercase().split_whitespace().map(whole).sum(), score))
}

/// How `name`, in lowercase, has `word`: 3 when it is the word, 2 when it
/// starts with it, 1 when it's in it, else 0.
pub fn name_tier(name: &str, word: &str) -> u32 {
    if name == word {
        3
    } else if name.starts_with(word) {
        2
    } else if name.contains(word) {
        1
    } else {
        0
    }
}

/// What `text` having `word` in one piece at the start of one of its words
/// adds, so that "split" finds "Split up" before the letters of "tab's
/// panes … letter in tab". Two letters or one are more often initials, as
/// "np" for "Next pane", and add nothing.
fn whole_word(word: &str, text: &[char]) -> i32 {
    let word: Vec<char> = word.chars().collect();
    if word.len() < 3 {
        return 0;
    }
    let starts = |at: usize| at == 0 || !text[at - 1].is_alphanumeric();
    match (0..text.len()).any(|at| starts(at) && text[at..].starts_with(&word)) {
        true => 20,
        false => 0,
    }
}

/// The best of the matches starting at each place `word`'s first letter
/// is.
fn word_score(word: &[char], text: &[char]) -> Option<i32> {
    (0..text.len()).filter(|&i| text[i] == word[0]).filter_map(|start| match_from(word, text, start)).max()
}

fn match_from(word: &[char], text: &[char], start: usize) -> Option<i32> {
    let mut score = 0;
    let mut next = 0;
    let mut last: Option<usize> = None;
    for (i, &c) in text.iter().enumerate().skip(start) {
        if next == word.len() {
            break;
        }
        if c != word[next] {
            continue;
        }
        score += 1;
        if last.is_some_and(|l| l + 1 == i) {
            score += 4;
        }
        if i == 0 || !text[i - 1].is_alphanumeric() {
            score += 6;
        }
        last = Some(i);
        next += 1;
    }
    (next == word.len()).then_some(score)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn matches_letters_in_order() {
        assert!(score("spl rig", "Split right with a terminal").is_some());
        assert!(score("gtw", "Go to workspace app1").is_some());
        assert!(score("xyz", "Split right").is_none());
        assert!(score("tfs", "Fullscreen").is_none());
        assert_eq!(score(" ", "anything"), Some(0));
    }

    #[test]
    fn word_starts_and_runs_rank_first() {
        fn best(query: &str, texts: &[&'static str]) -> &'static str {
            texts.iter().max_by_key(|t| score(query, t).unwrap_or(i32::MIN)).copied().unwrap_or_default()
        }
        assert_eq!(best("pref", &["Previous pane", "Preferences"]), "Preferences");
        assert_eq!(best("np", &["Unpin", "Next pane"]), "Next pane");
        assert_eq!(best("full", &["Sidebar: full, compact, or hidden", "Fullscreen"]), "Fullscreen");
        let arrange = "Arrange the tab's panes hold the keys and press a letter for an arrangement, or in a tab";
        assert_eq!(best("split", &[arrange, "Split up with a viewer Panes"]), "Split up with a viewer Panes");
    }

    #[test]
    fn names_rank_before_what_mentions_them() {
        // The first of `items`, each a name and the rest said about it, as
        // `rank` orders them.
        fn first(query: &str, items: &[(&'static str, &'static str)]) -> &'static str {
            let ranked = items.iter().filter_map(|(name, rest)| rank(query, name, rest).map(|r| (r, *name)));
            ranked.max_by_key(|(r, _)| *r).map(|(_, name)| name).unwrap_or_default()
        }
        // `score` alone puts the shorter text first: the one that only
        // mentions what's typed.
        let hosts = [("atlas", "orion SSH"), ("orion", "me@orion.example.org SSH hosts")];
        assert!(score("orion", "atlas orion SSH") > score("orion", "orion me@orion.example.org SSH hosts"));
        assert_eq!(first("orion", &hosts), "orion");
        assert_eq!(first("or", &hosts), "orion");
        assert_eq!(first("ORION", &hosts), "orion");
        assert_eq!(first("atlas", &hosts), "atlas");
        // the name itself, then one it starts, then one it's in
        let names = [("my-orion", ""), ("orionids", ""), ("orion", "")];
        assert_eq!(first("orion", &names), "orion");
        assert_eq!(first("orion", &names[..2]), "orionids");
        assert_eq!(first("orion", &names[..1]), "my-orion");
        // each word counts, wherever the others are found
        assert_eq!(first("ssh orion", &hosts), "orion");
        // letters here and there, at the starts of words in a shorter text,
        // don't beat a word whole
        let scattered = [("postgres-read-only", "db"), ("db1", "deploy@prod.example.org")];
        assert_eq!(first("prod", &scattered), "db1");
        assert_eq!(rank("xyz", "orion", "SSH hosts"), None);
        assert_eq!(rank("", "orion", "").map(|r| r.0), Some(0));
    }
}
