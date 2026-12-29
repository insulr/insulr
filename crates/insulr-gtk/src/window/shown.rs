//! What the windows show, for the events that tell of it changing (see
//! `events::look_soon`): each window's profile and view, the pane in use,
//! each tab's and pane's name and color, and where its panes are.

use std::collections::HashMap;

use super::*;
use crate::events::{self, Shown, ShownPane, ShownTab, ShownWindow};

/// What the windows show now, and the panes by their numbers.
pub fn shown() -> (Shown, HashMap<u64, gtk::Widget>) {
    let mut shown = Shown::default();
    let mut leaves = HashMap::new();
    for app in Shared::get().windows() {
        let window = ShownWindow { profile: app.profile_id(), view: app.current_view() };
        shown.windows.insert(app.id, window);
        if app.window.is_active() || app.active_popout().is_some() {
            shown.focused = app.active_leaf().as_ref().and_then(panes::id);
        }
        for (view, v) in app.views.borrow().iter() {
            for page in (0..v.tabs.n_pages()).map(|i| v.tabs.nth_page(i)) {
                let root = page.child();
                let Some(tab) = events::tab_number(&root) else { continue };
                let numbered = numbered(&root);
                let panes: Vec<u64> = numbered.iter().filter_map(|(_, leaf)| panes::id(leaf)).collect();
                let arrangement = panes::arrangement(&root);
                let shape = arrangement.shape;
                let color = panes::tab_color(&root);
                shown.tabs.insert(
                    tab,
                    ShownTab {
                        view: view.clone(),
                        name: tab_name(&page),
                        color,
                        panes,
                        shape,
                        sizes: arrangement.sizes,
                    },
                );
                for (_, leaf) in numbered {
                    let Some(id) = panes::id(&leaf) else { continue };
                    let (name, color) = (panes::name(&leaf), panes::color(&leaf));
                    shown.panes.insert(id, ShownPane { name, color, window: app.id, tab });
                    leaves.insert(id, leaf);
                }
            }
        }
    }
    (shown, leaves)
}
