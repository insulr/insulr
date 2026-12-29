//! Lays out a widget's one child centered in the window rather than in the
//! widget, as far as the widget's room allows: how the window's title sits
//! in the header bar beside the sidebar, which would otherwise move it as
//! the sidebar opens, closes or changes width.

use std::cell::Cell;

use gtk::prelude::*;
use gtk::subclass::prelude::*;
use gtk::{glib, graphene};

/// The narrowest the child gets to stay centered: with less room either
/// side of the middle than half this, it moves off it.
const NARROWEST: i32 = 240;

/// How far right of where `widget` starts the middle of its window is, as
/// they were last laid out.
fn window_middle(widget: &gtk::Widget) -> Option<i32> {
    let root = widget.root()?;
    let root = root.upcast_ref::<gtk::Widget>();
    let at = widget.compute_point(root, &graphene::Point::zero())?;
    Some((root.width() as f32 / 2.0 - at.x()).round() as i32)
}

/// How far right of the middle of the header bar `widget` is in the middle
/// of its window is. Unlike `widget`'s own, the bar's middle doesn't move
/// with the room it gives `widget`.
fn bar_off_middle(widget: &gtk::Widget) -> i32 {
    let bar = widget.ancestor(adw::HeaderBar::static_type()).unwrap_or_else(|| widget.clone());
    window_middle(&bar).map_or(0, |middle| middle - bar.width() / 2)
}

mod imp {
    use super::*;

    #[derive(Default)]
    pub struct WindowCentered {
        /// How far the middle of its header bar was from the window's when
        /// it was last measured, which it asks for room enough to make up.
        pub off: Cell<i32>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for WindowCentered {
        const NAME: &'static str = "InsulrWindowCentered";
        type Type = super::WindowCentered;
        type ParentType = gtk::LayoutManager;
    }

    impl ObjectImpl for WindowCentered {}

    impl LayoutManagerImpl for WindowCentered {
        fn measure(&self, widget: &gtk::Widget, orientation: gtk::Orientation, for_size: i32) -> (i32, i32, i32, i32) {
            let Some(child) = widget.first_child().filter(|c| c.is_visible()) else { return (0, 0, -1, -1) };
            let (min, nat, min_base, nat_base) = child.measure(orientation, for_size);
            match orientation {
                gtk::Orientation::Horizontal => (min, nat + 2 * self.off.get().abs(), -1, -1),
                _ => (min, nat, min_base, nat_base),
            }
        }

        fn allocate(&self, widget: &gtk::Widget, width: i32, height: i32, baseline: i32) {
            let Some(child) = widget.first_child().filter(|c| c.is_visible()) else { return };
            let (min, nat, _, _) = child.measure(gtk::Orientation::Horizontal, -1);
            let middle = window_middle(widget).unwrap_or(width / 2);
            let either_side = middle.min(width - middle).max(0);
            let shown = nat.min((2 * either_side).max(NARROWEST)).min(width).max(min);
            let x = (middle - shown / 2).clamp(0, (width - shown).max(0));
            child.size_allocate(&gtk::Allocation::new(x, 0, shown, height), baseline);
            // Measured with another distance, it asks again for the room
            // this one needs.
            let off = bar_off_middle(widget);
            if self.off.replace(off) != off {
                let widget = widget.downgrade();
                glib::idle_add_local_once(move || {
                    if let Some(widget) = widget.upgrade() {
                        widget.queue_resize();
                    }
                });
            }
        }
    }
}

glib::wrapper! {
    pub struct WindowCentered(ObjectSubclass<imp::WindowCentered>) @extends gtk::LayoutManager;
}

/// A widget showing `child` centered in its window as far as it can.
pub fn new(child: &impl IsA<gtk::Widget>) -> gtk::Box {
    let holder = gtk::Box::new(gtk::Orientation::Horizontal, 0);
    holder.set_layout_manager(Some(glib::Object::new::<WindowCentered>()));
    holder.append(child);
    holder
}
