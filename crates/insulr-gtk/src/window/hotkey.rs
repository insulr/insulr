//! The key that shows the window used last from anywhere on the desktop,
//! or hides it (see `crate::hotkey`), and `insulr window toggle`, which a
//! desktop without the portal can run from a key of its own.

use super::*;

/// Whether the key is bound, as Preferences say.
pub fn on() -> bool {
    !storybook::running() && Shared::get().settings.borrow().show_hide_key
}

/// Binds the key, or lets it go.
pub fn set_on(on: bool) -> Result<(), Said> {
    let saved = {
        let shared = Shared::get();
        let mut settings = shared.settings.borrow_mut();
        settings.show_hide_key = on;
        settings.try_save()
    };
    follow();
    saved
}

/// Binds the key, or lets it go, as Preferences say.
pub fn follow() {
    match (on(), crate::hotkey::bound()) {
        (true, false) => crate::hotkey::bind(refused),
        (false, true) => crate::hotkey::unbind(),
        _ => {}
    }
}

/// Finds the desktop's portal, and binds the key as Preferences say.
pub fn start() {
    crate::hotkey::start(on, toggle, refused);
}

/// The desktop turned the key down, which it would ask about again each
/// time Insulr starts.
fn refused() {
    if let Err(e) = set_on(false) {
        eprintln!("insulr: {}", e.english);
    }
}

/// Brings the window used last to the desktop workspace that's showing,
/// with the focus, which `token` lets it have; or hides it while it has
/// the focus. With none open, opens one.
pub fn toggle(token: Option<String>) {
    let Some(last) = Shared::get().last() else {
        if let Some(app) = gio::Application::default() {
            app.activate();
        }
        return;
    };
    let window = &last.window;
    if window.is_visible() && window.is_active() {
        window.set_visible(false);
        return;
    }
    // Shown afresh, it opens where a new window would, on the workspace
    // showing, rather than taking the desktop to the one it's on.
    window.set_visible(false);
    if let Some(token) = token {
        window.set_startup_id(&token);
    }
    window.present();
}
