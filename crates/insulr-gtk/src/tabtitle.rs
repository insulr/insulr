//! What a tab is called: in the user's language for its window, and in
//! English for what `insulr` prints. libadwaita keeps only the one that
//! shows, so a tab's title is set and read here, and clippy.toml says so.

use crate::data::Key;
use crate::i18n::Said;

const TITLE: Key<Said> = Key::new("insulr-tab-title");

/// Has the tab `page` be called `title`.
#[allow(clippy::disallowed_methods)]
pub fn set(page: &adw::TabPage, title: Said) {
    // Before the window's, as what follows that asks here.
    TITLE.set(page, title.clone());
    if page.title() != title.shown {
        page.set_title(&title.shown);
    }
}

/// What the tab `page` is called.
pub fn of(page: &adw::TabPage) -> Said {
    TITLE.get(page).unwrap_or_default()
}

/// What its window calls the tab `page`.
pub fn shown(page: &adw::TabPage) -> String {
    of(page).shown
}
