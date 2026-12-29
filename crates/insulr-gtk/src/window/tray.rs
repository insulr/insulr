//! What Insulr's icon in the tray shows (see `crate::tray`): a dot while
//! panes of any profile wait in the queue, what they wait for in its
//! tooltip, and in its menu the panes themselves to go to, a new window,
//! the profile to show, Preferences and Quit. Clicking the icon brings the
//! window used last forward, and clicking it with the middle button goes
//! to the first pane waiting.

use super::*;
use crate::i18n::{gettext, ngettext, pgettext};
use crate::tray::{Item, Shown};

/// The most panes the menu lists; the queue's list has the rest.
const LISTED: usize = 8;

/// Whether Insulr shows its icon in the tray, as Preferences say.
pub fn on() -> bool {
    Shared::get().settings.borrow().tray_icon
}

/// Has Insulr show its icon in the tray, or stop.
pub fn set_on(on: bool) -> Result<(), String> {
    let saved = {
        let shared = Shared::get();
        let mut settings = shared.settings.borrow_mut();
        settings.tray_icon = on;
        settings.save()
    };
    follow();
    saved
}

/// Puts the icon in the tray, or takes it out, as Preferences say.
pub fn follow() {
    if !on() {
        crate::tray::stop();
        return;
    }
    let Some(application) = gio::Application::default() else { return };
    crate::tray::start(&application, shown, show_last, go_to_first);
}

/// What the icon shows now.
fn shown() -> Shown {
    let shared = Shared::get();
    let Some(last) = shared.last() else {
        return Shown { attention: false, tip: String::new(), items: Vec::new() };
    };
    let (waiting, words) = shared.waiting();
    let tip = match waiting.len() {
        0 => gettext("No panes need attention"),
        n => super::queue::count_waiting(n, &words),
    };
    let mut items = vec![Item::action(gettext("Show Insulr"), show_last), Item::Separator];
    if waiting.is_empty() {
        items.push(Item::note(gettext("No panes need attention")));
    }
    let more = waiting.len().saturating_sub(LISTED);
    for one in waiting.iter().take(LISTED) {
        let go = one.go.clone();
        items.push(Item::action(i18n::facts(&[&one.title, &one.state, &one.place]), move || go()));
    }
    if more > 0 {
        // Translators: In the tray's menu: how many more panes wait for you
        // than it lists.
        items.push(Item::action(ngettext!("{n} more…", "{n} more…", more), || {
            if let Some(last) = Shared::get().last() {
                crate::tray::hand_token(&last.window);
                last.window.present();
                last.open_queue();
            }
        }));
    }
    items.push(Item::Separator);
    items.push(Item::action(gettext("New Window"), || {
        if let Some(last) = Shared::get().last() {
            last.new_window();
        }
    }));
    let profiles = last.profile_names();
    if profiles.len() > 1 {
        let current = last.profile_id();
        let choices = profiles
            .into_iter()
            .map(|(id, name)| Item::Action {
                radio: Some(id == current),
                label: name,
                enabled: true,
                run: Some(Rc::new(move || {
                    let Some(last) = Shared::get().last() else { return };
                    crate::tray::hand_token(&last.window);
                    last.window.present();
                    last.set_profile(&id, None);
                })),
            })
            .collect();
        items.push(Item::Submenu { label: gettext("Profile"), items: choices });
    }
    items.push(Item::Separator);
    items.push(Item::action(gettext("Preferences"), || {
        if let Some(last) = Shared::get().last() {
            crate::tray::hand_token(&last.window);
            last.window.present();
            dialogs::preferences(&last, None);
        }
    }));
    items.push(Item::action(pgettext("an action", "Quit"), || {
        if let Some(last) = Shared::get().last() {
            last.quit();
        }
    }));
    Shown { attention: !waiting.is_empty(), tip, items }
}

/// Brings the window used last forward.
fn show_last() {
    let Some(last) = Shared::get().last() else { return };
    crate::tray::hand_token(&last.window);
    last.window.present();
}

/// Goes to the first pane waiting in any profile's queue, or brings the
/// window forward while none is.
fn go_to_first() {
    match Shared::get().waiting().0.first() {
        Some(first) => (first.go)(),
        None => show_last(),
    }
}
