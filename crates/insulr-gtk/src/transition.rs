//! Switching tabs, workspaces and profiles: what showed before moves off as
//! what shows now comes in. A `Transition` holds one child and keeps what
//! the child drew last, so it can still draw that once the child has
//! changed (see `begin`). It also blurs its child, as frosted glass, behind
//! what shows over it (see `frost`).

use std::cell::{Cell, RefCell};

use adw::prelude::*;
use adw::subclass::prelude::*;
use gtk::{gdk, glib, graphene, gsk};

/// How far what's behind a dialog is blurred, and how long it takes to
/// be, at full speed.
const FROST_RADIUS: f64 = 14.0;
const FROST_MS: u32 = 200;

/// How what showed before goes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// Off to the left, what shows now coming in from the right.
    Left,
    Right,
    /// Up, what shows now coming in from below.
    Up,
    Down,
    /// Fading into what shows now.
    Fade,
}

impl Kind {
    /// Left for going forwards along a row, right for back.
    pub fn along(forwards: bool) -> Self {
        if forwards { Kind::Left } else { Kind::Right }
    }

    /// Up for going down a list, down for going up it.
    pub fn down(forwards: bool) -> Self {
        if forwards { Kind::Up } else { Kind::Down }
    }

    fn duration(self) -> u32 {
        match self {
            Kind::Left | Kind::Right => 200,
            Kind::Up | Kind::Down => 240,
            Kind::Fade => 220,
        }
    }
}

mod imp {
    use super::*;

    #[derive(Default)]
    pub struct Transition {
        /// What the child drew last.
        pub last: RefCell<Option<gsk::RenderNode>>,
        /// What showed before the change and how it goes, while it goes.
        pub old: RefCell<Option<(gsk::RenderNode, Kind)>>,
        /// The part of it that moves, while what's round it shows what
        /// shows now from the start, such as a pane's header and border
        /// round what it shows; all of it with none.
        pub within: Cell<Option<graphene::Rect>>,
        /// How far it has gone, from 0 to 1.
        pub progress: Cell<f64>,
        pub animation: RefCell<Option<adw::TimedAnimation>>,
        /// How far the child is blurred now, and the animation getting it
        /// there.
        pub frost: Cell<f64>,
        pub frosting: RefCell<Option<adw::TimedAnimation>>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for Transition {
        const NAME: &'static str = "InsulrTransition";
        type Type = super::Transition;
        type ParentType = gtk::Widget;

        fn class_init(class: &mut Self::Class) {
            class.set_css_name("transition");
            class.set_layout_manager_type::<gtk::BinLayout>();
        }
    }

    impl ObjectImpl for Transition {
        fn dispose(&self) {
            for animation in [self.animation.take(), self.frosting.take()].into_iter().flatten() {
                animation.skip();
            }
            while let Some(child) = self.obj().first_child() {
                child.unparent();
            }
        }
    }

    impl WidgetImpl for Transition {
        fn snapshot(&self, snapshot: &gtk::Snapshot) {
            let obj = self.obj();
            let Some(child) = obj.first_child() else { return };
            let own = gtk::Snapshot::new();
            obj.snapshot_child(&child, &own);
            let node = own.to_node();
            let old = self.old.borrow();
            let frost = self.frost.get();
            if frost > 0.0 {
                snapshot.push_blur(frost);
            }
            match (&node, old.as_ref()) {
                (Some(new), Some((old, kind))) => {
                    let (width, height) = (obj.width() as f32, obj.height() as f32);
                    let whole = graphene::Rect::new(0.0, 0.0, width, height);
                    let within = self.within.get().and_then(|w| w.intersection(&whole)).unwrap_or(whole);
                    super::compose(snapshot, new, old, *kind, self.progress.get() as f32, &whole, &within);
                }
                (Some(new), None) => snapshot.append_node(new),
                (None, _) => {}
            }
            if frost > 0.0 {
                snapshot.pop();
            }
            drop(old);
            *self.last.borrow_mut() = node;
        }

        fn unmap(&self) {
            // Nothing to move off from while it doesn't show.
            if let Some(animation) = self.animation.take() {
                animation.skip();
            }
            self.parent_unmap();
        }
    }
}

glib::wrapper! {
    pub struct Transition(ObjectSubclass<imp::Transition>)
        @extends gtk::Widget,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget;
}

impl Transition {
    pub fn new(child: &impl IsA<gtk::Widget>) -> Self {
        let transition: Self = glib::Object::builder().property("hexpand", true).property("vexpand", true).build();
        child.set_parent(&transition);
        transition
    }

    /// Moves what showed last off as `kind`, the child having changed since
    /// or about to before the next frame. Does nothing while it doesn't
    /// show and while animations are off.
    pub fn begin(&self, kind: Kind) {
        self.begin_within(kind, None);
    }

    /// `begin`, but only the part `within` moves, and what's round it shows
    /// what shows now from the start.
    pub fn begin_within(&self, kind: Kind, within: Option<graphene::Rect>) {
        let imp = self.imp();
        if !self.is_mapped() || !self.settings().is_gtk_enable_animations() {
            return;
        }
        let Some(last) = imp.last.borrow().clone() else { return };
        self.import(&last);
        if let Some(animation) = imp.animation.take() {
            animation.skip();
        }
        *imp.old.borrow_mut() = Some((last, kind));
        imp.within.set(within);
        imp.progress.set(0.0);
        let weak = self.downgrade();
        let target = adw::CallbackAnimationTarget::new(move |value| {
            if let Some(transition) = weak.upgrade() {
                transition.imp().progress.set(value);
                transition.queue_draw();
            }
        });
        let animation = crate::look::animation(self, 0.0, 1.0, crate::look::duration(self, kind.duration()), &target);
        let weak = self.downgrade();
        animation.connect_done(move |_| {
            if let Some(transition) = weak.upgrade() {
                transition.imp().old.take();
                transition.queue_draw();
            }
        });
        *imp.animation.borrow_mut() = Some(animation.clone());
        self.queue_draw();
        animation.play();
    }
}

impl Transition {
    /// Has the renderer import the textures in `node` that are a program's
    /// buffers, unless it did as it drew them. WebKit closes a page's with
    /// its view, and one that was off the window's edge until then, as when
    /// its tab was closed while sliding in, couldn't be drawn any more.
    fn import(&self, node: &gsk::RenderNode) {
        let mut textures = Vec::new();
        buffers(node, &mut textures);
        let Some(renderer) = self.native().and_then(|native| native.renderer()).filter(|_| !textures.is_empty()) else {
            return;
        };
        let pixel = graphene::Rect::new(0.0, 0.0, 1.0, 1.0);
        let nodes: Vec<_> = textures.iter().map(|t| gsk::TextureNode::new(t, &pixel).upcast()).collect();
        renderer.render_texture(gsk::ContainerNode::new(&nodes), Some(&pixel));
    }

    /// Blurs the child, as behind frosted glass, or brings it back into
    /// focus: at once while animations are off.
    pub fn frost(&self, on: bool) {
        let imp = self.imp();
        let target = if on { FROST_RADIUS } else { 0.0 };
        if let Some(animation) = imp.frosting.take() {
            animation.pause();
        }
        if imp.frost.get() == target {
            return;
        }
        if !self.is_mapped() || !self.settings().is_gtk_enable_animations() {
            imp.frost.set(target);
            self.queue_draw();
            return;
        }
        let weak = self.downgrade();
        let to = adw::CallbackAnimationTarget::new(move |value| {
            if let Some(transition) = weak.upgrade() {
                transition.imp().frost.set(value);
                transition.queue_draw();
            }
        });
        let duration = crate::look::duration(self, FROST_MS);
        let animation = crate::look::animation(self, imp.frost.get(), target, duration, &to);
        let weak = self.downgrade();
        animation.connect_done(move |_| {
            if let Some(transition) = weak.upgrade() {
                transition.imp().frosting.take();
            }
        });
        *imp.frosting.borrow_mut() = Some(animation.clone());
        animation.play();
    }
}

/// Adds the textures drawn by `node` that are dmabufs to `found`.
fn buffers(node: &gsk::RenderNode, found: &mut Vec<gdk::Texture>) {
    if let Some(node) = node.downcast_ref::<gsk::TextureNode>() {
        let texture = node.texture();
        if texture.is::<gdk::DmabufTexture>() {
            found.push(texture);
        }
    } else if let Some(node) = node.downcast_ref::<gsk::ContainerNode>() {
        (0..node.n_children()).for_each(|i| buffers(&node.child(i), found));
    } else if let Some(node) = node.downcast_ref::<gsk::TransformNode>() {
        buffers(&node.child(), found);
    } else if let Some(node) = node.downcast_ref::<gsk::ClipNode>() {
        buffers(&node.child(), found);
    } else if let Some(node) = node.downcast_ref::<gsk::RoundedClipNode>() {
        buffers(&node.child(), found);
    } else if let Some(node) = node.downcast_ref::<gsk::OpacityNode>() {
        buffers(&node.child(), found);
    }
}

/// `new` coming in as `old` goes, `progress` of the way, in `whole`, the
/// widget's area, where only the part `moving` moves and `new` shows as it
/// is round it.
fn compose(
    snapshot: &gtk::Snapshot,
    new: &gsk::RenderNode,
    old: &gsk::RenderNode,
    kind: Kind,
    progress: f32,
    whole: &graphene::Rect,
    moving: &graphene::Rect,
) {
    let (width, height) = (moving.width(), moving.height());
    let (dx, dy) = match kind {
        Kind::Left => (-width, 0.0),
        Kind::Right => (width, 0.0),
        Kind::Up => (0.0, -height),
        Kind::Down => (0.0, height),
        Kind::Fade => {
            snapshot.push_cross_fade(f64::from(progress));
            snapshot.append_node(old);
            snapshot.pop();
            snapshot.append_node(new);
            snapshot.pop();
            return;
        }
    };
    // Round what moves: above and below it, and either side of it.
    let (x, y, right, bottom) = (moving.x(), moving.y(), moving.x() + width, moving.y() + height);
    let still = [
        graphene::Rect::new(whole.x(), whole.y(), whole.width(), y - whole.y()),
        graphene::Rect::new(whole.x(), bottom, whole.width(), whole.y() + whole.height() - bottom),
        graphene::Rect::new(whole.x(), y, x - whole.x(), height),
        graphene::Rect::new(right, y, whole.x() + whole.width() - right, height),
    ];
    for area in still.iter().filter(|area| area.width() > 0.0 && area.height() > 0.0) {
        snapshot.push_clip(area);
        snapshot.append_node(new);
        snapshot.pop();
    }
    snapshot.push_clip(moving);
    for (node, along) in [(old, progress), (new, progress - 1.0)] {
        snapshot.save();
        snapshot.translate(&graphene::Point::new(dx * along, dy * along));
        // Only its own part that moves, without what stays round it.
        snapshot.push_clip(moving);
        snapshot.append_node(node);
        snapshot.pop();
        snapshot.restore();
    }
    snapshot.pop();
}
