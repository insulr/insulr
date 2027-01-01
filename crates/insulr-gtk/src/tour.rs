//! The tour: a card in a corner of the window, shown the first time
//! Insulr starts and from the main menu, that goes through what Insulr is
//! and how to work in it a step at a time. It doesn't stop you working:
//! each step names the keys to try, as they are now, and moves on by itself
//! once you've done what it suggests. While a step shows, a ring is drawn
//! round each thing in the window it's about, such as the button it names.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::Duration;

use gtk::prelude::*;
use gtk::{glib, graphene};

use crate::i18n::{self, Text, gettext, gettext_noop, pgettext};
use crate::{a11y, shortcuts};

/// A step: its heading, what it says, the shortcuts it names by id with
/// what each does, what doing it looks like to `Tour::happened`, and the
/// things in the window it's about, by the names the window knows them by
/// (see `Tour::set_finder`).
struct Step {
    title: Text,
    body: Text,
    keys: &'static [(&'static str, Text)],
    try_it: Option<(&'static str, Text)>,
    marks: &'static [&'static str],
}

/// The things a step can be about.
pub const HOST: &str = "host";
pub const NEW_WORKSPACE: &str = "new-workspace";
pub const PROFILE: &str = "profile";
pub const PANE: &str = "pane";
pub const PANE_HEADER: &str = "pane-header";
pub const PANE_NUMBERS: &str = "pane-numbers";
pub const SPLIT: &str = "split";
pub const TABS: &str = "tabs";
pub const MENU: &str = "menu";
pub const USAGE: &str = "usage";
pub const QUEUE: &str = "queue";

/// What doing what a step suggests looks like to `Tour::happened`, for
/// those named outside the window's own methods.
pub const WORKSPACE: &str = "workspace";
pub const ARRANGE: &str = "arrange";
pub const VIEWER: &str = "viewer";

/// The card's distance from the edges of the panes.
const MARGIN: i32 = 16;
/// How often the rings are put back round what they mark, as it moves.
const FOLLOW: Duration = Duration::from_millis(150);
/// How long a step's rings ripple for when it shows, and each ripple.
const RIPPLING: f64 = 1.6;
const RIPPLE: f64 = 0.8;

const STEPS: &[Step] = &[
    Step {
        title: gettext_noop("Welcome to Insulr"),
        body: gettext_noop(
            // Translators: Host is the name of the entry for this computer,
            // which stays as it is.
            "Insulr keeps each project in a workspace of its own: its terminals, browsers, editors, viewers, and \
               other programs side by side in panes, with the directory and environment it needs. Host, at the top \
               of the sidebar, is this computer outside any workspace.\n\nThis tour takes a minute. Try each step \
               as you go; it moves on once you have.",
        ),
        keys: &[],
        try_it: None,
        marks: &[HOST],
    },
    Step {
        title: gettext_noop("Workspaces and profiles"),
        body: gettext_noop(
            "The + button in the sidebar makes a pane, a tab, a window, a workspace, or a profile. A workspace \
               is a name and a directory its terminals start in. Profiles, from their button in the header, keep sets of \
               workspaces and preferences apart, each with a look of its own.",
        ),
        keys: &[
            ("next-workspace", gettext_noop("Next workspace")),
            ("go-to-workspace", gettext_noop("Workspace by its number")),
            ("go-to-host", Text::Same("Host")),
            ("next-profile", gettext_noop("Next profile")),
        ],
        try_it: Some((WORKSPACE, gettext_noop("Make a workspace"))),
        marks: &[NEW_WORKSPACE, PROFILE],
    },
    Step {
        title: gettext_noop("Splitting panes"),
        body: gettext_noop(
            // Translators: B, A, V, E, and C are keys.
            "Split the pane you're in. Let go of the keys for a terminal, or keep holding them and press B for a \
               browser, A for an application, V for a viewer, E for an editor, or C for a connection. Pressing \
               the keys again while holding them splits once more. The + button in the focused pane's header \
               splits it too.",
        ),
        keys: &[
            ("split-right", gettext_noop("Split right")),
            ("split-down", gettext_noop("Split down")),
            ("stack-pane", gettext_noop("Stack a new pane on this one, with a tab each")),
            ("close-pane", gettext_noop("Close the pane")),
        ],
        try_it: Some(("split", gettext_noop("Split a pane"))),
        marks: &[PANE, SPLIT],
    },
    Step {
        title: gettext_noop("Moving between panes"),
        body: gettext_noop(
            "Panes are numbered left to right, top to bottom. The expo zooms out to every pane of the workspaces \
               open in the window, side by side, to pick one with the mouse or the arrow keys and Enter.",
        ),
        keys: &[
            ("focus-right", gettext_noop("The pane to the right, and so on")),
            ("go-to-pane", gettext_noop("Pane by its number")),
            ("recent-pane", gettext_noop("Back to the pane used last")),
            ("expo", gettext_noop("Expo")),
        ],
        try_it: Some(("expo", gettext_noop("Open the expo"))),
        marks: &[PANE_NUMBERS],
    },
    Step {
        title: gettext_noop("Arranging them"),
        body: gettext_noop(
            // Translators: Arrange is an item of the tab's menu.
            "Drag a pane by its header onto another pane's edge to put it there, or out of the window for a \
               window of its own. A new tab puts its panes side by side in columns, which scroll sideways once \
               more are open than fit. Arrange, in the tab's menu, places them other ways: in a grid, as one \
               main pane beside the rest, or one at a time.",
        ),
        keys: &[
            ("move-pane-right", gettext_noop("Move the pane: tap to swap, hold to pick its place")),
            ("resize-pane", gettext_noop("Resize: tap for equal sizes, hold to move dividers")),
            ("maximize-pane", gettext_noop("Maximize the pane")),
        ],
        try_it: Some((ARRANGE, gettext_noop("Move, arrange, or maximize a pane"))),
        marks: &[PANE_HEADER],
    },
    Step {
        title: gettext_noop("Tabs"),
        body: gettext_noop(
            // Translators: Escape is a key. Save as Layout… is an item of a
            // tab's menu.
            "Each workspace has its own tabs, in a tree in the tab sidebar. Hold the keys of a new tab and press \
               a letter for another kind of pane in it, as for splits. A peek opens one over the window instead, \
               and leaves the tab as it is: Escape hides it, still running, and its keys show it again. Save as Layout…, in a tab's \
               menu, keeps its panes and what they run, to open again in any workspace.",
        ),
        keys: &[
            ("new-terminal-tab", gettext_noop("New tab")),
            // Translators: It's indented under this tab, as its child.
            ("new-child-tab", gettext_noop("New tab under this one")),
            ("next-tab", gettext_noop("Next tab")),
            ("new-peek", gettext_noop("A pane in a peek, over the window")),
        ],
        try_it: Some(("tab", gettext_noop("Open a tab"))),
        marks: &[TABS],
    },
    Step {
        title: gettext_noop("Finding things"),
        body: gettext_noop(
            "The command palette finds any command, pane, tab, workspace, profile, or preference from a few \
               letters. The find bar finds text in what a terminal has shown or in a page, and copy mode selects a \
               terminal's from the keyboard. The main menu opens the palette too.",
        ),
        keys: &[
            ("palette", gettext_noop("Command palette")),
            ("go-to", gettext_noop("Go to a pane by name, those used last first")),
            ("find", gettext_noop("Find in a terminal or a page")),
            ("copy-mode", gettext_noop("Copy mode")),
        ],
        try_it: Some(("palette", gettext_noop("Open the palette"))),
        marks: &[MENU],
    },
    Step {
        title: gettext_noop("Panes that need you"),
        body: gettext_noop(
            "The queue lists the panes waiting on you: a pane joins it when its agent finishes, fails, or waits \
               for an answer, or when it shows something new out of sight, and leaves once you've seen it. The \
               bell in the header bar counts it and opens it, beside the history of everything Insulr has told \
               you, which stays there rather than popping up while you work. Insulr's icon in the panel's tray \
               shows the queue too, where the desktop has a tray.",
        ),
        keys: &[
            ("attention-queue", gettext_noop("The queue")),
            ("next-new-output", gettext_noop("The next pane that needs attention")),
            ("notification-history", gettext_noop("What Insulr has told you")),
        ],
        try_it: Some(("queue", gettext_noop("Open the queue"))),
        marks: &[QUEUE],
    },
    Step {
        title: gettext_noop("Viewers, editors, and programs"),
        body: gettext_noop(
            // Translators: insulr open viewer FILE is a command, whose FILE
            // can be translated.
            "A viewer shows Markdown as GitHub does, and images, video, audio, and PDFs, again each time they \
               change: Ctrl+click a file's path in a terminal, or run “insulr open viewer FILE” there. A program \
               with windows started in a terminal, such as gitg, opens in a pane beside it, and pages a \
               workspace's terminals open go to its browser. Preferences, in the main menu, pick the terminal, \
               browser, editor, and viewer, any program included.",
        ),
        keys: &[],
        try_it: Some((VIEWER, gettext_noop("Open a file in a viewer"))),
        marks: &[MENU],
    },
    Step {
        title: gettext_noop("Keeping an eye on it"),
        body: gettext_noop(
            "Resource usage, which the meters at the foot of the sidebar open, adds up what each pane's \
               programs use, by tab, workspace, window, and profile. The cheatsheet lists the keys for moving around while you hold it, \
               and Preferences change any of them. That's the tour; the main menu has it again.",
        ),
        keys: &[
            ("resource-usage", gettext_noop("Resource usage")),
            ("cheatsheet", gettext_noop("Cheatsheet")),
            ("pane-takes-keys", gettext_noop("Send shortcuts to the pane, or take them back")),
        ],
        try_it: None,
        marks: &[USAGE, MENU],
    },
];

pub struct Tour {
    card: gtk::Box,
    /// Over the whole window, to draw a ring round each thing the step
    /// shown is about.
    rings: gtk::DrawingArea,
    /// Finds the widgets a step's marks name, as they are now.
    finder: RefCell<Option<Box<Finder>>>,
    /// Where the pane in use is, in the card's parent, for the card to
    /// keep off it.
    avoid: RefCell<Option<Box<Avoid>>>,
    /// Whether the card goes on the right by choice, away from the tab
    /// sidebar, and the corner it's in now, once placed: on the right, and
    /// at the top.
    right: Cell<bool>,
    corner: Cell<Option<(bool, bool)>>,
    /// Where the rings were drawn last.
    ringed: RefCell<Vec<graphene::Rect>>,
    /// When the step shown showed, for its rings' ripples, and whether
    /// they're still being drawn.
    shown_at: Cell<i64>,
    rippling: Cell<bool>,
    /// Puts the rings back round what they mark, while the tour shows.
    following: RefCell<Option<glib::SourceId>>,
    step: Cell<usize>,
    /// What's been tried on the step shown.
    done: Cell<bool>,
    /// Called once it's finished or put away.
    on_end: RefCell<Option<Box<dyn Fn()>>>,
}

/// The widgets on screen that go by a name, such as `SPLIT`.
type Finder = dyn Fn(&str) -> Vec<gtk::Widget>;
/// Where the pane in use is, in the coordinates of the card's parent.
type Avoid = dyn Fn(&gtk::Widget) -> Option<graphene::Rect>;

impl Tour {
    pub fn new() -> Rc<Tour> {
        let card = new_card();
        card.set_halign(gtk::Align::Start);
        card.set_valign(gtk::Align::End);
        card.set_margin_start(MARGIN);
        card.set_margin_bottom(MARGIN);
        card.set_visible(false);
        let rings = gtk::DrawingArea::builder().can_target(false).visible(false).css_classes(["tour-rings"]).build();
        let tour = Rc::new(Tour {
            card,
            rings,
            finder: RefCell::default(),
            avoid: RefCell::default(),
            right: Cell::new(false),
            corner: Cell::new(None),
            ringed: RefCell::default(),
            shown_at: Cell::new(0),
            rippling: Cell::new(false),
            following: RefCell::default(),
            step: Cell::new(0),
            done: Cell::new(false),
            on_end: RefCell::default(),
        });
        let weak = Rc::downgrade(&tour);
        tour.rings.set_draw_func(move |area, cr, _, _| {
            if let Some(tour) = weak.upgrade() {
                tour.draw_rings(area, cr);
            }
        });
        tour
    }

    /// What draws the rings, to lay over the whole window.
    pub fn rings(&self) -> &gtk::DrawingArea {
        &self.rings
    }

    /// Has `finder` find the widgets on screen that the steps' marks name.
    pub fn set_finder(&self, finder: impl Fn(&str) -> Vec<gtk::Widget> + 'static) {
        *self.finder.borrow_mut() = Some(Box::new(finder));
    }

    /// Has the card keep off the pane in use, which `avoid` gives the
    /// bounds of in the widget it's given, the card's parent.
    pub fn set_avoid(&self, avoid: impl Fn(&gtk::Widget) -> Option<graphene::Rect> + 'static) {
        *self.avoid.borrow_mut() = Some(Box::new(avoid));
    }

    /// Puts the card in the corner, of the bottom one on its side, the top
    /// one there and those on the other side, that's off the pane in use,
    /// such as the one a step just had you open, and off what the step is
    /// about, else off the pane at least: the first of them that is, and
    /// the bottom one on its side when none is.
    fn place(&self) {
        let Some(parent) = self.card.parent() else { return };
        let pane = self.avoid.borrow().as_ref().and_then(|avoid| avoid(&parent));
        let marks: Vec<graphene::Rect> = {
            let finder = self.finder.borrow();
            let widgets = finder
                .as_ref()
                .map(|finder| STEPS[self.step.get()].marks.iter().flat_map(|name| finder(name)).collect::<Vec<_>>());
            let widgets = widgets.unwrap_or_default();
            widgets.iter().filter(|w| w.is_mapped()).filter_map(|w| w.compute_bounds(&parent)).collect()
        };
        let (width, height) = (parent.width() as f32, parent.height() as f32);
        let (w, h) = (self.card.width() as f32, self.card.height() as f32);
        let side = self.right.get();
        let corners = [(side, false), (side, true), (!side, false), (!side, true)];
        let at = |(right, top): (bool, bool)| {
            let x = if right { width - w - MARGIN as f32 } else { MARGIN as f32 };
            let y = if top { MARGIN as f32 } else { height - h - MARGIN as f32 };
            graphene::Rect::new(x, y, w, h)
        };
        let covers = |corner: (bool, bool), rect: &graphene::Rect| at(corner).intersection(rect).is_some();
        let cost = |corner: (bool, bool)| {
            let on_pane = pane.as_ref().is_some_and(|p| covers(corner, p));
            2 * u8::from(on_pane) + u8::from(marks.iter().any(|m| covers(corner, m)))
        };
        let corner = match w > 0.0 && h > 0.0 {
            true => corners.into_iter().min_by_key(|c| cost(*c)).unwrap_or(corners[0]),
            false => corners[0],
        };
        if self.corner.replace(Some(corner)) == Some(corner) {
            return;
        }
        let (right, top) = corner;
        self.card.set_halign(if right { gtk::Align::End } else { gtk::Align::Start });
        self.card.set_valign(if top { gtk::Align::Start } else { gtk::Align::End });
        self.card.set_margin_start(if right { 0 } else { MARGIN });
        self.card.set_margin_end(if right { MARGIN } else { 0 });
        self.card.set_margin_top(if top { MARGIN } else { 0 });
        self.card.set_margin_bottom(if top { 0 } else { MARGIN });
    }

    /// Where the things the step shown is about are now, in the rings'
    /// own coordinates.
    fn marked(&self) -> Vec<graphene::Rect> {
        let finder = self.finder.borrow();
        let Some(finder) = finder.as_ref() else { return Vec::new() };
        let widgets = STEPS[self.step.get()].marks.iter().flat_map(|name| finder(name));
        widgets.filter(|w| w.is_mapped()).filter_map(|w| w.compute_bounds(&self.rings)).collect()
    }

    /// A ring round each thing the step is about, a little outside it and
    /// inside the window, and for a moment after the step shows, ripples
    /// going out from it.
    fn draw_rings(&self, area: &gtk::DrawingArea, cr: &gtk::cairo::Context) {
        let marked = self.marked();
        let (width, height) = (f64::from(area.width()), f64::from(area.height()));
        let color = area.color();
        let (r, g, b) = (f64::from(color.red()), f64::from(color.green()), f64::from(color.blue()));
        let since = (glib::monotonic_time() - self.shown_at.get()) as f64 / 1e6;
        let rippling = since < RIPPLING && area.settings().is_gtk_enable_animations();
        for rect in &marked {
            let (x, y) = (f64::from(rect.x()), f64::from(rect.y()));
            let (w, h) = (f64::from(rect.width()), f64::from(rect.height()));
            // The ring `out` pixels outside the widget, kept in the window.
            let ring = |out: f64, line: f64, alpha: f64| {
                let (left, top) = ((x - out).max(1.0), (y - out).max(1.0));
                let (right, bottom) = ((x + w + out).min(width - 1.0), (y + h + out).min(height - 1.0));
                if right - left < 4.0 || bottom - top < 4.0 {
                    return;
                }
                rounded(cr, left, top, right - left, bottom - top, 6.0 + out);
                cr.set_source_rgba(r, g, b, alpha);
                cr.set_line_width(line);
                let _ = cr.stroke();
            };
            ring(3.0, 6.0, 0.22);
            ring(3.0, 2.0, 0.95);
            if rippling {
                let phase = (since % RIPPLE) / RIPPLE;
                ring(3.0 + 16.0 * phase, 2.0, 0.6 * (1.0 - phase));
            }
        }
        *self.ringed.borrow_mut() = marked;
    }

    /// Draws the step's rings, rippling at first, and keeps them round
    /// what they mark as it moves, until the tour ends.
    fn show_rings(self: &Rc<Self>) {
        self.rings.set_visible(true);
        self.shown_at.set(glib::monotonic_time());
        self.rings.queue_draw();
        if self.rings.settings().is_gtk_enable_animations() && !self.rippling.replace(true) {
            let weak = Rc::downgrade(self);
            self.rings.add_tick_callback(move |rings, _| {
                rings.queue_draw();
                let Some(tour) = weak.upgrade() else { return glib::ControlFlow::Break };
                let since = (glib::monotonic_time() - tour.shown_at.get()) as f64 / 1e6;
                if since < RIPPLING && tour.is_shown() {
                    return glib::ControlFlow::Continue;
                }
                tour.rippling.set(false);
                glib::ControlFlow::Break
            });
        }
        if self.following.borrow().is_none() {
            let weak = Rc::downgrade(self);
            let id = glib::timeout_add_local(FOLLOW, move || {
                let Some(tour) = weak.upgrade() else { return glib::ControlFlow::Break };
                tour.place();
                if *tour.ringed.borrow() != tour.marked() {
                    tour.rings.queue_draw();
                }
                glib::ControlFlow::Continue
            });
            *self.following.borrow_mut() = Some(id);
        }
    }

    /// Keeps it on the other side from the tab sidebar, which is on the
    /// right when `right`, unless the pane in use is there.
    pub fn set_side(&self, right: bool) {
        self.right.set(!right);
        self.corner.set(None);
        self.place();
    }

    pub fn widget(&self) -> &gtk::Box {
        &self.card
    }

    /// Starts it from the first step; `on_end` runs once it's finished or
    /// put away.
    pub fn start(self: &Rc<Self>, on_end: impl Fn() + 'static) {
        *self.on_end.borrow_mut() = Some(Box::new(on_end));
        self.show(0);
    }

    pub fn is_shown(&self) -> bool {
        self.card.is_visible()
    }

    /// Puts it away, as its × does.
    pub fn put_away(&self) {
        if self.is_shown() {
            self.end();
        }
    }

    /// Something the tour suggests trying happened: `what` is a step's
    /// `try_it` name. That step moves on by itself a moment later.
    pub fn happened(self: &Rc<Self>, what: &str) {
        if !self.is_shown() || self.done.get() {
            return;
        }
        let step = self.step.get();
        if STEPS[step].try_it.is_some_and(|(name, _)| name == what) {
            self.done.set(true);
            self.show(step);
            let weak = Rc::downgrade(self);
            glib::timeout_add_local_once(std::time::Duration::from_millis(1200), move || {
                if let Some(tour) = weak.upgrade().filter(|t| t.is_shown() && t.step.get() == step && t.done.get()) {
                    tour.show(step + 1);
                }
            });
        }
    }

    fn end(&self) {
        self.card.set_visible(false);
        self.rings.set_visible(false);
        if let Some(id) = self.following.take() {
            id.remove();
        }
        if let Some(f) = self.on_end.take() {
            f();
        }
    }

    fn show(self: &Rc<Self>, index: usize) {
        if index >= STEPS.len() {
            return self.end();
        }
        if index != self.step.get() {
            self.done.set(false);
        }
        self.step.set(index);
        let weak = Rc::downgrade(self);
        fill(&self.card, index, self.done.get(), move |to| {
            let Some(tour) = weak.upgrade() else { return };
            match to {
                Some(to) => tour.show(to),
                None => tour.end(),
            }
        });
        self.card.set_visible(true);
        self.place();
        self.show_rings();
        self.read_out();
    }

    /// Has a screen reader say the step, as the focus stays in the panes:
    /// what it says and the keys it names, or that what it suggests is
    /// done.
    fn read_out(&self) {
        let step = &STEPS[self.step.get()];
        if self.done.get() {
            // Translators: What a step of the tour suggests has been done.
            return a11y::say(&self.card, &pgettext("the tour", "Done"));
        }
        let mut lines = vec![step.title.get(), step.body.get()];
        lines.extend(step.keys.iter().filter_map(|(id, what)| Some(i18n::labeled(&what.get(), &keys_of(id)?))));
        lines.extend(step.try_it.map(|(_, what)| what.get()));
        a11y::say(&self.card, &lines.join("\n"));
    }
}

/// The card a step shows in, before it's filled.
fn new_card() -> gtk::Box {
    gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(10)
        .width_request(380)
        .css_classes(["tour"])
        .accessible_role(gtk::AccessibleRole::Group)
        .build()
}

/// The keys of the shortcut called `id`, if it has any.
fn keys_of(id: &str) -> Option<String> {
    let label = shortcuts::label(id)?;
    Some(match shortcuts::find(id) {
        Some(s) if s.digits => format!("{label} … 9"),
        _ => label,
    })
}

/// The number of steps.
pub const fn steps() -> usize {
    STEPS.len()
}

/// Step `index`'s card by itself, as the storybook shows it: `done` once
/// what it suggests has been tried, and its buttons calling `go` (see
/// `fill`).
pub fn step_card(index: usize, done: bool, go: impl Fn(Option<usize>) + 'static) -> gtk::Box {
    let card = new_card();
    fill(&card, index, done, go);
    card
}

/// Fills `card` with step `index`, `done` once what it suggests has been
/// tried. Its buttons call `go` with the step to show next, past the last
/// when it's finished, or with `None` to put the tour away.
fn fill(card: &gtk::Box, index: usize, done: bool, go: impl Fn(Option<usize>) + 'static) {
    let go = Rc::new(go);
    let step = &STEPS[index];
    a11y::name(card, &step.title.get());
    let focused = card.focus_child().is_some();
    while let Some(child) = card.first_child() {
        card.remove(&child);
    }
    let top = gtk::Box::builder().spacing(8).build();
    top.append(
        &gtk::Label::builder()
            .label(gettext!("{step} of {steps}", step = index + 1, steps = STEPS.len()))
            .xalign(0.0)
            .hexpand(true)
            .css_classes(["caption", "dim-label"])
            .build(),
    );
    let close = gtk::Button::builder()
        .icon_name("window-close-symbolic")
        .tooltip_text(gettext("Put the tour away (Esc); the main menu has it again"))
        .css_classes(["flat", "circular"])
        .build();
    let closing = go.clone();
    close.connect_clicked(move |_| closing(None));
    top.append(&close);
    card.append(&top);
    card.append(&gtk::Label::builder().label(step.title.get()).xalign(0.0).wrap(true).css_classes(["title-3"]).build());
    card.append(&gtk::Label::builder().label(step.body.get()).xalign(0.0).wrap(true).max_width_chars(48).build());
    let keys = gtk::Grid::builder().row_spacing(6).column_spacing(12).build();
    let mut row = 0;
    for (id, what) in step.keys {
        let Some(label) = keys_of(id) else { continue };
        keys.attach(
            &gtk::Label::builder().label(&label).css_classes(["keycap"]).halign(gtk::Align::Start).build(),
            0,
            row,
            1,
            1,
        );
        keys.attach(&gtk::Label::builder().label(what.get()).xalign(0.0).wrap(true).build(), 1, row, 1, 1);
        row += 1;
    }
    if row > 0 {
        card.append(&keys);
    }
    if let Some((_, what)) = step.try_it {
        let try_it = gtk::Box::builder().spacing(8).css_classes(["tour-try"]).build();
        try_it.append(&gtk::Image::from_icon_name(if done {
            "object-select-symbolic"
        } else {
            "input-keyboard-symbolic"
        }));
        try_it.append(
            &gtk::Label::builder()
                .label(if done { pgettext("the tour", "Done") } else { what.get() })
                .xalign(0.0)
                .build(),
        );
        if done {
            try_it.add_css_class("done");
        }
        card.append(&try_it);
    }
    let buttons = gtk::Box::builder().spacing(8).halign(gtk::Align::End).build();
    if index > 0 {
        let back = gtk::Button::builder().label(pgettext("an action", "Back")).build();
        let going = go.clone();
        back.connect_clicked(move |_| going(Some(index - 1)));
        buttons.append(&back);
    }
    let last = index + 1 == STEPS.len();
    let next = gtk::Button::builder()
        .label(if last {
            pgettext("an action", "Done")
        } else if index == 0 {
            pgettext("an action", "Start")
        } else {
            pgettext("an action", "Next")
        })
        .css_classes(["suggested-action"])
        .build();
    next.connect_clicked(move |_| go(Some(index + 1)));
    buttons.append(&next);
    card.append(&buttons);
    // The button pressed is gone.
    if focused {
        next.grab_focus();
    }
}

/// A rectangle with rounded corners, as a path.
fn rounded(cr: &gtk::cairo::Context, x: f64, y: f64, w: f64, h: f64, radius: f64) {
    use std::f64::consts::{FRAC_PI_2, PI};
    let r = radius.min(w / 2.0).min(h / 2.0);
    cr.new_sub_path();
    cr.arc(x + w - r, y + r, r, -FRAC_PI_2, 0.0);
    cr.arc(x + w - r, y + h - r, r, 0.0, FRAC_PI_2);
    cr.arc(x + r, y + h - r, r, FRAC_PI_2, PI);
    cr.arc(x + r, y + r, r, PI, 3.0 * FRAC_PI_2);
    cr.close_path();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn steps_name_shortcuts_that_exist() {
        for step in STEPS {
            for (id, _) in step.keys {
                assert!(shortcuts::find(id).is_some(), "{}: {id}", step.title.english());
            }
        }
    }

    #[test]
    fn steps_are_about_things_the_window_knows() {
        let known = [HOST, NEW_WORKSPACE, PROFILE, PANE, PANE_HEADER, PANE_NUMBERS, SPLIT, TABS, MENU, USAGE, QUEUE];
        for step in STEPS {
            assert!(!step.marks.is_empty(), "{}", step.title.english());
            for mark in step.marks {
                assert!(known.contains(mark), "{}: {mark}", step.title.english());
            }
        }
    }
}
