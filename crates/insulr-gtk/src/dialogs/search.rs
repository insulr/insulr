//! Searching Preferences: the rows of Insulr's General page and of a
//! profile's tabs that have every word typed, in their titles, what they
//! say under them, their choices or their groups, each listed with where
//! it is, and the Shortcuts page with the same words when shortcuts have
//! them.

use std::rc::Rc;
use std::time::Duration;

use adw::prelude::*;
use gtk::glib;

use super::{Section, matches_search};
use crate::i18n::{gettext, ngettext, pgettext};

/// How many rows the results list.
const SHOWN: usize = 60;

/// A row of Preferences that has what was searched for.
pub struct Found {
    /// The part of the sidebar it's in, and its tab there, if it has tabs.
    pub section: Section,
    pub tab: Option<String>,
    pub row: glib::WeakRef<adw::PreferencesRow>,
    title: String,
    /// Where it is, such as "Work › Terminals › Built-in terminal".
    place: String,
    /// Every word is in its title.
    in_title: bool,
}

/// Where the rows of a page are: the part of the sidebar, the tab, and
/// what to call those.
pub struct Place {
    pub section: Section,
    pub tab: Option<String>,
    /// Such as "General" or "Work › Terminals".
    pub called: String,
}

/// The rows of `page` that have every word of `query`, in the page's order.
pub fn find(query: &str, page: &adw::PreferencesPage, place: &Place) -> Vec<Found> {
    let mut rows = Vec::new();
    rows_in(page.upcast_ref(), "", &mut rows);
    rows.into_iter()
        .filter_map(|(row, group)| {
            let title = row.title().to_string();
            let mut said = Vec::new();
            labels(row.upcast_ref(), &mut said);
            let text = format!("{title} {} {group} {}", said.join(" "), place.called);
            if !matches_search(query, &text, &[]) {
                return None;
            }
            Some(Found {
                section: place.section.clone(),
                tab: place.tab.clone(),
                row: row.downgrade(),
                in_title: matches_search(query, &title, &[]),
                place: match group.is_empty() {
                    true => place.called.clone(),
                    false => format!("{} › {group}", place.called),
                },
                title,
            })
        })
        .collect()
}

/// The rows shown under `widget`, each with the title of the group it's
/// in, or `group` when it isn't in one of its own.
fn rows_in(widget: &gtk::Widget, group: &str, rows: &mut Vec<(adw::PreferencesRow, String)>) {
    let mut child = widget.first_child();
    while let Some(widget) = child {
        child = widget.next_sibling();
        if !widget.is_visible() {
            continue;
        }
        let titled = widget.downcast_ref::<adw::PreferencesGroup>().map(|g| g.title().to_string());
        let group = titled.as_deref().unwrap_or(group);
        if let Some(row) = widget.downcast_ref::<adw::PreferencesRow>()
            && !row.title().is_empty()
        {
            rows.push((row.clone(), group.to_string()));
        }
        // An expander's own rows are under it.
        rows_in(&widget, group, rows);
    }
}

/// What the labels under `widget` say, but those of the rows under it,
/// such as an expander's: what's under a row's title and its choices.
fn labels(widget: &gtk::Widget, said: &mut Vec<String>) {
    let mut child = widget.first_child();
    while let Some(widget) = child {
        child = widget.next_sibling();
        if widget.is::<adw::PreferencesRow>() {
            continue;
        }
        if let Some(label) = widget.downcast_ref::<gtk::Label>() {
            said.push(label.text().to_string());
        }
        labels(&widget, said);
    }
}

/// Puts those with every word in their titles first, keeping the order
/// of each.
pub fn rank(found: &mut [Found]) {
    found.sort_by_key(|f| !f.in_title);
}

/// The page of what was found, `shortcuts` the number of shortcuts that
/// have the words too. Picking a row runs `go` with it, and picking the
/// shortcuts runs `to_shortcuts`.
pub fn results(
    found: Vec<Found>,
    shortcuts: usize,
    go: Rc<dyn Fn(&Found)>,
    to_shortcuts: Rc<dyn Fn()>,
) -> adw::NavigationPage {
    let view = adw::ToolbarView::new();
    view.add_top_bar(&adw::HeaderBar::new());
    if found.is_empty() && shortcuts == 0 {
        view.set_content(Some(
            &adw::StatusPage::builder().icon_name("edit-find-symbolic").title(gettext("No preferences match")).build(),
        ));
        return adw::NavigationPage::builder().title(pgettext("an action", "Search")).child(&view).build();
    }
    let page = adw::PreferencesPage::new();
    let rows = adw::PreferencesGroup::new();
    let next = || gtk::Image::from_icon_name("go-next-symbolic");
    for found in found.into_iter().take(SHOWN) {
        let row = adw::ActionRow::builder().title(&found.title).subtitle(&found.place).activatable(true).build();
        row.add_suffix(&next());
        let go = go.clone();
        row.connect_activated(move |_| go(&found));
        rows.add(&row);
    }
    if shortcuts > 0 {
        let title = ngettext!("{n} shortcut", "{n} shortcuts", shortcuts);
        let row = adw::ActionRow::builder().title(title).subtitle(gettext("Shortcuts")).activatable(true).build();
        row.add_suffix(&next());
        row.connect_activated(move |_| to_shortcuts());
        rows.add(&row);
    }
    page.add(&rows);
    view.set_content(Some(&page));
    adw::NavigationPage::builder().title(pgettext("an action", "Search")).child(&view).build()
}

/// The first row under `widget` that can be picked, as the first result.
pub fn first(widget: &gtk::Widget) -> Option<adw::ActionRow> {
    let mut child = widget.first_child();
    while let Some(widget) = child {
        if let Some(row) = widget.downcast_ref::<adw::ActionRow>()
            && row.is_activatable()
        {
            return Some(row.clone());
        }
        if let Some(row) = first(&widget) {
            return Some(row);
        }
        child = widget.next_sibling();
    }
    None
}

/// Shows `row`, once its page is: opens the expanders it's in, scrolls it
/// into view, gives it the focus and lights it up a moment.
pub fn reveal(row: &adw::PreferencesRow) {
    let mut up = row.parent();
    while let Some(widget) = up {
        if let Some(expander) = widget.downcast_ref::<adw::ExpanderRow>() {
            expander.set_expanded(true);
        }
        up = widget.parent();
    }
    let row = row.downgrade();
    // Once the page has been laid out.
    glib::timeout_add_local_once(Duration::from_millis(150), move || {
        let Some(row) = row.upgrade() else { return };
        if let Some(scrolled) = row.ancestor(gtk::ScrolledWindow::static_type()).and_downcast::<gtk::ScrolledWindow>()
            && let Some(bounds) = row.compute_bounds(&scrolled)
        {
            let scroll = scrolled.vadjustment();
            let to = scroll.value() + f64::from(bounds.y()) - scroll.page_size() / 3.0;
            scroll.set_value(to.clamp(scroll.lower(), (scroll.upper() - scroll.page_size()).max(scroll.lower())));
        }
        row.grab_focus();
        row.add_css_class("preferences-found");
        let row = row.downgrade();
        glib::timeout_add_local_once(Duration::from_millis(1500), move || {
            if let Some(row) = row.upgrade() {
                row.remove_css_class("preferences-found");
            }
        });
    });
}
