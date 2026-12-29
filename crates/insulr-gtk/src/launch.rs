//! Running programs from the app in the environment it was started in,
//! without what a wrapper put in its own (see `insulr_core::wrapped`).

use gtk::prelude::*;
use gtk::{gio, glib};
use insulr_core::wrapped;

use crate::i18n::gettext;

/// What starts a program with `flags`.
pub fn launcher(flags: gio::SubprocessFlags) -> gio::SubprocessLauncher {
    let launcher = gio::SubprocessLauncher::new(flags);
    for (name, value) in wrapped::undoing() {
        match value {
            Some(value) => launcher.setenv(name, value, true),
            None => launcher.unsetenv(name),
        }
    }
    launcher
}

/// The most characters of an address in a toast, which shows four lines at
/// most and says after the address why it didn't open.
const ADDRESS_CHARS: usize = 80;

/// `uri` for a toast: one too long for it is cut in the middle, as where it
/// leads is at its start.
fn shown(uri: &str) -> String {
    let count = uri.chars().count();
    if count <= ADDRESS_CHARS {
        return uri.to_string();
    }
    let end = ADDRESS_CHARS / 4;
    let start: String = uri.chars().take(ADDRESS_CHARS - end - 1).collect();
    start + "…" + &uri.chars().skip(count - end).collect::<String>()
}

/// Opens `uri` in the desktop's app for it, saying so over `window` when
/// it can't. GTK's own launcher does, except where the environment needs
/// changing, which it has no way to do.
pub fn open_uri(uri: &str, window: Option<&gtk::Window>) {
    let (path, over) = (shown(uri), window.map(glib::prelude::ObjectExt::downgrade));
    let opened = move |result: Result<(), glib::Error>| {
        if let Err(e) = result
            && !e.matches(gtk::DialogError::Dismissed)
            && let Some(window) = over.and_then(|window| window.upgrade())
        {
            crate::window::toast_over(&window, &gettext!("Couldn't open {path}: {error}", path, error = e.message()));
        }
    };
    let undoing = wrapped::undoing();
    let display = window.map(gtk::prelude::WidgetExt::display).or_else(gtk::gdk::Display::default);
    let Some(display) = display.filter(|_| !undoing.is_empty()) else {
        return gtk::UriLauncher::new(uri).launch(window, None::<&gio::Cancellable>, opened);
    };
    let context = display.app_launch_context();
    for (name, value) in undoing {
        match value {
            Some(value) => context.setenv(name, value),
            None => context.unsetenv(name),
        }
    }
    let uri = uri.to_string();
    glib::spawn_future_local(async move {
        opened(gio::AppInfo::launch_default_for_uri_future(&uri, Some(&context)).await);
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_long_address_leaves_room_for_whats_said_after_it() {
        let short = format!("https://example.com/{}", "é".repeat(60));
        assert_eq!(shown(&short), short);
        let long = shown(&format!("https://example.com/{}/the/end", "é/".repeat(400)));
        assert_eq!(long.chars().count(), ADDRESS_CHARS);
        assert!(long.starts_with("https://example.com/é/") && long.contains('…') && long.ends_with("é//the/end"));
    }
}
