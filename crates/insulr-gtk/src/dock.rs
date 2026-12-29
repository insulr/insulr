//! How many panes need attention, on Insulr's icon in the docks and task
//! bars that show a count on an app's icon: Dash to Dock, Ubuntu's dock
//! and Plasma's task manager among them. They read it from the
//! `com.canonical.Unity.LauncherEntry.Update` signal on the session bus,
//! which names the app by its desktop file, and drop it when the app
//! leaves the bus.

use std::cell::Cell;
use std::collections::HashMap;

use gtk::prelude::*;
use gtk::{gio, glib};

const INTERFACE: &str = "com.canonical.Unity.LauncherEntry";

thread_local! {
    /// The count said last, so that it's said again only once it changes.
    static SAID: Cell<Option<usize>> = const { Cell::new(None) };
}

/// Shows `count` on Insulr's icon, and no count while it's 0.
pub fn show(count: usize) {
    if SAID.replace(Some(count)) == Some(count) {
        return;
    }
    let Some(app) = gio::Application::default() else { return };
    let (Some(bus), Some(path), Some(id)) = (app.dbus_connection(), app.dbus_object_path(), app.application_id())
    else {
        return;
    };
    let parameters = (format!("application://{id}.desktop"), properties(count)).to_variant();
    if let Err(e) = bus.emit_signal(None, &format!("{path}/LauncherEntry"), INTERFACE, "Update", Some(&parameters)) {
        eprintln!("insulr: couldn't show the count on Insulr's icon: {e}");
    }
}

/// What the signal says of the icon for `count`.
fn properties(count: usize) -> HashMap<String, glib::Variant> {
    HashMap::from([
        ("count".to_string(), i64::try_from(count).unwrap_or(i64::MAX).to_variant()),
        ("count-visible".to_string(), (count > 0).to_variant()),
    ])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn says_the_count_and_hides_none() {
        let three = (String::from("application://dev.insulr.Insulr.desktop"), properties(3)).to_variant();
        assert_eq!(three.type_().as_str(), "(sa{sv})");
        let props = properties(3);
        assert_eq!(props["count"].get::<i64>(), Some(3));
        assert_eq!(props["count-visible"].get::<bool>(), Some(true));
        assert_eq!(properties(0)["count-visible"].get::<bool>(), Some(false));
    }
}
