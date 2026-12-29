//! Terminal color schemes. Each has colors for the app's dark style and
//! for its light one, and terminals switch between them with the style.
//! Material (from Tilix) is the default. Schemes made in Preferences
//! (`Custom`) are kept with a profile's settings, after these.

use gtk::gdk;
use serde::{Deserialize, Serialize};

use crate::i18n::{Text, gettext, pgettext_noop};

/// A built-in scheme's colors in one style, as #rrggbb.
pub struct Colors {
    pub foreground: &'static str,
    pub background: &'static str,
    /// Black, red, green, yellow, blue, magenta, cyan and white, then their
    /// bright versions.
    pub palette: [&'static str; 16],
}

pub struct Scheme {
    pub id: &'static str,
    pub label: &'static str,
    pub dark: Colors,
    pub light: Colors,
}

impl Scheme {
    pub fn colors(&self, dark: bool) -> &Colors {
        if dark { &self.dark } else { &self.light }
    }
}

/// What the palette's colors are called, in its order.
pub const PALETTE_NAMES: [Text; 16] = [
    pgettext_noop("a color", "Black"),
    pgettext_noop("a color", "Red"),
    pgettext_noop("a color", "Green"),
    pgettext_noop("a color", "Yellow"),
    pgettext_noop("a color", "Blue"),
    pgettext_noop("a color", "Magenta"),
    pgettext_noop("a color", "Cyan"),
    pgettext_noop("a color", "White"),
    pgettext_noop("a color", "Bright black"),
    pgettext_noop("a color", "Bright red"),
    pgettext_noop("a color", "Bright green"),
    pgettext_noop("a color", "Bright yellow"),
    pgettext_noop("a color", "Bright blue"),
    pgettext_noop("a color", "Bright magenta"),
    pgettext_noop("a color", "Bright cyan"),
    pgettext_noop("a color", "Bright white"),
];

const GNOME: [&str; 16] = [
    "#171421", "#c01c28", "#26a269", "#a2734c", "#12488b", "#a347ba", "#2aa1b3", "#d0cfcc", "#5e5c64", "#f66151",
    "#33da7a", "#e9ad0c", "#2a7bde", "#c061cb", "#33c7de", "#ffffff",
];
const SOLARIZED: [&str; 16] = [
    "#073642", "#dc322f", "#859900", "#b58900", "#268bd2", "#d33682", "#2aa198", "#eee8d5", "#002b36", "#cb4b16",
    "#586e75", "#657b83", "#839496", "#6c71c4", "#93a1a1", "#fdf6e3",
];

/// Light variants are the scheme's own light counterpart where it has one:
/// Solarized Light, Dracula's Alucard, Gruvbox Light, Catppuccin Latte and
/// One Light (One Half Light, whose bright colors are the dark scheme's and
/// too pale on white, so here they're the same as the others). Material and
/// Nord have none, so theirs are darker shades of the same colors on their
/// palettes' lightest gray.
pub const SCHEMES: &[Scheme] = &[
    Scheme {
        id: "material",
        label: "Material",
        dark: Colors {
            foreground: "#a1b0b8",
            background: "#263238",
            palette: [
                "#252525", "#ff5252", "#c3d82c", "#ffc135", "#42a5f5", "#d81b60", "#00acc1", "#f5f5f5", "#708284",
                "#ff5252", "#c3d82c", "#ffc135", "#42a5f5", "#d81b60", "#00acc1", "#f5f5f5",
            ],
        },
        light: Colors {
            foreground: "#37474f",
            background: "#fafafa",
            palette: [
                "#263238", "#e53935", "#558b2f", "#ef6c00", "#1976d2", "#d81b60", "#00838f", "#cfd8dc", "#78909c",
                "#e53935", "#558b2f", "#ef6c00", "#1976d2", "#d81b60", "#00838f", "#eceff1",
            ],
        },
    },
    Scheme {
        id: "gnome",
        label: "GNOME",
        dark: Colors { foreground: "#d0cfcc", background: "#171421", palette: GNOME },
        light: Colors { foreground: "#171421", background: "#ffffff", palette: GNOME },
    },
    Scheme {
        id: "solarized",
        label: "Solarized",
        dark: Colors { foreground: "#839496", background: "#002b36", palette: SOLARIZED },
        light: Colors { foreground: "#657b83", background: "#fdf6e3", palette: SOLARIZED },
    },
    Scheme {
        id: "dracula",
        label: "Dracula",
        dark: Colors {
            foreground: "#f8f8f2",
            background: "#282a36",
            palette: [
                "#21222c", "#ff5555", "#50fa7b", "#f1fa8c", "#bd93f9", "#ff79c6", "#8be9fd", "#f8f8f2", "#6272a4",
                "#ff6e6e", "#69ff94", "#ffffa5", "#d6acff", "#ff92df", "#a4ffff", "#ffffff",
            ],
        },
        light: Colors {
            foreground: "#1f1f1f",
            background: "#fffbeb",
            palette: [
                "#1f1f1f", "#cb3a2a", "#14710a", "#846e15", "#644ac9", "#a3144d", "#036a96", "#cfcfde", "#6c664b",
                "#d74c3d", "#198d0c", "#9e841a", "#7862d0", "#bf185a", "#047fb4", "#ffffff",
            ],
        },
    },
    Scheme {
        id: "gruvbox-dark",
        label: "Gruvbox",
        dark: Colors {
            foreground: "#ebdbb2",
            background: "#282828",
            palette: [
                "#282828", "#cc241d", "#98971a", "#d79921", "#458588", "#b16286", "#689d6a", "#a89984", "#928374",
                "#fb4934", "#b8bb26", "#fabd2f", "#83a598", "#d3869b", "#8ec07c", "#ebdbb2",
            ],
        },
        light: Colors {
            foreground: "#3c3836",
            background: "#fbf1c7",
            palette: [
                "#fbf1c7", "#cc241d", "#98971a", "#d79921", "#458588", "#b16286", "#689d6a", "#7c6f64", "#928374",
                "#9d0006", "#79740e", "#b57614", "#076678", "#8f3f71", "#427b58", "#3c3836",
            ],
        },
    },
    Scheme {
        id: "nord",
        label: "Nord",
        dark: Colors {
            foreground: "#d8dee9",
            background: "#2e3440",
            palette: [
                "#3b4252", "#bf616a", "#a3be8c", "#ebcb8b", "#81a1c1", "#b48ead", "#88c0d0", "#e5e9f0", "#4c566a",
                "#bf616a", "#a3be8c", "#ebcb8b", "#81a1c1", "#b48ead", "#8fbcbb", "#eceff4",
            ],
        },
        light: Colors {
            foreground: "#2e3440",
            background: "#eceff4",
            palette: [
                "#3b4252", "#b54954", "#597442", "#8d6618", "#496f95", "#8c5d83", "#357587", "#d8dee9", "#616e88",
                "#bf616a", "#67864c", "#a2761c", "#5e81ac", "#9f6e96", "#518786", "#e5e9f0",
            ],
        },
    },
    Scheme {
        id: "catppuccin-mocha",
        label: "Catppuccin",
        dark: Colors {
            foreground: "#cdd6f4",
            background: "#1e1e2e",
            palette: [
                "#45475a", "#f38ba8", "#a6e3a1", "#f9e2af", "#89b4fa", "#f5c2e7", "#94e2d5", "#bac2de", "#585b70",
                "#f38ba8", "#a6e3a1", "#f9e2af", "#89b4fa", "#f5c2e7", "#94e2d5", "#a6adc8",
            ],
        },
        light: Colors {
            foreground: "#4c4f69",
            background: "#eff1f5",
            palette: [
                "#5c5f77", "#d20f39", "#40a02b", "#df8e1d", "#1e66f5", "#ea76cb", "#179299", "#acb0be", "#6c6f85",
                "#d20f39", "#40a02b", "#df8e1d", "#1e66f5", "#ea76cb", "#179299", "#bcc0cc",
            ],
        },
    },
    Scheme {
        id: "one-dark",
        label: "Atom One",
        dark: Colors {
            foreground: "#abb2bf",
            background: "#282c34",
            palette: [
                "#282c34", "#e06c75", "#98c379", "#e5c07b", "#61afef", "#c678dd", "#56b6c2", "#abb2bf", "#5c6370",
                "#e06c75", "#98c379", "#e5c07b", "#61afef", "#c678dd", "#56b6c2", "#ffffff",
            ],
        },
        light: Colors {
            foreground: "#383a42",
            background: "#fafafa",
            palette: [
                "#383a42", "#e45649", "#50a14f", "#c18401", "#0184bc", "#a626a4", "#0997b3", "#fafafa", "#4f525e",
                "#e45649", "#50a14f", "#c18401", "#0184bc", "#a626a4", "#0997b3", "#ffffff",
            ],
        },
    },
];

/// What the ids of schemes made in Preferences start with.
const CUSTOM_PREFIX: &str = "custom-";

/// Unknown or empty ids give the default scheme, the first.
pub fn get(id: &str) -> &'static Scheme {
    SCHEMES.iter().find(|s| s.id == id).unwrap_or(&SCHEMES[0])
}

/// One of a scheme's colors.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Slot {
    Foreground,
    Background,
    /// The palette's color at this index.
    Palette(usize),
}

/// A scheme's colors in one style: a scheme made in Preferences keeps
/// them so, and any scheme's are given so to the terminals.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Variant {
    pub foreground: String,
    pub background: String,
    /// As in `Colors`.
    pub palette: Vec<String>,
}

impl From<&Colors> for Variant {
    fn from(colors: &Colors) -> Variant {
        Variant {
            foreground: colors.foreground.into(),
            background: colors.background.into(),
            palette: colors.palette.iter().map(|c| c.to_string()).collect(),
        }
    }
}

impl Variant {
    /// These colors with any that's missing or unreadable taken from `base`.
    fn completed(&self, base: &Colors) -> Variant {
        let pick = |own: Option<&String>, fallback: &str| match own {
            Some(color) if gdk::RGBA::parse(color.as_str()).is_ok() => color.clone(),
            _ => fallback.to_string(),
        };
        Variant {
            foreground: pick(Some(&self.foreground), base.foreground),
            background: pick(Some(&self.background), base.background),
            palette: (0..16).map(|i| pick(self.palette.get(i), base.palette[i])).collect(),
        }
    }

    pub fn get(&self, slot: Slot) -> &str {
        match slot {
            Slot::Foreground => &self.foreground,
            Slot::Background => &self.background,
            Slot::Palette(i) => self.palette.get(i).map_or("", String::as_str),
        }
    }
}

/// A color scheme made in Preferences.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Custom {
    /// What `Settings::terminal_scheme` names it by: `custom-` and a number.
    pub id: String,
    pub name: String,
    pub dark: Variant,
    pub light: Variant,
}

impl Custom {
    /// Its colors in the dark or light style, with any that's missing or
    /// unreadable the default scheme's.
    pub fn colors(&self, dark: bool) -> Variant {
        (if dark { &self.dark } else { &self.light }).completed(SCHEMES[0].colors(dark))
    }

    /// Sets one of its colors in the dark or light style.
    pub fn set(&mut self, dark: bool, slot: Slot, color: String) {
        let mut colors = self.colors(dark);
        match slot {
            Slot::Foreground => colors.foreground = color,
            Slot::Background => colors.background = color,
            Slot::Palette(i) if i < colors.palette.len() => colors.palette[i] = color,
            Slot::Palette(_) => {}
        }
        *(if dark { &mut self.dark } else { &mut self.light }) = colors;
    }
}

/// Every scheme there is to choose, as (id, label): the built-in ones, then
/// those made in Preferences.
pub fn choices(custom: &[Custom]) -> Vec<(String, String)> {
    let built_in = SCHEMES.iter().map(|s| (s.id.to_string(), s.label.to_string()));
    built_in.chain(custom.iter().map(|c| (c.id.clone(), c.name.clone()))).collect()
}

/// The id `choices` lists the scheme `id` by: its own, or the default
/// scheme's for one there isn't.
pub fn resolve(id: &str, custom: &[Custom]) -> String {
    if custom.iter().any(|c| c.id == id) { id.into() } else { get(id).id.into() }
}

/// The colors of the scheme `id` in the dark or light style.
pub fn variant(id: &str, custom: &[Custom], dark: bool) -> Variant {
    match custom.iter().find(|c| c.id == id) {
        Some(c) => c.colors(dark),
        None => get(id).colors(dark).into(),
    }
}

/// A new scheme with the colors of the scheme `id`, named after it.
pub fn copy(id: &str, custom: &[Custom]) -> Custom {
    let name = match custom.iter().find(|c| c.id == id) {
        Some(c) => c.name.clone(),
        None => get(id).label.to_string(),
    };
    let taken = |name: &str| custom.iter().any(|c| c.name == name);
    // Translators: The name of a copy of the color scheme {name}.
    let first = gettext!("{name} copy", name);
    let name = if taken(&first) { (2..).map(|n| format!("{first} {n}")).find(|n| !taken(n)).unwrap() } else { first };
    let number = custom.iter().filter_map(|c| c.id.strip_prefix(CUSTOM_PREFIX)?.parse::<u32>().ok()).max();
    Custom {
        id: format!("{CUSTOM_PREFIX}{}", number.unwrap_or(0) + 1),
        name,
        dark: variant(id, custom, true),
        light: variant(id, custom, false),
    }
}

/// `percent` of `tint` mixed into `color`, a color as CSS gives one, as
/// #rrggbb.
pub fn mix(color: &str, tint: gdk::RGBA, percent: u32) -> String {
    let base = gdk::RGBA::parse(color).unwrap_or(gdk::RGBA::BLACK);
    let t = percent.min(100) as f32 / 100.0;
    let channel = |from: f32, to: f32| from + (to - from) * t;
    hex(&gdk::RGBA::new(
        channel(base.red(), tint.red()),
        channel(base.green(), tint.green()),
        channel(base.blue(), tint.blue()),
        1.0,
    ))
}

/// `rgba` as #rrggbb.
pub fn hex(rgba: &gdk::RGBA) -> String {
    let byte = |c: f32| (c.clamp(0.0, 1.0) * 255.0).round() as u8;
    format!("#{:02x}{:02x}{:02x}", byte(rgba.red()), byte(rgba.green()), byte(rgba.blue()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn luminance(hex: &str) -> f64 {
        let channel = |i: usize| {
            let c = f64::from(u8::from_str_radix(&hex[i..i + 2], 16).unwrap()) / 255.0;
            if c <= 0.03928 { c / 12.92 } else { ((c + 0.055) / 1.055).powf(2.4) }
        };
        0.2126 * channel(1) + 0.7152 * channel(3) + 0.0722 * channel(5)
    }

    fn contrast(a: &str, b: &str) -> f64 {
        let (a, b) = (luminance(a), luminance(b));
        (a.max(b) + 0.05) / (a.min(b) + 0.05)
    }

    #[test]
    fn a_tint_mixes_into_a_color() {
        assert_eq!(mix("#000000", gdk::RGBA::WHITE, 0), "#000000");
        assert_eq!(mix("#000000", gdk::RGBA::WHITE, 50), "#808080");
        assert_eq!(mix("#102030", gdk::RGBA::WHITE, 100), "#ffffff");
    }

    #[test]
    fn colors_parse() {
        for scheme in SCHEMES {
            for colors in [&scheme.dark, &scheme.light] {
                for c in colors.palette.iter().chain([&colors.foreground, &colors.background]) {
                    assert!(c.len() == 7 && c.starts_with('#') && u32::from_str_radix(&c[1..], 16).is_ok(), "{c}");
                }
            }
        }
        assert_eq!(get("").id, "material");
        assert_eq!(get("nord").label, "Nord");
    }

    #[test]
    fn each_scheme_has_a_dark_and_a_light_style() {
        for scheme in SCHEMES {
            assert!(luminance(scheme.dark.background) < 0.05, "{} dark", scheme.id);
            assert!(luminance(scheme.light.background) > 0.7, "{} light", scheme.id);
            for colors in [&scheme.dark, &scheme.light] {
                assert!(contrast(colors.foreground, colors.background) > 4.0, "{} {}", scheme.id, colors.foreground);
            }
        }
    }

    #[test]
    fn solarized_is_one_scheme() {
        assert_eq!(resolve("solarized", &[]), "solarized");
        assert_eq!(variant("solarized", &[], false).background, "#fdf6e3");
        assert_eq!(variant("solarized", &[], true).background, "#002b36");
        let ids: Vec<String> = choices(&[]).into_iter().map(|(id, _)| id).collect();
        assert!(ids.contains(&"solarized".to_string()) && !ids.iter().any(|id| id.starts_with("solarized-")));
    }

    #[test]
    fn custom_schemes_follow_the_built_in_ones() {
        let first = copy("nord", &[]);
        assert_eq!((first.id.as_str(), first.name.as_str()), ("custom-1", "Nord copy"));
        assert_eq!(first.colors(true), Variant::from(&get("nord").dark));
        assert_eq!(first.colors(false), Variant::from(&get("nord").light));
        let second = copy("nord", std::slice::from_ref(&first));
        assert_eq!((second.id.as_str(), second.name.as_str()), ("custom-2", "Nord copy 2"));
        let custom = vec![first, second];
        let listed = choices(&custom);
        assert_eq!(listed.len(), SCHEMES.len() + 2);
        assert_eq!(listed[SCHEMES.len()], ("custom-1".to_string(), "Nord copy".to_string()));
        assert_eq!(resolve("custom-2", &custom), "custom-2");
        // a deleted one gives the default
        assert_eq!(resolve("custom-3", &custom), "material");
        assert_eq!(variant("custom-3", &custom, true), Variant::from(&SCHEMES[0].dark));
        assert_eq!(copy("custom-2", &custom).name, "Nord copy 2 copy");
    }

    #[test]
    fn custom_colors_fill_their_gaps() {
        let mut custom = Custom {
            id: "custom-1".into(),
            name: "Mine".into(),
            dark: Variant {
                foreground: "#123456".into(),
                background: "nonsense".into(),
                palette: vec!["#ff0000".into()],
            },
            light: Variant::default(),
        };
        let dark = custom.colors(true);
        assert_eq!((dark.foreground.as_str(), dark.background.as_str()), ("#123456", SCHEMES[0].dark.background));
        assert_eq!(dark.palette.len(), 16);
        assert_eq!((dark.palette[0].as_str(), dark.palette[1].as_str()), ("#ff0000", SCHEMES[0].dark.palette[1]));
        assert_eq!(custom.colors(false), Variant::from(&SCHEMES[0].light));
        custom.set(false, Slot::Palette(15), "#abcdef".into());
        custom.set(false, Slot::Background, "#000000".into());
        assert_eq!(custom.light.palette.len(), 16);
        assert_eq!((custom.light.get(Slot::Palette(15)), custom.light.get(Slot::Background)), ("#abcdef", "#000000"));
        assert_eq!(hex(&gdk::RGBA::new(1.0, 0.5, 0.0, 1.0)), "#ff8000");
    }
}
