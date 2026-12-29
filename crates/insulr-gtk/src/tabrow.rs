//! How a tab's row in a tab list lays out its parts: side by side as a
//! box would, except that a tab with a name of its own keeps the whole
//! name and drops its usage figures when both don't fit, that the figures
//! can go on a line of their own under the name, that what says the tab
//! has new output follows the name, which is shortened before that goes,
//! that the tally of its panes' states, the figures and the buttons keep
//! to the line's end, and that what an agent in the tab said goes on a
//! line under the name, above the figures. The lines under the name start
//! where the row does, so that what's in front of the name comes and goes
//! without moving them.

use gtk::glib;
use gtk::prelude::*;
use gtk::subclass::prelude::*;

/// The row's CSS class while its usage figures go under its name.
pub const BELOW: &str = "usage-below";
/// Between the parts of a line, as the row's box had.
const SPACING: i32 = 6;
/// Between the name and the figures under it.
const LINE_GAP: i32 = 1;

/// The parts of a row: its name, what says it has new output, the tally of
/// its panes' states, its usage figures, what its agent said, and
/// everything else, in order, which keep their natural widths.
struct Parts {
    name: Option<gtk::Widget>,
    new: Option<gtk::Widget>,
    tally: Option<gtk::Widget>,
    usage: Option<gtk::Widget>,
    said: Option<gtk::Widget>,
    /// Each with whether it's before the name.
    others: Vec<(gtk::Widget, bool)>,
}

fn parts(row: &gtk::Widget) -> Parts {
    let mut parts = Parts { name: None, new: None, tally: None, usage: None, said: None, others: Vec::new() };
    for child in std::iter::successors(row.first_child(), |c| c.next_sibling()) {
        if !child.is_visible() {
            continue;
        }
        if child.has_css_class("tab-said") {
            parts.said = Some(child);
        } else if child.has_css_class("tab-tally") {
            parts.tally = Some(child);
        } else if child.has_css_class("tab-new") {
            parts.new = Some(child);
        } else if child.has_css_class("tab-usage") {
            parts.usage = Some(child);
        } else if parts.name.is_none() && child.is::<gtk::Label>() && child.hexpands() {
            parts.name = Some(child);
        } else {
            let before = parts.name.is_none();
            parts.others.push((child, before));
        }
    }
    parts
}

fn width(widget: &gtk::Widget) -> (i32, i32) {
    let (min, nat, _, _) = widget.measure(gtk::Orientation::Horizontal, -1);
    (min, nat)
}

fn height(widget: &gtk::Widget, for_width: i32) -> (i32, i32) {
    let (min, nat, _, _) = widget.measure(gtk::Orientation::Vertical, for_width);
    (min, nat)
}

mod imp {
    use super::*;

    /// Says whether a row's tab has a name of its own.
    pub type Named = Box<dyn Fn(&gtk::Widget) -> bool>;

    #[derive(Default)]
    pub struct TabRowLayout {
        /// Whether a row's tab has a name of its own, which keeps its whole
        /// name rather than its figures.
        pub named: std::cell::OnceCell<Named>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for TabRowLayout {
        const NAME: &'static str = "InsulrTabRowLayout";
        type Type = super::TabRowLayout;
        type ParentType = gtk::LayoutManager;
    }

    impl ObjectImpl for TabRowLayout {}

    impl LayoutManagerImpl for TabRowLayout {
        // What the agent said wraps, so it's as tall as the row's width
        // makes it.
        fn request_mode(&self, _widget: &gtk::Widget) -> gtk::SizeRequestMode {
            gtk::SizeRequestMode::HeightForWidth
        }

        fn measure(&self, widget: &gtk::Widget, orientation: gtk::Orientation, for_size: i32) -> (i32, i32, i32, i32) {
            let parts = parts(widget);
            let below = widget.has_css_class(BELOW);
            let named = self.named.get().is_some_and(|named| named(widget));
            let line: Vec<&gtk::Widget> = parts
                .others
                .iter()
                .map(|(w, _)| w)
                .chain(parts.name.as_ref())
                .chain(parts.new.as_ref())
                .chain(parts.tally.as_ref())
                .collect();
            let gaps = SPACING * (line.len() as i32 - 1).max(0);
            if orientation == gtk::Orientation::Horizontal {
                let (mut min, mut nat) =
                    line.iter().map(|w| width(w)).fold((gaps, gaps), |a, b| (a.0 + b.0, a.1 + b.1));
                if let Some(said) = &parts.said {
                    let (said_min, said_nat) = width(said);
                    min = min.max(said_min);
                    nat = nat.max(said_nat);
                }
                if let Some(usage) = &parts.usage {
                    let (usage_min, usage_nat) = width(usage);
                    if below {
                        min = min.max(usage_min);
                        nat = nat.max(usage_nat);
                    } else {
                        // A tab named by hand can drop its figures instead.
                        if !named {
                            min += usage_min + SPACING;
                        }
                        nat += usage_nat + SPACING;
                    }
                }
                return (min, nat, -1, -1);
            }
            let mut on_line: Vec<&gtk::Widget> = line;
            if !below {
                on_line.extend(parts.usage.as_ref());
            }
            let (mut min, mut nat) =
                on_line.iter().map(|w| height(w, -1)).fold((0, 0), |a, b| (a.0.max(b.0), a.1.max(b.1)));
            for under in parts.said.iter().chain(parts.usage.as_ref().filter(|_| below)) {
                let (under_min, under_nat) = height(under, for_size);
                min += LINE_GAP + under_min;
                nat += LINE_GAP + under_nat;
            }
            (min, nat, -1, -1)
        }

        fn allocate(&self, widget: &gtk::Widget, width_: i32, height_: i32, _baseline: i32) {
            let parts = parts(widget);
            let below = widget.has_css_class(BELOW);
            let named = self.named.get().is_some_and(|named| named(widget));
            let mut line_height = height_;
            let said_height = parts.said.as_ref().map_or(0, |said| height(said, width_).1);
            if parts.said.is_some() {
                line_height = (line_height - said_height - LINE_GAP).max(0);
            }
            let before: Vec<&gtk::Widget> = parts.others.iter().filter(|(_, b)| *b).map(|(w, _)| w).collect();
            let after: Vec<&gtk::Widget> = parts.others.iter().filter(|(_, b)| !*b).map(|(w, _)| w).collect();
            // What keeps to the line's end, and what's before the name.
            let trailing: i32 =
                after.iter().chain(parts.tally.as_ref().iter()).map(|w| width(w).1 + SPACING).sum::<i32>();
            let leading: i32 = before.iter().map(|w| width(w).1 + SPACING).sum();
            let new_width = parts.new.as_ref().map_or(0, |new| width(new).1 + SPACING);
            // What the name and its new output's tag have, and the
            // figures where they're on the line.
            let mut room = (width_ - leading - trailing - new_width).max(0);
            let mut usage_at = None;
            if let Some(usage) = &parts.usage {
                let (usage_min, usage_nat) = width(usage);
                if below {
                    let (_, usage_height) = height(usage, -1);
                    line_height = (line_height - usage_height - LINE_GAP).max(0);
                    usage.set_child_visible(true);
                    usage_at = Some((usage.clone(), usage_nat, usage_height));
                } else {
                    let name_nat = parts.name.as_ref().map_or(0, |n| width(n).1);
                    let fits = name_nat + SPACING + usage_nat <= room;
                    let shown = fits || !named;
                    usage.set_child_visible(shown);
                    if shown {
                        let usage_width = usage_nat.min(room - SPACING).max(usage_min);
                        room = (room - usage_width - SPACING).max(0);
                        usage_at = Some((usage.clone(), usage_width, height_));
                    }
                }
            }
            let mut x = 0;
            for w in &before {
                let w_width = width(w).1;
                w.size_allocate(&gtk::Allocation::new(x, 0, w_width, line_height), -1);
                x += w_width + SPACING;
            }
            if let Some(name) = &parts.name {
                // As long as it is, so what follows it is beside its end.
                let name_width = width(name).1.min(room).max(0);
                name.size_allocate(&gtk::Allocation::new(x, 0, name_width, line_height), -1);
                x += name_width + SPACING;
            }
            if let Some(new) = &parts.new {
                let new_width = width(new).1;
                new.size_allocate(&gtk::Allocation::new(x, 0, new_width, line_height), -1);
            }
            // From the line's end back.
            let mut end = width_;
            let from_end = |w: &gtk::Widget, w_width: i32, end: &mut i32| {
                *end -= w_width;
                w.size_allocate(&gtk::Allocation::new(*end, 0, w_width, line_height), -1);
                *end -= SPACING;
            };
            for w in after.iter().rev() {
                from_end(w, width(w).1, &mut end);
            }
            let mut under_y = line_height + LINE_GAP;
            if let Some(said) = &parts.said {
                said.size_allocate(&gtk::Allocation::new(0, under_y, width_, said_height), -1);
                under_y += said_height + LINE_GAP;
            }
            match usage_at {
                Some((usage, usage_width, usage_height)) if below => {
                    let usage_width = usage_width.min(width_).max(width(&usage).0);
                    usage.size_allocate(&gtk::Allocation::new(0, under_y, usage_width, usage_height), -1);
                }
                Some((usage, usage_width, _)) => from_end(&usage, usage_width, &mut end),
                None => {}
            }
            if let Some(tally) = &parts.tally {
                from_end(tally, width(tally).1, &mut end);
            }
        }
    }
}

glib::wrapper! {
    pub struct TabRowLayout(ObjectSubclass<imp::TabRowLayout>) @extends gtk::LayoutManager;
}

impl TabRowLayout {
    /// `named` says whether a row's tab has a name of its own.
    pub fn new(named: impl Fn(&gtk::Widget) -> bool + 'static) -> TabRowLayout {
        let layout: TabRowLayout = glib::Object::new();
        let _ = layout.imp().named.set(Box::new(named));
        layout
    }
}
