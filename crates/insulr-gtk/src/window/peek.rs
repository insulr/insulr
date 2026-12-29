//! A pane over the window, in a dialog: a preview of a pane out of sight,
//! or a peek, which is a new pane in no tab.
//!
//! A preview has the pane, live, to answer an agent or glance at a page
//! without going there and finding the way back. Go To, the palette and the
//! queue open one with Shift+Enter, and the expo with Space. Its bar has the
//! pane's mark, title, workspace and tab, Go To, which goes to the pane after
//! all, and Move Pane Here, which moves the pane into the tab in use, each
//! with its shortcut. Escape closes it, back to where it was opened, as its
//! Close shortcut and the New Pane in a Peek keys do. A pane looked at in a
//! preview counts as seen. Dragging its edges resizes a preview that isn't
//! showing a terminal at its own rows and columns.
//!
//! A terminal insulrd keeps shows in a second view of it, at the rows and
//! columns it has, so its program draws nothing again, while its pane
//! stays where it is. Any other pane lends the preview what it shows, and
//! gets it back as the preview closes (`panes::lend`).
//!
//! A peek opens on a new pane, as `insulr open --peek`, the New Pane in a
//! Peek keys and the palette make one, for a program used now and then, such
//! as lazygit or htop: the pane is in no tab, and the peek shows it whole,
//! header and all, and goes once its program ends, as the pane would, with
//! the focus back in the pane it was opened from. Escape and those keys hide
//! it, its programs still running, as a preview or another peek opening
//! does, and the keys tapped again show it again (see `Kept`), as Go To does.
//! Its close button and Close shortcut close its panes, asking first while
//! one runs something, as closing them in a tab does. More panes stack on it
//! there, as on a pane in a tab, with the stack keys, its menu's Stacked on
//! This Pane, or another new pane in a peek, and the stack goes wherever it
//! goes. Move Pane to Tab, in place of Move Pane Here, puts them in the tab,
//! beside that pane. A peek opens at the size one was last dragged to.
//!
//! insulrd keeps the peeks with the windows, each with the tab it belongs
//! to (see `follow`): they go on running as Insulr quits, and the next one
//! has them hidden, whether they were open or not, as far as the same panes
//! in a tab come back.
//!
//! In either, Escape goes to the pane instead with that chosen on the
//! Shortcuts page of Preferences, or while every key is sent to the pane, as
//! the pane's own Send Shortcuts keys toggle; its foot says which.

use insulr_core::api::Reply;
use insulr_core::terminals::Size;

use super::*;
use crate::i18n::{self, Said, gettext, ngettext, pgettext};
use crate::{agents, events};

/// How a preview ended, for what opened it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Left {
    /// Closed, back to what opened it.
    Back,
    /// To the pane, or with the pane brought here: what opened it closes
    /// too.
    Elsewhere,
}

/// What runs once a preview has closed.
pub type AfterPreview = Box<dyn FnOnce(Left)>;

/// The class of a preview's or a peek's dialog.
const DIALOG: &str = "pane-over";

/// Whether `dialog` is a preview or a peek.
pub fn is_over(dialog: &adw::Dialog) -> bool {
    dialog.has_css_class(DIALOG)
}

/// How much of the window a preview of a pane that lends it what it shows
/// takes.
const LENT_SHARE: f64 = 0.8;
/// The most columns the pane in a peek is given, of its terminal font,
/// so that it isn't hundreds wide on a wide screen.
const NEW_COLUMNS: f64 = 120.0;
/// How much of the window a preview of a terminal can take, and what its
/// bars and edges take of that, in pixels.
const TERMINAL_SHARE: f64 = 0.92;
const BARS_HEIGHT: f64 = 72.0;
const EDGES: f64 = 24.0;
/// How far in from a preview's or a peek's edges dragging resizes it, and
/// the least it's made, in pixels.
const GRIP: i32 = 6;
const LEAST_WIDTH: i32 = 360;
const LEAST_HEIGHT: i32 = 240;

/// On a row of the list of kept peeks: what holds that one's panes (see
/// `Fresh`).
const KEPT: Key<glib::WeakRef<gtk::Box>> = Key::new("insulr-kept");
/// The frame of the dialog its content takes the focus on: after
/// the second, on which `adw::Dialog` moves the focus into itself.
const FOCUS_FRAME: u32 = 3;

/// What a preview or a peek shows.
enum Shows {
    /// A second view of the terminal with this id, of this size.
    Terminal(String, Size),
    /// What the pane lends it.
    Lent,
    /// A peek's panes, whole: the pane, or the stack of them, in the box
    /// that holds them (see `Fresh`).
    Panes,
}

/// A preview or a peek open over a window.
pub(super) struct Open {
    dialog: glib::WeakRef<adw::Dialog>,
    leaf: glib::WeakRef<gtk::Widget>,
    /// What shows the pane: a second view of its terminal, what holds what
    /// it lent, or what holds a peek's panes.
    content: gtk::Widget,
    /// What the pane lent, to give back.
    lent: Option<gtk::Widget>,
    left: Cell<Left>,
    after: RefCell<Option<AfterPreview>>,
    /// What to do once it has closed and given back what it was lent: go
    /// to the pane, or bring it here.
    then: RefCell<Option<Box<dyn FnOnce()>>>,
    /// What closes it if the pane closes first.
    closing: RefCell<Option<glib::SignalHandlerId>>,
    /// The tab's own window it was opened from, to go back to.
    popout: Option<glib::WeakRef<gtk::Window>>,
    /// What Escape does, as Preferences say.
    escape: PeekEscape,
    bar: Bar,
    /// A peek's panes, while they're in no tab; none for a preview.
    fresh: RefCell<Option<Fresh>>,
    /// A peek's panes go as it closes, rather than being kept, hidden.
    ends: Cell<bool>,
    /// The window it's over, for its keys that stack panes in it.
    app: std::rc::Weak<App>,
}

/// The panes of peeks hidden, their programs still running, to show again.
/// Each belongs to the tab it was opened from: the New Pane in a Peek keys
/// tapped show the one hidden last from the tab shown, a letter with them the
/// last with a pane that letter makes in it, and a button in the header bar
/// lists them all while there are any. Closing the tab ends them, asking
/// first; a tab that closes as its last pane does leaves them to the tab
/// shown in its place, which shows the last of them.
pub(super) struct Kept {
    /// Holds them in the window, out of sight, so that they still count as
    /// in it, and their programs aren't closed as gone.
    shelf: gtk::Box,
    button: gtk::MenuButton,
    panes: RefCell<Vec<Fresh>>,
    /// The panes of one closed by Move Pane to Tab, until the tab has them.
    moving: RefCell<Option<Fresh>>,
}

/// A peek of a window, open or hidden, for `follow`.
pub(super) struct Known {
    /// What holds its panes (see `Fresh`).
    pub holder: gtk::Widget,
    pub view: String,
    pub tab: Option<adw::TabPage>,
}

impl Kept {
    pub(super) fn new() -> Kept {
        let shelf = gtk::Box::builder().visible(false).can_target(false).build();
        let button = gtk::MenuButton::builder().icon_name("view-reveal-symbolic").visible(false).build();
        Kept { shelf, button, panes: RefCell::default(), moving: RefCell::default() }
    }

    /// What holds them, to put in the window.
    pub(super) fn shelf(&self) -> &gtk::Box {
        &self.shelf
    }

    /// The button that lists them, for the header bar.
    pub(super) fn button(&self) -> &gtk::MenuButton {
        &self.button
    }
}

/// The panes of a peek, in no tab until Move Pane to Tab puts them in
/// one: the pane it opened on, and those stacked on it there.
pub(super) struct Fresh {
    /// What holds the pane, or the stack of panes it became, which nothing
    /// else holds while they're in no tab: the peek shows it, and while
    /// it's hidden the shelf keeps it. It says the view they run in.
    holder: gtk::Box,
    /// The pane in use when it opened: Move Pane to Tab puts them beside
    /// that, and that has the focus back once the peek closes.
    from: Option<glib::WeakRef<gtk::Widget>>,
    /// The workspace it was made in, or a profile's Host view, which a
    /// pane in no tab can't say itself.
    view: String,
    /// The tab it was opened from, which it belongs to while hidden.
    tab: Option<glib::WeakRef<adw::TabPage>>,
    /// Where typing was in its pane in front as it was hidden, and in
    /// `from` as it opened, if in an entry.
    typing: Option<Typing>,
    from_typing: Option<Typing>,
}

impl Fresh {
    /// Of `leaf`, a pane, or the holder of a stack of them.
    fn new(leaf: &gtk::Widget, from: Option<&gtk::Widget>, view: &str, tab: Option<&adw::TabPage>) -> Fresh {
        let holder = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .hexpand(true)
            .vexpand(true)
            .css_classes(["peek-panes"])
            .build();
        panes::set_peek_view(&holder, view);
        holder.append(leaf);
        Fresh {
            holder,
            from: from.map(|from| from.downgrade()),
            view: view.to_string(),
            tab: tab.map(|page| page.downgrade()),
            typing: None,
            from_typing: None,
        }
    }

    /// The tab it belongs to, while that's open.
    fn tab(&self) -> Option<adw::TabPage> {
        let page = self.tab.as_ref()?.upgrade()?;
        page.child().ancestor(adw::TabView::static_type()).is_some().then_some(page)
    }

    /// Its pane, or the holder of its stack.
    fn place(&self) -> Option<gtk::Widget> {
        self.holder.first_child()
    }

    /// Its panes, those behind others too, in their tabs' order.
    fn panes(&self) -> Vec<gtk::Widget> {
        panes::every(self.holder.upcast_ref())
    }

    /// Its pane in front.
    fn front(&self) -> Option<gtk::Widget> {
        panes::leaves(self.holder.upcast_ref()).into_iter().next()
    }

    /// Its panes, the one in front first.
    fn front_first(&self) -> Vec<gtk::Widget> {
        let front = self.front();
        let mut panes = self.panes();
        panes.sort_by_key(|leaf| Some(leaf) != front.as_ref());
        panes
    }

    fn holds(&self, leaf: &gtk::Widget) -> bool {
        self.panes().contains(leaf)
    }

    /// What it's called in lists: the title of its pane in front, and how
    /// many are behind it.
    fn title(&self) -> Said {
        let front = self.front().map(|front| panes::title(&front).map(|title| agents::clean_title(title).to_string()));
        match (front.unwrap_or_default(), self.panes().len()) {
            (front, 0 | 1) => front,
            // Translators: {pane} is the title of the pane in front, and {n}
            // is how many are behind it.
            (front, n) => Said {
                english: format!("{} and {} more", front.english, n - 1),
                shown: ngettext!("{pane} and {n} more", "{pane} and {n} more", n - 1, pane = front.shown),
            },
        }
    }

    /// Takes its pane, or the holder of its stack, out of the box that
    /// holds it, and that box out of what it's in.
    fn take_place(&self) -> Option<gtk::Widget> {
        self.release();
        let place = self.place()?;
        self.holder.remove(&place);
        Some(place)
    }

    /// Ends what runs in its panes, which go.
    fn end(self) {
        for leaf in self.panes() {
            terminal::hang_up_of(&leaf);
            crate::app::close_program(&leaf);
        }
        self.release();
    }

    /// Takes the box that holds its panes out of the peek or the shelf.
    fn release(&self) {
        if let Some(parent) = self.holder.parent().and_downcast::<gtk::Box>() {
            parent.remove(&self.holder);
        }
    }
}

/// An entry that had the keyboard focus, such as a browser's address, and
/// what was selected in it, or where its cursor was. `panes::focus` gives
/// the focus to the page, and an entry given it any other way selects all
/// its text, for the next key to replace.
struct Typing {
    entry: glib::WeakRef<gtk::Text>,
    selected: (i32, i32),
}

impl Typing {
    /// Where typing goes in `window`, if that's in an entry of `pane`.
    fn of(window: &gtk::Window, pane: &gtk::Widget) -> Option<Typing> {
        let entry = gtk::prelude::GtkWindowExt::focus(window).and_downcast::<gtk::Text>()?;
        let selected = entry.selection_bounds().unwrap_or((entry.position(), entry.position()));
        entry.is_ancestor(pane).then(|| Typing { entry: entry.downgrade(), selected })
    }

    /// Has typing go on there. False when its entry is gone or doesn't show.
    fn resume(&self) -> bool {
        let Some(entry) = self.entry.upgrade().filter(|entry| entry.is_mapped()) else { return false };
        let focused = entry.grab_focus_without_selecting();
        entry.select_region(self.selected.0, self.selected.1);
        focused
    }
}

/// The New Pane in a Peek keys as they hide a peek or close a preview, while
/// their modifiers are held. The pane under it has the focus by then, but a
/// kind's letter pressed with those was for it still, as when they open one,
/// and would go to the pane's program or be another shortcut.
pub(super) struct PeekKeys {
    key: gdk::Key,
    mods: gdk::ModifierType,
}

/// What the bars hold that changes, or that the keys of a preview or a peek
/// press.
pub(super) struct Bar {
    top: gtk::Box,
    /// Along its foot: how to close it, and how keys get to the pane.
    hint: gtk::Label,
    /// The pane's state, as the queue marks it.
    mark: crate::cue::StateMark,
    /// While it's down, every key goes to the pane, Escape and the
    /// dialog's own too, but the one that lifts it.
    sends: gtk::ToggleButton,
    move_here: gtk::Button,
    go: gtk::Button,
    close: gtk::Button,
}

impl App {
    /// Opens a preview of the pane `leaf` over this window, and runs `after`
    /// once it has closed.
    pub fn preview_pane(self: &Rc<Self>, leaf: &gtk::Widget, after: AfterPreview) {
        self.close_over();
        let Some(id) = events::terminal_of(leaf) else { return self.show_over(leaf, Shows::Lent, None, after) };
        // A second view of its terminal, if insulrd has it and its program
        // still runs.
        let (this, leaf) = (self.clone(), leaf.downgrade());
        glib::spawn_future_local(async move {
            let size = match daemon::call(Request::Terminal { id: id.clone(), wait_ms: 0 }).await {
                Ok(Reply::Terminals { terminals }) => {
                    terminals.into_iter().next().filter(|t| t.ended.is_none()).map(|t| t.size)
                }
                _ => None,
            };
            let Some(leaf) = leaf.upgrade() else { return };
            let shows = match size {
                Some(size) => Shows::Terminal(id, size),
                None => Shows::Lent,
            };
            this.show_over(&leaf, shows, None, after);
        });
    }

    /// Opens a peek on `leaf`, a new pane in no tab, made beside `from`,
    /// the pane in use: see `Fresh`. While a peek of the same view is open,
    /// it's stacked on the pane in front there instead.
    pub(super) fn peek_new(self: &Rc<Self>, leaf: &gtk::Widget, from: Option<&gtk::Widget>, view: &str) {
        let open = self.pane_over.borrow().clone();
        if let Some(open) = open
            && let Some(front) = open.front_in(view)
        {
            panes::stack(&front, leaf);
            panes::focus(leaf);
            return;
        }
        self.close_over();
        // The tab it's opened from: `from`'s, else the one in use.
        let tab = from.and_then(panes::root_of).and_then(|root| page_of_root(&root)).map(|(_, page)| page);
        let tab =
            tab.or_else(|| self.tab_in_use().filter(|page| panes::view_of(&page.child()).as_deref() == Some(view)));
        self.show_fresh(Fresh::new(leaf, from, view, tab.as_ref()));
    }

    /// Opens a peek on the panes of `fresh`.
    fn show_fresh(self: &Rc<Self>, mut fresh: Fresh) {
        self.close_over();
        let Some(front) = fresh.front() else { return };
        let from = fresh.from.as_ref().and_then(|from| from.upgrade());
        fresh.from_typing = from.and_then(|from| Typing::of(&self.window_with(&from), &from));
        self.show_over(&front, Shows::Panes, Some(fresh), Box::new(|_| {}));
    }

    /// Whether `leaf` is one of the panes a peek over this window shows.
    pub(super) fn peeks_new(&self, leaf: &gtk::Widget) -> bool {
        let open = self.pane_over.borrow();
        open.as_ref().is_some_and(|open| open.fresh.borrow().as_ref().is_some_and(|fresh| fresh.holds(leaf)))
    }

    /// The panes, in no tab, of the peek over this window and of those
    /// hidden, for commands that name a pane.
    pub(super) fn peek_panes(&self) -> Vec<gtk::Widget> {
        let open = self.pane_over.borrow();
        let shown = open.as_ref().map(|open| open.fresh.borrow().as_ref().map(Fresh::panes).unwrap_or_default());
        let hidden = self.kept_peeks.panes.borrow().iter().flat_map(Fresh::panes).collect::<Vec<_>>();
        shown.unwrap_or_default().into_iter().chain(hidden).collect()
    }

    /// The pane in front in the peek over this window.
    pub(super) fn peek_front(&self) -> Option<gtk::Widget> {
        self.pane_over.borrow().as_ref()?.fresh.borrow().as_ref()?.front()
    }

    /// The peek of this window that the pane `leaf` is in.
    pub(super) fn peek_with(&self, leaf: &gtk::Widget) -> Option<Known> {
        self.peeks().into_iter().find(|peek| leaf.is_ancestor(&peek.holder))
    }

    /// Shows `leaf`, a new pane of a peek over this window or of one
    /// hidden, in its peek, in front of the others stacked with it there.
    /// False when it's neither.
    pub(super) fn show_peek_pane(self: &Rc<Self>, leaf: &gtk::Widget) -> bool {
        if self.peeks_new(leaf) {
            panes::focus(leaf);
            return true;
        }
        let at = self.kept_peeks.panes.borrow().iter().position(|fresh| fresh.holds(leaf));
        let Some(at) = at else { return false };
        self.show_kept_peek(Some(at));
        // Once its peek has it.
        let leaf = leaf.clone();
        glib::idle_add_local_once(move || panes::focus(&leaf));
        true
    }

    /// Does what the pane `leaf`, in the peek over this window, asks: a pane
    /// stacked on it, or split from it, which stacks in a peek as it's one
    /// place, closing it, and what acts on it alone. What's for a tab waits
    /// until it's in one.
    pub(super) fn peek_command(self: &Rc<Self>, leaf: &gtk::Widget, command: Command) {
        let view = {
            let open = self.pane_over.borrow();
            let fresh = open.as_ref().and_then(|open| open.fresh.borrow().as_ref().map(|fresh| fresh.view.clone()));
            let Some(view) = fresh else { return };
            view
        };
        match command {
            Command::Stack(kind) | Command::Split(kind, _) => {
                let new = self.split_pane(&view, kind, leaf);
                panes::stack(leaf, &new);
            }
            Command::Close => self.close_pane(leaf),
            Command::Ended => self.close_ended(leaf),
            Command::CloseStack => self.close_panes(&panes::closed_with(leaf)),
            Command::ToNewTab => {
                if let Some(open) = self.pane_over.borrow().clone() {
                    open.bar.move_here.emit_clicked();
                }
            }
            Command::Rename => dialogs::rename_pane(self, leaf),
            Command::CopyReference => self.copy_reference(leaf),
            Command::CopyLastOutput(with_line) => {
                self.copy_last_command(leaf, with_line);
            }
            Command::SendSelection => self.send_selection(leaf),
            Command::TakeKeys => self.toggle_takes_keys(leaf),
            Command::KeepKeys => self.toggle_keeps_keys(leaf),
            Command::Focused => {
                notify::withdraw(leaf);
                panes::mark_active(leaf);
            }
            Command::TabsWidth(width) => self.set_stack_tabs_width(width),
            Command::TabsAt(tabs) => self.set_stack_tabs(tabs),
            Command::MenuOpening => {
                panes::offer_local(leaf, false, false);
                panes::offer_close_opened(leaf, !control::opened_by_pane(leaf).is_empty());
            }
            Command::CloseOpened => self.close_opened(control::opened_by_pane(leaf)),
            Command::Retitled | Command::Equalize => {}
            Command::Maximize
            | Command::MaximizeRow
            | Command::MaximizeColumn
            | Command::Rotate(_)
            | Command::EditOrView
            | Command::SwitchKind(_)
            | Command::SwitchToLocal
            | Command::ToNewWindow
            | Command::StackToNewWindow
            | Command::PopOut
            | Command::ShowUsage
            | Command::OpenPort(_) => self.toast(&gettext(
                // Translators: Move Pane to Tab is a button.
                "That's for a pane in a tab: Move Pane to Tab puts this one in one",
            )),
        }
    }

    /// Closes the pane `leaf` of a peek over this window, or of one hidden,
    /// without asking, as closing it in a tab would: what runs in it ends,
    /// and its last pane takes the peek with it. False when it's in neither.
    pub(super) fn close_peek_pane(self: &Rc<Self>, leaf: &gtk::Widget) -> bool {
        let open = self.pane_over.borrow().clone().filter(|_| self.peeks_new(leaf));
        if open.is_none() && !self.keeps_peek(leaf) {
            return false;
        }
        if panes::stacked(leaf).len() > 1 {
            panes::remove(leaf);
            self.show_kept_peeks();
            return true;
        }
        if let Some(open) = open {
            open.ends.set(true);
            open.close();
            return true;
        }
        let fresh = {
            let mut kept = self.kept_peeks.panes.borrow_mut();
            let at = kept.iter().position(|fresh| fresh.holds(leaf));
            at.map(|at| kept.remove(at))
        };
        if let Some(fresh) = fresh {
            fresh.end();
        }
        self.show_kept_peeks();
        self.close_if_empty();
        true
    }

    /// Closes the panes of the peek `open`, asking first while one of them
    /// runs something.
    fn close_peek(self: &Rc<Self>, open: &Open) {
        let panes = open.fresh.borrow().as_ref().map(Fresh::panes).unwrap_or_default();
        self.close_panes(&panes);
    }

    /// Whether a peek of this window has a terminal that goes on running as
    /// Insulr quits.
    pub(super) fn keeps_terminal_in_peek(&self) -> bool {
        self.peek_panes().iter().any(|leaf| terminal::outlives_insulr(leaf) || crate::app::outlives_insulr(leaf))
    }

    /// What runs in the panes of the peek over this window and of those
    /// hidden: only in those of `only`, given them.
    pub(super) fn running_in_peeks(&self, only: Option<&[gtk::Widget]>) -> Vec<Busy> {
        let open = self.pane_over.borrow();
        let shown = open.as_ref().map(|open| open.fresh.borrow());
        let shown = shown.as_ref().and_then(|fresh| fresh.as_ref());
        let hidden = self.kept_peeks.panes.borrow();
        let peeks = shown.into_iter().chain(hidden.iter());
        peeks.flat_map(|fresh| running(&fresh.view, BusyIn::Peek(fresh.holder.clone()), only)).collect()
    }

    fn show_over(self: &Rc<Self>, leaf: &gtk::Widget, shows: Shows, fresh: Option<Fresh>, after: AfterPreview) {
        // One opened while insulrd was asked about this one.
        self.close_over();
        let dialog =
            adw::Dialog::builder().title(agents::clean_title(&panes::title(leaf).shown)).css_classes([DIALOG]).build();
        let resizes = !matches!(shows, Shows::Terminal(..));
        let (content, lent) = match shows {
            Shows::Terminal(id, size) => {
                let shared = terminal::shared_of(leaf).unwrap_or_else(|| self.current_profile().terminals.clone());
                let weak = dialog.downgrade();
                let ended = move || {
                    if let Some(dialog) = weak.upgrade() {
                        dialog.force_close();
                    }
                };
                let view = terminal::second_view(&shared, &id, size, self.preview_scale(&shared, size), ended);
                dialog.set_follows_content_size(true);
                (view, None)
            }
            Shows::Lent => {
                let holder = gtk::Box::builder()
                    .orientation(gtk::Orientation::Vertical)
                    .hexpand(true)
                    .vexpand(true)
                    .css_classes(["lent-content"])
                    .build();
                let placeholder = adw::StatusPage::builder()
                    .icon_name("view-reveal-symbolic")
                    .title(gettext("In a Preview"))
                    .description(gettext("This pane shows in a preview, and comes back here once that closes."))
                    .build();
                let Some(child) = panes::lend(leaf, &placeholder, &holder) else { return after(Left::Back) };
                dialog.set_content_width(share_of(self.window.width()));
                dialog.set_content_height(share_of(self.window.height()));
                (holder.upcast(), Some(child))
            }
            Shows::Panes => {
                let Some(fresh) = &fresh else { return after(Left::Back) };
                self.size_peek(&dialog, leaf);
                fresh.release();
                let frame = gtk::Box::builder().hexpand(true).vexpand(true).build();
                frame.append(&fresh.holder);
                (frame.upcast(), None)
            }
        };
        let escape = self.shared.settings.borrow().peek_escape;
        let from = fresh.as_ref().map(|fresh| fresh.from.as_ref().and_then(|from| from.upgrade()));
        let bar = self.over_bar(leaf, escape, from);
        let view = adw::ToolbarView::new();
        view.add_top_bar(&bar.top);
        view.add_bottom_bar(&bar.hint);
        view.set_content(Some(&content));
        match resizes {
            true => {
                let remembers = fresh.is_some();
                dialog.set_child(Some(&self.resizable(&dialog, &view, remembers)));
            }
            false => dialog.set_child(Some(&view)),
        }

        let new_panes = fresh.is_some();
        let popout = self.active_popout().map(|(window, _)| window.downgrade());
        let opened_in = self.tab_in_use().map(|page| page.downgrade());
        let open = Rc::new(Open {
            dialog: dialog.downgrade(),
            leaf: leaf.downgrade(),
            content,
            lent,
            left: Cell::new(Left::Back),
            after: RefCell::new(Some(after)),
            then: RefCell::default(),
            closing: RefCell::default(),
            popout,
            escape,
            bar,
            fresh: RefCell::new(fresh),
            ends: Cell::new(false),
            app: Rc::downgrade(self),
        });
        open.show_sending();
        // A pane closed meanwhile takes its preview with it. A peek's panes
        // close through their window (see `peek_command`), one of a stack
        // leaving the others.
        if !new_panes {
            let gone = dialog.downgrade();
            *open.closing.borrow_mut() = Some(leaf.connect_destroy(move |_| {
                if let Some(dialog) = gone.upgrade() {
                    dialog.force_close();
                }
            }));
            panes::set_previewed(leaf, Some(self.window.upcast_ref()));
        }
        *self.pane_over.borrow_mut() = Some(open.clone());
        self.show_preview_mark();

        let weak = Rc::downgrade(self);
        let closing = open.clone();
        dialog.connect_closed(move |_| {
            if let Some(this) = weak.upgrade() {
                this.over_closed(&closing);
            }
        });
        // Its own keys, whatever has the focus in it, ahead of the pane.
        let keys = gtk::EventControllerKey::new();
        keys.set_propagation_phase(gtk::PropagationPhase::Capture);
        let keyed = Rc::downgrade(&open);
        keys.connect_key_pressed(move |keys, key, _, state| match keyed.upgrade() {
            Some(open) if open.key(key, state) => glib::Propagation::Stop,
            // The window's keys, which run these for its panes, don't reach a dialog.
            Some(open) if open.app.upgrade().is_some_and(|app| app.run_shifted_digit(keys.current_event())) => {
                glib::Propagation::Stop
            }
            _ => glib::Propagation::Proceed,
        });
        dialog.add_controller(keys);
        shortcuts::follow_keys(&dialog);
        let (shared, going) = (self.shared.clone(), Rc::downgrade(&open));
        open.bar.go.connect_clicked(move |_| {
            let Some(going) = going.upgrade() else { return };
            let (shared, leaf) = (shared.clone(), going.leaf.clone());
            going.leave(Box::new(move || {
                if let Some(leaf) = leaf.upgrade()
                    && let Some(app) = shared.app_of(&leaf)
                {
                    app.show_pane(&leaf);
                }
            }));
        });
        let (weak, moving) = (Rc::downgrade(self), Rc::downgrade(&open));
        open.bar.move_here.connect_clicked(move |_| {
            let Some(moving) = moving.upgrade() else { return };
            let weak = weak.clone();
            // New panes, kept in the window until they're in the tab.
            if let Some(fresh) = moving.fresh.take() {
                if let Some(this) = weak.upgrade() {
                    this.kept_peeks.moving.replace(Some(fresh));
                }
                return moving.leave(Box::new(move || {
                    if let Some(this) = weak.upgrade()
                        && let Some(fresh) = this.kept_peeks.moving.take()
                    {
                        this.keep_new_panes(&fresh);
                    }
                }));
            }
            let (leaf, into) = (moving.leaf.clone(), opened_in.clone());
            moving.leave(Box::new(move || {
                if let (Some(this), Some(leaf)) = (weak.upgrade(), leaf.upgrade()) {
                    this.move_here(&leaf, into.and_then(|page| page.upgrade()));
                }
            }));
        });
        let sending = Rc::downgrade(&open);
        open.bar.sends.connect_toggled(move |_| {
            if let Some(open) = sending.upgrade() {
                open.show_sending();
            }
        });
        let (weak, closing) = (Rc::downgrade(self), Rc::downgrade(&open));
        open.bar.close.connect_clicked(move |_| {
            let (Some(this), Some(closing)) = (weak.upgrade(), closing.upgrade()) else { return };
            match closing.is_peek() {
                true => this.close_peek(&closing),
                false => closing.close(),
            }
        });
        // Escape that's the pane's and that it lets by would close the dialog.
        let after = gtk::EventControllerKey::new();
        let passed = Rc::downgrade(&open);
        after.connect_key_pressed(move |_, key, _, _| match passed.upgrade() {
            Some(open) if key == gdk::Key::Escape && open.sends_escape() => glib::Propagation::Stop,
            _ => glib::Propagation::Proceed,
        });
        view.add_controller(after);

        dialog.present(Some(&self.window));
        if open.popout.is_some() {
            self.window.present();
        }
        // What it shows gets what's typed, once it's there: the pane in
        // front, of a peek's. Not before the dialog's second frame, when
        // it moves the focus itself, to its first button unless something
        // in it has the focus already; an application pane's view can't
        // until it's mapped.
        let shown = Rc::downgrade(&open);
        let frames = Cell::new(0);
        // Opened as Insulr starts, a peek has its size once the window does.
        let unsized_window = new_panes && self.window.width() == 0;
        dialog.add_tick_callback(move |dialog, _| {
            frames.set(frames.get() + 1);
            if frames.get() < FOCUS_FRAME {
                return glib::ControlFlow::Continue;
            }
            if let Some(shown) = shown.upgrade() {
                if let (true, Some(app), Some(leaf)) = (unsized_window, shown.app.upgrade(), shown.leaf.upgrade()) {
                    app.size_peek(dialog, &leaf);
                }
                shown.focus();
            }
            glib::ControlFlow::Break
        });
        // Its agent's turn, what it showed and what was said of it are
        // seen now.
        self.seen_over(leaf);
    }

    /// `view`, the inside of `dialog`, with edges that resize it as they're
    /// dragged, and with `remembers`, keep the size it's let go at for the
    /// next peek.
    fn resizable(self: &Rc<Self>, dialog: &adw::Dialog, view: &adw::ToolbarView, remembers: bool) -> gtk::Overlay {
        let overlay = gtk::Overlay::builder().child(view).build();
        use gtk::Align::{Center, End, Fill, Start};
        // Where each grip is, how the width and the height follow it, and
        // what the pointer shows on it.
        let grips: [(gtk::Align, gtk::Align, i32, i32, &str); 8] = [
            (End, Fill, 1, 0, "ew-resize"),
            (Start, Fill, -1, 0, "ew-resize"),
            (Fill, End, 0, 1, "ns-resize"),
            (Fill, Start, 0, -1, "ns-resize"),
            (End, End, 1, 1, "nwse-resize"),
            (Start, Start, -1, -1, "nwse-resize"),
            (End, Start, 1, -1, "nesw-resize"),
            (Start, End, -1, 1, "nesw-resize"),
        ];
        for (halign, valign, xs, ys, cursor) in grips {
            let corner = xs != 0 && ys != 0;
            let grip = gtk::Box::builder()
                .halign(halign)
                .valign(valign)
                .width_request(if xs != 0 { GRIP * if corner { 2 } else { 1 } } else { -1 })
                .height_request(if ys != 0 { GRIP * if corner { 2 } else { 1 } } else { -1 })
                .css_classes(["over-grip"])
                .build();
            // Along an edge from end to end, but clear of the corners'.
            if !corner {
                match (halign, valign) {
                    (Fill, _) => grip.set_margin_start(GRIP * 2),
                    _ => grip.set_margin_top(GRIP * 2),
                }
                match (halign, valign) {
                    (Fill, _) => grip.set_margin_end(GRIP * 2),
                    _ => grip.set_margin_bottom(GRIP * 2),
                }
            }
            debug_assert!(halign != Center && valign != Center);
            grip.set_cursor_from_name(Some(cursor));
            let drag = gtk::GestureDrag::new();
            // The size it had and where the pointer was, as the drag began,
            // in the window's own terms: the grip moves as the dialog grows,
            // so the drag's offsets from it would undo each step the next.
            let from: Rc<Cell<(i32, i32)>> = Rc::default();
            let from_at: Rc<Cell<(f64, f64)>> = Rc::default();
            let (start, start_at) = (from.clone(), from_at.clone());
            drag.connect_drag_begin(glib::clone!(
                #[weak]
                view,
                move |drag, _, _| {
                    let Some(at) = drag.current_event().and_then(|event| event.position()) else { return };
                    drag.set_state(gtk::EventSequenceState::Claimed);
                    start.set((view.width(), view.height()));
                    start_at.set(at);
                }
            ));
            let (weak_dialog, weak_app) = (dialog.downgrade(), Rc::downgrade(self));
            drag.connect_drag_update(move |drag, _, _| {
                let (Some(dialog), Some(this)) = (weak_dialog.upgrade(), weak_app.upgrade()) else { return };
                let Some((x, y)) = drag.current_event().and_then(|event| event.position()) else { return };
                let ((w, h), (x0, y0)) = (from.get(), from_at.get());
                let (dx, dy) = ((x - x0) as i32, (y - y0) as i32);
                // The dialog stays in the middle, so it grows twice as far as
                // its edge moves.
                let most = (this.window.width() - 2 * GRIP, this.window.height() - 2 * GRIP);
                if xs != 0 {
                    let wanted = w + 2 * xs * dx;
                    dialog.set_content_width(wanted.clamp(LEAST_WIDTH, most.0.max(LEAST_WIDTH)));
                }
                if ys != 0 {
                    let wanted = h + 2 * ys * dy;
                    dialog.set_content_height(wanted.clamp(LEAST_HEIGHT, most.1.max(LEAST_HEIGHT)));
                }
            });
            let (weak_dialog, weak_app) = (dialog.downgrade(), Rc::downgrade(self));
            drag.connect_drag_end(move |_, _, _| {
                let (Some(dialog), Some(this)) = (weak_dialog.upgrade(), weak_app.upgrade()) else { return };
                if remembers {
                    this.set_peek_size(dialog.content_width(), dialog.content_height());
                }
            });
            grip.add_controller(drag);
            overlay.add_overlay(&grip);
        }
        overlay
    }

    /// The bars along a preview's or a peek's top and foot. Along its top: the pane's
    /// mark, title, workspace and tab, then the button that sends every key
    /// to the pane, Move Pane Here, Go To and the close button. Move Pane
    /// Here is only for a pane of the workspace shown, in another tab: a
    /// pane runs in its workspace. Along its foot: how to close it, and
    /// how keys get to the pane, which `escape` changes. For a peek's panes,
    /// made beside `fresh_from` when it's `Some`, the workspace and
    /// tab are those they would go to, Move Pane Here is Move Pane to Tab,
    /// and there's no Go To, nor mark or title: their headers show those.
    fn over_bar(
        self: &Rc<Self>,
        leaf: &gtk::Widget,
        escape: PeekEscape,
        fresh_from: Option<Option<gtk::Widget>>,
    ) -> Bar {
        let mark = crate::cue::StateMark::new();
        mark.add_css_class("palette-mark");
        let fresh = fresh_from.is_some();
        let title = gtk::Label::builder()
            .label(agents::clean_title(&panes::title(leaf).shown))
            .ellipsize(gtk::pango::EllipsizeMode::End)
            .xalign(0.0)
            .visible(!fresh)
            .css_classes(["heading"])
            .build();
        let mut place = String::new();
        let placed = match fresh_from {
            Some(from) => from.filter(|from| panes::root_of(from).is_some()).or_else(|| self.active_leaf()),
            None => Some(leaf.clone()),
        };
        if let Some(leaf) = &placed
            && let Some(view) = panes::view_of(leaf)
        {
            place = self.listed_view(&view);
            let tab = panes::root_of(leaf).and_then(|root| page_of_root(&root));
            if let Some((tabs, page)) = tab {
                place.push_str(&format!(" › {}", tab_label(&page, tabs.page_position(&page).max(0) as usize).shown));
            }
            if !self.shared.app_of(leaf).is_some_and(|app| Rc::ptr_eq(&app, self)) {
                place = gettext!("{place}, in another window", place);
            }
        }
        let place = gtk::Label::builder()
            .label(place)
            .ellipsize(gtk::pango::EllipsizeMode::End)
            .hexpand(true)
            .xalign(0.0)
            .css_classes(["caption", "dim-label"])
            .build();
        let sending = match (escape, fresh) {
            // Translators: Escape is a key.
            (PeekEscape::Closes, _) => gettext("Send every key to the pane, Escape too"),
            // Translators: The keys that hide or close the peek.
            (PeekEscape::Pane, true) => gettext("Send every key to the pane, the peek's own too"),
            // Translators: The keys that close the preview.
            (PeekEscape::Pane, false) => gettext("Send every key to the pane, the preview's own too"),
        };
        let sends = gtk::ToggleButton::builder()
            .icon_name("input-keyboard-symbolic")
            .tooltip_text(shortcuts::hinted(sending, PANE_TAKES_KEYS))
            .css_classes(["flat"])
            .build();
        let label = if fresh { gettext("Move Pane to Tab") } else { gettext("Move Pane Here") };
        let move_here = gtk::Button::builder().label(label).css_classes(["flat"]).build();
        let into = self.tab_root();
        let same_view = panes::view_of(leaf).is_some_and(|view| into.as_ref().and_then(panes::view_of) == Some(view));
        let other_tab = panes::root_of(leaf) != into;
        move_here.set_sensitive(fresh || (same_view && other_tab));
        move_here.set_tooltip_text(Some(&match (fresh, same_view, other_tab) {
            (true, _, _) => {
                let tip =
                    gettext("Put the pane in this tab, with those stacked on it, beside the one it was opened from");
                shortcuts::hinted(tip, PEEK_MOVE_HERE)
            }
            (false, true, true) => {
                shortcuts::hinted(gettext("Move the pane into this tab, beside its pane in use"), PEEK_MOVE_HERE)
            }
            (false, true, false) => gettext("It's in this tab already"),
            (false, false, _) => gettext("Only a pane of the workspace shown can move into its tab"),
        }));
        let go = gtk::Button::builder()
            .label(pgettext("an action", "Go To"))
            .tooltip_text(shortcuts::hinted(gettext("Go to the pane, in its tab"), PREVIEW_GO_TO))
            .css_classes(["flat"])
            .visible(!fresh)
            .build();
        let close = gtk::Button::builder().icon_name("window-close-symbolic").css_classes(["flat"]).build();
        let top = gtk::Box::builder().spacing(8).css_classes(["over-bar"]).build();
        top.append(&mark);
        top.append(&title);
        top.append(&place);
        top.append(&sends);
        top.append(&move_here);
        top.append(&go);
        top.append(&close);
        let hint = gtk::Label::builder()
            .xalign(0.0)
            .ellipsize(gtk::pango::EllipsizeMode::End)
            .css_classes(["caption", "dim-label", "over-hint"])
            .build();
        crate::longer::whole_under_pointer(&hint);
        Bar { top, hint, mark, sends, move_here, go, close }
    }

    /// Makes `dialog`, a peek's on the pane `leaf`, as big as the last one
    /// was dragged to, else most of the window, but no wider than its
    /// columns need. A window that has no size yet counts as the size it
    /// opens at.
    fn size_peek(&self, dialog: &adw::Dialog, leaf: &gtk::Widget) {
        let (across, down) = match self.window.width() {
            0 => self.window.default_size(),
            width => (width, self.window.height()),
        };
        let (width, height) = match self.peek_size() {
            Some((w, h)) => (across * w as i32 / 100, down * h as i32 / 100),
            None => (share_of(across).min(self.new_peek_width(leaf)), share_of(down)),
        };
        dialog.set_content_width(width.max(LEAST_WIDTH));
        dialog.set_content_height(height.max(LEAST_HEIGHT));
    }

    /// The widest a peek on the new pane `leaf` is, in pixels: as wide as
    /// `NEW_COLUMNS` of its terminal font, or the profile's.
    fn new_peek_width(&self, leaf: &gtk::Widget) -> i32 {
        let shared = terminal::shared_of(leaf).unwrap_or_else(|| self.current_profile().terminals.clone());
        let font = gtk::pango::FontDescription::from_string(&shared.settings.borrow().terminal_font());
        let (cw, _) = crate::screen::cell_size(&self.window.pango_context(), &font);
        (NEW_COLUMNS * cw + EDGES) as i32
    }

    /// How much a second view of a terminal of `size` scales its font, in
    /// `shared`'s look, to fit over this window: at most as it is.
    fn preview_scale(&self, shared: &terminal::Shared, size: Size) -> f64 {
        let font = gtk::pango::FontDescription::from_string(&shared.settings.borrow().terminal_font());
        let (cw, ch) = crate::screen::cell_size(&self.window.pango_context(), &font);
        let room_w = f64::from(self.window.width()) * TERMINAL_SHARE - EDGES;
        let room_h = f64::from(self.window.height()) * TERMINAL_SHARE - BARS_HEIGHT - EDGES;
        let (w, h) = (f64::from(size.cols.max(1)) * cw, f64::from(size.rows.max(1)) * ch);
        if w <= 0.0 || h <= 0.0 {
            return 1.0;
        }
        (room_w / w).min(room_h / h).clamp(0.3, 1.0)
    }

    /// Shows in the open preview's bar what state its pane is in, as the
    /// queue marks it: its agent's, or new output. The headers of a peek's
    /// panes show it themselves.
    pub(super) fn show_preview_mark(&self) {
        let Some(open) = self.pane_over.borrow().clone() else { return };
        if open.fresh.borrow().is_some() {
            return;
        }
        let Some(leaf) = open.leaf.upgrade() else { return };
        let shown = crate::cue::of_pane(&leaf, true);
        let mark = &open.bar.mark;
        mark.set_cue(shown);
        mark.set_tooltip_text(shown.map(|cue| cue.words()).as_deref());
    }

    /// Puts away what's open over this window, if anything is, for a preview
    /// or a peek: closes a preview and hides a peek. What opened it isn't
    /// told: the other is back to it.
    pub(super) fn close_over(&self) {
        let Some(open) = self.pane_over.borrow_mut().take() else { return };
        open.after.take();
        open.left.set(Left::Elsewhere);
        open.hide();
    }

    /// Puts away what's open over this window, if anything is, to go to what
    /// it covers: hides a peek, and closes a preview with what opened it.
    pub(super) fn leave_over(&self) {
        let open = self.pane_over.borrow().clone();
        if let Some(open) = open {
            open.left.set(Left::Elsewhere);
            open.hide();
        }
    }

    /// Gives what the preview or peek in `dialog` shows the keyboard focus,
    /// if that's one.
    pub(super) fn focus_over(&self, dialog: &adw::Dialog) {
        let open = self.pane_over.borrow().clone();
        if let Some(open) = open.filter(|open| open.dialog.upgrade().as_ref() == Some(dialog)) {
            open.focus();
        }
    }

    /// The preview or peek `open` has closed: a pane previewed gets back what
    /// it lent and counts as seen, and what opened it and what it left to do
    /// run.
    fn over_closed(self: &Rc<Self>, open: &Rc<Open>) {
        // A key still held was for it, such as the one that closed it.
        shortcuts::spend_key();
        if self.pane_over.borrow().as_ref().is_some_and(|now| Rc::ptr_eq(now, open)) {
            self.pane_over.borrow_mut().take();
        }
        if let Some(leaf) = open.leaf.upgrade() {
            if let Some(handler) = open.closing.take() {
                leaf.disconnect(handler);
            }
            if let Some(child) = &open.lent {
                panes::take_back(&leaf, child);
            }
            self.seen_over(&leaf);
            panes::set_previewed(&leaf, None);
        }
        // A peek's panes are kept, hidden, unless they closed; the pane they
        // were opened from has the focus back, unless something else is over
        // the window now.
        if let Some(mut fresh) = open.fresh.take() {
            let back = fresh.from.as_ref().and_then(|from| from.upgrade());
            let typing = fresh.from_typing.take();
            if open.ends.get() || fresh.panes().is_empty() {
                fresh.end();
            } else {
                self.window_of(fresh.tab().as_ref()).keep_hidden(fresh);
            }
            if let Some(from) = back {
                let weak = Rc::downgrade(self);
                glib::idle_add_local_once(move || {
                    let covered = |this: Rc<Self>| this.pane_over.borrow().is_some();
                    if weak.upgrade().is_none_or(covered) {
                        return;
                    }
                    if !typing.is_some_and(|typing| typing.resume()) {
                        panes::focus(&from);
                    }
                });
            }
            self.close_if_empty();
        }
        if let Some(from) = open.popout.as_ref().filter(|_| open.left.get() == Left::Back) {
            self.back_to(from);
        }
        if let Some(after) = open.after.take() {
            after(open.left.get());
        }
        if let Some(then) = open.then.take() {
            // Once the focus is back where it was.
            glib::idle_add_local_once(then);
        }
    }

    /// Whether `fresh`, the panes of a peek hidden, belong to the tab
    /// shown: the one they were opened from, or with that gone, any of its
    /// workspace's.
    fn hidden_here(&self, fresh: &Fresh) -> bool {
        let shown = self.tab_in_use();
        match (fresh.tab(), &shown) {
            (Some(tab), shown) => shown.as_ref() == Some(&tab),
            (None, Some(shown)) => panes::view_of(&shown.child()).as_ref() == Some(&fresh.view),
            (None, None) => self.current_view().as_ref() == Some(&fresh.view),
        }
    }

    /// Shows again the panes of a peek hidden, those at `at` among
    /// those kept, going to their tab first, or with `None` those hidden
    /// last from the tab shown. False when there are none.
    pub(super) fn show_kept_peek(self: &Rc<Self>, at: Option<usize>) -> bool {
        let fresh = {
            let mut panes = self.kept_peeks.panes.borrow_mut();
            let at = at.or_else(|| panes.iter().rposition(|f| self.hidden_here(f)));
            match at.filter(|at| *at < panes.len()) {
                Some(at) => panes.remove(at),
                None => return false,
            }
        };
        fresh.release();
        self.show_kept_peeks();
        let tab = fresh.tab();
        // A tab in a window of its own is shown there, whatever this window
        // shows.
        if !tab.as_ref().is_some_and(|tab| panes::is_popped_out(&tab.child())) {
            if self.current_view().as_ref() != Some(&fresh.view) {
                self.ensure_view(&fresh.view);
                self.select(&fresh.view);
            }
            if let Some(tab) = &tab
                && let Some((tabs, _)) = page_of_root(&tab.child())
            {
                tabs.set_selected_page(tab);
            }
        }
        // The pane they were opened from while it's still in a tab, else
        // the one in use; their tab, which may have gone, is the one shown
        // now.
        let from = fresh.from.as_ref().and_then(|from| from.upgrade()).filter(|from| panes::root_of(from).is_some());
        let from = from.or_else(|| self.active_leaf());
        let tab = tab.or_else(|| self.tab_in_use());
        let fresh = Fresh { from: from.map(|from| from.downgrade()), tab: tab.map(|page| page.downgrade()), ..fresh };
        self.show_fresh(fresh);
        self.window.present();
        true
    }

    /// The pane like `made` hidden last from the tab shown: where its peek is
    /// among those kept, the pane, and whether it's in front there.
    fn kept_like(&self, made: &NewPane) -> Option<(usize, gtk::Widget, bool)> {
        let keyed = self.keyed_panes();
        let peeks = self.kept_peeks.panes.borrow();
        let like = |fresh: &Fresh| fresh.front_first().iter().map(|l| self.keyed_as(&keyed, &fresh.view, l)).collect();
        let hidden: Vec<_> = peeks.iter().map(|fresh| (self.hidden_here(fresh), like(fresh))).collect();
        let (at, pane) = last_of(made, &hidden)?;
        Some((at, peeks[at].front_first().swap_remove(pane), pane == 0))
    }

    /// What the pane `leaf`, in `view`, is among `keyed`, what keys make:
    /// one of the pane type it was made as while that has a key, else a
    /// local terminal or one of its kind (see `changes_as`). None for one
    /// standing for a pane this Insulr can't show.
    fn keyed_as(&self, keyed: &[(char, NewPane)], view: &str, leaf: &gtk::Widget) -> Option<NewPane> {
        if follow::stands_in(leaf) {
            return None;
        }
        let name = panes::remembered_type(leaf);
        let typed =
            keyed.iter().find(|(_, made)| matches!(made, NewPane::Typed(typed) if Some(&typed.name) == name.as_ref()));
        typed.map(|(_, made)| made.clone()).or_else(|| self.changes_as(view, leaf))
    }

    /// Shows the pane like `made` hidden last from the tab shown again, in
    /// front of the others of its stack. False when there's none.
    pub(super) fn show_kept_like(self: &Rc<Self>, made: &NewPane) -> bool {
        match self.kept_like(made) {
            Some((at, _, true)) => self.show_kept_peek(Some(at)),
            Some((_, leaf, false)) => self.show_peek_pane(&leaf),
            None => false,
        }
    }

    /// Does as `show_kept_like`, or with `None` as `show_kept_peek`, for the
    /// action. A toast says when there's none, unless a command asked: it
    /// says so itself, given false.
    pub(super) fn show_kept_or_say(self: &Rc<Self>, made: Option<NewPane>) -> bool {
        let shown = match &made {
            Some(made) => self.show_kept_like(made),
            None => self.show_kept_peek(None),
        };
        if shown || asking::commanded() {
            return shown;
        }
        self.toast(&match made {
            // Translators: {kind} is such as "browser", or a pane type's name.
            // If it would need another form here, use a colon: "No peek of
            // this kind is hidden from this tab: {kind}".
            Some(made) => gettext!("No {kind} peek is hidden from this tab", kind = made.called(Called::Bare)),
            None => gettext("No peek is hidden from this tab"),
        });
        true
    }

    /// Whether the New Pane in a Peek keys and `made`'s would show one
    /// hidden from the tab shown again.
    pub(super) fn has_kept_like(&self, made: &NewPane) -> bool {
        self.kept_like(made).is_some()
    }

    /// Whether `key`, pressed with `state`, is still for the peek or preview
    /// the keys held down hid or closed (see `PeekKeys`).
    pub(super) fn peek_keys_take(&self, key: gdk::Key, state: gdk::ModifierType) -> bool {
        // Their key again, let go of since, opens or shows a peek.
        let again = |keys: &PeekKeys| key.to_lower() == keys.key.to_lower();
        let Some(keys) = self.peek_keys.take().filter(|keys| !again(keys)) else { return false };
        let letter = key.to_lower().to_unicode().filter(|_| state.contains(keys.mods));
        self.peek_keys.replace(Some(keys));
        self.keyed_panes().into_iter().any(|(k, _)| Some(k) == letter)
    }

    /// `key` was let go of, with `state` before that.
    pub(super) fn peek_keys_released(&self, key: gdk::Key, state: gdk::ModifierType) {
        let kept = self.peek_keys.take().filter(|keys| !shortcuts::lets_go(key, state, keys.key, keys.mods));
        self.peek_keys.replace(kept);
    }

    /// The title of the pane `show_kept_peek` with `None` would show.
    pub(super) fn kept_peek_title(&self) -> Option<String> {
        let panes = self.kept_peeks.panes.borrow();
        let fresh = panes.iter().rev().find(|f| self.hidden_here(f))?;
        Some(fresh.title().shown)
    }

    /// The titles of the panes of peeks hidden from tab `page`.
    pub(super) fn hidden_from(&self, page: &adw::TabPage) -> Vec<Said> {
        let panes = self.kept_peeks.panes.borrow();
        let from = panes.iter().filter(|f| f.tab().as_ref() == Some(page));
        from.map(Fresh::title).collect()
    }

    /// Ends what runs in the panes of the peeks hidden from tab
    /// `page`, which is closing.
    pub(super) fn end_hidden_from(self: &Rc<Self>, page: &adw::TabPage) {
        loop {
            let at = self.kept_peeks.panes.borrow().iter().position(|f| f.tab().as_ref() == Some(page));
            let Some(at) = at else { break };
            let fresh = self.kept_peeks.panes.borrow_mut().remove(at);
            fresh.end();
        }
        self.show_kept_peeks();
        self.close_if_empty();
    }

    /// What holds the panes of each peek hidden from tab `page`.
    pub(super) fn hidden_panes(&self, page: &adw::TabPage) -> Vec<gtk::Widget> {
        let panes = self.kept_peeks.panes.borrow();
        panes.iter().filter(|f| f.tab().as_ref() == Some(page)).map(|f| f.holder.clone().upcast()).collect()
    }

    /// The panes of the peeks hidden whose holders are `held`, whose
    /// tab closed as its last pane did, belong now to the tab `view` shows,
    /// if there's one, and the last of them shows; a toast says how many
    /// more are still hidden.
    pub(super) fn hand_on_hidden(self: &Rc<Self>, held: &[gtk::Widget], view: &str) {
        let tab = self.views.borrow().get(view).and_then(|v| v.tabs.selected_page());
        let mut last = None;
        for (at, fresh) in self.kept_peeks.panes.borrow_mut().iter_mut().enumerate() {
            if held.iter().any(|h| h == fresh.holder.upcast_ref::<gtk::Widget>()) && fresh.tab().is_none() {
                fresh.tab = tab.as_ref().map(|page| page.downgrade());
                last = Some((at, last.map_or(0, |(_, more)| more + 1)));
            }
        }
        let Some((at, more)) = last else { return };
        if self.pane_over.borrow().is_none() {
            self.show_kept_peek(Some(at));
        } else {
            // A preview or another peek is open: this one waits, as the
            // others do.
            return self.say_still_hidden(more + 1);
        }
        if more > 0 {
            self.say_still_hidden(more);
        }
    }

    /// Says that `n` peeks are still hidden, now from the tab shown, with a
    /// button that shows the last of them.
    fn say_still_hidden(self: &Rc<Self>, n: usize) {
        let title =
            ngettext!("A peek is still hidden, now from this tab", "{n} peeks are still hidden, now from this tab", n);
        let toast = adw::Toast::builder().title(title).button_label(pgettext("an action", "Show")).timeout(6).build();
        let weak = Rc::downgrade(self);
        toast.connect_button_clicked(move |_| {
            if let Some(this) = weak.upgrade() {
                this.show_kept_peek(None);
            }
        });
        self.toasts.add_toast(toast);
    }

    /// Whether a peek is open over this window, or hidden from it.
    pub(super) fn has_peeks(&self) -> bool {
        self.pane_over.borrow().is_some() || !self.kept_peeks.panes.borrow().is_empty()
    }

    /// Has the peeks hidden from tab `page`, which came from another window,
    /// go with it to this one.
    pub(super) fn take_hidden_of(self: &Rc<Self>, page: &adw::TabPage) {
        self.take_hidden(|fresh| fresh.tab.as_ref().and_then(|tab| tab.upgrade()).as_ref() == Some(page));
    }

    /// Keeps the peek whose panes `holder` holds, hidden over another
    /// window, hidden over this one.
    pub(super) fn take_hidden_peek(self: &Rc<Self>, holder: &gtk::Widget) {
        self.take_hidden(|fresh| fresh.holder == *holder);
    }

    fn take_hidden(self: &Rc<Self>, its: impl Fn(&Fresh) -> bool) {
        for other in self.shared.windows().into_iter().filter(|other| !Rc::ptr_eq(other, self)) {
            let hidden: Vec<Fresh> = other.kept_peeks.panes.borrow_mut().extract_if(.., |fresh| its(fresh)).collect();
            if hidden.is_empty() {
                continue;
            }
            for fresh in hidden {
                self.keep_hidden(fresh);
            }
            other.show_kept_peeks();
            other.close_if_empty();
        }
    }

    /// Keeps the panes of a peek hidden over this window, as those hidden
    /// last.
    fn keep_hidden(self: &Rc<Self>, fresh: Fresh) {
        fresh.release();
        self.kept_peeks.shelf.append(&fresh.holder);
        self.kept_peeks.panes.borrow_mut().push(fresh);
        self.show_kept_peeks();
    }

    /// The window tab `page` is in, over which the peeks that belong to it
    /// are hidden, else this one.
    pub(super) fn window_of(self: &Rc<Self>, page: Option<&adw::TabPage>) -> Rc<App> {
        page.and_then(|page| self.shared.app_of(&page.child())).unwrap_or_else(|| self.clone())
    }

    /// The peeks of this window: those hidden, the one hidden last coming
    /// last, then the one open over it.
    pub(super) fn peeks(&self) -> Vec<Known> {
        let known =
            |fresh: &Fresh| Known { holder: fresh.holder.clone().upcast(), view: fresh.view.clone(), tab: fresh.tab() };
        let mut peeks: Vec<Known> = self.kept_peeks.panes.borrow().iter().map(known).collect();
        peeks.extend(self.kept_peeks.moving.borrow().as_ref().map(known));
        let open = self.pane_over.borrow();
        peeks.extend(open.as_ref().and_then(|open| open.fresh.borrow().as_ref().map(known)));
        peeks
    }

    /// Keeps `place`, a pane or the holder of a stack of them, which run in
    /// `view`, as a peek hidden from tab `page` over this window. Returns
    /// what holds its panes.
    pub(super) fn hide_new(
        self: &Rc<Self>,
        place: &gtk::Widget,
        view: &str,
        page: Option<&adw::TabPage>,
    ) -> gtk::Widget {
        let fresh = Fresh::new(place, None, view, page);
        let holder = fresh.holder.clone().upcast();
        self.keep_hidden(fresh);
        holder
    }

    /// Has the peek whose panes `holder` holds belong to tab `page`.
    pub(super) fn set_peek_tab(&self, holder: &gtk::Widget, page: &adw::TabPage) {
        let mut hidden = self.kept_peeks.panes.borrow_mut();
        let open = self.pane_over.borrow();
        let mut shown = open.as_ref().map(|open| open.fresh.borrow_mut());
        let mut peeks = hidden.iter_mut().chain(shown.as_mut().and_then(|fresh| fresh.as_mut()));
        if let Some(fresh) = peeks.find(|fresh| fresh.holder == *holder) {
            fresh.tab = Some(page.downgrade());
        }
    }

    /// Lets go of the peeks whose panes were all taken out of them.
    pub(super) fn drop_emptied_peeks(self: &Rc<Self>) {
        let emptied = |fresh: &Fresh| fresh.place().is_none();
        if self.kept_peeks.panes.borrow_mut().extract_if(.., |fresh| emptied(fresh)).count() > 0 {
            self.show_kept_peeks();
            self.close_if_empty();
        }
        let open = self.pane_over.borrow().clone();
        if let Some(open) = open.filter(|open| open.fresh.borrow().as_ref().is_some_and(emptied)) {
            open.close();
        }
    }

    /// Ends the peeks of `view`, which has gone, the one open over this
    /// window too.
    pub(super) fn end_peeks_of(self: &Rc<Self>, view: &str) {
        let open = self.pane_over.borrow().clone();
        if let Some(open) = open.filter(|open| open.front_in(view).is_some()) {
            open.ends.set(true);
            open.close();
        }
        let gone: Vec<Fresh> = self.kept_peeks.panes.borrow_mut().extract_if(.., |fresh| fresh.view == view).collect();
        gone.into_iter().for_each(Fresh::end);
        self.show_kept_peeks();
    }

    /// Whether a peek over this window, open or hidden, runs in `view`.
    pub(super) fn has_peek_in(&self, view: &str) -> bool {
        let open = self.pane_over.borrow();
        open.as_ref().is_some_and(|open| open.front_in(view).is_some()) || self.hides_peek_in(view)
    }

    /// Whether the panes of a peek hidden over this window run in
    /// `view`.
    pub(super) fn hides_peek_in(&self, view: &str) -> bool {
        self.kept_peeks.panes.borrow().iter().any(|fresh| fresh.view == view)
    }

    /// Whether `leaf` is one of the panes of a peek hidden over this
    /// window.
    pub(super) fn keeps_peek(&self, leaf: &gtk::Widget) -> bool {
        self.kept_peeks.panes.borrow().iter().any(|f| f.holds(leaf))
    }

    /// Ends what runs in the panes of the peeks hidden over this window,
    /// which is closing, unless Insulr closes with it. Application panes
    /// there close with the window's.
    pub(super) fn end_kept_peeks(&self) {
        for fresh in self.kept_peeks.panes.borrow().iter() {
            fresh.panes().iter().for_each(terminal::hang_up_of);
        }
    }

    /// Where the peek hidden whose panes `holder` holds is among those
    /// kept, if it's still one.
    fn kept_at(&self, holder: &glib::WeakRef<gtk::Box>) -> Option<usize> {
        let holder = holder.upgrade()?;
        self.kept_peeks.panes.borrow().iter().position(|fresh| fresh.holder == holder)
    }

    /// Shows the header bar's button for the peeks hidden while there are
    /// any, which lists them: each shows its peek again, and its close
    /// button closes it.
    fn show_kept_peeks(self: &Rc<Self>) {
        let button = &self.kept_peeks.button;
        let n = self.kept_peeks.panes.borrow().len();
        button.set_visible(n > 0);
        // Open, it lists those there are now.
        if let Some(popover) = button.popover().filter(|popover| popover.is_visible()) {
            match n {
                0 => popover.popdown(),
                _ => {
                    popover.set_child(Some(&self.kept_peeks_list(&popover)));
                    popover.child_focus(gtk::DirectionType::TabForward);
                }
            }
        }
        self.show_folds();
        button.set_tooltip_text(Some(&match shortcuts::label(NEW_PEEK) {
            Some(keys) => ngettext!(
                "A peek hidden, its programs running: {keys} shows the last",
                "{n} peeks hidden, their programs running: {keys} shows the last",
                n,
                keys
            ),
            None => ngettext!("A peek hidden, its programs running", "{n} peeks hidden, their programs running", n),
        }));
        let weak = Rc::downgrade(self);
        button.set_create_popup_func(move |button| {
            if let Some(this) = weak.upgrade() {
                let popover = gtk::Popover::new();
                popover.set_child(Some(&this.kept_peeks_list(&popover)));
                button.set_popover(Some(&popover));
            }
        });
    }

    /// Where the panes `fresh` of a peek hidden would go: their
    /// workspace, and the tab they belong to.
    fn kept_place(&self, fresh: &Fresh) -> String {
        let mut place = self.listed_view(&fresh.view);
        if let Some(tab) = fresh.tab()
            && let Some(tabs) = tab.child().ancestor(adw::TabView::static_type()).and_downcast::<adw::TabView>()
        {
            place.push_str(&format!(" › {}", tab_label(&tab, tabs.page_position(&tab).max(0) as usize).shown));
        }
        place
    }

    /// Each new pane of the peeks hidden over this window, those behind
    /// others too, with where its peek is among them, for Go To: its
    /// title, and where it would go.
    pub(super) fn kept_peek_panes(&self) -> Vec<(gtk::Widget, String, String)> {
        let panes = self.kept_peeks.panes.borrow();
        panes
            .iter()
            .flat_map(|fresh| {
                let place = self.kept_place(fresh);
                fresh.panes().into_iter().map(move |leaf| {
                    let title = agents::clean_title(&panes::title(&leaf).shown).to_string();
                    (leaf, title, place.clone())
                })
            })
            .collect()
    }

    /// The peeks hidden, for `popover`, the header bar's list of them.
    fn kept_peeks_list(self: &Rc<Self>, popover: &gtk::Popover) -> gtk::ListBox {
        let list = gtk::ListBox::builder().css_classes(["navigation-sidebar"]).build();
        let kept = self.kept_peeks.panes.borrow();
        // The one hidden last first.
        for fresh in kept.iter().rev() {
            let holder = fresh.holder.downgrade();
            let words = gtk::Box::builder()
                .orientation(gtk::Orientation::Vertical)
                .valign(gtk::Align::Center)
                .hexpand(true)
                .build();
            let label = |text: &str| {
                gtk::Label::builder()
                    .label(text)
                    .xalign(0.0)
                    .max_width_chars(40)
                    .ellipsize(gtk::pango::EllipsizeMode::End)
                    .build()
            };
            words.append(&label(&fresh.title().shown));
            let under = label(&self.kept_place(fresh));
            under.add_css_class("caption");
            under.add_css_class("dim-label");
            words.append(&under);
            let close = gtk::Button::builder()
                .icon_name("window-close-symbolic")
                .tooltip_text(pgettext("an action", "Close"))
                .css_classes(["flat", "circular", "pane-button"])
                .valign(gtk::Align::Center)
                .build();
            let (weak, held) = (Rc::downgrade(self), holder.clone());
            close.connect_clicked(glib::clone!(
                #[weak]
                popover,
                move |_| {
                    popover.popdown();
                    if let Some(this) = weak.upgrade()
                        && let Some(at) = this.kept_at(&held)
                    {
                        let panes = this.kept_peeks.panes.borrow()[at].panes();
                        this.close_panes(&panes);
                    }
                }
            ));
            let line = gtk::Box::builder().spacing(6).build();
            line.append(&words);
            line.append(&close);
            let row = gtk::ListBoxRow::builder().child(&line).build();
            crate::a11y::name_row(&row);
            KEPT.set(&row, holder);
            list.append(&row);
        }
        let weak = Rc::downgrade(self);
        list.connect_row_activated(glib::clone!(
            #[weak]
            popover,
            move |_, row| {
                popover.popdown();
                if let Some(this) = weak.upgrade()
                    && let Some(at) = KEPT.get(row).and_then(|holder| this.kept_at(&holder))
                {
                    this.show_kept_peek(Some(at));
                }
            }
        ));
        list
    }

    /// Marks what the pane `leaf`, in a preview or a peek, showed as seen: its agent's
    /// finished or failed turn, its new output and what the desktop was
    /// told of it.
    fn seen_over(&self, leaf: &gtk::Widget) {
        agents::seen_if_done(leaf);
        notify::withdraw(leaf);
        match self.shared.app_of(leaf).filter(|_| panes::root_of(leaf).is_some()) {
            Some(owner) => owner.mark_seen_here(leaf),
            None => panes::mark_seen(leaf),
        }
    }

    /// Move Pane to Tab, for a peek's panes: puts them, the pane or its
    /// stack, beside the pane they were opened from while that's still in a
    /// tab of their workspace, else beside the pane in use there, or in a
    /// tab of their own, and goes to the one in front.
    fn keep_new_panes(self: &Rc<Self>, fresh: &Fresh) {
        let front = fresh.front();
        let Some(place) = fresh.take_place() else { return };
        let theirs = |leaf: &gtk::Widget| {
            panes::root_of(leaf).is_some() && panes::view_of(leaf).as_deref() == Some(fresh.view.as_str())
        };
        let from = fresh.from.as_ref().and_then(|from| from.upgrade());
        match from.filter(theirs).or_else(|| self.active_leaf().filter(theirs)) {
            Some(beside) => panes::split(&beside, &place, Direction::Right),
            None => self.add_tab(&fresh.view, &place),
        }
        if let Some(front) = front {
            self.retitle_tab(&front);
            self.show_pane(&front);
        }
    }

    /// Move Pane Here: moves the pane `leaf` into tab `into`, in use as its
    /// preview opened, beside its pane in use, and goes to it there.
    fn move_here(self: &Rc<Self>, leaf: &gtk::Widget, into: Option<adw::TabPage>) {
        let Some(page) = into.or_else(|| self.tab_in_use()) else { return };
        if self.move_to_tab(leaf, Some(&page)) {
            self.show_pane(leaf);
        } else {
            self.toast(&gettext("Couldn't move the pane here"));
        }
    }
}

impl Open {
    /// Whether it's a peek, rather than a preview.
    fn is_peek(&self) -> bool {
        self.fresh.borrow().is_some()
    }

    /// The pane in front in it, when it's a peek of `view`.
    fn front_in(&self, view: &str) -> Option<gtk::Widget> {
        self.fresh.borrow().as_ref().filter(|fresh| fresh.view == view)?.front()
    }

    fn close(&self) {
        if let Some(dialog) = self.dialog.upgrade() {
            dialog.force_close();
        }
    }

    /// Hides a peek, its programs still running, with where typing was in
    /// it to go on from. It closes a preview.
    fn hide(&self) {
        if let (Some(app), Some(fresh)) = (self.app.upgrade(), self.fresh.borrow_mut().as_mut()) {
            fresh.typing = fresh.front().and_then(|front| Typing::of(app.window.upcast_ref(), &front));
        }
        self.close();
    }

    /// Closes it to go elsewhere, then does `then`.
    fn leave(&self, then: Box<dyn FnOnce()>) {
        self.left.set(Left::Elsewhere);
        *self.then.borrow_mut() = Some(then);
        self.close();
    }

    /// Does what `key` pressed with `state` does in it, ahead of the pane:
    /// its own shortcuts, and Escape, which hides a peek and closes a
    /// preview unless Preferences have it go to the pane, and in a peek, the
    /// shortcuts that close its pane, stack another on it and go through
    /// their stack.
    /// While every key goes to the pane, only the one that takes them back.
    /// False when the key is the pane's.
    fn key(&self, key: gdk::Key, state: gdk::ModifierType) -> bool {
        use gdk::ModifierType as M;
        let sends = &self.bar.sends;
        if shortcuts::pressed(PANE_TAKES_KEYS, key, state) {
            sends.set_active(!sends.is_active());
            return true;
        }
        if sends.is_active() {
            return false;
        }
        let plain = !state.intersects(M::CONTROL_MASK | M::ALT_MASK | M::SHIFT_MASK | M::SUPER_MASK);
        let escape = key == gdk::Key::Escape && plain;
        // A find bar with the focus closes first.
        if escape && (self.escape == PeekEscape::Pane || self.finding()) {
            return false;
        }
        // The keys that open a new pane in a peek hide it, its program
        // still running, to show again; a preview they close.
        let toggled = shortcuts::pressed(NEW_PEEK, key, state);
        if toggled && let Some(app) = self.app.upgrade() {
            let mods = state & gtk::accelerator_get_default_mod_mask();
            app.peek_keys.replace(Some(PeekKeys { key, mods }));
        }
        let peek = self.is_peek();
        if escape || toggled {
            self.hide();
        } else if shortcuts::pressed(PEEK_CLOSE, key, state) {
            self.bar.close.emit_clicked();
        } else if shortcuts::pressed(PREVIEW_GO_TO, key, state) {
            // A peek's panes are in no tab to go to.
            if !peek {
                self.bar.go.emit_clicked();
            }
        } else if shortcuts::pressed(PEEK_MOVE_HERE, key, state) {
            if self.bar.move_here.is_sensitive() {
                self.bar.move_here.emit_clicked();
            }
        } else if peek && shortcuts::pressed("close-pane", key, state) {
            if let Some(app) = self.app.upgrade() {
                app.close_pane(&self.focused_content());
            }
        } else if peek && let Some(under) = stacking(key, state) {
            self.stack_new(under);
        } else if peek && shortcuts::pressed("next-stacked-pane", key, state) {
            self.step_stack(1);
        } else if peek && shortcuts::pressed("previous-stacked-pane", key, state) {
            self.step_stack(-1);
        // As in a pane, which has these from the window's shortcuts, which
        // don't run in a dialog.
        } else if shortcuts::pressed("copy", key, state) {
            return terminal::copy(&self.focused_content());
        } else if shortcuts::pressed("paste", key, state) {
            return terminal::paste(&self.focused_content());
        } else if shortcuts::pressed("find", key, state) {
            return self.finds_in().is_some_and(|leaf| find_in(&leaf));
        } else {
            return false;
        }
        true
    }

    /// What copying and pasting act on: of a peek's panes, the one in front.
    fn focused_content(&self) -> gtk::Widget {
        let front = self.fresh.borrow().as_ref().and_then(Fresh::front);
        front.unwrap_or_else(|| self.content.clone())
    }

    /// The pane whose find bar is in it: what a pane lends has its own, and a
    /// second view of a terminal has none.
    fn finds_in(&self) -> Option<gtk::Widget> {
        match self.lent {
            Some(_) => self.leaf.upgrade(),
            None => Some(self.focused_content()),
        }
    }

    /// Whether a find bar in it has the keyboard focus.
    fn finding(&self) -> bool {
        let focus = self.dialog.upgrade().and_then(|dialog| dialog.root()).and_then(|root| root.focus());
        std::iter::successors(focus, |w| w.parent()).any(|w| w.has_css_class("find-bar"))
    }

    /// Gives what it shows the keyboard focus: the pane in front, of new
    /// panes, and the entry in it that had it as they were hidden.
    fn focus(&self) {
        let typing = self.fresh.borrow_mut().as_mut().and_then(|fresh| fresh.typing.take());
        if typing.is_some_and(|typing| typing.resume()) {
            return;
        }
        let front = self.fresh.borrow().as_ref().and_then(Fresh::front);
        match front {
            Some(front) => panes::focus(&front),
            None => panes::focus_in(&self.content),
        }
    }

    /// Stacks a new terminal on the new pane in front, its tab under that
    /// one's with `under`.
    fn stack_new(&self, under: bool) {
        let (Some(app), Some((front, view))) = (
            self.app.upgrade(),
            self.fresh.borrow().as_ref().and_then(|fresh| Some((fresh.front()?, fresh.view.clone()))),
        ) else {
            return;
        };
        let new = app.split_pane(&view, Kind::Terminal, &front);
        match under {
            true => panes::stack_under(&front, &new, true),
            false => panes::stack(&front, &new),
        }
    }

    /// Brings the next of a peek's stack in front, or with `delta`
    /// -1 the one before, round again at either end.
    fn step_stack(&self, delta: i32) {
        let Some(front) = self.fresh.borrow().as_ref().and_then(Fresh::front) else { return };
        let stacked = panes::stacked(&front);
        if stacked.len() < 2 {
            return;
        }
        let at = stacked.iter().position(|pane| *pane == front).unwrap_or(0);
        let next = (at as i32 + delta).rem_euclid(stacked.len() as i32) as usize;
        panes::focus(&stacked[next]);
    }

    /// Whether Escape goes to the pane.
    fn sends_escape(&self) -> bool {
        self.bar.sends.is_active() || self.escape == PeekEscape::Pane
    }

    /// Shows whether every key goes to the pane: along its foot, how to
    /// hide or close it and get keys to the pane or back.
    fn show_sending(&self) {
        let (peek, sends) = (self.is_peek(), self.bar.sends.is_active());
        self.bar.close.set_tooltip_text(Some(&match self.escape {
            PeekEscape::Closes if !peek => gettext("Close (Escape)"),
            _ => shortcuts::hinted(pgettext("an action", "Close"), PEEK_CLOSE),
        }));
        let hide = shortcuts::label(NEW_PEEK);
        let closes = shortcuts::label(PEEK_CLOSE);
        // Translators: In place of the keys that do it, at the start of a
        // sentence such as {keys} takes them back.
        let keys = shortcuts::label(PANE_TAKES_KEYS).unwrap_or_else(|| gettext("The keyboard button"));
        let escape = self.escape == PeekEscape::Closes;
        if sends {
            // What puts it away once the keys are taken back.
            let back = match (peek, escape, hide) {
                // Translators: Them are the keys, and it is the peek.
                (true, true, _) => gettext!("{keys} takes them back, then Escape hides it.", keys),
                // Translators: Them are the keys. Escape closes the preview.
                (false, true, _) => gettext!("{keys} takes them back, then Escape closes.", keys),
                (true, false, Some(hide)) => gettext!("{keys} takes them back, then {hide} hides it.", keys, hide),
                (true, false, None) => match closes {
                    Some(close) => gettext!("{keys} takes them back, then {close} closes it.", keys, close),
                    None => gettext!("{keys} takes them back, then the close button closes it.", keys),
                },
                (false, false, _) => match closes {
                    Some(close) => gettext!("{keys} takes them back, then {close} closes.", keys, close),
                    None => gettext!("{keys} takes them back, then the close button closes.", keys),
                },
            };
            self.bar.hint.set_label(&i18n::sentences(&[gettext("Every key goes to the pane."), back]));
            return;
        }
        let mut said = match (peek, escape) {
            // Translators: Escape is a key, which closes the preview.
            (false, true) => vec![gettext("Escape closes.")],
            (false, false) => vec![
                // Translators: Escape is a key. Pressed, the program in the
                // pane gets it.
                gettext("Escape goes to the pane."),
                match &closes {
                    // Translators: {keys} close the preview.
                    Some(keys) => gettext!("{keys} closes.", keys),
                    // Translators: It closes the preview.
                    None => gettext("The close button closes."),
                },
            ],
            // Translators: Escape is a key, and it is the peek.
            (true, true) => vec![gettext("Escape hides it, still running.")],
            (true, false) => {
                // Translators: It is the peek. {keys} are keys.
                let hides = hide.map(|hide| gettext!("{keys} hides it, still running.", keys = hide));
                [gettext("Escape goes to the pane.")].into_iter().chain(hides).collect()
            }
        };
        if peek {
            said.push(match closes {
                // Translators: It is the peek. {keys} are keys. "{keys}: closes
                // it." is fine.
                Some(keys) => gettext!("{keys} closes it.", keys),
                // Translators: It is the peek.
                None => gettext("The close button closes it."),
            });
            said.extend(
                shortcuts::label(panes::STACK_ID).map(|keys| gettext!("{keys} stacks a terminal on it.", keys)),
            );
        }
        if escape {
            // Translators: Escape is a key.
            said.push(gettext!("{keys} sends every key to the pane, Escape too.", keys));
        }
        self.bar.hint.set_label(&i18n::sentences(&said));
    }
}

/// What a preview, or a peek none was sized before, takes of `n` pixels of
/// the window.
fn share_of(n: i32) -> i32 {
    (f64::from(n) * LENT_SHARE) as i32
}

/// Of the peeks `hidden`, the one hidden last coming last, each with whether
/// it belongs to the tab shown and what its panes are, the one in front
/// first: the last of that tab's with a pane that's `made` in it, and which
/// of its panes that is.
fn last_of<T: PartialEq>(made: &T, hidden: &[(bool, Vec<Option<T>>)]) -> Option<(usize, usize)> {
    hidden.iter().enumerate().rev().filter(|(_, (here, _))| *here).find_map(|(at, (_, panes))| {
        let pane = panes.iter().position(|pane| pane.as_ref() == Some(made))?;
        Some((at, pane))
    })
}

/// Whether `key` pressed with `state` is one of the shortcuts that stack a
/// new pane on the one in use: `Some(true)` for the one that puts its tab
/// under that one's.
fn stacking(key: gdk::Key, state: gdk::ModifierType) -> Option<bool> {
    if shortcuts::pressed(panes::STACK_UNDER_ID, key, state) {
        Some(true)
    } else if shortcuts::pressed(panes::STACK_ID, key, state) {
        Some(false)
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_pane_shown_again_is_the_last_like_it_hidden_from_the_tab() {
        for made in Kind::ALL {
            let own = Some(made);
            let other = Kind::ALL.into_iter().find(|kind| *kind != made);
            assert_eq!(last_of(&made, &[]), None);
            // Another tab's and another kind's aren't it.
            let hidden = [(false, vec![own]), (true, vec![other])];
            assert_eq!(last_of(&made, &hidden), None);
            // The later of two, though all of those came after.
            let hidden = [&[(true, vec![own]), (true, vec![own])], &hidden[..]].concat();
            assert_eq!(last_of(&made, &hidden), Some((1, 0)));
        }
    }

    #[test]
    fn a_pane_behind_another_kind_is_shown_again() {
        let (terminal, viewer, browser) = (Some(Kind::Terminal), Some(Kind::Viewer), Some(Kind::Browser));
        let hidden = [(true, vec![terminal, viewer, browser])];
        assert_eq!(last_of(&Kind::Viewer, &hidden), Some((0, 1)));
        assert_eq!(last_of(&Kind::Browser, &hidden), Some((0, 2)));
        // Once it's closed, or in a tab, the peek is none of its kind's.
        assert_eq!(last_of(&Kind::Viewer, &[(true, vec![terminal, browser])]), None);
    }

    #[test]
    fn a_pane_type_with_a_key_isnt_a_terminal() {
        let typed = |name: &str| NewPane::Typed(PaneType { name: name.into(), ..Default::default() });
        let hidden = [(true, vec![Some(NewPane::Kind(Kind::Terminal))]), (true, vec![Some(typed("Lazygit"))])];
        assert_eq!(last_of(&NewPane::Kind(Kind::Terminal), &hidden), Some((0, 0)));
        assert_eq!(last_of(&typed("Lazygit"), &hidden), Some((1, 0)));
        assert_eq!(last_of(&typed("htop"), &hidden), None);
        assert_eq!(last_of(&NewPane::Local, &hidden), None);
    }
}
