//! The stage's zoom: a layout that lays out its widget's one child that
//! many times as large, so that a story can be looked at closely.

use gtk::glib;
use gtk::prelude::*;
use gtk::subclass::prelude::ObjectSubclassIsExt;

mod imp {
    use std::cell::Cell;

    use gtk::glib;
    use gtk::prelude::*;
    use gtk::subclass::prelude::*;

    /// Lays out its one child that many times as large: what zooms the
    /// stage.
    pub struct Zoom {
        pub scale: Cell<f64>,
    }

    impl Default for Zoom {
        fn default() -> Zoom {
            Zoom { scale: Cell::new(1.0) }
        }
    }

    #[glib::object_subclass]
    impl ObjectSubclass for Zoom {
        const NAME: &'static str = "InsulrStorybookZoom";
        type Type = super::Zoom;
        type ParentType = gtk::LayoutManager;
    }

    impl ObjectImpl for Zoom {}

    impl LayoutManagerImpl for Zoom {
        fn measure(&self, widget: &gtk::Widget, orientation: gtk::Orientation, for_size: i32) -> (i32, i32, i32, i32) {
            let Some(child) = widget.first_child().filter(|c| c.is_visible()) else { return (0, 0, -1, -1) };
            let scale = self.scale.get();
            let for_size = if for_size < 0 { -1 } else { (for_size as f64 / scale).floor() as i32 };
            let (min, nat, _, _) = child.measure(orientation, for_size);
            ((min as f64 * scale).ceil() as i32, (nat as f64 * scale).ceil() as i32, -1, -1)
        }

        fn allocate(&self, widget: &gtk::Widget, width: i32, height: i32, _baseline: i32) {
            let Some(child) = widget.first_child().filter(|c| c.is_visible()) else { return };
            let scale = self.scale.get();
            let transform = (scale != 1.0).then(|| gtk::gsk::Transform::new().scale(scale as f32, scale as f32));
            child.allocate((width as f64 / scale) as i32, (height as f64 / scale) as i32, -1, transform);
        }
    }
}

glib::wrapper! {
    pub struct Zoom(ObjectSubclass<imp::Zoom>) @extends gtk::LayoutManager;
}

impl Zoom {
    /// Lays out what it's the layout of `scale` times as large.
    pub fn set_scale(&self, widget: &impl IsA<gtk::Widget>, scale: f64) {
        if self.imp().scale.replace(scale) != scale {
            widget.as_ref().queue_resize();
        }
    }
}
