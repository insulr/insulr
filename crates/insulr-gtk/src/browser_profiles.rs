//! Browser profiles: which cookie jar and storage a browser tab uses. Each
//! Insulr profile (see `profiles`) has its own set.
//!
//! * Isolated: one per workspace (the default), so app1's logins never reach
//!   app2. Each Insulr profile's Host view has its own.
//! * Shared: one jar for the workspaces of an Insulr profile that pick it,
//!   e.g. to stay signed in to an identity provider across workspaces.
//!   "shared" always exists; more can be named.
//! * Private: in memory only, gone when the app quits.
//! * Temporary containers (Ctrl+E): each in memory and on its own, gone when
//!   its last tab closes. Each has a color its tabs show.

use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::rc::Rc;

use gtk::prelude::*;
use gtk::{gdk, gio, glib};
use insulr_core::paths;

use crate::i18n::{gettext, pgettext};

/// Temporary containers' colors, Firefox's container colors.
pub const CONTAINER_COLORS: [&str; 8] =
    ["#37adff", "#00c79a", "#51cd00", "#ffcb00", "#ff9f00", "#ff613d", "#ff4bda", "#af51f5"];

pub const DEFAULT_SHARED: &str = "shared";

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum BrowserProfile {
    Isolated,
    Shared(String),
    Private,
    /// A temporary container, by id.
    Container(u32),
}

impl BrowserProfile {
    /// Stable string form, used in gui.toml and as widget data.
    pub fn key(&self) -> String {
        match self {
            BrowserProfile::Isolated => "isolated".into(),
            BrowserProfile::Private => "private".into(),
            BrowserProfile::Shared(name) => format!("shared:{name}"),
            BrowserProfile::Container(id) => format!("container:{id}"),
        }
    }

    pub fn from_key(key: &str) -> BrowserProfile {
        if key == "private" {
            return BrowserProfile::Private;
        }
        if let Some(id) = key.strip_prefix("container:").and_then(|id| id.parse().ok()) {
            return BrowserProfile::Container(id);
        }
        match key.strip_prefix("shared:") {
            Some(name) if !name.is_empty() => BrowserProfile::Shared(name.to_string()),
            _ => BrowserProfile::Isolated,
        }
    }

    pub fn label(&self) -> String {
        match self {
            BrowserProfile::Isolated => pgettext("a browser profile", "Isolated"),
            BrowserProfile::Private => pgettext("a browser profile", "Private"),
            BrowserProfile::Shared(name) if name == DEFAULT_SHARED => pgettext("a browser profile", "Shared"),
            BrowserProfile::Shared(name) => name.clone(),
            BrowserProfile::Container(_) => pgettext("a browser profile", "Temporary container"),
        }
    }

    /// Symbolic icon for the toolbar button.
    pub fn icon(&self) -> &'static str {
        match self {
            BrowserProfile::Isolated => "channel-secure-symbolic",
            BrowserProfile::Private => "view-conceal-symbolic",
            BrowserProfile::Shared(name) if name == DEFAULT_SHARED => "system-users-symbolic",
            BrowserProfile::Shared(_) => "folder-publicshare-symbolic",
            BrowserProfile::Container(_) => "package-x-generic-symbolic",
        }
    }

    pub fn description(&self, workspace: &str) -> String {
        match self {
            // Translators: Host is the name of the entry for this computer,
            // which stays as it is.
            BrowserProfile::Isolated if workspace.starts_with('@') => gettext("Only Host sees these cookies"),
            BrowserProfile::Isolated => gettext!("Only {workspace} sees these cookies", workspace),
            BrowserProfile::Private => gettext("Forgotten when Insulr quits"),
            BrowserProfile::Shared(_) => gettext("Shared by the workspaces in this profile that pick it"),
            // Translators: Its is a browser profile's.
            BrowserProfile::Container(_) => gettext("Its own cookies, forgotten when its last tab closes"),
        }
    }
}

/// Turns a user-typed profile name into something usable as a directory.
pub fn sanitize(name: &str) -> String {
    let name: String = name
        .trim()
        .to_lowercase()
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() || c == '-' || c == '_' { c } else { '-' })
        .collect();
    name.trim_matches('-').chars().take(40).collect()
}

/// One NetworkSession per browser profile of an Insulr profile. WebKit
/// keeps one network process per session, so sharing them also keeps memory
/// down.
pub struct Sessions {
    /// The Insulr profile's own data (`paths::profile_data_dir`).
    root: PathBuf,
    sessions: RefCell<HashMap<String, webkit::NetworkSession>>,
    /// Live temporary containers: id -> (color, open tabs).
    containers: RefCell<BTreeMap<u32, (usize, usize)>>,
    last_container: Cell<u32>,
}

impl Sessions {
    pub fn new(profile: &str) -> Sessions {
        Sessions {
            root: paths::profile_data_dir(profile),
            sessions: RefCell::default(),
            containers: RefCell::default(),
            last_container: Cell::default(),
        }
    }

    /// `workspace` is a workspace's name, or the Host view's `@host`.
    pub fn get(&self, workspace: &str, profile: &BrowserProfile) -> webkit::NetworkSession {
        let key = match profile {
            BrowserProfile::Isolated => format!("isolated:{workspace}"),
            other => other.key(),
        };
        self.sessions
            .borrow_mut()
            .entry(key)
            .or_insert_with(|| {
                let session = match profile {
                    BrowserProfile::Isolated if workspace.starts_with('@') => {
                        persistent(&self.root.join("browser").join(workspace))
                    }
                    BrowserProfile::Isolated => persistent(&paths::browser_dir(workspace)),
                    BrowserProfile::Shared(name) => persistent(&self.root.join("browser/profiles").join(name)),
                    BrowserProfile::Private | BrowserProfile::Container(_) => webkit::NetworkSession::new_ephemeral(),
                };
                crate::window::follow_downloads(&session, |_, suggested| Ok(suggested.into()));
                session
            })
            .clone()
    }

    /// A new temporary container, in the first color no live one has.
    pub fn new_container(&self) -> BrowserProfile {
        let id = self.last_container.get() + 1;
        self.last_container.set(id);
        let color = self.free_color(id);
        self.containers.borrow_mut().insert(id, (color, 0));
        BrowserProfile::Container(id)
    }

    fn free_color(&self, id: u32) -> usize {
        let containers = self.containers.borrow();
        (0..CONTAINER_COLORS.len())
            .find(|c| !containers.values().any(|(used, _)| used == c))
            .unwrap_or(id as usize % CONTAINER_COLORS.len())
    }

    pub fn container_color(&self, id: u32) -> Option<usize> {
        self.containers.borrow().get(&id).map(|(color, _)| *color)
    }

    pub fn container_tab_added(&self, id: u32) {
        let color = self.container_color(id).unwrap_or_else(|| self.free_color(id));
        self.containers.borrow_mut().entry(id).or_insert((color, 0)).1 += 1;
    }

    /// Forgets the container and its cookies once its last tab has gone.
    /// Not until the main loop comes round again: a tab dragged to another
    /// pane leaves one and joins the other in the same turn.
    pub fn container_tab_removed(self: &Rc<Self>, id: u32) {
        let left = match self.containers.borrow_mut().get_mut(&id) {
            Some((_, tabs)) => {
                *tabs = tabs.saturating_sub(1);
                *tabs
            }
            None => return,
        };
        if left > 0 {
            return;
        }
        let this = Rc::downgrade(self);
        glib::idle_add_local_once(move || {
            let Some(this) = this.upgrade() else { return };
            if this.containers.borrow().get(&id).is_some_and(|(_, tabs)| *tabs == 0) {
                this.containers.borrow_mut().remove(&id);
                this.sessions.borrow_mut().remove(&BrowserProfile::Container(id).key());
            }
        });
    }
}

/// A dot in a container's color, for its tabs.
pub fn container_dot(color: usize) -> gio::Icon {
    thread_local! {
        static DOTS: RefCell<HashMap<usize, gdk::Texture>> = RefCell::default();
    }
    DOTS.with(|dots| {
        dots.borrow_mut()
            .entry(color)
            .or_insert_with(|| {
                let rgba =
                    gdk::RGBA::parse(CONTAINER_COLORS[color % CONTAINER_COLORS.len()]).unwrap_or(gdk::RGBA::BLACK);
                // Drawn at twice the size it's shown, for HiDPI.
                const SIZE: usize = 32;
                let (center, radius) = (SIZE as f64 / 2.0, 10.0);
                let mut pixels = Vec::with_capacity(SIZE * SIZE * 4);
                for y in 0..SIZE {
                    for x in 0..SIZE {
                        let d = ((x as f64 + 0.5 - center).powi(2) + (y as f64 + 0.5 - center).powi(2)).sqrt();
                        let alpha = (radius + 0.5 - d).clamp(0.0, 1.0);
                        let channel = |c: f32| (c * 255.0).round() as u8;
                        pixels.extend([
                            channel(rgba.red()),
                            channel(rgba.green()),
                            channel(rgba.blue()),
                            (alpha * 255.0).round() as u8,
                        ]);
                    }
                }
                gdk::MemoryTexture::new(
                    SIZE as i32,
                    SIZE as i32,
                    gdk::MemoryFormat::R8g8b8a8,
                    &glib::Bytes::from_owned(pixels),
                    SIZE * 4,
                )
                .upcast()
            })
            .clone()
            .upcast()
    })
}

/// CSS for container colors: the left edge of their tabs in the tab list,
/// and the color of the profile button.
pub fn container_css() -> String {
    CONTAINER_COLORS
        .iter()
        .enumerate()
        .map(|(i, c)| {
            format!(
                ".tab-row.container-{i} {{ border-left: 3px solid {c}; padding-left: 6px; }}\n\
                 menubutton.container-{i} > button {{ color: {c}; }}\n"
            )
        })
        .collect()
}

fn persistent(dir: &Path) -> webkit::NetworkSession {
    webkit::NetworkSession::new(Some(&dir.join("data").to_string_lossy()), Some(&dir.join("cache").to_string_lossy()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_round_trip() {
        for p in [
            BrowserProfile::Isolated,
            BrowserProfile::Private,
            BrowserProfile::Shared("work".into()),
            BrowserProfile::Container(3),
        ] {
            assert_eq!(BrowserProfile::from_key(&p.key()), p);
        }
        assert_eq!(BrowserProfile::from_key("garbage"), BrowserProfile::Isolated);
        assert_eq!(sanitize(" My Work! "), "my-work");
    }
}
