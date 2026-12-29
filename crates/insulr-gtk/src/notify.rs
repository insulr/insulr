//! Notifications from panes: a command that finished, a bell, a terminal
//! gone quiet, a trigger's, or an agent's. While one of Insulr's windows is
//! the one in use, its profile's preferences say whether a toast there says
//! it, with Go To and Preview, or the desktop, or nothing but the history;
//! otherwise the desktop does. Each pane has one at a time, which a newer one
//! replaces; clicking it goes to the pane (`app.show-pane`), and going to
//! the pane takes it away. The notification history keeps them all
//! (`history`), and going to the pane marks them read.

use std::cell::RefCell;
use std::collections::HashMap;
use std::time::{Duration, Instant};

use gtk::prelude::*;
use gtk::{gio, glib};
use insulr_core::agents::disarmed;

use crate::data::Key;
use crate::history::Kind;
use crate::panes;

/// The application action a notification's click activates, with the
/// pane's number.
pub const SHOW_PANE: &str = "show-pane";

/// Whether `leaf` is out of sight: not shown, in its tab, a preview or a peek, or in
/// a window that isn't the one in use.
pub fn out_of_sight(leaf: &gtk::Widget) -> bool {
    !panes::shown_in_window(leaf).is_some_and(|w| w.is_active())
}

/// Says `title` and `body` for the pane `leaf`, about `kind`, in place of
/// what it last said, and keeps it in the history. What a terminal showed
/// can be in either, so they go without the characters `disarmed` takes
/// out.
pub fn send(leaf: &gtk::Widget, kind: Kind, title: &str, body: &str) {
    let (Some(app), Some(id)) = (gio::Application::default(), panes::id(leaf)) else { return };
    let (title, body) = (&disarmed(title), &disarmed(body));
    keep(leaf, kind, title, body);
    if crate::window::say_in_window(leaf, title, body) {
        return;
    }
    let notification = gio::Notification::new(title);
    if !body.is_empty() {
        notification.set_body(Some(body));
    }
    notification.set_default_action_and_target_value(&format!("app.{SHOW_PANE}"), Some(&id.to_variant()));
    let as_markup = escaped(body);
    let Some(bus) = app.dbus_connection().filter(|_| as_markup != *body) else {
        WAITING.with_borrow_mut(|waiting| waiting.remove(&id));
        return app.send_notification(Some(&key(id)), &notification);
    };
    WAITING.with_borrow_mut(|waiting| waiting.insert(id, notification.clone()));
    glib::spawn_future_local(async move {
        if reads_markup(&bus).await {
            notification.set_body(Some(&as_markup));
        }
        let waits = WAITING.with_borrow_mut(|waiting| {
            waiting.get(&id).is_some_and(|last| *last == notification) && waiting.remove(&id).is_some()
        });
        if waits {
            app.send_notification(Some(&key(id)), &notification);
        }
    });
}

thread_local! {
    /// What's to be said for a pane, by its number, once it's known how the
    /// desktop reads it. A newer one takes its place, and going to the pane
    /// takes it away.
    static WAITING: RefCell<HashMap<u64, gio::Notification>> = RefCell::default();
}

/// Whether the desktop reads a notification's body as markup. The
/// freedesktop specification has a server say so, and GLib gives it the
/// body as it is. GNOME Shell shows the body as written when it comes
/// through a service of its own, which GLib uses where there is one. Asked
/// each time, as another server can take over, and asking starts one that
/// isn't running, as the notification would.
async fn reads_markup(bus: &gio::DBusConnection) -> bool {
    let ask = |name, path, interface, method, given: Option<glib::Variant>| {
        bus.call_future(Some(name), path, interface, method, given.as_ref(), None, gio::DBusCallFlags::NONE, 5000)
    };
    let bus_name = "org.freedesktop.DBus";
    let own = Some(("org.gtk.Notifications",).to_variant());
    let owned = ask(bus_name, "/org/freedesktop/DBus", bus_name, "NameHasOwner", own).await;
    if owned.ok().and_then(|owned| owned.get::<(bool,)>()) == Some((true,)) {
        return false;
    }
    let server = "org.freedesktop.Notifications";
    let can = ask(server, "/org/freedesktop/Notifications", server, "GetCapabilities", None).await;
    // One that doesn't answer may read it.
    let can = can.ok().and_then(|can| can.get::<(Vec<String>,)>());
    can.is_none_or(|(can,)| can.iter().any(|can| can == "body-markup"))
}

/// `text` as markup that shows it as it is.
fn escaped(text: &str) -> String {
    text.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;")
}

/// On a pane: when a screen reader last said why it's marked.
const MARK_SAID: Key<Instant> = Key::new("insulr-mark-said");
/// The shortest time between two of those: a program can ring the bell as
/// fast as it writes.
const MARK_SAID_EVERY: Duration = Duration::from_secs(5);

/// Has a screen reader say `title` of the pane `leaf`, which only a mark
/// says: a flash, or out of sight what marks its tab. Not when it isn't
/// marked, as one whose agent says what it's doing isn't, nor of the pane in
/// use.
pub fn say_marked(leaf: &gtk::Widget, title: &str) {
    let marked = panes::in_sight(leaf) || panes::is_unseen(leaf);
    if !marked || crate::agents::attended(leaf) || MARK_SAID.get(leaf).is_some_and(|at| at.elapsed() < MARK_SAID_EVERY)
    {
        return;
    }
    MARK_SAID.set(leaf, Instant::now());
    crate::window::say_aloud(title, &pane_label(leaf));
}

/// `send`, without saying it in the window or on the desktop: it's only
/// kept in the history.
pub fn keep(leaf: &gtk::Widget, kind: Kind, title: &str, body: &str) {
    note(leaf, title);
    crate::events::notification_sent(leaf, title, body);
    crate::window::record_said(leaf, kind, title, body);
}

/// On a pane: the title of what was last said for it, until it's shown.
const SAID: Key<String> = Key::new("insulr-notified");

/// Has `said` give `title` for the pane `leaf`, which neither the desktop
/// nor the history is told.
pub fn note(leaf: &gtk::Widget, title: &str) {
    SAID.set(leaf, title.to_string());
}

/// What was last said for the pane `leaf` since it was last shown.
pub fn said(leaf: &gtk::Widget) -> Option<String> {
    SAID.get(leaf)
}

/// Forgets what was said for the pane `leaf`, which has been shown.
pub fn forget(leaf: &gtk::Widget) {
    SAID.remove(leaf);
}

/// Takes away what was said for the pane `leaf`, which is in sight now,
/// and marks it read in the history.
pub fn withdraw(leaf: &gtk::Widget) {
    forget(leaf);
    crate::window::withdraw_toast(leaf);
    crate::history::read_pane(panes::id(leaf), crate::events::terminal_of(leaf).as_deref());
    if let (Some(app), Some(id)) = (gio::Application::default(), panes::id(leaf)) {
        WAITING.with_borrow_mut(|waiting| waiting.remove(&id));
        app.withdraw_notification(&key(id));
    }
}

fn key(pane: u64) -> String {
    format!("pane-{pane}")
}

/// What a notification calls a pane: its number and title, and its tab's
/// workspace.
pub fn pane_label(leaf: &gtk::Widget) -> String {
    let title = panes::title(leaf).shown;
    match panes::number(leaf) {
        Some(n) => format!("{n}: {title}"),
        None => title,
    }
}

/// Registers `app.show-pane`, which `show` does with the pane's number.
pub fn install(app: &impl IsA<gio::ActionMap>, show: impl Fn(u64) + 'static) {
    let action = gio::SimpleAction::new(SHOW_PANE, Some(glib::VariantTy::UINT64));
    action.connect_activate(move |_, target| {
        if let Some(id) = target.and_then(|t| t.get::<u64>()) {
            show(id);
        }
    });
    app.add_action(&action);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn markup_shows_as_its_written() {
        assert_eq!(
            escaped("<b>done</b> & <img src='file:///x'/> &amp;"),
            "&lt;b&gt;done&lt;/b&gt; &amp; &lt;img src='file:///x'/&gt; &amp;amp;"
        );
    }
}
