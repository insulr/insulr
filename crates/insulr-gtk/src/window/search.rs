//! What GNOME Shell's search finds of Insulr (see `search_provider`): every
//! pane of every window and every workspace and Host view of every profile,
//! by their names, ranked as Go To ranks them.

use super::*;
use crate::i18n::gettext;

/// The most results the search shows at once.
const SHOWN: usize = 20;

/// Something the search can find: what it's called, what says where it is,
/// and an icon's name.
struct Found {
    id: String,
    name: String,
    description: String,
    icon: &'static str,
}

/// Whether the search finds Insulr's panes and workspaces, as Preferences
/// say.
pub fn on() -> bool {
    Shared::get().settings.borrow().shell_search
}

/// Has the search find Insulr's panes and workspaces, or stop.
pub fn set_on(on: bool) -> Result<(), String> {
    let shared = Shared::get();
    let mut settings = shared.settings.borrow_mut();
    settings.shell_search = on;
    settings.save()
}

/// The ids of what matches every one of `terms`, the best first.
pub fn results(terms: &[String]) -> Vec<String> {
    let query = terms.join(" ");
    let mut ranked: Vec<((u32, i32), String)> = everything()
        .into_iter()
        .filter_map(|found| Some((palette::rank(&query, &found.name, &found.description)?, found.id)))
        .collect();
    ranked.sort_by(|(a, _), (b, _)| b.cmp(a));
    ranked.into_iter().take(SHOWN).map(|(_, id)| id).collect()
}

/// What the search shows of each of `ids` still there: its id, name,
/// description and icon's name.
pub fn metas(ids: &[String]) -> Vec<(String, String, String, &'static str)> {
    let all = everything();
    ids.iter()
        .filter_map(|id| all.iter().find(|found| &found.id == id))
        .map(|found| (found.id.clone(), found.name.clone(), found.description.clone(), found.icon))
        .collect()
}

/// Goes to what `id` is, as Go To would, bringing its window forward with
/// the search's `timestamp`. What has gone since the search found it, or was
/// never there, brings the window used last forward as it is.
pub fn activate(id: &str, timestamp: u32) {
    let shared = Shared::get();
    let app = match id.split_once(':') {
        Some(("pane", pane)) => pane.parse().ok().and_then(|pane| {
            let leaf = shared.windows().into_iter().find_map(|app| {
                let leaf = app.views.borrow().values().find_map(|view| {
                    (0..view.tabs.n_pages())
                        .flat_map(|i| panes::every(&view.tabs.nth_page(i).child()))
                        .find(|leaf| panes::id(leaf) == Some(pane))
                });
                leaf.map(|leaf| (app, leaf))
            });
            let (app, leaf) = leaf?;
            app.show_pane(&leaf);
            Some(app)
        }),
        Some(("view", view)) => {
            let there = views(&shared.status.borrow()).any(|v| v == view);
            shared.last().filter(|_| there).inspect(|app| app.select(view))
        }
        _ => None,
    };
    if let Some(app) = app.or_else(|| shared.last()) {
        #[allow(deprecated)]
        app.window.present_with_time(timestamp);
    }
}

/// Brings the window used last forward with Go To open, for what the
/// search didn't show.
pub fn launch(timestamp: u32) {
    let Some(app) = Shared::get().last() else { return };
    #[allow(deprecated)]
    app.window.present_with_time(timestamp);
    app.open_go_to();
}

/// Every pane of every window, and every workspace and Host view. Nothing
/// while the search is off or no window is open.
fn everything() -> Vec<Found> {
    if !on() {
        return Vec::new();
    }
    let shared = Shared::get();
    let Some(last) = shared.last() else { return Vec::new() };
    let status = shared.status.borrow().clone();
    let profiles = status.profiles.len() > 1;
    // A view's name, with its profile's before it while there are others.
    let called = |view: &str| {
        let name = if is_host(view) { "Host".to_string() } else { Workspace::short(view).to_string() };
        match last.view_profile(view) {
            Some(profile) if profiles => format!("{} › {name}", status.profile_name(&profile)),
            _ => name,
        }
    };
    let mut all = Vec::new();
    for app in shared.windows() {
        for (view, shown) in app.views.borrow().iter() {
            for t in 0..shown.tabs.n_pages() {
                let page = shown.tabs.nth_page(t);
                for leaf in panes::every(&page.child()) {
                    let Some(pane) = panes::id(&leaf) else { continue };
                    all.push(Found {
                        id: format!("pane:{pane}"),
                        name: panes::title(&leaf).shown,
                        description: format!("{} › {}", called(view), tab_label(&page, t as usize).shown),
                        icon: icon_of(panes::kind_of(&leaf)),
                    });
                }
            }
        }
    }
    for view in views(&status) {
        let what = if is_host(&view) { gettext("This computer") } else { gettext("Workspace") };
        let name = called(&view);
        all.push(Found { id: format!("view:{view}"), name, description: what, icon: "folder-symbolic" });
    }
    all
}

/// The Host view of every profile and every workspace.
fn views(status: &Status) -> impl Iterator<Item = String> {
    status.profiles.iter().map(|p| host_key(&p.id)).chain(status.workspaces.iter().map(|w| w.name.clone()))
}

/// The icon the search shows for a pane of `kind`.
pub(super) fn icon_of(kind: Option<Kind>) -> &'static str {
    match kind {
        Some(Kind::Browser) => "web-browser-symbolic",
        Some(Kind::App) => "application-x-executable-symbolic",
        Some(Kind::Viewer) => "image-x-generic-symbolic",
        Some(Kind::Editor) => "accessories-text-editor-symbolic",
        Some(Kind::Connection) => "network-server-symbolic",
        Some(Kind::Terminal) | None => "utilities-terminal-symbolic",
    }
}
