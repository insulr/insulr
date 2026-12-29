//! Profiles: the contexts you work in, such as a workplace or your own
//! projects. Each has its own workspaces, Host view and preferences, and
//! insulrd keeps its name (`insulr_core::Profile`). Each window shows
//! one profile at a time and keeps the others' panes running meanwhile;
//! Resource Usage shows them all. A profile can have a color, which a window
//! takes while showing it, and an icon.

use std::cell::RefCell;
use std::path::Path;
use std::rc::Rc;

use gtk::prelude::*;
use gtk::{gdk, gio};

use crate::browser_profiles::Sessions;
use crate::i18n::{Text, pgettext_noop};
use crate::settings::Settings;
use crate::terminal;

/// Colors a profile can have besides a custom one: GNOME's accent
/// colors, by the names settings keep.
pub const COLORS: [(&str, Text, adw::AccentColor); 9] = [
    ("blue", pgettext_noop("a color", "Blue"), adw::AccentColor::Blue),
    ("teal", pgettext_noop("a color", "Teal"), adw::AccentColor::Teal),
    ("green", pgettext_noop("a color", "Green"), adw::AccentColor::Green),
    ("yellow", pgettext_noop("a color", "Yellow"), adw::AccentColor::Yellow),
    ("orange", pgettext_noop("a color", "Orange"), adw::AccentColor::Orange),
    ("red", pgettext_noop("a color", "Red"), adw::AccentColor::Red),
    ("pink", pgettext_noop("a color", "Pink"), adw::AccentColor::Pink),
    ("purple", pgettext_noop("a color", "Purple"), adw::AccentColor::Purple),
    ("slate", pgettext_noop("a color", "Slate"), adw::AccentColor::Slate),
];

/// The accent a profile has to keep the desktop's, whatever its color.
pub const DESKTOP_ACCENT: &str = "desktop";

pub const DEFAULT_ICON: &str = "avatar-default-symbolic";

/// Icons a profile can have, and what they show: those of Adwaita's
/// symbolic icons that suit a profile.
pub const ICONS: &[(&str, Text)] = &[
    (DEFAULT_ICON, pgettext_noop("an icon", "Person")),
    ("user-home-symbolic", pgettext_noop("an icon", "Home")),
    ("network-workgroup-symbolic", pgettext_noop("an icon", "Team")),
    ("applications-engineering-symbolic", pgettext_noop("an icon", "Tools")),
    ("applications-science-symbolic", pgettext_noop("an icon", "Science")),
    ("accessories-dictionary-symbolic", pgettext_noop("an icon", "Book")),
    ("applications-graphics-symbolic", pgettext_noop("an icon", "Art")),
    ("applications-games-symbolic", pgettext_noop("an icon", "Games")),
    ("audio-headphones-symbolic", pgettext_noop("an icon", "Music")),
    ("camera-photo-symbolic", pgettext_noop("an icon", "Camera")),
    ("emoji-nature-symbolic", pgettext_noop("an icon", "Nature")),
    ("emoji-travel-symbolic", pgettext_noop("an icon", "Travel")),
    ("emoji-food-symbolic", pgettext_noop("an icon", "Food")),
    ("weather-clear-symbolic", pgettext_noop("an icon", "Sun")),
    ("weather-clear-night-symbolic", pgettext_noop("an icon", "Moon")),
    ("starred-symbolic", pgettext_noop("an icon", "Star")),
    ("emote-love-symbolic", pgettext_noop("an icon", "Heart")),
    ("face-smile-symbolic", pgettext_noop("an icon", "Smile")),
    ("airplane-mode-symbolic", pgettext_noop("an icon", "Plane")),
    ("emoji-flags-symbolic", pgettext_noop("an icon", "Flag")),
    ("emoji-objects-symbolic", pgettext_noop("an icon", "Idea")),
    ("security-high-symbolic", pgettext_noop("an icon", "Shield")),
    ("network-server-symbolic", pgettext_noop("an icon", "Server")),
    ("computer-symbolic", pgettext_noop("an icon", "Computer")),
    ("utilities-terminal-symbolic", pgettext_noop("an icon", "Terminal")),
    ("emblem-system-symbolic", pgettext_noop("an icon", "Gear")),
    ("x-office-calendar-symbolic", pgettext_noop("an icon", "Calendar")),
    ("x-office-document-symbolic", pgettext_noop("an icon", "Document")),
    ("folder-symbolic", pgettext_noop("an icon", "Directory")),
];

/// A workspace's icon in the sidebar until it's given one.
pub const DEFAULT_WORKSPACE_ICON: &str = "folder-symbolic";

/// Icons a workspace can have, and what they show.
pub const WORKSPACE_ICONS: &[(&str, Text)] = &[
    (DEFAULT_WORKSPACE_ICON, pgettext_noop("an icon", "Directory")),
    ("utilities-terminal-symbolic", pgettext_noop("an icon", "Terminal")),
    ("text-x-generic-symbolic", pgettext_noop("an icon", "Text")),
    ("web-browser-symbolic", pgettext_noop("an icon", "Web")),
    ("network-server-symbolic", pgettext_noop("an icon", "Server")),
    ("computer-symbolic", pgettext_noop("an icon", "Computer")),
    ("drive-harddisk-symbolic", pgettext_noop("an icon", "Disk")),
    ("package-x-generic-symbolic", pgettext_noop("an icon", "Package")),
    ("system-run-symbolic", pgettext_noop("an icon", "Run")),
    ("emblem-system-symbolic", pgettext_noop("an icon", "Gear")),
    ("applications-engineering-symbolic", pgettext_noop("an icon", "Tools")),
    ("applications-science-symbolic", pgettext_noop("an icon", "Science")),
    ("security-high-symbolic", pgettext_noop("an icon", "Shield")),
    ("network-workgroup-symbolic", pgettext_noop("an icon", "Team")),
    ("user-home-symbolic", pgettext_noop("an icon", "Home")),
    ("mail-unread-symbolic", pgettext_noop("an icon", "Mail")),
    ("x-office-document-symbolic", pgettext_noop("an icon", "Document")),
    ("x-office-calendar-symbolic", pgettext_noop("an icon", "Calendar")),
    ("accessories-dictionary-symbolic", pgettext_noop("an icon", "Book")),
    ("applications-graphics-symbolic", pgettext_noop("an icon", "Art")),
    ("camera-photo-symbolic", pgettext_noop("an icon", "Camera")),
    ("audio-headphones-symbolic", pgettext_noop("an icon", "Music")),
    ("applications-games-symbolic", pgettext_noop("an icon", "Games")),
    ("emoji-objects-symbolic", pgettext_noop("an icon", "Idea")),
    ("emoji-nature-symbolic", pgettext_noop("an icon", "Nature")),
    ("emoji-travel-symbolic", pgettext_noop("an icon", "Travel")),
    ("emoji-food-symbolic", pgettext_noop("an icon", "Food")),
    ("emoji-flags-symbolic", pgettext_noop("an icon", "Flag")),
    ("starred-symbolic", pgettext_noop("an icon", "Star")),
    ("emote-love-symbolic", pgettext_noop("an icon", "Heart")),
    ("weather-clear-symbolic", pgettext_noop("an icon", "Sun")),
    ("weather-clear-night-symbolic", pgettext_noop("an icon", "Moon")),
    ("airplane-mode-symbolic", pgettext_noop("an icon", "Plane")),
    ("face-smile-symbolic", pgettext_noop("an icon", "Smile")),
];

/// What shows for a profile's or workspace's icon `icon`, as its settings
/// keep it: one of the icon theme's by name, or a picture by its file's
/// path. `None` for no icon, and for a picture whose file has gone, which
/// leaves the default.
pub fn icon(icon: &str) -> Option<gio::Icon> {
    let path = Path::new(icon);
    match icon {
        "" => None,
        _ if path.is_absolute() => path.is_file().then(|| gio::FileIcon::new(&gio::File::for_path(path)).upcast()),
        _ => Some(gio::ThemedIcon::new(icon).upcast()),
    }
}

/// What a profile's panes share.
pub struct Profile {
    pub id: String,
    pub settings: Rc<RefCell<Settings>>,
    /// Its terminals, which follow its font and color scheme.
    pub terminals: Rc<terminal::Shared>,
    /// Its browser panes' cookie jars.
    pub sessions: Rc<Sessions>,
}

impl Profile {
    pub fn load(id: &str) -> Rc<Profile> {
        let settings = Rc::new(RefCell::new(Settings::load(id)));
        Rc::new(Profile {
            id: id.to_string(),
            terminals: terminal::Shared::new(settings.clone()),
            settings,
            sessions: Rc::new(Sessions::new(id)),
        })
    }

    pub fn icon(&self) -> String {
        let icon = self.settings.borrow().icon.clone();
        if icon.is_empty() { DEFAULT_ICON.to_string() } else { icon }
    }

    /// The style, interface font and animations are the whole app's, so
    /// they follow the profile of the window used last.
    pub fn apply(&self) {
        let settings = self.settings.borrow();
        settings.theme.apply();
        settings.apply_interface_font();
        settings.animations.apply();
    }

    /// Its windows' colors, for the windows with CSS class `class`: the
    /// profile's and its accent, its marks for agents', and the queue's for
    /// new output.
    pub fn look(&self, class: &str) -> String {
        let settings = self.settings.borrow();
        let (color_name, accent_name) = settings.look_colors();
        let tint = color(color_name);
        look_css(tint, accent(tint, accent_name), class) + &crate::agents::colors_css(&settings.agents, class)
    }
}

/// The accent color of a profile with `settings`: its own, or the
/// desktop's.
pub fn accent_of(settings: &crate::settings::Settings) -> gdk::RGBA {
    let (color_name, accent_name) = settings.look_colors();
    accent(color(color_name), accent_name).unwrap_or_else(|| adw::StyleManager::default().accent_color_rgba())
}

/// A profile's accent given its color `tint` and its `accent` setting:
/// `None` for the desktop's.
fn accent(tint: Option<gdk::RGBA>, accent: &str) -> Option<gdk::RGBA> {
    match accent {
        DESKTOP_ACCENT => None,
        _ => color(accent).or(tint),
    }
}

/// A profile's color: one of `COLORS` by name, or a custom `#rrggbb`.
pub fn color(name: &str) -> Option<gdk::RGBA> {
    match COLORS.iter().find(|(n, _, _)| *n == name) {
        Some((_, _, color)) => Some(color.to_rgba()),
        None if name.starts_with('#') => gdk::RGBA::parse(name).ok(),
        None => None,
    }
}

pub fn hex(rgba: gdk::RGBA) -> String {
    let channel = |c: f32| (c * 255.0).round() as u8;
    format!("#{:02x}{:02x}{:02x}", channel(rgba.red()), channel(rgba.green()), channel(rgba.blue()))
}

/// How much of the profile's color the sidebar and the bar along the top
/// take on.
const TINT: u32 = 18;

/// A window's colors, its profile's, for the windows with CSS class
/// `class`. `accent` is the one selections, the active pane and suggested
/// buttons use; a window is a root, where libadwaita derives the accent's
/// other colors from it. The sidebar and the content's header bar, tab bar
/// and tab sidebar take one tint of `tint`, mixed into libadwaita's sidebar
/// color, so they frame the panes in it, and the profile button's icon
/// takes `tint` as libadwaita lightens or darkens an accent for text;
/// panes keep their own colors.
fn look_css(tint: Option<gdk::RGBA>, accent: Option<gdk::RGBA>, class: &str) -> String {
    let mut css = String::new();
    if let Some(accent) = accent {
        let (c, fg) = (hex(accent), text_on(accent));
        css += &format!("window.{class} {{ --accent-bg-color: {c}; --accent-fg-color: {fg}; }}\n");
    }
    if let Some(tint) = tint {
        let c = hex(tint);
        let mixed = format!("color-mix(in srgb, {c} {TINT}%, @sidebar_bg_color)");
        css += &format!(
            "window.{class} {{ --headerbar-bg-color: {mixed}; --headerbar-backdrop-color: {mixed}; \
             --sidebar-bg-color: {mixed}; --sidebar-backdrop-color: {mixed}; }}\n\
             window.{class} toolbarview:not(.sidebar-pane) > .top-bar {{ background-color: var(--headerbar-bg-color); \
             --queue-behind: var(--headerbar-bg-color); }}\n\
             window.{class} .insulr-pane {{ --headerbar-bg-color: @headerbar_bg_color; \
             --headerbar-backdrop-color: @headerbar_backdrop_color; --sidebar-bg-color: @sidebar_bg_color; \
             --sidebar-backdrop-color: @sidebar_backdrop_color; }}\n\
             window.{class} menubutton.profile-button > button {{ \
             color: oklab(from {c} var(--standalone-color-oklab)); }}\n"
        );
    }
    css
}

/// Relative luminance, 0 for black to 1 for white.
/// The color of text on `color`: dark on light colors, else white.
pub fn text_on(color: gdk::RGBA) -> &'static str {
    if luminance(color) > 0.5 { "rgb(0 0 6 / 80%)" } else { "#ffffff" }
}

fn luminance(rgba: gdk::RGBA) -> f32 {
    let linear = |c: f32| if c <= 0.04045 { c / 12.92 } else { ((c + 0.055) / 1.055).powf(2.4) };
    0.2126 * linear(rgba.red()) + 0.7152 * linear(rgba.green()) + 0.0722 * linear(rgba.blue())
}

/// The profile dialog's color swatches.
/// The look of panes and tabs given one of the colors: a pane's header
/// tinted with it, more so while the pane is active, and a tab's row in
/// the tab sidebar with a stripe of it down its side.
pub fn color_css() -> String {
    COLORS.iter().map(|(name, _, color)| color_rules(name, &hex(color.to_rgba()))).collect()
}

/// The rules that give panes and tabs with the class `pane-color-<name>`
/// and `tab-color-<name>` the color `c`.
pub fn color_rules(name: &str, c: &str) -> String {
    format!(
        ".insulr-pane.pane-color-{name} .pane-header, .pane-tab.pane-color-{name}, .tab-row.tab-color-{name} {{ \
         --dim-opacity: var(--dim-on-color); --faint-opacity: var(--dim-on-color); }}\n\
         .insulr-pane.pane-color-{name} > .pane-header {{ background-image: \
         linear-gradient(alpha({c}, 0.3), alpha({c}, 0.3)); }}\n\
         .insulr-pane.pane-color-{name}.active > .pane-header {{ background-image: \
         linear-gradient(alpha({c}, 0.5), alpha({c}, 0.5)); }}\n\
         .insulr-pane.pane-color-{name} > overlay > .pane-header.over {{ background-image: \
         linear-gradient(alpha({c}, 0.3), alpha({c}, 0.3)); }}\n\
         .insulr-pane.pane-color-{name}.active > overlay > .pane-header.over {{ background-image: \
         linear-gradient(alpha({c}, 0.5), alpha({c}, 0.5)); }}\n\
         .pane-accordion > .pane-tab.pane-color-{name} {{ background-image: \
         linear-gradient(alpha({c}, 0.3), alpha({c}, 0.3)); }}\n\
         .tab-row.tab-color-{name} {{ box-shadow: inset 4px 0 0 0 {c}; \
         background-color: mix(@card_bg_color, {c}, 0.14); }}\n"
    )
}

pub fn swatch_css() -> String {
    COLORS
        .iter()
        .map(|(name, _, color)| format!(".profile-swatch.{name} {{ background: {}; }}\n", hex(color.to_rgba())))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_colors_are_those_insulr_checks_names_against() {
        let names: Vec<&str> = COLORS.iter().map(|(name, _, _)| *name).collect();
        assert_eq!(names, insulr_core::windows::ACCENT_COLORS);
    }

    #[test]
    fn the_accent_is_the_color_unless_another_is_chosen() {
        let (teal, orange) = (color("#2190a4"), color("#ed5b00"));
        assert_eq!(accent(teal, ""), teal);
        assert_eq!(accent(teal, "#ed5b00"), orange);
        assert_eq!(accent(teal, DESKTOP_ACCENT), None);
        assert_eq!(accent(None, ""), None);
        assert_eq!(accent(None, "#ed5b00"), orange);
        // Neither shows without the other.
        assert!(!look_css(None, orange, "w").contains("sidebar"));
        assert!(!look_css(teal, None, "w").contains("accent-bg"));
    }
}
