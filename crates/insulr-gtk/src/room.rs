//! Keeps what a tab's panes need from adding up to more than its window
//! has. GTK gives no widget less than its least size and makes the window
//! larger instead, so many panes would push its edges out, and keep it
//! from being made smaller. So a pane asks for little, whatever is in it:
//! given less than that needs, it shows as much of it as fits and cuts off
//! the rest (see `PaneLayout`). A tab asks for little too: with so many
//! panes that even as small as they get they don't fit, they're all drawn
//! smaller (see `TabLayout`), or where the tab scrolls sideways, those of
//! the column that has too many.

use gtk::prelude::*;
use gtk::subclass::prelude::*;
use gtk::{glib, graphene, gsk};

/// The least a pane asks for, inside its border: room for its number and a
/// little of its title, and nearly as much as its header is tall.
const PANE_WIDTH: i32 = 48;
const PANE_HEIGHT: i32 = 28;
/// The most a tab's panes together ask for as their least, each way.
pub const PANES: i32 = 120;

/// What `w` lays out, in order.
fn laid_out(w: &gtk::Widget) -> impl Iterator<Item = gtk::Widget> {
    std::iter::successors(w.first_child(), |c| c.next_sibling()).filter(|c| c.should_layout())
}

/// The least and the natural width of `w`.
fn width_of(w: &gtk::Widget) -> (i32, i32) {
    let (min, natural, ..) = w.measure(gtk::Orientation::Horizontal, -1);
    (min, natural)
}

/// The least and the natural height of `w` when it's `width` wide, or its
/// least width when that's more.
fn height_of(w: &gtk::Widget, width: i32) -> (i32, i32) {
    let (min, natural, ..) =
        w.measure(gtk::Orientation::Vertical, if width < 0 { -1 } else { width.max(width_of(w).0) });
    (min, natural)
}

/// How large what needs `least` at least is drawn to fit in `room`: 1 at
/// most, its own size.
fn scale(room: (i32, i32), least: (i32, i32)) -> f32 {
    let along = |room: i32, least: i32| room.max(1) as f32 / least.max(1) as f32;
    along(room.0, least.0).min(along(room.1, least.1)).min(1.0)
}

/// Gives `panes`, a tab's or a column's, the place `at`, drawn smaller
/// when they need more than that at least.
pub fn give(panes: &gtk::Widget, at: &gtk::Allocation) {
    let (width, height) = (at.width(), at.height());
    let least = (width_of(panes).0, height_of(panes, width).0);
    let scale = scale((width, height), least);
    if scale == 1.0 {
        return panes.size_allocate(at, -1);
    }
    let whole = |room: i32, least: i32| ((room as f32 / scale).round() as i32).max(least);
    let transform =
        gsk::Transform::new().translate(&graphene::Point::new(at.x() as f32, at.y() as f32)).scale(scale, scale);
    panes.allocate(whole(width, least.0), whole(height, least.1), -1, Some(transform));
}

mod imp {
    use super::*;

    #[derive(Default)]
    pub struct PaneLayout;

    #[glib::object_subclass]
    impl ObjectSubclass for PaneLayout {
        const NAME: &'static str = "InsulrPaneLayout";
        type Type = super::PaneLayout;
        type ParentType = gtk::LayoutManager;
    }

    impl ObjectImpl for PaneLayout {}

    impl LayoutManagerImpl for PaneLayout {
        fn request_mode(&self, _pane: &gtk::Widget) -> gtk::SizeRequestMode {
            gtk::SizeRequestMode::HeightForWidth
        }

        fn measure(&self, pane: &gtk::Widget, orientation: gtk::Orientation, for_size: i32) -> (i32, i32, i32, i32) {
            let (min, natural) = match orientation {
                gtk::Orientation::Horizontal => {
                    let (min, natural) =
                        laid_out(pane).map(|c| width_of(&c)).fold((0, 0), |a, b| (a.0.max(b.0), a.1.max(b.1)));
                    (min.min(PANE_WIDTH), natural)
                }
                _ => {
                    let (min, natural) =
                        laid_out(pane).map(|c| height_of(&c, for_size)).fold((0, 0), |a, b| (a.0 + b.0, a.1 + b.1));
                    (min.min(PANE_HEIGHT), natural)
                }
            };
            (min, natural, -1, -1)
        }

        fn allocate(&self, pane: &gtk::Widget, width: i32, height: i32, _baseline: i32) {
            let mut parts = laid_out(pane).peekable();
            let mut y = 0;
            while let Some(part) = parts.next() {
                let (min, natural) = height_of(&part, width);
                let tall = if parts.peek().is_some() { natural } else { (height - y).max(min) };
                part.size_allocate(&gtk::Allocation::new(0, y, width.max(width_of(&part).0), tall), -1);
                y += tall;
            }
        }
    }

    #[derive(Default)]
    pub struct TabLayout;

    #[glib::object_subclass]
    impl ObjectSubclass for TabLayout {
        const NAME: &'static str = "InsulrTabLayout";
        type Type = super::TabLayout;
        type ParentType = gtk::LayoutManager;
    }

    impl ObjectImpl for TabLayout {}

    impl LayoutManagerImpl for TabLayout {
        fn request_mode(&self, _root: &gtk::Widget) -> gtk::SizeRequestMode {
            gtk::SizeRequestMode::HeightForWidth
        }

        fn measure(&self, root: &gtk::Widget, orientation: gtk::Orientation, for_size: i32) -> (i32, i32, i32, i32) {
            let Some(tree) = laid_out(root).next() else { return (0, 0, -1, -1) };
            let (min, natural) = match orientation {
                gtk::Orientation::Horizontal => width_of(&tree),
                _ => height_of(&tree, for_size),
            };
            (min.min(PANES), natural, -1, -1)
        }

        fn allocate(&self, root: &gtk::Widget, width: i32, height: i32, _baseline: i32) {
            let Some(tree) = laid_out(root).next() else { return };
            give(&tree, &gtk::Allocation::new(0, 0, width, height));
        }
    }
}

glib::wrapper! {
    /// Lays out a pane's header over what the pane shows, each as wide as
    /// the pane, or as it needs, and cut off, when that's more.
    pub struct PaneLayout(ObjectSubclass<imp::PaneLayout>) @extends gtk::LayoutManager;
}

glib::wrapper! {
    /// Lays out the tree of a tab's panes over all of the tab.
    pub struct TabLayout(ObjectSubclass<imp::TabLayout>) @extends gtk::LayoutManager;
}

impl Default for PaneLayout {
    fn default() -> Self {
        glib::Object::new()
    }
}

impl Default for TabLayout {
    fn default() -> Self {
        glib::Object::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_tab_is_drawn_smaller_only_when_its_panes_dont_fit() {
        assert_eq!(scale((800, 600), (200, 100)), 1.0);
        assert_eq!(scale((800, 600), (800, 600)), 1.0);
        assert_eq!(scale((800, 600), (800, 1200)), 0.5);
        assert_eq!(scale((100, 600), (400, 1200)), 0.25);
        assert_eq!(scale((0, 0), (0, 0)), 1.0);
    }
}
