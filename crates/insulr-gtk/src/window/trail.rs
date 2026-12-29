//! Where the focus has been in the window: each pane it went to, in any
//! tab or workspace, for Back and Forward to go through as a browser goes
//! through the pages it showed. Going somewhere new after going back
//! drops what Forward would have gone to. Panes that have closed are
//! passed over, and so are those of a profile the window doesn't show.
//! A pane the focus only passes through, as going to a pane in another
//! workspace passes through the one that workspace had in use, isn't on
//! it.

use std::time::Duration;

use super::*;

/// The most panes it remembers.
const KEPT: usize = 100;
/// How long the focus stays in a pane before the pane is on the trail.
const SETTLED: Duration = Duration::from_millis(250);

pub(super) struct Trail<T: ObjectType = gtk::Widget> {
    panes: Vec<glib::WeakRef<T>>,
    /// Where on it the focus is.
    at: usize,
    /// Back or Forward is taking the focus there, which isn't a new place
    /// on it, nor are the panes it passes through.
    going: bool,
    /// Waiting for the focus to stay where it went.
    settling: Option<glib::SourceId>,
}

impl<T: ObjectType> Default for Trail<T> {
    fn default() -> Self {
        Trail { panes: Vec::new(), at: 0, going: false, settling: None }
    }
}

impl<T: ObjectType> Trail<T> {
    /// The focus went to `leaf`.
    fn went_to(&mut self, leaf: &T) {
        if self.going || self.panes.get(self.at).and_then(|pane| pane.upgrade()).as_ref() == Some(leaf) {
            return;
        }
        self.panes.truncate(self.at + 1);
        self.panes.retain(|pane| pane.upgrade().is_some());
        self.panes.push(leaf.downgrade());
        if self.panes.len() > KEPT {
            self.panes.remove(0);
        }
        self.at = self.panes.len() - 1;
    }

    /// The nearest pane `by` -1, back, or 1, forward, that `goes` says can
    /// be gone to, and where it is on the trail.
    fn next(&self, by: isize, goes: impl Fn(&T) -> bool) -> Option<(usize, T)> {
        let mut at = self.at as isize;
        loop {
            at += by;
            let pane = self.panes.get(usize::try_from(at).ok()?)?;
            if let Some(leaf) = pane.upgrade().filter(|leaf| goes(leaf)) {
                return Some((at as usize, leaf));
            }
        }
    }
}

impl App {
    /// Notes that the focus went to `leaf`, a pane of this window, once it
    /// has stayed there.
    pub(super) fn went_to(self: &Rc<Self>, leaf: &gtk::Widget) {
        let mut trail = self.trail.borrow_mut();
        if trail.going {
            return;
        }
        if let Some(waiting) = trail.settling.take() {
            waiting.remove();
        }
        let (weak, leaf) = (Rc::downgrade(self), leaf.downgrade());
        trail.settling = Some(glib::timeout_add_local_once(SETTLED, move || {
            let Some(this) = weak.upgrade() else { return };
            let mut trail = this.trail.borrow_mut();
            trail.settling = None;
            let Some(leaf) = leaf.upgrade() else { return };
            let focus = leaf.root().and_downcast::<gtk::Window>().and_then(|window| GtkWindowExt::focus(&window));
            if focus.as_ref().and_then(panes::leaf_of).as_ref() == Some(&leaf) {
                trail.went_to(&leaf);
            }
        }));
    }

    /// Has a mouse's back and forward buttons go back and forward in
    /// `window` while the window's layout says so. Over a browser or an
    /// application pane they're the pane's, for its own pages.
    pub(super) fn take_side_buttons(self: &Rc<Self>, window: &gtk::Window) {
        // 8 and 9, or 11 and 10 from a mouse with buttons named back and
        // forward.
        for (button, by) in [(8, -1), (9, 1), (11, -1), (10, 1)] {
            let click =
                gtk::GestureClick::builder().button(button).propagation_phase(gtk::PropagationPhase::Capture).build();
            let weak = Rc::downgrade(self);
            click.connect_pressed(move |click, _, x, y| {
                let Some(this) = weak.upgrade().filter(|this| this.window_layout.borrow().side_buttons) else {
                    return;
                };
                let under = click.widget().and_then(|window| window.pick(x, y, gtk::PickFlags::DEFAULT));
                let leaf = under.as_ref().and_then(panes::leaf_of);
                if leaf.as_ref().is_some_and(|leaf| matches!(panes::kind_of(leaf), Some(Kind::Browser | Kind::App))) {
                    return;
                }
                click.set_state(gtk::EventSequenceState::Claimed);
                this.go_along_trail(by);
            });
            window.add_controller(click);
        }
    }

    /// Goes back to the pane the focus was in before, `by` -1, or forward
    /// again, `by` 1, in whichever tab and workspace it's in. False when
    /// there's none to go to.
    pub(super) fn go_along_trail(self: &Rc<Self>, by: isize) -> bool {
        let (profile, current) = (self.profile_id(), self.active_leaf());
        let goes = |leaf: &gtk::Widget| {
            let here = panes::root_of(leaf)
                .and_then(|root| page_of_root(&root))
                .is_some_and(|(tabs, _)| self.views.borrow().values().any(|view| view.tabs == tabs));
            let shown = panes::view_of(leaf).and_then(|view| self.view_profile(&view)).as_ref() == Some(&profile);
            here && shown && Some(leaf) != current.as_ref()
        };
        let Some((at, leaf)) = self.trail.borrow().next(by, goes) else { return false };
        {
            let mut trail = self.trail.borrow_mut();
            trail.at = at;
            trail.going = true;
            if let Some(waiting) = trail.settling.take() {
                waiting.remove();
            }
        }
        self.show_pane(&leaf);
        // Once `show_pane` has given it the focus, which it does when idle.
        let weak = Rc::downgrade(self);
        glib::idle_add_local_once(move || {
            if let Some(this) = weak.upgrade() {
                this.trail.borrow_mut().going = false;
            }
        });
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn panes(n: usize) -> Vec<glib::Object> {
        (0..n).map(|_| glib::Object::new::<glib::Object>()).collect()
    }

    #[test]
    fn goes_back_and_forward_as_a_browser_does() {
        let p = panes(4);
        let mut trail = Trail::<glib::Object>::default();
        for leaf in [&p[0], &p[1], &p[1], &p[2]] {
            trail.went_to(leaf);
        }
        assert_eq!(trail.panes.len(), 3);
        let any = |_: &glib::Object| true;
        let (at, back) = trail.next(-1, any).unwrap();
        assert_eq!((at, &back), (1, &p[1]));
        trail.at = at;
        assert_eq!(trail.next(1, any).map(|(_, leaf)| leaf).as_ref(), Some(&p[2]));
        // Somewhere new after going back drops what was ahead.
        trail.went_to(&p[3]);
        assert_eq!(trail.next(1, any), None);
        assert_eq!(trail.next(-1, any).map(|(_, leaf)| leaf).as_ref(), Some(&p[1]));
        // Passing over what can't be gone to.
        let not_one = |leaf: &glib::Object| *leaf != p[1];
        assert_eq!(trail.next(-1, not_one).map(|(_, leaf)| leaf).as_ref(), Some(&p[0]));
    }

    #[test]
    fn closed_panes_are_passed_over() {
        let mut p = panes(3);
        let mut trail = Trail::<glib::Object>::default();
        for leaf in &p {
            trail.went_to(leaf);
        }
        let closed = p.remove(1);
        drop(closed);
        assert_eq!(trail.next(-1, |_| true).map(|(_, leaf)| leaf).as_ref(), Some(&p[0]));
    }
}
