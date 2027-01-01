//! Tests that a pane or a dialog that closes takes everything of it with it.
//! What a closure of its own holds on to would stay for as long as Insulr
//! runs, and add up over a day of opening and closing them.

use std::cell::RefCell;
use std::path::Path;
use std::process::Command;
use std::rc::{Rc, Weak};
use std::time::{Duration, Instant};

use adw::prelude::*;
use gtk::{gio, glib};
use insulr_core::connections::{self, Connection, File};

use crate::browser_profiles::Sessions;
use crate::panes::Kind;
use crate::profiles::Profile;
use crate::settings::Settings;
use crate::window::App;
use crate::{app, browser, connection, dialogs, look, panes, terminal, viewer};

/// Runs what's due for `least`, and then until `done`, or `most` has gone.
pub fn run_until(least: Duration, most: Duration, done: impl Fn() -> bool) {
    let (context, start) = (glib::MainContext::default(), Instant::now());
    while start.elapsed() < least || (start.elapsed() < most && !done()) {
        if !context.iteration(false) {
            std::thread::sleep(Duration::from_millis(2));
        }
    }
}

/// `widget` and every widget in it, each with what it is, for saying which
/// stayed.
fn all_of(widget: &gtk::Widget) -> Vec<(String, glib::WeakRef<glib::Object>)> {
    let classes = widget.css_classes().join(".");
    let mut all = vec![(format!("{} {classes}", widget.type_()), widget.clone().upcast::<glib::Object>().downgrade())];
    let children = std::iter::successors(widget.first_child(), |child| child.next_sibling());
    all.extend(children.flat_map(|child| all_of(&child)));
    all
}

/// The sections of the menus the buttons in `widget` have been given, which
/// GTK 4.24 never lets go of, each with its button's tooltip. A menu that's
/// only given as it opens isn't among them. A split button has no way to do
/// that, so what it's for empties its sections.
fn sections_of(widget: &gtk::Widget) -> Vec<(String, glib::WeakRef<glib::Object>)> {
    let mut all = Vec::new();
    if let Some((button, menu)) = widget.downcast_ref::<gtk::MenuButton>().and_then(|b| Some((b, b.menu_model()?))) {
        let what = format!("a section of the menu of {}", button.tooltip_text().unwrap_or_default());
        let sections = (0..menu.n_items()).filter_map(|i| menu.item_link(i, "section"));
        all.extend(sections.map(|section| (what.clone(), section.upcast::<glib::Object>().downgrade())));
    }
    let children = std::iter::successors(widget.first_child(), |child| child.next_sibling());
    all.extend(children.flat_map(|child| sections_of(&child)));
    all
}

/// Whether `part` of what has closed is still there, and isn't an empty
/// section (see `sections_of`).
fn is_left(part: &glib::WeakRef<glib::Object>) -> bool {
    part.upgrade().is_some_and(|part| part.downcast_ref::<gio::MenuModel>().is_none_or(|menu| menu.n_items() > 0))
}

/// What of the pane, or the page of a dialog, that `new` makes is still
/// there once it has closed.
fn left_of(new: impl FnOnce() -> gtk::Widget) -> Vec<String> {
    let made = new();
    run_until(Duration::from_millis(500), Duration::ZERO, || true);
    let mut all = all_of(&made);
    assert!(all.len() > 20, "it has something in it");
    all.extend(sections_of(&made));
    drop(made);
    run_until(Duration::ZERO, Duration::from_secs(5), || !all.iter().any(|(_, part)| is_left(part)));
    all.into_iter().filter(|(_, part)| is_left(part)).map(|(what, _)| what).collect()
}

/// Set for the process that opens and closes them.
const HERE: &str = "INSULR_CLOSED_TEST";

/// Runs `part` of the test `name`, with its modules, in a process of its
/// own, which is the test run again. GTK stays with the thread that started
/// it, and WebKit aborts as a process ends when that wasn't its main one, as
/// in a test, so the process ends without cleaning up.
pub fn alone(name: &str, part: fn()) {
    if std::env::var_os(HERE).is_some() {
        part();
        // SAFETY: nothing is left to do here.
        unsafe { libc::_exit(0) };
    }
    let dir = std::env::temp_dir().join(format!("insulr-{}-{}", name.replace("::", "-"), std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let mut again = Command::new(std::env::current_exe().unwrap());
    again.args(["--exact", name, "--nocapture"]).env(HERE, "1");
    for place in ["XDG_CONFIG_HOME", "XDG_DATA_HOME", "XDG_STATE_HOME", "XDG_CACHE_HOME"] {
        again.env(place, &dir);
    }
    let ended = again.output().unwrap();
    std::fs::remove_dir_all(&dir).unwrap();
    let said = String::from_utf8_lossy(&ended.stderr);
    assert!(ended.status.success(), "{}\n{said}", ended.status);
    eprint!("{said}");
}

/// Starts GTK as Insulr's storybook has it, apart from insulrd, where
/// `INSULR_TEST_DISPLAY` is set, as in CI. Without it the test is skipped,
/// as its windows would open on the desktop of whoever runs it.
pub fn started() -> bool {
    if std::env::var_os("INSULR_TEST_DISPLAY").is_none() {
        eprintln!("skipped, as INSULR_TEST_DISPLAY isn't set");
        return false;
    }
    if let Err(e) = adw::init() {
        panic!("no display: {e}");
    }
    // IBus's module for GTK keeps the text of every entry, closed or not.
    if let Some(gtk) = gtk::Settings::default() {
        gtk.set_gtk_im_module(Some("gtk-im-context-simple"));
    }
    crate::window::storybook::pretend();
    true
}

#[test]
fn a_closed_pane_leaves_nothing_behind() {
    alone("closed::a_closed_pane_leaves_nothing_behind", || {
        if started() {
            open_and_close_panes();
        }
    });
}

#[test]
fn a_closed_dialog_leaves_nothing_behind() {
    alone("closed::a_closed_dialog_leaves_nothing_behind", || {
        if started() {
            open_and_close_dialogs();
        }
    });
}

fn open_and_close_panes() {
    // VTE starts the program itself, without insulrd.
    let settings = Rc::new(RefCell::new(Settings { keep_panes: false, ..Settings::default() }));
    let private = ("test".to_string(), "private".to_string());
    settings.borrow_mut().workspace_browser_profiles.extend([private]);
    let host: panes::Host = Rc::new(|_, _| {});
    let toast: Rc<dyn Fn(&str)> = Rc::new(|_| {});

    let terminal = terminal::Env {
        view: "test".into(),
        workspace: None,
        host: host.clone(),
        shared: terminal::Shared::new(settings.clone()),
        status: Rc::default(),
        on_output: Rc::new(|_| {}),
        is_marked: Rc::new(|_| false),
        view_file: Rc::new(|_, _| {}),
        open_url: Rc::new(|_, _| {}),
        open_line: Rc::new(|_, _, _| {}),
        toast: toast.clone(),
    };
    let program = |words: &[&str]| terminal::Program {
        kind: Kind::Editor,
        label: "test".into(),
        words: words.iter().map(|word| word.to_string()).collect(),
        hold: true,
        launch: None,
        file: None,
        reconnects: None,
        pane_type: None,
    };
    let none = Vec::<String>::new();
    assert_eq!(left_of(|| terminal::new_program(&terminal, program(&["sleep", "60"]), None)), none, "while it runs");
    assert_eq!(left_of(|| terminal::new_program(&terminal, program(&["true"]), None)), none, "once it has ended");

    let viewer = viewer::Env {
        workspace: None,
        host: host.clone(),
        status: Rc::default(),
        settings: settings.clone(),
        open_url: Rc::new(|_| {}),
        toast: toast.clone(),
        open_custom: Rc::new(|_, _, _| false),
    };
    let file = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../README.md");
    assert_eq!(left_of(|| viewer::new(&viewer, None, None)), none, "a viewer's launcher");
    assert_eq!(left_of(|| viewer::new(&viewer, None, Some(&file))), none, "a viewer");

    let browser = browser::Env {
        workspace: "test".into(),
        sessions: Rc::new(Sessions::new("test")),
        settings: settings.clone(),
        listeners: Rc::default(),
        host: host.clone(),
        toast: toast.clone(),
        open_pane: Rc::new(|_, _, _, _, _| {}),
    };
    assert_eq!(left_of(|| browser::new(&browser, Some("about:blank"))), none, "a browser");

    let app = app::Env {
        workspace: None,
        profile: "test".into(),
        host: host.clone(),
        status: Rc::default(),
        settings,
        open: Rc::new(|_, _, _| {}),
        on_output: Rc::new(|_| {}),
        toast: toast.clone(),
    };
    assert_eq!(left_of(|| app::new(&app, Kind::App, None, None)), none, "an application pane's launcher");

    // Its list has a connection to show, and no source, as those run what's
    // installed here, such as docker and kubectl.
    let mut connections = File::default();
    for source in connections::built_in() {
        connections.enable_source(&source.builtin, false).unwrap();
    }
    let saved = Connection { name: "test".into(), command: "true".into(), ..Connection::default() };
    connections.connections.push(saved);
    connections.save("test").unwrap();
    let connection = connection::Env {
        workspace: None,
        profile: "test".into(),
        host,
        terminal,
        app,
        open: Rc::new(|_, _, _| {}),
        open_many: Rc::new(|_, _, _, _| {}),
        open_programs: Rc::new(|_, _| {}),
        toast,
    };
    assert_eq!(left_of(|| connection::new(&connection, None, None, false)), none, "a connection pane's list");

    let widget = gtk::Box::default();
    let target = adw::CallbackAnimationTarget::new(|_| {});
    let animation = look::animation(&widget, 0.0, 1.0, 100, &target).downgrade();
    assert!(animation.upgrade().is_none(), "an animation");
}

fn open_and_close_dialogs() {
    // The parts of Preferences and of a tab's menu whose rows and buttons
    // change with one another.
    let (app, none) = (Weak::new(), Vec::<String>::new());
    assert_eq!(left_of(|| dialogs::shortcuts_page(&app).0.upcast()), none, "Preferences' Shortcuts page");
    assert_eq!(left_of(|| dialogs::prefix_page(&app).0.upcast()), none, "Preferences' Prefix page");
    assert_eq!(left_of(|| App::arrange_menu(&app)), none, "a tab's Arrange menu");
    let profile = Profile::load(insulr_core::DEFAULT_PROFILE);
    let animations = || {
        let group = adw::PreferencesGroup::new();
        group.add(&dialogs::animations_row(&app, &profile, Rc::new(|_| {})));
        group.upcast()
    };
    assert_eq!(left_of(animations), none, "the row for animations, which follows the desktop");
    // Never shown, as this can run on a desktop in use.
    let window = adw::Window::new();
    let ask = || {
        let dialog = adw::AlertDialog::new(Some("test"), None);
        dialog.add_response("close", "Close");
        dialogs::choose(&dialog, Some(&window), |_| {});
        dialog
    };
    let asked = ask().downgrade();
    run_until(Duration::from_millis(500), Duration::ZERO, || true);
    asked.upgrade().expect("it's up").close();
    run_until(Duration::ZERO, Duration::from_secs(5), || asked.upgrade().is_none());
    assert!(asked.upgrade().is_none(), "a dialog that has been answered");
}
