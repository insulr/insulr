//! The expo: every pane of the workspaces open in a window at once, each
//! tab drawn small with its panes where they are in it, to pick one with
//! the pointer or the keyboard, or with Space to preview it. Panes out of
//! sight show what they showed when they were last in sight, or for a
//! terminal insulrd keeps, what it shows now. The panes behind another in
//! its stack are named along its top.

use std::cell::RefCell;
use std::rc::Rc;

use gtk::prelude::*;
use gtk::{gdk, glib};

use crate::i18n::{self, gettext};
use crate::panes::{Direction, Rect};
use crate::terminal;
use crate::window::{AfterPreview, Left};

/// A workspace's tabs.
pub struct Section {
    pub title: String,
    pub tabs: Vec<Tab>,
}

pub struct Tab {
    pub title: String,
    /// Shown now in its workspace.
    pub selected: bool,
    /// Its height over its width.
    pub aspect: f64,
    pub panes: Vec<Pane>,
}

pub struct Pane {
    pub leaf: gtk::Widget,
    pub place: Rect,
    pub number: usize,
    pub title: String,
    pub image: Option<gdk::Paintable>,
    /// The one with the focus now, which the expo starts on.
    pub focused: bool,
    /// The panes behind it in its stack, with their titles, in their tabs'
    /// order.
    pub behind: Vec<(String, gtk::Widget)>,
}

/// How wide a tab is drawn.
const TAB_WIDTH: f64 = 300.0;
/// The space between panes in a tab drawn.
const GAP: f64 = 3.0;
/// How long the title of a pane behind another is drawn, in characters, and
/// about how wide that is, to tell how many fit along a pane's top.
const CHIP_CHARS: i32 = 8;
const CHIP_WIDTH: f64 = 64.0;

/// Previews a pane, and once the preview has closed, runs what it's given.
pub type PreviewPane = Rc<dyn Fn(&gtk::Widget, AfterPreview)>;

/// What the expo does with a pane picked.
pub struct Picks {
    /// Goes to it.
    pub go: Rc<dyn Fn(&gtk::Widget)>,
    pub preview: PreviewPane,
    /// The look of terminals that have none of Insulr's own, to draw them
    /// as they are now.
    pub look: Rc<terminal::Shared>,
    /// While there are several profiles, whether it shows every profile's
    /// workspaces, which a check button along its top changes.
    pub all_profiles: Option<AllProfiles>,
}

/// Whether the expo shows every profile's workspaces, the keys that change
/// that, and what does.
pub struct AllProfiles {
    pub on: bool,
    pub keys: Option<String>,
    pub set: Rc<dyn Fn(bool)>,
}

pub struct Expo {
    revealer: gtk::Revealer,
    /// Along its top: whether it shows every profile's workspaces.
    top: gtk::Box,
    sections: gtk::Box,
    /// The panes' buttons, in the order the keyboard goes through them.
    buttons: Rc<RefCell<Vec<gtk::Button>>>,
}

impl Expo {
    pub fn new() -> Expo {
        let sections = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(24)
            .margin_top(24)
            .margin_bottom(24)
            .margin_start(24)
            .margin_end(24)
            .build();
        let scrolled = gtk::ScrolledWindow::builder()
            .child(&sections)
            .hscrollbar_policy(gtk::PolicyType::Never)
            .vexpand(true)
            .build();
        let top = gtk::Box::builder().halign(gtk::Align::End).margin_top(12).margin_end(24).visible(false).build();
        let column = gtk::Box::builder().orientation(gtk::Orientation::Vertical).build();
        column.append(&top);
        column.append(&scrolled);
        let revealer = gtk::Revealer::builder()
            .child(&column)
            .transition_type(gtk::RevealerTransitionType::Crossfade)
            .transition_duration(120)
            .visible(false)
            .css_classes(["expo"])
            .build();
        revealer.connect_child_revealed_notify(|revealer| {
            if !revealer.reveals_child() {
                revealer.set_visible(false);
            }
        });
        let keys = gtk::EventControllerKey::new();
        let weak = revealer.downgrade();
        keys.connect_key_pressed(move |_, key, _, _| {
            if key == gdk::Key::Escape
                && let Some(revealer) = weak.upgrade()
            {
                revealer.set_reveal_child(false);
                return glib::Propagation::Stop;
            }
            glib::Propagation::Proceed
        });
        revealer.add_controller(keys);
        let buttons: Rc<RefCell<Vec<gtk::Button>>> = Rc::default();
        let arrows = gtk::EventControllerKey::new();
        // Before the grids the panes are in, which take the arrows to pick
        // among their cards.
        arrows.set_propagation_phase(gtk::PropagationPhase::Capture);
        let (weak, panes) = (revealer.downgrade(), Rc::downgrade(&buttons));
        arrows.connect_key_pressed(move |_, key, _, state| {
            let dir = match key {
                gdk::Key::Left | gdk::Key::KP_Left => Direction::Left,
                gdk::Key::Right | gdk::Key::KP_Right => Direction::Right,
                gdk::Key::Up | gdk::Key::KP_Up => Direction::Up,
                gdk::Key::Down | gdk::Key::KP_Down => Direction::Down,
                _ => return glib::Propagation::Proceed,
            };
            let (Some(revealer), Some(panes)) = (weak.upgrade(), panes.upgrade()) else {
                return glib::Propagation::Proceed;
            };
            let panes = panes.borrow();
            let at = panes.iter().position(|pane| pane.has_focus());
            let Some(at) = at.filter(|_| (state & gtk::accelerator_get_default_mod_mask()).is_empty()) else {
                return glib::Propagation::Proceed;
            };
            let place = |pane: &gtk::Button| {
                let b = pane.compute_bounds(&revealer).unwrap_or_else(gtk::graphene::Rect::zero);
                Rect { x: b.x().into(), y: b.y().into(), w: b.width().into(), h: b.height().into() }
            };
            let places: Vec<Rect> = panes.iter().map(place).collect();
            // Past the end of a line, to the one Tab goes to.
            let next = crate::panes::pick_neighbor(places[at], &places, dir).or(match dir {
                Direction::Left | Direction::Up => at.checked_sub(1),
                Direction::Right | Direction::Down => Some(at + 1),
            });
            if let Some(pane) = next.and_then(|next| panes.get(next)) {
                pane.grab_focus();
            }
            glib::Propagation::Stop
        });
        revealer.add_controller(arrows);
        Expo { revealer, top, sections, buttons }
    }

    pub fn widget(&self) -> &gtk::Revealer {
        &self.revealer
    }

    pub fn is_open(&self) -> bool {
        self.revealer.reveals_child()
    }

    pub fn close(&self) {
        self.revealer.set_reveal_child(false);
    }

    /// Shows `sections`, whose panes are picked as `picks` says.
    pub fn open(&self, sections: Vec<Section>, picks: Picks) {
        while let Some(child) = self.sections.first_child() {
            self.sections.remove(&child);
        }
        self.buttons.borrow_mut().clear();
        while let Some(child) = self.top.first_child() {
            self.top.remove(&child);
        }
        self.top.set_visible(picks.all_profiles.is_some());
        if let Some(all) = &picks.all_profiles {
            let tip = gettext("Show every profile's workspaces, not only this profile's");
            let tip = all.keys.as_ref().map_or(tip.clone(), |keys| i18n::with_keys(&tip, keys));
            let check =
                gtk::CheckButton::builder().label(gettext("All profiles")).active(all.on).tooltip_text(tip).build();
            let set = all.set.clone();
            check.connect_toggled(move |check| set(check.is_active()));
            self.top.append(&check);
        }
        // The pane with the focus, else the first of a tab shown.
        let (mut focus, mut fallback): (Option<gtk::Button>, Option<gtk::Button>) = (None, None);
        for section in sections {
            let heading = gtk::Label::builder().label(&section.title).xalign(0.0).css_classes(["title-3"]).build();
            self.sections.append(&heading);
            // Each card as wide as its tab is drawn, not stretched along
            // the line.
            let tabs = gtk::FlowBox::builder()
                .halign(gtk::Align::Start)
                .selection_mode(gtk::SelectionMode::None)
                .column_spacing(16)
                .row_spacing(16)
                .homogeneous(false)
                .max_children_per_line(12)
                .build();
            crate::a11y::name(&tabs, &section.title);
            for tab in section.tabs {
                let (card, focused, shown) = self.tab_card(tab, &picks);
                focus = focus.or(focused);
                fallback = fallback.or(shown);
                // The keyboard goes from pane to pane, not by the cards that
                // hold them too.
                crate::a11y::put_in(&tabs, &card, -1);
            }
            self.sections.append(&tabs);
        }
        self.revealer.set_visible(true);
        self.revealer.set_reveal_child(true);
        // The storybook's controls keep the focus.
        if let Some(button) = focus.or(fallback).filter(|_| !crate::window::storybook::running()) {
            glib::idle_add_local_once(move || {
                button.grab_focus();
            });
        }
    }

    /// A tab drawn small, its panes where they are in it, the button of the
    /// one with the focus, and of its first pane when it's the tab shown.
    fn tab_card(&self, tab: Tab, picks: &Picks) -> (gtk::Widget, Option<gtk::Button>, Option<gtk::Button>) {
        let height = (TAB_WIDTH * tab.aspect.clamp(0.3, 1.5)).round();
        let fixed = gtk::Fixed::builder().width_request(TAB_WIDTH as i32).height_request(height as i32).build();
        let mut focused = None;
        let mut first = None;
        // Closes the expo and goes to the pane picked.
        let pick = |leaf: &gtk::Widget| {
            let (go, leaf, revealer) = (picks.go.clone(), leaf.downgrade(), self.revealer.downgrade());
            move |_: &gtk::Button| {
                if let Some(revealer) = revealer.upgrade() {
                    revealer.set_reveal_child(false);
                }
                if let Some(leaf) = leaf.upgrade() {
                    go(&leaf);
                }
            }
        };
        for pane in tab.panes {
            let (x, y) = (pane.place.x * TAB_WIDTH, pane.place.y * height);
            let (w, h) = (pane.place.w * TAB_WIDTH - GAP, pane.place.h * height - GAP);
            let picture = gtk::Picture::builder().content_fit(gtk::ContentFit::Contain).can_shrink(true).build();
            match &pane.image {
                Some(image) => picture.set_paintable(Some(image)),
                None => picture.add_css_class("expo-empty"),
            }
            let drawn = picture.downgrade();
            crate::screen::freshen(&picture, Some(&pane.leaf), &picks.look, move || {
                if let Some(picture) = drawn.upgrade() {
                    picture.remove_css_class("expo-empty");
                }
            });
            let label = gtk::Label::builder()
                .label(format!("{}: {}", pane.number, pane.title))
                .ellipsize(gtk::pango::EllipsizeMode::End)
                .halign(gtk::Align::Fill)
                .valign(gtk::Align::End)
                .xalign(0.0)
                .css_classes(["expo-label", "caption"])
                .build();
            // The picture lies over the pane's place rather than filling it:
            // it asks for its terminal's whole size, which the card would ask
            // for too, leaving room for fewer cards along a line.
            let overlay = gtk::Overlay::new();
            overlay.add_overlay(&picture);
            overlay.add_overlay(&label);
            let button = gtk::Button::builder()
                .child(&overlay)
                .width_request(w.max(24.0) as i32)
                .height_request(h.max(18.0) as i32)
                .tooltip_text(&pane.title)
                .overflow(gtk::Overflow::Hidden)
                .css_classes(["expo-pane"])
                .build();
            button.connect_clicked(pick(&pane.leaf));
            button.add_controller(self.preview_key(&pane.leaf, &button, &picture, picks));
            self.buttons.borrow_mut().push(button.clone());
            fixed.put(&button, x, y);
            if pane.focused {
                focused = Some(button.clone());
            }
            first.get_or_insert(button);
            // The panes behind it in its stack, along its top: as many as
            // fit, then how many more.
            if !pane.behind.is_empty() {
                let fit = ((w / CHIP_WIDTH) as usize).max(1);
                let more = pane.behind.len().saturating_sub(fit);
                let behind = gtk::Box::builder().spacing(2).build();
                for (title, leaf) in pane.behind.into_iter().take(fit) {
                    // As wide as its title, up to a few characters: what's
                    // put on the card gets no more than it asks for.
                    let chars = (title.chars().count() as i32).clamp(1, CHIP_CHARS);
                    let label = gtk::Label::builder()
                        .label(&title)
                        .ellipsize(gtk::pango::EllipsizeMode::End)
                        .width_chars(chars)
                        .max_width_chars(CHIP_CHARS)
                        .build();
                    let chip = gtk::Button::builder()
                        .child(&label)
                        .tooltip_text(gettext!("Behind it in its stack: {title}", title))
                        .css_classes(["expo-behind", "caption"])
                        .build();
                    chip.connect_clicked(pick(&leaf));
                    behind.append(&chip);
                }
                if more > 0 {
                    let more = gtk::Label::builder().label(format!("+{more}")).css_classes(["expo-label", "caption"]);
                    behind.append(&more.build());
                }
                fixed.put(&behind, x + GAP, y + GAP);
            }
        }
        let title = gtk::Label::builder()
            .label(&tab.title)
            .xalign(0.0)
            .ellipsize(gtk::pango::EllipsizeMode::End)
            .max_width_chars(36)
            .css_classes(["heading"])
            .build();
        let card =
            gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(6).css_classes(["expo-tab"]).build();
        if tab.selected {
            card.add_css_class("selected");
        }
        card.append(&title);
        card.append(&fixed);
        (card.upcast(), focused, first.filter(|_| tab.selected))
    }

    /// Has Space on `button`, the pane `leaf`'s, preview it, as Space
    /// previews a file in Files, and once the preview closes, draw it afresh
    /// in `picture` and move on to the next pane's button. Going to the
    /// pane from the preview closes the expo. A pane in sight under the expo
    /// is picked, as a click would.
    fn preview_key(
        &self,
        leaf: &gtk::Widget,
        button: &gtk::Button,
        picture: &gtk::Picture,
        picks: &Picks,
    ) -> gtk::EventControllerKey {
        let keys = gtk::EventControllerKey::new();
        // Before the button takes Space as a click.
        keys.set_propagation_phase(gtk::PropagationPhase::Capture);
        let (preview, leaf, button) = (picks.preview.clone(), leaf.downgrade(), button.downgrade());
        let (revealer, buttons) = (self.revealer.downgrade(), Rc::downgrade(&self.buttons));
        let (picture, look) = (picture.downgrade(), picks.look.clone());
        keys.connect_key_pressed(move |_, key, _, state| {
            let plain = !state.intersects(gdk::ModifierType::CONTROL_MASK | gdk::ModifierType::ALT_MASK);
            let (Some(leaf), Some(button)) = (leaf.upgrade(), button.upgrade()) else {
                return glib::Propagation::Proceed;
            };
            if !matches!(key, gdk::Key::space | gdk::Key::KP_Space) || !plain {
                return glib::Propagation::Proceed;
            }
            if crate::panes::in_sight(&leaf) {
                button.emit_clicked();
                return glib::Propagation::Stop;
            }
            let (revealer, buttons, previewed) = (revealer.clone(), buttons.clone(), leaf.downgrade());
            let (picture, look) = (picture.clone(), look.clone());
            let after = Box::new(move |left: Left| {
                let Some(revealer) = revealer.upgrade() else { return };
                if left == Left::Elsewhere {
                    revealer.set_reveal_child(false);
                    return;
                }
                if let (Some(picture), Some(leaf)) = (picture.upgrade(), previewed.upgrade()) {
                    crate::screen::freshen(&picture, Some(&leaf), &look, || {});
                }
                let buttons = buttons.upgrade().map(|b| b.borrow().clone()).unwrap_or_default();
                let at = buttons.iter().position(|b| *b == button);
                if let Some(next) = at.and_then(|at| buttons.get(at + 1)).or(at.and_then(|at| buttons.get(at))) {
                    next.grab_focus();
                }
            });
            preview(&leaf, after);
            glib::Propagation::Stop
        });
        keys
    }
}
