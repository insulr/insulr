//! Stories of built-in terminals: the preview of a color scheme that
//! Preferences shows, and a terminal pane with canned output in it, in a
//! scheme's colors with its cursor and padding. Neither runs anything.

use vte::prelude::*;

use super::drawings::{labeled, labels};
use super::headers::name_pane;
use super::*;
use crate::schemes;
use crate::settings::{CursorShape, Settings};

pub(super) fn components() -> Vec<Component> {
    vec![
        Component::new("Terminal", "Terminal preview", preview)
            .about(
                "The preview under Color scheme in Preferences: two small terminals in the terminals' font, a \
                 little smaller, showing a prompt, a build's result, and the palette, normal then bright, in the \
                 scheme's dark and light colors.",
            )
            .args(font_args(vec![choice("scheme", "Color scheme", scheme_labels()).under("Scheme")]))
            .story("Material, the default", &[])
            .story("GNOME", &[("scheme", "GNOME")])
            .story("Solarized", &[("scheme", "Solarized")])
            .story("Dracula", &[("scheme", "Dracula")])
            .story("Gruvbox", &[("scheme", "Gruvbox")])
            .story("Nord", &[("scheme", "Nord")])
            .story("Catppuccin", &[("scheme", "Catppuccin")])
            .story("Atom One", &[("scheme", "Atom One")])
            .story("A large font", &[("size", "18")])
            .story_by("Every scheme", every_preview),
        Component::new("Terminal", "Terminal pane", terminal_pane)
            .about(
                "A terminal pane with canned output fed to it and nothing running: its header, the scheme's \
                 colors in the style shown, the cursor's shape, which is hollow while the pane hasn't the \
                 focus, and the padding the Panes preferences in the toolbar give terminals.",
            )
            .args(font_args(vec![
                choice("output", "What it shows", OUTPUTS).under("Terminal"),
                switch("focused", "Its pane has the focus", true),
                choice("scheme", "Color scheme", scheme_labels()),
                choice("cursor", "Cursor", labels::<CursorShape>()),
            ]))
            .story("A build that failed", &[])
            .story("At a prompt", &[("output", "A prompt")])
            .story("Every color", &[("output", "Every color")])
            .story("Without the focus", &[("focused", "false")])
            .story("Solarized", &[("scheme", "Solarized")])
            .story("Gruvbox", &[("scheme", "Gruvbox")])
            .story("An I-beam cursor", &[("output", "A prompt"), ("cursor", "I-beam")])
            .story("An underline cursor", &[("output", "A prompt"), ("cursor", "Underline")])
            .story("A large font", &[("output", "A prompt"), ("size", "16")]),
    ]
}

/// `args`, and then those that set the terminals' font.
fn font_args(mut args: Vec<Arg>) -> Vec<Arg> {
    args.push(text("font", "Font, or empty for the desktop's monospace one", "").under("Font"));
    args.push(number("size", "Size, in points, or 0 for the font's own", (0.0, 48.0), 0.0));
    args
}

/// What the built-in schemes are called, as Preferences lists them.
fn scheme_labels() -> &'static [&'static str] {
    Box::leak(schemes::SCHEMES.iter().map(|scheme| scheme.label).collect::<Vec<_>>().into_boxed_slice())
}

/// The id of the built-in scheme called `label`.
fn scheme_id(label: &str) -> &'static str {
    schemes::SCHEMES.iter().find(|scheme| scheme.label == label).map_or("", |scheme| scheme.id)
}

/// A profile's settings with the terminals' font, scheme and cursor the
/// args give, and the rest as a new profile has them.
fn settings_of(args: &Args) -> Settings {
    let mut settings = Settings {
        terminal_font: args.get("font").trim().to_string(),
        terminal_scheme: scheme_id(args.get("scheme")).to_string(),
        terminal_cursor: labeled(args.get("cursor")),
        ..Settings::default()
    };
    let size = args.number("size");
    if size > 0.0 {
        let mut font = gtk::pango::FontDescription::from_string(&settings.terminal_font());
        font.set_size((size * f64::from(gtk::pango::SCALE)) as i32);
        settings.terminal_font = font.to_string();
    }
    settings
}

/// `row` in a list as Preferences shows its rows.
fn boxed(row: &impl IsA<gtk::Widget>) -> gtk::ListBox {
    let list = gtk::ListBox::builder().selection_mode(gtk::SelectionMode::None).css_classes(["boxed-list"]).build();
    list.append(row);
    list
}

/// The preview of the scheme `id` in the font of `settings`.
fn scheme_preview(id: &str, settings: &Settings) -> gtk::ListBox {
    let (preview, row) = crate::dialogs::Preview::new(&settings.terminal_font());
    preview.show(&schemes::variant(id, &[], true), &schemes::variant(id, &[], false));
    boxed(&row)
}

fn preview(args: &Args) -> gtk::Widget {
    scheme_preview(scheme_id(args.get("scheme")), &settings_of(args)).upcast()
}

fn every_preview(args: &Args) -> gtk::Widget {
    let settings = settings_of(args);
    let rows = column();
    for scheme in schemes::SCHEMES {
        rows.append(&named(scheme.label, &scheme_preview(scheme.id, &settings)));
    }
    rows.upcast()
}

const OUTPUTS: &[&str] = &["A build that failed", "A prompt", "Every color"];

/// The prompt the canned output has, as vte.sh's might be colored.
const PROMPT: &str = "\x1b[32muser@host\x1b[0m:\x1b[34m~/src/insulr\x1b[0m \x1b[35m(main)\x1b[0m$ ";

/// What a pane showing `output` is called, and what's fed to its terminal.
fn canned(output: &str) -> (&'static str, String) {
    match output {
        "A prompt" => (
            "zsh",
            format!(
                "{PROMPT}ls\r\n\
                 \x1b[1;34mcrates\x1b[0m  \x1b[1;34mdocs\x1b[0m  \x1b[32mbuild.sh\x1b[0m  Cargo.lock  Cargo.toml  \
                 \x1b[36mlatest\x1b[0m  README.md\r\n\
                 {PROMPT}git status --short\r\n\
                 \x1b[32mM\x1b[0m  crates/insulr-gtk/src/terminal.rs\r\n\
                 \x1b[31m M\x1b[0m crates/insulr-gtk/src/window.rs\r\n\
                 \x1b[31m??\x1b[0m notes.md\r\n\
                 {PROMPT}"
            ),
        ),
        "Every color" => {
            let mut fed = format!("{PROMPT}colors\r\n");
            for (from, to) in [(40, 47), (100, 107)] {
                for code in from..=to {
                    fed.push_str(&format!("\x1b[{code}m    \x1b[0m "));
                }
                fed.push_str("\r\n");
            }
            for (from, to) in [(30, 37), (90, 97)] {
                for code in from..=to {
                    fed.push_str(&format!("\x1b[{code}mText \x1b[0m"));
                }
                fed.push_str("\r\n");
            }
            fed.push_str(
                "\x1b[1mBold\x1b[0m \x1b[2mDim\x1b[0m \x1b[3mItalic\x1b[0m \x1b[4mUnderlined\x1b[0m \
                 \x1b[7mReversed\x1b[0m \x1b[9mStruck\x1b[0m\r\n",
            );
            fed.push_str(PROMPT);
            ("colors", fed)
        }
        _ => (
            "cargo build",
            format!(
                "{PROMPT}cargo build\r\n\
                 \x1b[1;32m   Compiling\x1b[0m insulr-core v0.1.0\r\n\
                 \x1b[1;32m   Compiling\x1b[0m insulr-gtk v0.1.0\r\n\
                 \x1b[1;33mwarning\x1b[0m\x1b[1m: unused variable: `tab`\x1b[0m\r\n\
                 \x1b[1;31merror[E0425]\x1b[0m\x1b[1m: cannot find value `pane` in this scope\x1b[0m\r\n\
                 \x1b[1;34m  --> \x1b[0msrc/window.rs:42:9\r\n\
                 \x1b[1;34m   |\x1b[0m\r\n\
                 \x1b[1;34m42 |\x1b[0m     pane.show();\r\n\
                 \x1b[1;34m   |\x1b[0m     \x1b[1;31m^^^^ not found in this scope\x1b[0m\r\n\
                 \r\n\
                 \x1b[1;31merror\x1b[0m\x1b[1m: could not compile `insulr-gtk` due to 1 previous error\x1b[0m\r\n\
                 {PROMPT}"
            ),
        ),
    }
}

fn terminal_pane(args: &Args) -> gtk::Widget {
    let term = vte::Terminal::builder().hexpand(true).vexpand(true).build();
    term.set_focusable(false);
    let scrolled = gtk::ScrolledWindow::builder()
        .child(&term)
        .hscrollbar_policy(gtk::PolicyType::Never)
        .hexpand(true)
        .vexpand(true)
        .build();
    let backdrop = gtk::Overlay::builder()
        .child(&scrolled)
        .hexpand(true)
        .vexpand(true)
        .overflow(gtk::Overflow::Hidden)
        .css_classes(["terminal-backdrop"])
        .build();
    let host: panes::Host = Rc::new(|_, _| {});
    let leaf = panes::new_leaf(panes::Kind::Terminal, &backdrop, &host);
    acting(&leaf, "term", &["read-only", "log-output", "take-size"]);
    terminal::furnish(&leaf);
    leaf.add_css_class(terminal::HAS_TERMINAL);
    leaf.set_hexpand(false);
    leaf.set_vexpand(false);
    leaf.set_size_request(720, 320);
    let changes = ["output", "focused", "scheme", "cursor", "font", "size", "dark"];
    updating(&leaf, args, &changes, move |leaf, args| {
        // As a profile's terminals are dressed again when its preferences
        // change.
        terminal::dress(&term, &settings_of(args), args.on("dark"));
        let (title, fed) = canned(args.get("output"));
        term.reset(true, true);
        term.feed(fed.as_bytes());
        name_pane(leaf, title, "~/src/insulr");
        set_class(leaf, "active", args.on("focused"));
    });
    leaf.upcast()
}
