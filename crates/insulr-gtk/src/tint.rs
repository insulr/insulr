//! A widget that is one color all over, which the renderer fills, so
//! laying one over a pane costs nothing however large the pane grows, as a
//! terminal's dimming is (see `terminal`).

use std::cell::Cell;

use gtk::prelude::*;
use gtk::subclass::prelude::*;
use gtk::{gdk, glib, graphene};

mod imp {
    use super::*;

    #[derive(Default)]
    pub struct Tint {
        pub color: Cell<Option<gdk::RGBA>>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for Tint {
        const NAME: &'static str = "InsulrTint";
        type Type = super::Tint;
        type ParentType = gtk::Widget;
    }

    impl ObjectImpl for Tint {}

    impl WidgetImpl for Tint {
        fn snapshot(&self, snapshot: &gtk::Snapshot) {
            let Some(color) = self.color.get() else { return };
            let tint = self.obj();
            snapshot.append_color(&color, &graphene::Rect::new(0.0, 0.0, tint.width() as f32, tint.height() as f32));
        }
    }
}

glib::wrapper! {
    pub struct Tint(ObjectSubclass<imp::Tint>)
        @extends gtk::Widget,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget;
}

impl Default for Tint {
    fn default() -> Self {
        glib::Object::builder().property("can-target", false).build()
    }
}

impl Tint {
    pub fn set_color(&self, color: gdk::RGBA) {
        if self.imp().color.replace(Some(color)) != Some(color) {
            self.queue_draw();
        }
    }
}
