//! Sending what's selected in a terminal or a viewer to another terminal
//! of the workspace: picked from a list as Go To lists panes, with each
//! shown beside it, the text is pasted there as it was selected, and the
//! pane shows, to add to it and press Enter. Agents, which say what
//! they're doing, are listed first, then the terminals of the pane's tab.

use super::*;
use crate::i18n::{self, gettext, gettext_noop};
use crate::{agents, events, terminal, viewer};

impl App {
    /// Sends what's selected in the pane `leaf`, a terminal or a viewer,
    /// to another terminal of its workspace that a list picks.
    pub(super) fn send_selection(self: &Rc<Self>, leaf: &gtk::Widget) {
        let (this, leaf) = (self.clone(), leaf.clone());
        glib::spawn_future_local(async move {
            let text = match panes::kind_of(&leaf) {
                Some(Kind::Viewer) => viewer::selection(&leaf).await,
                _ => terminal::selection(&leaf),
            };
            let Some(text) = text else {
                this.toast(&gettext("Select some text in a terminal or a viewer first"));
                return;
            };
            if this.send_targets(&leaf, &text).is_empty() {
                this.toast(&gettext("There's no other terminal in this workspace to send it to"));
                return;
            }
            let from = leaf.downgrade();
            let list = palette::List {
                title: gettext_noop("Send Selection To"),
                name: gettext_noop("Send To"),
                placeholder: gettext_noop("Terminals of this workspace"),
                empty: Some(gettext_noop("There's no other terminal in this workspace")),
                hint: gettext("Picking one pastes the selection there and goes to it"),
                fold: None,
                entries: Rc::new(move |app: &Rc<App>| match from.upgrade() {
                    Some(from) => app.send_targets(&from, &text).into_iter().map(palette::Entry::from).collect(),
                    None => Vec::new(),
                }),
                in_order: true,
                clears: None,
                row_clear: None,
                detail_lines: 1,
                buttons: Vec::new(),
            };
            palette::open_list(&this, list);
        });
    }

    /// The terminals of `from`'s workspace but its own, each as an item
    /// that pastes `text` there and goes to it: agents first, then those
    /// of its tab, then the rest, each in its tab's order.
    fn send_targets(&self, from: &gtk::Widget, text: &str) -> Vec<palette::Item> {
        let Some(view) = panes::view_of(from) else { return Vec::new() };
        let pages: Vec<adw::TabPage> = match self.views.borrow().get(&view) {
            Some(v) => (0..v.tabs.n_pages()).map(|i| v.tabs.nth_page(i)).collect(),
            None => return Vec::new(),
        };
        let own_tab = panes::root_of(from);
        let mut targets: Vec<(bool, bool, palette::Item)> = Vec::new();
        for (t, page) in pages.iter().enumerate() {
            let tab = tab_label(page, t).shown;
            for (i, leaf) in numbered(&page.child()).into_iter().filter(|(_, leaf)| leaf != from) {
                let Some(terminal) = events::terminal_of(&leaf) else { continue };
                let agent = agents::of_pane(&leaf);
                let group = match &agent {
                    Some(state) => i18n::list(&[tab.clone(), agents::words(&state.state).get()]),
                    None => tab.clone(),
                };
                let (weak, text) = (leaf.downgrade(), text.to_string());
                let run = Box::new(move |app: &Rc<App>| app.paste_into(&weak, &terminal, &text));
                let item = palette::Item {
                    title: format!("{i}: {}", panes::title(&leaf).shown),
                    group,
                    keys: None,
                    run,
                    preview: Some(leaf.downgrade()),
                    pane: Some(leaf.downgrade()),
                    shortcut: None,
                };
                targets.push((agent.is_some(), panes::root_of(&leaf) == own_tab, item));
            }
        }
        // Stable, so each group keeps the tabs' order.
        targets.sort_by_key(|(agent, here, _)| (!agent, !here));
        targets.into_iter().map(|(.., item)| item).collect()
    }

    /// Pastes `text` into `terminal`, which the pane `leaf` shows, as its
    /// program asked pastes to come, then goes to the pane.
    fn paste_into(self: &Rc<Self>, leaf: &glib::WeakRef<gtk::Widget>, terminal: &str, text: &str) {
        let (this, leaf) = (self.clone(), leaf.clone());
        let request = Request::Send {
            id: terminal.to_string(),
            text: text.to_string(),
            paste: true,
            when_idle: false,
            wait_ms: 0,
            confirm_ms: None,
        };
        glib::spawn_future_local(async move {
            if let Err(e) = daemon::call(request).await {
                this.toast(&e);
                return;
            }
            if let Some(leaf) = leaf.upgrade() {
                this.show_pane(&leaf);
            }
        });
    }
}
