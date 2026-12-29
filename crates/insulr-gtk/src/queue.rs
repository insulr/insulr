//! The queue of panes that want a person: every pane in a profile whose
//! agent waits for you, failed or is done, or that showed something out
//! of sight, the one that most needs you first and, among those alike,
//! the one that has waited longest. The header bar counts it, a list in
//! the palette shows it, and Ctrl+Alt+N goes through it
//! (`window::queue`).
//!
//! Each pane's place comes from what marks it already: its agent's state
//! and since when insulrd says it has been in it, or when it showed
//! something unseen. What's kept here is what a person did to the queue
//! itself: put a pane aside without going to it, or put it back as the
//! newest. Each holds until the pane's state changes.

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::time::{SystemTime, UNIX_EPOCH};

use gtk::glib;
use insulr_core::agents::{AgentState, BLOCKED, DONE, ERROR};

use crate::i18n::ngettext;

/// What a pane that showed something out of sight is, in the queue, where
/// it has no agent saying what it is.
pub const NEW: &str = "new";

/// The states that put a pane in the queue, the one that most needs a
/// person first.
pub const QUEUED: [&str; 4] = [BLOCKED, ERROR, DONE, NEW];

/// A pane's place in the queue.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Place {
    /// Which pane it is: its terminal's id, so that a terminal shown in
    /// two windows is in the queue once, else the pane's own.
    pub key: String,
    /// One of `QUEUED`.
    pub state: &'static str,
    /// Since when, in seconds since 1970.
    pub since: u64,
}

impl Place {
    /// Where it goes: by its state, then by how long it has waited, as
    /// long as since it was put back if it was.
    fn order(&self) -> (usize, u64) {
        let rank = QUEUED.iter().position(|state| *state == self.state).unwrap_or(QUEUED.len());
        let later = LATER.with_borrow(|later| later.get(&self.key).filter(|(place, _)| place == self).map(|l| l.1));
        (rank, later.map_or(self.since, |at| at.max(self.since)))
    }
}

thread_local! {
    /// The panes put aside, each with the place it had, which it stays
    /// aside for.
    static ASIDE: RefCell<HashMap<String, Place>> = RefCell::default();
    /// The panes put back as the newest: the place they had, and when they
    /// were put back.
    static LATER: RefCell<HashMap<String, (Place, u64)>> = RefCell::default();
    /// What happens once the queue has changed, and whether that's due.
    static ON_CHANGE: RefCell<Option<Box<dyn Fn()>>> = RefCell::default();
    static DUE: Cell<bool> = const { Cell::new(false) };
}

/// Now, in seconds since 1970.
pub fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

/// The key of the pane showing terminal `id`.
pub fn terminal_key(id: &str) -> String {
    format!("terminal:{id}")
}

/// The key of a pane with no terminal, by its number.
pub fn pane_key(id: u64) -> String {
    format!("pane:{id}")
}

/// The place in the queue of the pane showing terminal `id`, whose agent
/// is in `state`, if that puts it there.
pub fn agent_place(id: &str, state: &AgentState) -> Option<Place> {
    let queued = QUEUED.into_iter().find(|queued| *queued != NEW && *queued == state.state)?;
    Some(Place { key: terminal_key(id), state: queued, since: state.since })
}

/// Whether `place` was put aside, and is still in the state it was put
/// aside in.
pub fn is_aside(place: &Place) -> bool {
    ASIDE.with_borrow(|aside| aside.get(&place.key) == Some(place))
}

/// Takes the pane at `place` out of the queue until its state changes.
pub fn put_aside(place: &Place) {
    ASIDE.with_borrow_mut(|aside| aside.insert(place.key.clone(), place.clone()));
    changed();
}

/// Puts the pane at `place` back at the end of those in its state, as
/// though it had just come to it.
pub fn later(place: &Place) {
    LATER.with_borrow_mut(|later| later.insert(place.key.clone(), (place.clone(), now())));
    changed();
}

/// Forgets what was done to panes other than those with keys in `live`.
pub fn keep_only(live: &HashSet<String>) {
    ASIDE.with_borrow_mut(|aside| aside.retain(|key, _| live.contains(key)));
    LATER.with_borrow_mut(|later| later.retain(|key, _| live.contains(key)));
}

/// Puts `items` in the queue's order, by the place each has. Those with
/// none, or put aside, go.
pub fn sort<T>(items: &mut Vec<T>, place: impl Fn(&T) -> Option<&Place>) {
    items.retain(|item| place(item).is_some_and(|place| !is_aside(place)));
    // Stable, so those alike keep the order they were found in.
    items.sort_by_cached_key(|item| place(item).map(Place::order));
}

/// Has `f` run once the queue may have changed, as `changed` says.
pub fn on_change(f: impl Fn() + 'static) {
    ON_CHANGE.with_borrow_mut(|on| *on = Some(Box::new(f)));
}

/// Says the queue may have changed: a pane's state, a mark for new
/// output, or panes coming and going. What `on_change` gave runs once,
/// when the main loop is next idle, however often this is called before.
pub fn changed() {
    // Nothing to tell yet, as before the first window, or in tests.
    if ON_CHANGE.with_borrow(Option::is_none) || DUE.replace(true) {
        return;
    }
    glib::idle_add_local_once(|| {
        DUE.set(false);
        ON_CHANGE.with_borrow(|on| {
            if let Some(on) = on {
                on();
            }
        });
    });
}

/// How long it is from `since` to `now`, as a list says it: "40s", "4m",
/// "2h", "3d".
pub fn age(since: u64, now: u64) -> String {
    let secs = now.saturating_sub(since) as usize;
    match secs {
        // Translators: Seconds, as short as can be, such as 5s.
        0..60 => ngettext!("{n}s", "{n}s", secs),
        // Translators: Minutes, as short as can be, such as 5m.
        60..3600 => ngettext!("{n}m", "{n}m", secs / 60),
        // Translators: Hours, as short as can be, such as 5h.
        3600..86400 => ngettext!("{n}h", "{n}h", secs / 3600),
        // Translators: Days, as short as can be, such as 5d.
        _ => ngettext!("{n}d", "{n}d", secs / 86400),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn place(key: &str, state: &'static str, since: u64) -> Place {
        Place { key: key.into(), state, since }
    }

    fn keys(places: &[Place]) -> Vec<&str> {
        places.iter().map(|p| p.key.as_str()).collect()
    }

    #[test]
    fn needs_you_first_then_longest_waiting() {
        let mut places = vec![
            place("new", NEW, 10),
            place("done", DONE, 50),
            place("blocked now", BLOCKED, 100),
            place("blocked long ago", BLOCKED, 40),
            place("error", ERROR, 200),
            place("done earlier", DONE, 20),
        ];
        sort(&mut places, |p| Some(p));
        assert_eq!(keys(&places), ["blocked long ago", "blocked now", "error", "done earlier", "done", "new"]);
    }

    #[test]
    fn aside_until_the_state_changes() {
        let blocked = place("t1", BLOCKED, 100);
        put_aside(&blocked);
        assert!(is_aside(&blocked));
        let mut places = vec![blocked.clone(), place("t2", DONE, 5)];
        sort(&mut places, |p| Some(p));
        assert_eq!(keys(&places), ["t2"]);
        // blocked again later, a new question
        assert!(!is_aside(&place("t1", BLOCKED, 300)));
        // or it failed in the same second
        assert!(!is_aside(&place("t1", ERROR, 100)));
        keep_only(&HashSet::new());
        assert!(!is_aside(&blocked));
    }

    #[test]
    fn put_back_as_the_newest() {
        let first = place("first", BLOCKED, 10);
        later(&first);
        let mut places = vec![first.clone(), place("second", BLOCKED, 20), place("done", DONE, 1)];
        sort(&mut places, |p| Some(p));
        // still before what needs you less
        assert_eq!(keys(&places), ["second", "first", "done"]);
        // until its state changes
        let mut places = vec![place("first", BLOCKED, 30), place("second", BLOCKED, 20)];
        sort(&mut places, |p| Some(p));
        assert_eq!(keys(&places), ["second", "first"]);
        let mut places = vec![place("first", BLOCKED, 15), place("second", BLOCKED, 20)];
        sort(&mut places, |p| Some(p));
        assert_eq!(keys(&places), ["first", "second"]);
        let mut places = vec![place("first", DONE, 10), place("second", DONE, 20)];
        sort(&mut places, |p| Some(p));
        assert_eq!(keys(&places), ["first", "second"]);
    }

    #[test]
    fn ages_read_short() {
        assert_eq!(age(100, 100), "0s");
        assert_eq!(age(100, 159), "59s");
        assert_eq!(age(100, 340), "4m");
        assert_eq!(age(0, 7200), "2h");
        assert_eq!(age(0, 3 * 86400 + 5), "3d");
        // a clock behind insulrd's
        assert_eq!(age(200, 100), "0s");
    }
}
