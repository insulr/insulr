//! Insulr: a tiling workstation of workspaces, each with its own folder, environment and browser profile.

mod a11y;
mod agents;
mod ambient;
mod answers;
mod app;
mod backdrop;
mod branch;
mod browser;
mod browser_agents;
mod browser_profiles;
mod centered;
mod cheatsheet;
mod cli;
#[cfg(test)]
mod closed;
mod connection;
mod copymode;
mod cue;
mod daemon;
mod data;
mod debug_info;
mod details;
mod dialogs;
mod dock;
mod dropped;
mod editing;
mod editor;
mod environment;
mod events;
mod expo;
mod far;
mod finder;
mod ghostty_bus;
mod glide;
mod history;
mod hosts;
mod hotkey;
mod i18n;
mod launch;
mod layouts;
mod longer;
mod look;
mod notices;
mod notify;
mod opener;
mod page_find;
mod palette;
mod panes;
mod paste;
mod picker;
mod piped;
mod profiles;
mod programs;
mod queue;
mod reconnecting;
mod room;
mod schemes;
mod screen;
mod search_provider;
mod settings;
mod shortcuts;
mod sketch;
mod spring;
mod strip;
mod switcher;
mod tablist;
mod tabrow;
mod tabtitle;
mod tabtree;
mod terminal;
mod tint;
mod tour;
mod transition;
mod tray;
mod treemap;
mod triggers;
mod tunnel;
mod typing;
mod usage;
mod viewer;
mod window;

use adw::prelude::*;
use gtk::glib;

/// GApplication is single-instance per id, so a debug build gets its own id
/// and `cargo run` opens a new window even while the installed app is open.
const APP_ID: &str = cli::APP_ID;

fn main() -> glib::ExitCode {
    // Warnings from the application panes' compositor; INSULR_LOG as for
    // the daemon.
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_env("INSULR_LOG")
                .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new(insulr_compositor::LOG_FILTER)),
        )
        .with_writer(std::io::stderr)
        .init();
    // Insulr carries on after a panic that's caught, as one answering a
    // Wayland client is, and tells of it then. At any other it closes, and
    // the next Insulr tells of it.
    insulr_core::crash::install("insulr-app", |_| {
        glib::idle_add_once(window::tell_of_panics);
    });
    // `insulr open app --here` runs its program where it is, and `--env` prints
    // what makes one show in a pane: neither is for the Insulr that's
    // running to do.
    let args: Vec<String> = std::env::args().skip(1).collect();
    if let Ok(cli::Asked::App(asked)) = cli::Asked::from_args(&args)
        && (asked.here || asked.env)
    {
        // In the Insulr the pane it's run in is in, a debug build's too.
        return ambient::here(&cli::asked_app(), asked);
    }
    // SAFETY: no other thread has started yet.
    unsafe { terminal::forget_outer_terminal() };
    far::init();
    // What a bug report needs, from this build, when no Insulr is open to
    // say it.
    if let Ok(cli::Asked::DebugInfo { json }) = cli::Asked::from_args(&args) {
        let lines = debug_info::gather(&settings::WindowSettings::load().profile);
        let stdout = insulr_core::printed::Stdout::here();
        insulr_core::printed::out(&if json { debug_info::json(&lines, stdout) } else { debug_info::text(&lines) });
        return glib::ExitCode::SUCCESS;
    }
    insulr_core::child::raise_file_limit(insulr_core::child::FILES);
    if let Err(e) = insulr_core::paths::close_own_dirs() {
        eprintln!("insulr: {e:#}");
    }
    i18n::init();
    // A tool for working on Insulr's widgets (see `window::storybook`).
    if args.first().is_some_and(|arg| arg == "--storybook") {
        return window::storybook::run(&args[1..]);
    }
    // What else `insulr` asks comes through insulrd (see `answers`).
    if !(args.is_empty() || args == [cli::NO_WINDOW]) {
        eprintln!("insulr-app takes no arguments: run insulr, and insulr --help for what it does");
        return glib::ExitCode::FAILURE;
    }
    // One that shows a host is apart from this machine's (see
    // `far::app_id`).
    let id = far::app_id();
    // GTK, which the application starts otherwise, says only that it failed
    // to open the display. One that's open already needs none here to be
    // brought forward.
    if !is_open(&id) && gtk::init().is_err() {
        eprintln!("insulr-app: {}", no_display(|var| std::env::var(var).ok()));
        return glib::ExitCode::FAILURE;
    }
    // What a screen reader calls it.
    glib::set_application_name(&far::app_name());
    let app = adw::Application::builder().application_id(id).flags(gio::ApplicationFlags::HANDLES_COMMAND_LINE).build();
    app.connect_startup(|app| {
        let display = gtk::gdk::Display::default().expect("no display");
        settle_text_resolution(&display);
        settings::follow_desktop_animations(&display);
        terminal::install_termprops();
        // The desktop's search and its panel's tray find this machine's
        // Insulr, not one that shows a host.
        if far::shown().is_none() {
            search_provider::register(app);
        }
        // What workspace terminals open pages and edit files with.
        if let Err(e) = opener::install() {
            eprintln!("insulr: couldn't write the scripts in {}: {e}", opener::dir().display());
        }
        // Where the programs terminals start find Insulr.
        ambient::listen(app);
        // What `insulr` asks, which may come before any window.
        answers::listen(app);
        // Each program an application pane starts has a scope of its own.
        insulr_compositor::start_in_scopes(app::scope_of);
        // Clicking a pane's notification goes to the pane.
        notify::install(app, window::show_pane_by_id);
        load_style();
        a11y::follow_focus();
        window::follow_insulrd();
        // Insulr's icon in the panel's tray, where there's one, and the
        // desktop's key to show or hide it.
        if far::shown().is_none() {
            window::tray::follow();
            window::hotkey::start();
        }
    });
    // Launching it again brings the window used last forward; New Window
    // opens another, which shares this one's daemon connection.
    app.connect_activate(|app| match app.active_window() {
        Some(window) => window.present(),
        None => window::App::start(app, true),
    });
    // Opening Insulr, by itself or again. With `--no-window`, `insulr` has
    // started it to ask it through insulrd for what to open, so it waits
    // for that rather than opening a window, and an Insulr that's open
    // already has nothing to do.
    app.connect_command_line(|app, line| {
        let no_window = line.arguments().get(1).is_some_and(|arg| arg.to_str() == Some(cli::NO_WINDOW));
        match no_window {
            false => app.activate(),
            true if !line.is_remote() && app.windows().is_empty() => answers::wait_to_be_asked(app),
            true => {}
        }
        glib::ExitCode::SUCCESS
    });
    let code = app.run();
    // Its panes said they closed as its windows went.
    events::flush(std::time::Duration::from_millis(500));
    // What it said, and when it closed, for the next Insulr.
    history::save_now();
    typing::stop();
    code
}

/// Whether an Insulr with application id `id` is open on this session bus.
fn is_open(id: &str) -> bool {
    const BUS: &str = "org.freedesktop.DBus";
    let asked = gio::bus_get_sync(gio::BusType::Session, None::<&gio::Cancellable>).and_then(|bus| {
        let name = (id,).to_variant();
        let flags = gio::DBusCallFlags::NONE;
        bus.call_sync(
            Some(BUS),
            "/org/freedesktop/DBus",
            BUS,
            "NameHasOwner",
            Some(&name),
            None,
            flags,
            1000,
            None::<&gio::Cancellable>,
        )
    });
    asked.is_ok_and(|reply| reply.get::<(bool,)>() == Some((true,)))
}

/// What says there's no display to open on, with `var` giving the
/// environment's variables.
fn no_display(var: impl Fn(&str) -> Option<String>) -> String {
    let named: Vec<String> = ["WAYLAND_DISPLAY", "DISPLAY"]
        .into_iter()
        .filter_map(|name| var(name).filter(|value| !value.is_empty()).map(|value| format!("{name}={value}")))
        .collect();
    let why = match named.as_slice() {
        [] => "neither WAYLAND_DISPLAY nor DISPLAY is set".to_string(),
        named => format!("couldn't open {}", named.join(" or ")),
    };
    format!("there's no display to open Insulr on: {why}")
}

/// Sets the text resolution to the 96 dpi GTK draws at while the desktop
/// gives none, as one without a settings portal does. WebKit reads the
/// setting too. At -1 it goes by the size in millimeters the monitor
/// reports instead, which a virtual one gives as 0, and its pages are blank,
/// as they are at the 0 of a portal that has no text scale. A resolution the
/// desktop gives, now or later, is left as it is.
fn settle_text_resolution(display: &gtk::gdk::Display) {
    const RESOLUTION: &str = "gtk-xft-dpi";
    let settings = gtk::Settings::for_display(display);
    let settle = |settings: &gtk::Settings| {
        if settings.gtk_xft_dpi() <= 0 {
            settings.set_gtk_xft_dpi(96 * 1024);
        }
    };
    settle(&settings);
    // Before WebKit follows the setting, so it never sees one that isn't
    // settled.
    settings.connect_gtk_xft_dpi_notify(settle);
    // GTK keeps to a setting the program made, so it's undone for GTK to
    // take up the desktop's.
    display.connect_setting_changed(move |_, name| {
        if name == RESOLUTION {
            settings.reset_property(RESOLUTION);
        }
    });
}

/// Gives the display Insulr's style: style.css, and the colors it makes.
pub(crate) fn load_style() -> gtk::CssProvider {
    let display = gtk::gdk::Display::default().expect("no display");
    let css = gtk::CssProvider::new();
    css.load_from_string(&style(include_str!("style.css")));
    gtk::style_context_add_provider_for_display(&display, &css, gtk::STYLE_PROVIDER_PRIORITY_APPLICATION);
    let strengths = gtk::CssProvider::new();
    gtk::style_context_add_provider_for_display(&display, &strengths, gtk::STYLE_PROVIDER_PRIORITY_APPLICATION);
    let manager = adw::StyleManager::default();
    let load = move |manager: &adw::StyleManager| {
        strengths.load_from_string(&strengths_css(manager.is_dark(), manager.is_high_contrast()));
    };
    load(&manager);
    manager.connect_dark_notify(load.clone());
    manager.connect_high_contrast_notify(load);
    css
}

/// How strong what stands back from the text is, for style.css and
/// libadwaita's own dimmed labels: the least that can be read, by the 4.5:1
/// that WCAG asks of text and the 3:1 of marks and of the focus. Dark text
/// needs more of its color on light grounds than white on dark ones, where
/// libadwaita dims both alike, and either needs more on a picked row and
/// other colored grounds (`--dim-on-color`). In dark there's room for what's
/// fainter still (`--faint-opacity`), as a pane's directory is while it's
/// without the focus. With high contrast on, they are as strong as
/// libadwaita has its own, and so are the edges of cards and bars.
fn strengths_css(dark: bool, high_contrast: bool) -> String {
    let (dim, faint, on_color, mark, edge) = match (high_contrast, dark) {
        (true, _) => (90, 90, 90, 90, 50),
        (_, true) => (60, 54, 75, 50, 13),
        (_, false) => (72, 72, 78, 58, 13),
    };
    // A workspace's color as an icon and as initials, by its lightness: in the
    // sidebar, whatever its tint, and on the row that's picked.
    let ([icon, picked_icon], [initials, picked_initials]) = if dark {
        (["max(l, 0.68)", "max(l, 0.82)"], ["max(l, 0.87)", "max(l, 0.97)"])
    } else {
        (["min(l, 0.54)", "min(l, 0.5)"], ["min(l, 0.45)", "min(l, 0.4)"])
    };
    // An agent's state as a mark and as what it said, and the plate of the
    // mark for one that waits for you, which has a dark glyph in light too.
    let (state, plate) = if dark { ("max(l, 0.87)", "max(l, 0.8)") } else { ("min(l, 0.46)", "l") };
    // The bars' fill is under their figures.
    let fill = match (high_contrast, dark) {
        (true, _) => 36,
        (_, true) => 45,
        (_, false) => 55,
    };
    let ring = if dark { 60 } else { 75 };
    let rest = match high_contrast {
        // libadwaita has a ring of its own then, and bars whose empty part is
        // too light for their figures in dark.
        true => "levelbar.usage-bar > trough > block.empty { background-color: color-mix(in srgb, currentColor 20%, transparent); }\n"
            .into(),
        false => format!(
            ":focus:focus-visible {{ outline-color: color-mix(in srgb, var(--accent-color) {ring}%, transparent); }}\n"
        ),
    };
    format!(
        ":root {{ --dim-opacity: {dim}%; --faint-opacity: {faint}%; --dim-on-color: {on_color}%; \
         --mark-opacity: {mark}%; --edge-opacity: {edge}%; --icon-color-oklab: {icon} a b; \
         --initials-color-oklab: {initials} a b; --state-color-oklab: {state} a b; --state-plate-oklab: {plate} a b; \
         --usage-fill-opacity: {fill}%; }}\n\
         row:selected {{ --icon-color-oklab: {picked_icon} a b; --initials-color-oklab: {picked_initials} a b; }}\n{rest}"
    )
}

/// Insulr's style with `css` as its style.css, and the colors it makes.
pub(crate) fn style(css: &str) -> String {
    format!("{css}{}{}{}", browser_profiles::container_css(), profiles::swatch_css(), profiles::color_css())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_stands_back_is_stronger_in_light_and_with_high_contrast() {
        assert!(strengths_css(false, false).contains("--dim-opacity: 72%"));
        assert!(strengths_css(true, false).contains("--dim-opacity: 60%"));
        for dark in [false, true] {
            let css = strengths_css(dark, true);
            assert!(css.contains("--dim-opacity: 90%") && !css.contains("outline-color"), "{css}");
        }
    }

    #[test]
    fn no_display_says_what_was_tried() {
        let none = "there's no display to open Insulr on: ";
        assert_eq!(no_display(|_| None), format!("{none}neither WAYLAND_DISPLAY nor DISPLAY is set"));
        let x11 = |var: &str| Some(if var == "DISPLAY" { ":7" } else { "" }.to_string());
        assert_eq!(no_display(x11), format!("{none}couldn't open DISPLAY=:7"));
        let both = |var: &str| Some(if var == "DISPLAY" { ":7" } else { "wayland-9" }.to_string());
        assert_eq!(no_display(both), format!("{none}couldn't open WAYLAND_DISPLAY=wayland-9 or DISPLAY=:7"));
    }
}
