//! The storybook's window (see `storybook`): the list of components and
//! their stories, the stage with its toolbar over it, and the panel beside
//! it of the story's controls, what it did and what GTK said.

use std::collections::HashSet;

use serde::{Deserialize, Serialize};

use super::zoom::Zoom;
use super::*;

use crate::data::Key;

/// What the stage shows: a component's page of all its stories, or one
/// of them.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub(super) enum Shown {
    Docs(usize),
    Story(usize, usize),
}

impl Shown {
    fn component(self) -> usize {
        match self {
            Shown::Docs(c) | Shown::Story(c, _) => c,
        }
    }
}

/// The name of the list's row for `shown`.
fn row_name(shown: Shown) -> String {
    match shown {
        Shown::Docs(c) => format!("c{c}"),
        Shown::Story(c, s) => format!("s{c}.{s}"),
    }
}

fn shown_of(name: &str) -> Option<Shown> {
    if let Some(c) = name.strip_prefix('c') {
        return c.parse().ok().map(Shown::Docs);
    }
    let (c, s) = name.strip_prefix('s')?.split_once('.')?;
    Some(Shown::Story(c.parse().ok()?, s.parse().ok()?))
}

/// What `id` names: a component, as `tab-row`, or one of its stories, as
/// `tab-row/needs-you`.
pub(super) fn find(components: &[Component], id: &str) -> Option<Shown> {
    let (component, story) = match id.split_once('/') {
        Some((c, s)) => (c, Some(s)),
        None => (id, None),
    };
    let c = components.iter().position(|c| c.id() == component)?;
    match story {
        None => Some(Shown::Docs(c)),
        Some(story) => components[c].stories.iter().position(|s| slug(s.name) == story).map(|s| Shown::Story(c, s)),
    }
}

/// How bad what the Log panel lists is.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum Said {
    Note,
    Warning,
    Error,
}

/// What puts what was said in the Log panel.
type Logger = Rc<dyn Fn(Said, String)>;

thread_local! {
    /// What's told what GTK and the storybook said: the Log panel, once
    /// it's open, and what was said before it was.
    static LOGGED: RefCell<Option<Logger>> = const { RefCell::new(None) };
    static UNLOGGED: RefCell<Vec<(Said, String)>> = const { RefCell::new(Vec::new()) };
    /// Insulr's style, and what follows style.css in the checkout.
    static STYLE: RefCell<Option<(gtk::CssProvider, Option<gio::FileMonitor>)>> = const { RefCell::new(None) };
}

/// Puts `said` in the Log panel.
pub(super) fn log(how: Said, said: impl Into<String>) {
    let said = said.into();
    match LOGGED.with_borrow(|logged| logged.clone()) {
        Some(log) => log(how, said),
        None => UNLOGGED.with_borrow_mut(|unlogged| unlogged.push((how, said))),
    }
}

/// What GTK says whatever a story does, which says nothing about one: a
/// locale the C library lacks, and on X11 before GTK 4.25, a frame that a
/// window and its tooltip both drew, which each says it has submitted.
const NOISE: &[&str] =
    &["gdk_frame_timings_submitted() called on submitted frame", "Locale not supported by C library"];

/// Has what GLib and GTK warn of go to the Log panel too.
pub(super) fn follow_warnings() {
    let (sender, receiver) = async_channel::unbounded::<(Said, String)>();
    glib::log_set_writer_func(move |level, fields| {
        let how = match level {
            glib::LogLevel::Error | glib::LogLevel::Critical => Some(Said::Error),
            glib::LogLevel::Warning => Some(Said::Warning),
            _ => None,
        };
        if let Some(how) = how {
            let field = |key: &str| fields.iter().find(|f| f.key() == key).and_then(|f| f.value_str());
            let message = field("MESSAGE").unwrap_or_default();
            if NOISE.iter().any(|noise| message.starts_with(noise)) {
                return glib::log_writer_default(level, fields);
            }
            let said = match field("GLIB_DOMAIN") {
                Some(domain) => format!("{domain}: {message}"),
                None => message.to_string(),
            };
            let _ = sender.try_send((how, said));
        }
        glib::log_writer_default(level, fields)
    });
    glib::spawn_future_local(async move {
        while let Ok((how, said)) = receiver.recv().await {
            log(how, said);
        }
    });
}

/// Where style.css is in the checkout this was built from, while it's
/// there.
fn style_file() -> Option<PathBuf> {
    let file = PathBuf::from(concat!(env!("CARGO_MANIFEST_DIR"), "/src/style.css"));
    file.exists().then_some(file)
}

/// Gives the display Insulr's style and the storybook's own, and follows
/// style.css in the checkout, so that a change to it shows at once.
pub(super) fn load_style() {
    let provider = crate::load_style();
    provider.connect_parsing_error(|_, section, error| {
        let line = section.start_location().lines() + 1;
        log(Said::Error, format!("style.css:{line}: {error}"));
    });
    let monitor = style_file().and_then(|file| {
        let monitor =
            gio::File::for_path(&file).monitor_file(gio::FileMonitorFlags::NONE, gio::Cancellable::NONE).ok()?;
        let pending = Rc::new(Cell::new(false));
        monitor.connect_changed(move |_, _, _, event| {
            if !matches!(event, gio::FileMonitorEvent::ChangesDoneHint | gio::FileMonitorEvent::Created) {
                return;
            }
            // An editor that writes a file in steps has it read once.
            if pending.replace(true) {
                return;
            }
            let pending = pending.clone();
            let file = file.clone();
            glib::timeout_add_local_once(std::time::Duration::from_millis(100), move || {
                pending.set(false);
                reload_style(&file);
            });
        });
        Some(monitor)
    });
    STYLE.with_borrow_mut(|style| *style = Some((provider, monitor)));
    let css = gtk::CssProvider::new();
    css.load_from_string(STAGE_CSS);
    if let Some(display) = gdk::Display::default() {
        gtk::style_context_add_provider_for_display(&display, &css, gtk::STYLE_PROVIDER_PRIORITY_APPLICATION + 1);
    }
}

fn reload_style(file: &Path) {
    let Ok(text) = std::fs::read_to_string(file) else { return };
    STYLE.with_borrow(|style| {
        if let Some((provider, _)) = style {
            provider.load_from_string(&crate::style(&text));
        }
    });
    log(Said::Note, "style.css changed, and shows as it is now");
}

/// The storybook's own look: the stage, what's on it, and its lists.
const STAGE_CSS: &str = "
.storybook-stage { padding: 32px; }
.storybook-stage.fills { padding: 0; }
.on-window { background-color: var(--window-bg-color); color: var(--window-fg-color); }
.on-sidebar { background-color: var(--sidebar-bg-color); color: var(--sidebar-fg-color); }
.on-terminal { background-color: #263238; color: #eceff1; }
.storybook-outlined * { outline: 1px solid alpha(var(--accent-color), 0.45); outline-offset: -1px; }
.storybook-measure { border: 1px solid var(--accent-color); background-color: alpha(var(--accent-bg-color), 0.15); }
.storybook-handle { min-width: 6px; margin-left: 4px; border-radius: 3px; background-color: alpha(currentColor, 0.12); }
.storybook-handle:hover { background-color: alpha(var(--accent-bg-color), 0.6); }
.storybook-list > row { padding: 5px 8px; min-height: 0; }
.storybook-list > row.story { padding-left: 34px; }
.storybook-list .expander { min-width: 16px; min-height: 16px; padding: 0; margin: 0 2px 0 -4px; }
.storybook-status { padding: 2px 12px; font-size: smaller; }
.storybook-testing { padding: 4px 6px 4px 12px; }
.storybook-feed .storybook-times { background: alpha(currentColor, 0.1); border-radius: 99px; padding: 0 6px; }
.storybook-docs { padding: 24px 32px 48px 32px; }
.storybook-card { padding: 0; }
.storybook-card > .head { padding: 6px 6px 6px 14px; }
.storybook-well { padding: 20px; border-bottom-left-radius: 12px; border-bottom-right-radius: 12px; }
.storybook-failed { padding: 16px; border-radius: 12px; background-color: alpha(var(--error-bg-color), 0.15); }
.storybook-panel { padding: 12px; }
row.changed { box-shadow: inset 3px 0 var(--accent-bg-color); }
.storybook-feed > row { padding: 6px 12px; }
";

/// What the storybook remembers between runs, in
/// `~/.local/state/insulr/storybook.json`.
#[derive(Default, Serialize, Deserialize)]
#[serde(default)]
struct Kept {
    /// The id of what the stage showed.
    shown: Option<String>,
    globals: HashMap<String, String>,
    /// The components open in the list, by id.
    open: Vec<String>,
    stories_hidden: bool,
    panel_hidden: bool,
    panel_page: Option<String>,
    list_width: Option<i32>,
    panel_width: Option<i32>,
}

impl Kept {
    fn file() -> PathBuf {
        paths::state_dir().join("storybook.json")
    }

    fn load() -> Kept {
        std::fs::read(Kept::file()).ok().and_then(|bytes| serde_json::from_slice(&bytes).ok()).unwrap_or_default()
    }

    fn save(&self) {
        let file = Kept::file();
        if let (Some(dir), Ok(json)) = (file.parent(), serde_json::to_vec_pretty(self)) {
            let _ = std::fs::create_dir_all(dir).and_then(|_| std::fs::write(&file, json));
        }
    }
}

/// How wide the window, the list and the panel start, and how narrow the
/// list and panel can be dragged.
const WIDTH: i32 = 1440;
const LIST_WIDTH: i32 = 260;
const PANEL_WIDTH: i32 = 360;
const NARROWEST: i32 = 180;

/// The class of the storybook's window, which the look's CSS is for.
const LOOK: &str = "storybook-look";

/// The globals that change only how a story is shown, not what it's
/// built from, so that it isn't built again for them.
pub(super) const SHOWING: &[&str] = &[
    "zoom",
    "width",
    "outline",
    "measure",
    "backdrop",
    "border",
    "border_gradient",
    "glow",
    "gaps",
    "corners",
    "border_motion",
    "fade",
    "desaturate",
    "dim",
    "terminal_padding",
    "edge_marks",
];

/// The globals that set how the whole window draws panes, which a story
/// may set too, but a component's page can't show one story's of.
const WINDOW_WIDE: &[&str] = &[
    "border",
    "border_gradient",
    "glow",
    "gaps",
    "corners",
    "border_motion",
    "fade",
    "desaturate",
    "dim",
    "terminal_padding",
    "edge_marks",
    "blocked_color",
    "error_color",
    "done_color",
];

/// The storybook, open.
pub(super) struct Book {
    pub(super) window: adw::ApplicationWindow,
    pub(super) components: Vec<Component>,
    pub(super) shown: Cell<Shown>,
    /// The args of the story shown, as its controls have them now.
    args: RefCell<Args>,
    pub(super) globals: RefCell<Args>,
    /// Whether it remembers what it shows for the next time.
    keeps: bool,
    list: gtk::ListBox,
    /// The components whose stories the list shows.
    open: RefCell<HashSet<usize>>,
    search: gtk::SearchEntry,
    stage: gtk::Box,
    /// What holds the story: the zoom, the frame in it, and the handle
    /// that sets the frame's width.
    holder: gtk::Box,
    zoom: Zoom,
    zoomed: gtk::Box,
    pub(super) frame: gtk::Box,
    overlay: gtk::Overlay,
    measured: gtk::Box,
    measuring: Cell<Option<gdk::Rectangle>>,
    controls: gtk::ScrolledWindow,
    /// The controls shown, each with its arg, and the button that sets
    /// them back.
    rows: RefCell<Vec<(Arg, gtk::Widget)>>,
    reset: RefCell<Option<gtk::Button>>,
    /// Under them, which of them change the story where it is.
    changes: RefCell<Option<gtk::Label>>,
    panel: adw::ViewStack,
    actions: gtk::ListBox,
    logged: gtk::ListBox,
    title: adw::WindowTitle,
    status: gtk::Label,
    size: gtk::Label,
    toasts: adw::ToastOverlay,
    css: gtk::CssProvider,
    zoom_label: gtk::Button,
    width_button: gtk::MenuButton,
    toggles: RefCell<Vec<(&'static str, gtk::ToggleButton)>>,
    backdrop: gtk::DropDown,
    sides: [gtk::ToggleButton; 2],
    panes: [gtk::Paned; 2],
    /// While the list or the toolbar is set to what's shown, which
    /// changes nothing.
    syncing: Cell<bool>,
    /// What went wrong as the story shown was built, and what GTK said
    /// while it showed, for `check`.
    pub(super) failed: RefCell<Option<String>>,
    pub(super) warned: RefCell<Vec<String>>,
    /// The stories, and component pages, that panicked or made GTK warn
    /// the last time they were built, which their rows mark.
    marks: RefCell<HashMap<Shown, Said>>,
    /// The button that checks every story, and what the last check found.
    pub(super) check_button: gtk::Button,
    pub(super) checked: gtk::Label,
}

pub(super) fn open(app: &adw::Application, asked: &Asked) {
    let components = components();
    let keeps = !asked.check && asked.shot.is_none();
    let kept = if keeps { Kept::load() } else { Kept::default() };
    let mut globals = Args::of(&storybook_globals());
    for (key, value) in kept.globals.iter().chain(asked.sets.iter().map(|(k, v)| (k, v))) {
        if globals.0.contains_key(key) {
            globals.set(key, value);
        }
    }
    if let Some(id) = asked.id.as_deref().filter(|id| !asked.check && find(&components, id).is_none()) {
        eprintln!("storybook: {id}: no component or story has that id, and --list lists them");
    }
    let first = asked
        .id
        .as_deref()
        .filter(|_| !asked.check)
        .or(kept.shown.as_deref())
        .and_then(|id| find(&components, id))
        .unwrap_or(Shown::Docs(0));

    let window = adw::ApplicationWindow::builder()
        .application(app)
        .title("Insulr Storybook")
        .default_width(WIDTH)
        .default_height(920)
        .build();
    window.add_css_class("insulr-main");
    window.add_css_class(LOOK);
    let css = gtk::CssProvider::new();
    gtk::style_context_add_provider_for_display(
        &gtk::prelude::WidgetExt::display(&window),
        &css,
        gtk::STYLE_PROVIDER_PRIORITY_APPLICATION,
    );

    let list = gtk::ListBox::builder().css_classes(["navigation-sidebar", "storybook-list"]).build();
    let search = gtk::SearchEntry::builder()
        .placeholder_text("Find a component or story")
        .margin_start(8)
        .margin_end(8)
        .margin_top(8)
        .margin_bottom(4)
        .build();
    let stage = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .hexpand(true)
        .vexpand(true)
        .css_classes(["storybook-stage"])
        .build();
    let frame = gtk::Box::builder().orientation(gtk::Orientation::Vertical).build();
    let zoom = glib::Object::new::<Zoom>();
    let zoomed = gtk::Box::new(gtk::Orientation::Vertical, 0);
    zoomed.set_layout_manager(Some(zoom.clone()));
    zoomed.append(&frame);
    let handle = gtk::Box::builder()
        .css_classes(["storybook-handle"])
        .tooltip_text("Drag to set the width the story has")
        .build();
    handle.set_cursor_from_name(Some("col-resize"));
    let holder = gtk::Box::new(gtk::Orientation::Horizontal, 0);
    holder.append(&zoomed);
    holder.append(&handle);
    let measured = gtk::Box::builder().css_classes(["storybook-measure"]).can_target(false).visible(false).build();
    let scroller = gtk::ScrolledWindow::builder().child(&stage).vexpand(true).build();
    let overlay = gtk::Overlay::builder().child(&scroller).build();
    overlay.add_overlay(&measured);

    let controls = gtk::ScrolledWindow::builder().hscrollbar_policy(gtk::PolicyType::Never).vexpand(true).build();
    let panel = adw::ViewStack::builder().vexpand(true).build();
    let (actions_page, actions) =
        feed("What the story did", "Nothing yet: what a story's buttons and menus do shows here.");
    let (log_page, logged) = feed(
        "What GTK and the storybook said",
        "Nothing yet: warnings and criticals GTK logs, CSS that doesn't parse, and panics show here.",
    );
    panel.add_titled_with_icon(&controls, Some("controls"), "Controls", "preferences-system-symbolic");
    panel.add_titled_with_icon(&actions_page, Some("actions"), "Actions", "media-playback-start-symbolic");
    panel.add_titled_with_icon(&log_page, Some("log"), "Log", "dialog-warning-symbolic");
    if let Some(page) = kept.panel_page.as_deref() {
        panel.set_visible_child_name(page);
    }

    let title = adw::WindowTitle::new("Insulr Storybook", "");
    let status = gtk::Label::builder().xalign(0.0).hexpand(true).ellipsize(gtk::pango::EllipsizeMode::End).build();
    let size = gtk::Label::builder().css_classes(["numeric"]).build();
    let toasts = adw::ToastOverlay::new();
    let zoom_label = gtk::Button::builder()
        .label("100%")
        .css_classes(["flat", "numeric"])
        .tooltip_text("Zoom to 100% (Ctrl+0)")
        .build();
    let width_button = gtk::MenuButton::builder().label("Its own width").css_classes(["flat"]).build();
    let backdrop = gtk::DropDown::from_strings(&["The story's backdrop", "Window", "Sidebar", "Terminal"]);
    backdrop.set_tooltip_text(Some("What the story is shown on"));
    let sides = [
        gtk::ToggleButton::builder()
            .icon_name("sidebar-show-symbolic")
            .tooltip_text("Show the list of components (Ctrl+1)")
            .active(!kept.stories_hidden)
            .build(),
        gtk::ToggleButton::builder()
            .icon_name("sidebar-show-right-symbolic")
            .tooltip_text("Show the panel (Ctrl+2)")
            .active(!kept.panel_hidden)
            .build(),
    ];
    let panes = [gtk::Paned::new(gtk::Orientation::Horizontal), gtk::Paned::new(gtk::Orientation::Horizontal)];

    let book = Rc::new(Book {
        window: window.clone(),
        components,
        shown: Cell::new(first),
        args: RefCell::default(),
        globals: RefCell::new(globals),
        keeps,
        list: list.clone(),
        open: RefCell::new(HashSet::new()),
        search: search.clone(),
        stage: stage.clone(),
        holder: holder.clone(),
        zoom,
        zoomed,
        frame,
        overlay: overlay.clone(),
        measured,
        measuring: Cell::new(None),
        controls: controls.clone(),
        rows: RefCell::default(),
        reset: RefCell::default(),
        changes: RefCell::default(),
        panel: panel.clone(),
        actions,
        logged,
        title: title.clone(),
        status: status.clone(),
        size: size.clone(),
        toasts: toasts.clone(),
        css,
        zoom_label,
        width_button,
        toggles: RefCell::default(),
        backdrop,
        sides: sides.clone(),
        panes: panes.clone(),
        syncing: Cell::new(false),
        failed: RefCell::default(),
        warned: RefCell::default(),
        marks: RefCell::default(),
        check_button: gtk::Button::builder()
            .icon_name("media-playback-start-symbolic")
            .tooltip_text("Check every story")
            .css_classes(["flat"])
            .build(),
        checked: gtk::Label::builder()
            .label("Not checked yet")
            .xalign(0.0)
            .hexpand(true)
            .ellipsize(gtk::pango::EllipsizeMode::End)
            .css_classes(["caption", "dim-label"])
            .build(),
    });
    for id in &kept.open {
        if let Some(c) = book.components.iter().position(|c| c.id() == *id) {
            book.open.borrow_mut().insert(c);
        }
    }
    book.fill_list();
    book.follow_search();
    book.follow_handle(&handle);
    book.follow_measure(&scroller);
    book.follow_panel(&actions_page, &log_page);

    // The marks read their colors from it.
    let probe = gtk::Box::builder().visible(true).can_target(false).build();
    crate::cue::add_probe(&probe);

    let sidebar = gtk::Box::builder().orientation(gtk::Orientation::Vertical).width_request(NARROWEST).build();
    sidebar.add_css_class("sidebar-pane");
    sidebar.append(&search);
    sidebar.append(
        &gtk::ScrolledWindow::builder().child(&list).vexpand(true).hscrollbar_policy(gtk::PolicyType::Never).build(),
    );
    sidebar.append(&probe);
    // Storybook's test widget: each story built in turn, those that fail
    // marked in the list.
    let testing = gtk::Box::builder().spacing(6).css_classes(["storybook-testing"]).build();
    testing.append(&book.checked);
    testing.append(&book.check_button);
    let weak = Rc::downgrade(&book);
    book.check_button.connect_clicked(move |_| {
        if let Some(book) = weak.upgrade() {
            super::check::run_here(&book);
        }
    });
    sidebar.append(&gtk::Separator::new(gtk::Orientation::Horizontal));
    sidebar.append(&testing);
    let footer = gtk::Box::builder().css_classes(["storybook-status", "dim-label"]).spacing(12).build();
    footer.append(&status);
    footer.append(&size);
    let canvas = gtk::Box::builder().orientation(gtk::Orientation::Vertical).hexpand(true).build();
    canvas.append(&book.toolbar());
    canvas.append(&gtk::Separator::new(gtk::Orientation::Horizontal));
    canvas.append(&overlay);
    canvas.append(&gtk::Separator::new(gtk::Orientation::Horizontal));
    canvas.append(&footer);
    // Each tab's icon over its name, as the panel is too narrow to have
    // them side by side.
    let switcher = adw::ViewSwitcher::builder().stack(&panel).policy(adw::ViewSwitcherPolicy::Narrow).build();
    let side = gtk::Box::builder().orientation(gtk::Orientation::Vertical).width_request(NARROWEST).build();
    let switcher_bar = gtk::Box::builder().margin_top(6).margin_bottom(6).margin_start(6).margin_end(6).build();
    switcher.set_hexpand(true);
    switcher_bar.append(&switcher);
    side.append(&switcher_bar);
    side.append(&gtk::Separator::new(gtk::Orientation::Horizontal));
    side.append(&panel);

    // Either side is as wide as its edge is dragged, and can be put away,
    // for a wider stage, which takes what the window gains.
    let [outer, inner] = &panes;
    inner.set_start_child(Some(&canvas));
    inner.set_end_child(Some(&side));
    inner.set_resize_start_child(true);
    inner.set_resize_end_child(false);
    inner.set_shrink_start_child(false);
    inner.set_shrink_end_child(false);
    let list_width = kept.list_width.unwrap_or(LIST_WIDTH);
    let panel_width = kept.panel_width.unwrap_or(PANEL_WIDTH);
    inner.set_position(WIDTH - list_width - panel_width);
    outer.set_start_child(Some(&sidebar));
    outer.set_end_child(Some(inner));
    outer.set_resize_start_child(false);
    outer.set_resize_end_child(true);
    outer.set_shrink_start_child(false);
    outer.set_shrink_end_child(false);
    outer.set_position(list_width);
    toasts.set_child(Some(outer));

    let header = adw::HeaderBar::builder().title_widget(&title).build();
    header.pack_start(&sides[0]);
    header.pack_end(&sides[1]);
    header.pack_end(&book.help_button());
    let copy = gtk::Button::builder()
        .icon_name("edit-copy-symbolic")
        .tooltip_text("Copy the command that opens this as it is now (Ctrl+Shift+C)")
        .build();
    let weak = Rc::downgrade(&book);
    copy.connect_clicked(move |_| {
        if let Some(book) = weak.upgrade() {
            book.copy_command();
        }
    });
    header.pack_end(&copy);
    for (toggle, side) in sides.iter().zip([sidebar.upcast_ref::<gtk::Widget>(), side.upcast_ref()]) {
        toggle.bind_property("active", side, "visible").sync_create().build();
        let weak = Rc::downgrade(&book);
        toggle.connect_active_notify(move |_| {
            if let Some(book) = weak.upgrade() {
                book.keep();
            }
        });
    }
    let view = adw::ToolbarView::builder().content(&toasts).build();
    view.add_top_bar(&header);
    window.set_content(Some(&view));
    book.add_shortcuts();

    let weak = Rc::downgrade(&book);
    LOGGED.with_borrow_mut(|logged| {
        *logged = Some(Rc::new(move |how, said| {
            if let Some(book) = weak.upgrade() {
                book.log(how, &said);
            }
        }))
    });
    for (how, said) in UNLOGGED.take() {
        book.log(how, &said);
    }
    let weak = Rc::downgrade(&book);
    TOLD.with_borrow_mut(|told| {
        *told = Some(Rc::new(move |what| {
            if let Some(book) = weak.upgrade() {
                book.acted(&what);
            }
        }))
    });
    if style_file().is_some() && !asked.check {
        log(Said::Note, "Following style.css in the checkout: a change to it shows at once");
    }

    // Present first: presenting moves the focus into the list, which picks
    // its first row.
    window.present();
    book.show(first, &asked.sets);
    // Its window keeps it, as what it does in it holds it only weakly.
    keep(&window, "insulr-storybook", book.clone());
    for paned in &panes {
        let weak = Rc::downgrade(&book);
        paned.connect_position_notify(move |_| {
            if let Some(book) = weak.upgrade() {
                book.keep();
            }
        });
    }
    if asked.check {
        check::run(&book, asked);
    } else if let Some(file) = asked.shot.clone() {
        let (book, whole) = (book.clone(), asked.whole);
        glib::timeout_add_local_once(std::time::Duration::from_millis(1500), move || {
            let shown: gtk::Widget = match (whole, book.shown.get()) {
                (true, _) => view.clone().upcast(),
                (false, Shown::Story(..)) => book.frame.clone().upcast(),
                (false, Shown::Docs(_)) => book.stage.clone().upcast(),
            };
            if let Err(e) = texture_of(&shown).and_then(|t| t.save_to_png(&file).map_err(|e| e.to_string())) {
                eprintln!("storybook: {e}");
            }
            book.window.close();
        });
    }
}

/// The globals with the storybook's own first.
fn storybook_globals() -> Vec<Arg> {
    globals()
}

/// A page of the panel that lists what's told it, newest first, with
/// `heading` over it and `empty` while there's nothing.
fn feed(heading: &str, empty: &str) -> (gtk::Box, gtk::ListBox) {
    let page = gtk::Box::builder().orientation(gtk::Orientation::Vertical).build();
    let head = gtk::Box::builder().spacing(6).margin_start(12).margin_end(6).margin_top(6).margin_bottom(6).build();
    head.append(&gtk::Label::builder().label(heading).css_classes(["heading"]).xalign(0.0).hexpand(true).build());
    let clear = gtk::Button::builder()
        .icon_name("edit-clear-all-symbolic")
        .tooltip_text("Clear the list")
        .css_classes(["flat"])
        .build();
    head.append(&clear);
    let list = gtk::ListBox::builder().css_classes(["storybook-feed"]).selection_mode(gtk::SelectionMode::None).build();
    list.set_placeholder(Some(
        &gtk::Label::builder()
            .label(empty)
            .wrap(true)
            .margin_top(24)
            .margin_start(24)
            .margin_end(24)
            .css_classes(["dim-label"])
            .build(),
    ));
    let weak = list.downgrade();
    clear.connect_clicked(move |_| {
        if let Some(list) = weak.upgrade() {
            list.remove_all();
        }
    });
    page.append(&head);
    page.append(&gtk::Separator::new(gtk::Orientation::Horizontal));
    page.append(
        &gtk::ScrolledWindow::builder().child(&list).vexpand(true).hscrollbar_policy(gtk::PolicyType::Never).build(),
    );
    (page, list)
}

/// Puts what happened at the top of `list`, or where it's what the top
/// row has already, counts it there once more.
fn add_to_feed(list: &gtk::ListBox, icon: Option<&str>, what: &str, at: &str) {
    let key = format!("{at}\n{what}");
    if let Some(top) = list.row_at_index(0)
        && FEED_KEY.get(&top).is_some_and(|said| said == key)
    {
        let times = FEED_TIMES.get(&top);
        if let (Some(times), Some(count), Some(when)) = (
            times,
            find_in(top.upcast_ref(), "storybook-times").and_downcast::<gtk::Label>(),
            find_in(top.upcast_ref(), "storybook-when").and_downcast::<gtk::Label>(),
        ) {
            FEED_TIMES.set(&top, times + 1);
            count.set_label(&format!("×{}", times + 1));
            count.set_visible(true);
            when.set_label(&format!("{}  {at}", clock()));
            return;
        }
    }
    let row = feed_row(icon, what, at);
    FEED_KEY.set(&row, key);
    FEED_TIMES.set(&row, 1);
    list.prepend(&row);
}

const FEED_KEY: Key<String> = Key::new("insulr-storybook-feed-key");
const FEED_TIMES: Key<u32> = Key::new("insulr-storybook-feed-times");

/// The mark at the end of a row of the list that says its story failed
/// or warned, hidden until it does.
fn status_mark() -> gtk::Image {
    gtk::Image::builder().visible(false).css_classes(["storybook-mark"]).build()
}

/// Shows on `mark` how bad it went, or with `None` hides it.
fn show_status_mark(mark: &gtk::Widget, how: Option<Said>) {
    let Some(image) = mark.downcast_ref::<gtk::Image>() else { return };
    image.set_visible(how.is_some_and(|how| how != Said::Note));
    image.remove_css_class("error");
    image.remove_css_class("warning");
    match how {
        Some(Said::Error) => {
            image.set_icon_name(Some("dialog-error-symbolic"));
            image.add_css_class("error");
            image.set_tooltip_text(Some("It panicked, or GTK said something went wrong, the last time it was built"));
        }
        Some(Said::Warning) => {
            image.set_icon_name(Some("dialog-warning-symbolic"));
            image.add_css_class("warning");
            image.set_tooltip_text(Some("GTK warned the last time it was built"));
        }
        _ => {}
    }
}

/// The first widget under `widget` with style class `class`.
fn find_in(widget: &gtk::Widget, class: &str) -> Option<gtk::Widget> {
    let mut child = widget.first_child();
    while let Some(c) = child {
        if c.has_css_class(class) {
            return Some(c);
        }
        if let Some(found) = find_in(&c, class) {
            return Some(found);
        }
        child = c.next_sibling();
    }
    None
}

/// The time now, as a feed shows it.
fn clock() -> String {
    glib::DateTime::now_local().ok().and_then(|now| now.format("%H:%M:%S").ok()).map(String::from).unwrap_or_default()
}

/// A row of a feed: when, what, and where it was when it happened.
fn feed_row(icon: Option<&str>, what: &str, at: &str) -> gtk::ListBoxRow {
    let line = gtk::Box::builder().spacing(8).build();
    if let Some(icon) = icon {
        line.append(&gtk::Image::builder().icon_name(icon).valign(gtk::Align::Start).build());
    }
    let words = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(2).hexpand(true).build();
    words.append(
        &gtk::Label::builder()
            .label(what)
            .xalign(0.0)
            .wrap(true)
            .wrap_mode(gtk::pango::WrapMode::WordChar)
            .selectable(true)
            .build(),
    );
    words.append(
        &gtk::Label::builder()
            .label(format!("{}  {at}", clock()))
            .xalign(0.0)
            .css_classes(["caption", "dim-label", "numeric", "storybook-when"])
            .build(),
    );
    line.append(&words);
    line.append(
        &gtk::Label::builder()
            .visible(false)
            .valign(gtk::Align::Start)
            .css_classes(["caption", "numeric", "storybook-times"])
            .tooltip_text("Times in a row")
            .build(),
    );
    let row = gtk::ListBoxRow::builder().child(&line).activatable(false).build();
    crate::a11y::name_row(&row);
    row
}

impl Book {
    /// The list's rows: a component's, which opens its page, and under it
    /// one for each of its stories while it's open or found.
    fn fill_list(self: &Rc<Self>) {
        for (c, component) in self.components.iter().enumerate() {
            let line = gtk::Box::builder().spacing(4).build();
            let expander = gtk::Button::builder()
                .icon_name("pan-end-symbolic")
                .css_classes(["flat", "expander"])
                .valign(gtk::Align::Center)
                .tooltip_text("Show its stories")
                .build();
            let weak = Rc::downgrade(self);
            expander.connect_clicked(move |_| {
                if let Some(book) = weak.upgrade() {
                    let open = !book.open.borrow().contains(&c);
                    book.open_component(c, open);
                }
            });
            line.append(&expander);
            line.append(
                &gtk::Label::builder()
                    .label(component.title)
                    .xalign(0.0)
                    .hexpand(true)
                    .ellipsize(gtk::pango::EllipsizeMode::End)
                    .build(),
            );
            line.append(&status_mark());
            line.append(
                &gtk::Label::builder()
                    .label(component.stories.len().to_string())
                    .css_classes(["caption", "dim-label", "numeric"])
                    .build(),
            );
            let row = gtk::ListBoxRow::builder().child(&line).name(row_name(Shown::Docs(c))).build();
            crate::a11y::name_row(&row);
            row.add_css_class("component");
            self.list.append(&row);
            for (s, story) in component.stories.iter().enumerate() {
                let line = gtk::Box::builder().spacing(4).build();
                line.append(
                    &gtk::Label::builder()
                        .label(story.name)
                        .xalign(0.0)
                        .hexpand(true)
                        .ellipsize(gtk::pango::EllipsizeMode::End)
                        .tooltip_text(format!("{}\n{}", story.name, component.story_id(s)))
                        .build(),
                );
                line.append(&status_mark());
                let row = gtk::ListBoxRow::builder().child(&line).name(row_name(Shown::Story(c, s))).build();
                crate::a11y::name_row(&row);
                row.add_css_class("story");
                self.list.append(&row);
            }
        }
        self.list.set_placeholder(Some(
            &gtk::Label::builder()
                .label("No component or story has that name")
                .wrap(true)
                .margin_top(24)
                .margin_start(12)
                .margin_end(12)
                .css_classes(["dim-label"])
                .build(),
        ));
        let weak = Rc::downgrade(self);
        self.list.set_filter_func(move |row| {
            let Some(book) = weak.upgrade() else { return true };
            let Some(shown) = shown_of(&row.widget_name()) else { return true };
            book.listed(shown)
        });
        let weak = Rc::downgrade(self);
        self.list.set_header_func(move |row, before| {
            let Some(book) = weak.upgrade() else { return };
            let section = |row: &gtk::ListBoxRow| {
                shown_of(&row.widget_name()).map(|shown| book.components[shown.component()].section)
            };
            let heading = (before.and_then(section) != section(row)).then(|| {
                gtk::Label::builder()
                    .label(section(row).unwrap_or_default())
                    .xalign(0.0)
                    .margin_start(12)
                    .margin_top(12)
                    .margin_bottom(2)
                    .css_classes(["caption-heading", "dim-label"])
                    .build()
            });
            row.set_header(heading.as_ref());
        });
        let weak = Rc::downgrade(self);
        self.list.connect_row_selected(move |_, row| {
            let (Some(book), Some(row)) = (weak.upgrade(), row) else { return };
            if book.syncing.get() {
                return;
            }
            if let Some(shown) = shown_of(&row.widget_name())
                && shown != book.shown.get()
            {
                book.show(shown, &[]);
            }
        });
        // Left closes the component picked, or goes up to it from one of
        // its stories, and Right opens it.
        let keys = gtk::EventControllerKey::new();
        let weak = Rc::downgrade(self);
        keys.connect_key_pressed(move |_, key, _, state| {
            let Some(book) = weak.upgrade() else { return glib::Propagation::Proceed };
            if !state.is_empty() {
                return glib::Propagation::Proceed;
            }
            let shown = book.shown.get();
            match (key, shown) {
                (gdk::Key::Left, Shown::Docs(c)) => book.open_component(c, false),
                (gdk::Key::Left, Shown::Story(c, _)) => book.show(Shown::Docs(c), &[]),
                (gdk::Key::Right, Shown::Docs(c)) => book.open_component(c, true),
                _ => return glib::Propagation::Proceed,
            }
            glib::Propagation::Stop
        });
        self.list.add_controller(keys);
        for c in self.open.borrow().iter() {
            self.turn_expander(*c, true);
        }
    }

    /// Whether the list shows the row of `shown`, as what's typed in the
    /// search and the components open have it.
    fn listed(&self, shown: Shown) -> bool {
        let wanted = self.search.text().to_lowercase();
        let component = &self.components[shown.component()];
        let found = |text: &str| text.to_lowercase().contains(&wanted);
        let component_found = found(component.title) || found(component.section);
        match shown {
            _ if wanted.is_empty() => match shown {
                Shown::Docs(_) => true,
                Shown::Story(c, _) => self.open.borrow().contains(&c),
            },
            Shown::Docs(_) => component_found || component.stories.iter().any(|s| found(s.name)),
            Shown::Story(_, s) => component_found || found(component.stories[s].name),
        }
    }

    fn follow_search(self: &Rc<Self>) {
        let weak = Rc::downgrade(self);
        self.search.connect_search_changed(move |_| {
            if let Some(book) = weak.upgrade() {
                book.list.invalidate_filter();
                book.list.invalidate_headers();
            }
        });
        // Enter shows the first found, and Down goes to the list.
        let weak = Rc::downgrade(self);
        self.search.connect_activate(move |_| {
            if let Some(book) = weak.upgrade()
                && let Some(row) = book
                    .visible_rows()
                    .into_iter()
                    .find(|r| r.has_css_class("story"))
                    .or_else(|| book.visible_rows().into_iter().next())
                && let Some(shown) = shown_of(&row.widget_name())
            {
                book.show(shown, &[]);
            }
        });
        let weak = Rc::downgrade(self);
        self.search.connect_next_match(move |_| {
            if let Some(book) = weak.upgrade() {
                book.list.child_focus(gtk::DirectionType::TabForward);
            }
        });
        self.search.set_key_capture_widget(Some(&self.list));
    }

    fn visible_rows(&self) -> Vec<gtk::ListBoxRow> {
        std::iter::successors(self.list.first_child(), |w| w.next_sibling())
            .filter_map(|w| w.downcast::<gtk::ListBoxRow>().ok())
            .filter(|row| row.is_child_visible())
            .collect()
    }

    /// Shows or hides the stories of component `c` in the list.
    fn open_component(&self, c: usize, open: bool) {
        let changed = match open {
            true => self.open.borrow_mut().insert(c),
            false => self.open.borrow_mut().remove(&c),
        };
        if changed {
            self.turn_expander(c, open);
            self.list.invalidate_filter();
            self.list.invalidate_headers();
            self.keep();
        }
    }

    /// The components whose stories the list shows.
    pub(super) fn open_components(&self) -> HashSet<usize> {
        self.open.borrow().clone()
    }

    /// Has the list show the stories of the components in `open`, and of
    /// no others.
    pub(super) fn set_open_components(&self, open: &HashSet<usize>) {
        for c in 0..self.components.len() {
            self.open_component(c, open.contains(&c));
        }
    }

    fn turn_expander(&self, c: usize, open: bool) {
        let row = self.row(Shown::Docs(c));
        if let Some(expander) =
            row.and_then(|r| r.child()).and_then(|line| line.first_child()).and_downcast::<gtk::Button>()
        {
            expander.set_icon_name(if open { "pan-down-symbolic" } else { "pan-end-symbolic" });
            expander.set_tooltip_text(Some(if open { "Hide its stories" } else { "Show its stories" }));
        }
    }

    /// Marks the row of `shown` with `how` bad it went, or with `None`
    /// clears it, and its component's row with the worst of its own and
    /// its stories'.
    pub(super) fn mark(&self, shown: Shown, how: Option<Said>) {
        {
            let mut marks = self.marks.borrow_mut();
            match how {
                Some(how) => marks.insert(shown, how),
                None => marks.remove(&shown),
            };
        }
        let c = shown.component();
        let marks = self.marks.borrow();
        let worst = marks.iter().filter(|(at, _)| at.component() == c).map(|(_, how)| *how).max();
        let own = |shown: Shown| marks.get(&shown).copied();
        for (row, how) in [(Shown::Docs(c), worst), (shown, own(shown))] {
            if let Some(mark) = self.row(row).and_then(|row| find_in(row.upcast_ref(), "storybook-mark")) {
                show_status_mark(&mark, how);
            }
        }
    }

    fn row(&self, shown: Shown) -> Option<gtk::ListBoxRow> {
        let name = row_name(shown);
        std::iter::successors(self.list.first_child(), |w| w.next_sibling())
            .filter_map(|w| w.downcast::<gtk::ListBoxRow>().ok())
            .find(|row| row.widget_name() == name)
    }

    /// Shows the next row of the list, or with `by` -1 the one before.
    fn step(self: &Rc<Self>, by: i32) {
        let rows = self.visible_rows();
        let name = row_name(self.shown.get());
        let at = rows.iter().position(|r| r.widget_name() == name);
        let next = match at {
            Some(at) => at as i32 + by,
            None => 0,
        };
        if let Some(row) = usize::try_from(next).ok().and_then(|i| rows.get(i))
            && let Some(shown) = shown_of(&row.widget_name())
        {
            self.show(shown, &[]);
            row.grab_focus();
        }
    }

    /// Shows `shown`, a story with its args as it starts and as `sets`
    /// says, or a component's page.
    pub(super) fn show(self: &Rc<Self>, shown: Shown, sets: &[(String, String)]) {
        self.shown.set(shown);
        let component = &self.components[shown.component()];
        if let Shown::Story(c, _) = shown {
            self.open_component(c, true);
        }
        if let Some(row) = self.row(shown) {
            self.syncing.set(true);
            self.list.select_row(Some(&row));
            self.syncing.set(false);
        }
        match shown {
            Shown::Docs(c) => {
                *self.args.borrow_mut() = Args::of(&component.args);
                self.title.set_title(component.title);
                self.title.set_subtitle(component.section);
                self.controls.set_child(Some(&self.docs_panel(c)));
                self.rows.borrow_mut().clear();
            }
            Shown::Story(c, s) => {
                let mut args = component.story_args(s);
                for (key, value) in sets {
                    if args.0.contains_key(key) {
                        args.set(key, value);
                    }
                }
                *self.args.borrow_mut() = args;
                self.title.set_title(&format!("{} › {}", component.title, component.stories[s].name));
                self.title.set_subtitle(component.section);
                self.controls.set_child(Some(&self.story_panel(c, s)));
            }
        }
        self.keep();
        self.rebuild();
    }

    /// Builds what's shown again, as its args and the globals are now.
    pub(super) fn rebuild(self: &Rc<Self>) {
        self.failed.replace(None);
        self.warned.borrow_mut().clear();
        self.mark(self.shown.get(), None);
        while let Some(child) = self.stage.first_child() {
            self.stage.remove(&child);
        }
        let globals = self.globals.borrow().clone();
        match self.shown.get() {
            Shown::Docs(c) => {
                self.stage.append(&self.docs_page(c, &globals));
            }
            Shown::Story(c, s) => {
                while let Some(child) = self.frame.first_child() {
                    self.frame.remove(&child);
                }
                let component = &self.components[c];
                let built = self.build(c, s, &self.args.borrow(), &globals);
                self.frame.append(&built);
                self.stage.append(&self.holder);
                self.show_changes(c, &built);
                if let Some(play) = component.stories[s].play {
                    built.add_tick_callback(move |built, _| {
                        play(built);
                        glib::ControlFlow::Break
                    });
                }
            }
        }
        self.present();
    }

    /// Story `s` of component `c` built with `args` over `globals`, or
    /// what went wrong in its place.
    fn build(&self, c: usize, s: usize, args: &Args, globals: &Args) -> gtk::Widget {
        let component = &self.components[c];
        let built = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| component.build(s, args, globals)));
        match built {
            Ok(widget) => widget,
            Err(panic) => {
                let said = panicked(&*panic);
                let id = component.story_id(s);
                self.mark(Shown::Story(c, s), Some(Said::Error));
                log(Said::Error, format!("{id} panicked: {said}"));
                self.failed.replace(Some(format!("it panicked: {said}")));
                let failed = gtk::Box::builder()
                    .orientation(gtk::Orientation::Vertical)
                    .spacing(6)
                    .css_classes(["storybook-failed"])
                    .build();
                failed.append(
                    &gtk::Label::builder()
                        .label("This story panicked")
                        .css_classes(["heading", "error"])
                        .xalign(0.0)
                        .build(),
                );
                failed.append(&gtk::Label::builder().label(&said).wrap(true).selectable(true).xalign(0.0).build());
                failed.upcast()
            }
        }
    }

    /// Brings what's shown to its args and the globals as they are now,
    /// after `key` changed: where it is, as its story's `Update` changes
    /// it, when it can, else by building it again.
    fn refresh(self: &Rc<Self>, key: &str) {
        if !self.update(&[key]) {
            self.rebuild();
        }
    }

    /// Changes the story shown to its args over the globals where it is,
    /// as its `Update` does, after those in `changed` changed. False, and
    /// nothing done, when it has none, or none for one of those.
    fn update(&self, changed: &[&str]) -> bool {
        let Shown::Story(c, s) = self.shown.get() else { return false };
        let Some(widget) = self.frame.first_child() else { return false };
        let Some(update) = update_of(&widget).filter(|update| update.covers(changed)) else { return false };
        // The look first, which what it draws may read.
        self.present();
        let args = self.args.borrow().clone().over(&self.globals.borrow());
        if let Err(panic) = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| (update.to)(&widget, &args))) {
            let said = panicked(&*panic);
            self.mark(Shown::Story(c, s), Some(Said::Error));
            log(Said::Error, format!("{} panicked as it changed: {said}", self.components[c].story_id(s)));
            self.failed.replace(Some(format!("it panicked as it changed: {said}")));
        }
        true
    }

    /// Changes what's shown, a story of component `c`, to its story `s`
    /// where it is, as its `Update` does, for `check`. False, and nothing
    /// done, when it can't.
    pub(super) fn change_to(&self, s: usize) -> bool {
        let Shown::Story(c, was) = self.shown.get() else { return false };
        let globals = self.globals.borrow().clone();
        let args = self.components[c].story_args(s);
        let changed = self.args.borrow().clone().over(&globals).differing(&args.clone().over(&globals));
        let changed: Vec<&str> = changed.iter().map(String::as_str).collect();
        let before = self.args.replace(args);
        self.shown.set(Shown::Story(c, s));
        if self.update(&changed) {
            return true;
        }
        self.args.replace(before);
        self.shown.set(Shown::Story(c, was));
        false
    }

    /// Says under the story's controls which of them change it where it
    /// is, as `built`, its widget, has it.
    fn show_changes(&self, c: usize, built: &gtk::Widget) {
        let Some(label) = self.changes.borrow().clone() else { return };
        let Some(update) = update_of(built) else {
            label.set_visible(false);
            return;
        };
        let rebuilt: Vec<&str> =
            self.components[c].args.iter().filter(|arg| !update.keys.contains(&arg.key)).map(|arg| arg.title).collect();
        let changes = "A change to its args changes it in place, as Insulr changes it, with Insulr's animations.";
        label.set_label(&match rebuilt.split_last() {
            None => changes.to_string(),
            Some((last, [])) => format!("{changes} A change to {last} builds it again."),
            Some((last, [first])) => format!("{changes} A change to {first} or {last} builds it again."),
            Some((last, rest)) => format!("{changes} A change to {}, or {last} builds it again.", rest.join(", ")),
        });
        label.set_visible(true);
    }

    /// Puts `said` in the Log panel as said by `shown`, which it marks in
    /// the list, for `check` to say what it found of a story that isn't
    /// the one shown.
    pub(super) fn report(&self, shown: Shown, said: &str) {
        let component = &self.components[shown.component()];
        let at = match shown {
            Shown::Docs(_) => component.id(),
            Shown::Story(_, s) => component.story_id(s),
        };
        add_to_feed(&self.logged, Some("dialog-error-symbolic"), said, &at);
        self.mark(shown, Some(Said::Error));
        self.count_unseen("log", true);
    }

    /// Shows what's built as the globals say: light or dark, the look,
    /// the backdrop, zoom and width, outlines and measuring.
    fn present(&self) {
        let globals = self.globals.borrow().clone();
        adw::StyleManager::default().set_color_scheme(match globals.on("dark") {
            true => adw::ColorScheme::ForceDark,
            false => adw::ColorScheme::ForceLight,
        });
        if let Some(settings) = gtk::Settings::default() {
            settings.set_gtk_enable_animations(globals.on("animations"));
        }
        // A story may set some of them itself, as "Without gaps" does.
        let window = match self.shown.get() {
            Shown::Story(..) => self.args.borrow().clone().over(&globals),
            Shown::Docs(_) => globals.clone(),
        };
        let layout = window.layout();
        self.css.load_from_string(&format!(
            "{}{}",
            look_css(LOOK, &layout, None),
            crate::agents::colors_css(&window.look(), LOOK)
        ));
        // What the panes read from their window, as `App::apply_motion`
        // sets it.
        let accent = adw::StyleManager::default().accent_color_rgba();
        crate::look::set(&self.window, crate::look::Look::of(&layout, accent));
        strip::set_gap(&self.window, layout.gaps.min(crate::look::MAX_GAPS));
        strip::set_marks(&self.window, layout.edge_marks);
        glide::redraw(&self.window);
        let component = &self.components[self.shown.get().component()];
        let backdrop = match globals.get("backdrop") {
            "Window" => Backdrop::Window,
            "Sidebar" => Backdrop::Sidebar,
            "Terminal" => Backdrop::Terminal,
            _ => component.backdrop,
        };
        set_backdrop(self.stage.upcast_ref(), backdrop);
        let story = matches!(self.shown.get(), Shown::Story(..));
        let fills = story && component.frame == Frame::Fill;
        let set = |widget: &gtk::Widget, class: &str, on: bool| match on {
            true => widget.add_css_class(class),
            false => widget.remove_css_class(class),
        };
        set(self.stage.upcast_ref(), "fills", fills);
        set(self.stage.upcast_ref(), "storybook-outlined", globals.on("outline"));
        let (align, expand) = match component.frame {
            Frame::Centered => (gtk::Align::Center, false),
            Frame::Padded => (gtk::Align::Start, false),
            Frame::Fill => (gtk::Align::Fill, true),
        };
        let width = globals.number("width").round() as i32;
        self.holder.set_halign(align);
        self.holder.set_valign(align);
        self.holder.set_hexpand(expand);
        self.holder.set_vexpand(expand || component.frame == Frame::Centered);
        self.zoomed.set_hexpand(expand);
        self.zoomed.set_vexpand(expand);
        self.frame.set_hexpand(expand);
        self.frame.set_vexpand(expand);
        self.frame.set_width_request(if width > 0 { width } else { -1 });
        if let Some(specimen) = self.frame.first_child() {
            let fill = expand || width > 0;
            specimen.set_halign(if fill { gtk::Align::Fill } else { gtk::Align::Start });
            specimen.set_valign(if expand { gtk::Align::Fill } else { gtk::Align::Start });
            specimen.set_hexpand(fill);
            specimen.set_vexpand(expand);
        }
        let zoom = globals.number("zoom").clamp(100.0, 800.0) / 100.0;
        self.zoom.set_scale(&self.zoomed, zoom);
        self.zoom_label.set_label(&format!("{}%", (zoom * 100.0).round()));
        self.width_button.set_label(&match width {
            0 => "Its own width".to_string(),
            width => format!("{width} px wide"),
        });
        if !globals.on("measure") {
            self.measuring.set(None);
            self.measured.set_visible(false);
        }
        self.syncing.set(true);
        for (key, toggle) in self.toggles.borrow().iter() {
            toggle.set_active(globals.on(key));
        }
        self.backdrop.set_selected(match globals.get("backdrop") {
            "Window" => 1,
            "Sidebar" => 2,
            "Terminal" => 3,
            _ => 0,
        });
        self.syncing.set(false);
        self.show_status();
    }

    /// The footer: what's shown, by its id, and how big it is.
    fn show_status(&self) {
        let component = &self.components[self.shown.get().component()];
        let id = match self.shown.get() {
            Shown::Docs(_) => component.id(),
            Shown::Story(_, s) => component.story_id(s),
        };
        self.status.set_label(&id);
        let weak = self.frame.downgrade();
        let size = self.size.downgrade();
        let story = matches!(self.shown.get(), Shown::Story(..));
        glib::idle_add_local_once(move || {
            if let (Some(frame), Some(size)) = (weak.upgrade(), size.upgrade()) {
                size.set_label(&match story {
                    true => format!("{} × {}", frame.width(), frame.height()),
                    false => String::new(),
                });
            }
        });
    }

    /// Sets global `key` to `value`, and shows the story with it.
    pub(super) fn set_global(self: &Rc<Self>, key: &str, value: &str) {
        if self.globals.borrow().get(key) == value {
            return;
        }
        self.globals.borrow_mut().set(key, value);
        self.keep();
        match SHOWING.contains(&key) {
            true => self.present(),
            false => self.refresh(key),
        }
    }

    fn toggle_global(self: &Rc<Self>, key: &str) {
        let on = self.globals.borrow().on(key);
        self.set_global(key, &(!on).to_string());
    }

    fn zoom_by(self: &Rc<Self>, by: f64) {
        let zoom = self.globals.borrow().number("zoom");
        let steps = [100.0, 150.0, 200.0, 300.0, 400.0, 600.0, 800.0];
        let next = match by > 0.0 {
            true => steps.iter().copied().find(|s| *s > zoom + 0.5).unwrap_or(800.0),
            false => steps.iter().rev().copied().find(|s| *s < zoom - 0.5).unwrap_or(100.0),
        };
        self.set_global("zoom", &next.to_string());
    }

    /// The toolbar over the stage: zoom, width and backdrop, outlines and
    /// measuring, then light or dark, animations, the preferences the
    /// widgets read, and building the story again, saving it and GTK's
    /// inspector.
    fn toolbar(self: &Rc<Self>) -> gtk::Box {
        let bar = gtk::Box::builder()
            .spacing(4)
            .margin_start(8)
            .margin_end(8)
            .margin_top(4)
            .margin_bottom(4)
            .css_classes(["toolbar"])
            .build();
        let button = |icon: &str, tooltip: &str, run: fn(&Rc<Book>)| {
            let button = gtk::Button::builder().icon_name(icon).tooltip_text(tooltip).css_classes(["flat"]).build();
            let weak = Rc::downgrade(self);
            button.connect_clicked(move |_| {
                if let Some(book) = weak.upgrade() {
                    run(&book);
                }
            });
            button
        };
        let toggle = |key: &'static str, icon: &str, tooltip: &str| {
            let toggle = gtk::ToggleButton::builder().icon_name(icon).tooltip_text(tooltip).build();
            let weak = Rc::downgrade(self);
            toggle.connect_toggled(move |toggle| {
                if let Some(book) = weak.upgrade()
                    && !book.syncing.get()
                {
                    book.set_global(key, &toggle.is_active().to_string());
                }
            });
            self.toggles.borrow_mut().push((key, toggle.clone()));
            toggle
        };
        bar.append(&button("zoom-out-symbolic", "Zoom out (Ctrl+−)", |book| book.zoom_by(-1.0)));
        let weak = Rc::downgrade(self);
        self.zoom_label.connect_clicked(move |_| {
            if let Some(book) = weak.upgrade() {
                book.set_global("zoom", "100");
            }
        });
        bar.append(&self.zoom_label);
        bar.append(&button("zoom-in-symbolic", "Zoom in (Ctrl++)", |book| book.zoom_by(1.0)));
        bar.append(&gtk::Separator::new(gtk::Orientation::Vertical));
        self.width_button.set_popover(Some(&self.width_popover()));
        self.width_button.set_tooltip_text(Some("The width the story has, which its handle sets too"));
        bar.append(&self.width_button);
        let weak = Rc::downgrade(self);
        self.backdrop.connect_selected_notify(move |dropdown| {
            if let Some(book) = weak.upgrade()
                && !book.syncing.get()
            {
                let value = ["The story's", "Window", "Sidebar", "Terminal"][dropdown.selected().min(3) as usize];
                book.set_global("backdrop", value);
            }
        });
        bar.append(&self.backdrop);
        bar.append(&toggle("outline", "view-grid-symbolic", "Outline every widget (Ctrl+L)"));
        bar.append(&toggle(
            "measure",
            "find-location-symbolic",
            "Measure: point at a widget for its type, classes, and size (Ctrl+M)",
        ));
        bar.append(&gtk::Box::builder().hexpand(true).build());
        bar.append(&toggle("dark", "weather-clear-night-symbolic", "Dark (Ctrl+D)"));
        bar.append(&toggle("animations", "media-playback-start-symbolic", "Animations"));
        bar.append(&self.preferences_button());
        bar.append(&gtk::Separator::new(gtk::Orientation::Vertical));
        bar.append(&button("view-refresh-symbolic", "Build it again (Ctrl+R)", |book| book.rebuild()));
        bar.append(&button("camera-photo-symbolic", "Save it as a PNG (Ctrl+S)", |book| book.save_png()));
        bar.append(&button("applications-engineering-symbolic", "GTK Inspector (Ctrl+Shift+I)", |_| {
            gtk::Window::set_interactive_debugging(true)
        }));
        bar
    }

    /// The widths to pick from, and one to type.
    fn width_popover(self: &Rc<Self>) -> gtk::Popover {
        let rows = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(2).build();
        let widths = [
            (0, "Its own width"),
            (72, "72, the compact sidebar"),
            (260, "260, the sidebar"),
            (320, "320, a narrow pane"),
            (560, "560, a pane"),
            (900, "900, a tab"),
        ];
        let popover = gtk::Popover::builder().child(&rows).build();
        for (width, label) in widths {
            let item = gtk::Button::builder().label(label).css_classes(["flat"]).build();
            if let Some(label) = item.child().and_downcast::<gtk::Label>() {
                label.set_xalign(0.0);
            }
            let weak = Rc::downgrade(self);
            let shut = popover.downgrade();
            item.connect_clicked(move |_| {
                if let Some(book) = weak.upgrade() {
                    book.set_global("width", &width.to_string());
                }
                if let Some(popover) = shut.upgrade() {
                    popover.popdown();
                }
            });
            rows.append(&item);
        }
        let typed = gtk::SpinButton::with_range(0.0, 4000.0, 10.0);
        typed.set_margin_top(6);
        let weak = Rc::downgrade(self);
        typed.connect_value_changed(move |typed| {
            if let Some(book) = weak.upgrade() {
                book.set_global("width", &typed.value().to_string());
            }
        });
        let weak = Rc::downgrade(self);
        let spin = typed.downgrade();
        popover.connect_show(move |_| {
            if let (Some(book), Some(spin)) = (weak.upgrade(), spin.upgrade()) {
                spin.set_value(book.globals.borrow().number("width"));
            }
        });
        rows.append(&typed);
        popover
    }

    /// The menu of the preferences the widgets read, by group.
    fn preferences_button(self: &Rc<Self>) -> gtk::MenuButton {
        let globals = self.globals.borrow().clone();
        let page = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(18)
            .margin_start(12)
            .margin_end(12)
            .margin_top(12)
            .margin_bottom(12)
            .build();
        let mut groups: Vec<(&str, adw::PreferencesGroup)> = Vec::new();
        for arg in storybook_globals().into_iter().filter(|a| a.group != TOOLBAR) {
            if groups.last().is_none_or(|(g, _)| *g != arg.group) {
                let group = adw::PreferencesGroup::builder().title(arg.group).build();
                page.append(&group);
                groups.push((arg.group, group));
            }
            let weak = Rc::downgrade(self);
            let row = control(&arg, &globals, move |key, value| {
                if let Some(book) = weak.upgrade() {
                    book.set_global(key, &value);
                }
            });
            if let Some((_, group)) = groups.last() {
                group.add(&row);
            }
        }
        let scrolled = gtk::ScrolledWindow::builder()
            .child(&page)
            .hscrollbar_policy(gtk::PolicyType::Never)
            .propagate_natural_height(true)
            .max_content_height(700)
            .width_request(420)
            .build();
        gtk::MenuButton::builder()
            .icon_name("emblem-system-symbolic")
            .tooltip_text("The preferences the widgets read, as a profile has them")
            .popover(&gtk::Popover::builder().child(&scrolled).build())
            .build()
    }

    /// The header bar's list of the storybook's keys.
    fn help_button(self: &Rc<Self>) -> gtk::MenuButton {
        let grid = gtk::Grid::builder()
            .row_spacing(6)
            .column_spacing(18)
            .margin_start(12)
            .margin_end(12)
            .margin_top(12)
            .margin_bottom(12)
            .build();
        for (i, (keys, what)) in KEYS.iter().enumerate() {
            let keys = gtk::Label::builder()
                .label(
                    gtk::accelerator_parse(*keys)
                        .map(|(key, mods)| shortcuts::keys_label(key, mods))
                        .unwrap_or_default(),
                )
                .halign(gtk::Align::End)
                .css_classes(["dim-label"])
                .build();
            grid.attach(&keys, 0, i as i32, 1, 1);
            grid.attach(&gtk::Label::builder().label(*what).xalign(0.0).build(), 1, i as i32, 1, 1);
        }
        gtk::MenuButton::builder()
            .icon_name("input-keyboard-symbolic")
            .tooltip_text("Keys")
            .popover(&gtk::Popover::builder().child(&grid).build())
            .build()
    }

    fn add_shortcuts(self: &Rc<Self>) {
        let controller = gtk::ShortcutController::new();
        let add = |keys: &str, run: fn(&Rc<Book>)| {
            let weak = Rc::downgrade(self);
            let action = gtk::CallbackAction::new(move |_, _| {
                if let Some(book) = weak.upgrade() {
                    run(&book);
                }
                glib::Propagation::Stop
            });
            controller.add_shortcut(gtk::Shortcut::new(gtk::ShortcutTrigger::parse_string(keys), Some(action)));
        };
        add("<Control>f", |book| {
            book.search.grab_focus();
        });
        add("<Alt>Down", |book| book.step(1));
        add("<Alt>Up", |book| book.step(-1));
        add("<Control>1", |book| book.sides[0].set_active(!book.sides[0].is_active()));
        add("<Control>2", |book| book.sides[1].set_active(!book.sides[1].is_active()));
        add("<Control>d", |book| book.toggle_global("dark"));
        add("<Control>l", |book| book.toggle_global("outline"));
        add("<Control>m", |book| book.toggle_global("measure"));
        add("<Control>r", |book| book.rebuild());
        add("<Control>s", |book| book.save_png());
        add("<Control><Shift>c", |book| book.copy_command());
        add("<Control>plus|<Control>equal|<Control>KP_Add", |book| book.zoom_by(1.0));
        add("<Control>minus|<Control>KP_Subtract", |book| book.zoom_by(-1.0));
        add("<Control>0", |book| book.set_global("zoom", "100"));
        add("<Control><Shift>i", |_| gtk::Window::set_interactive_debugging(true));
        add("<Control>q|<Control>w", |book| book.window.close());
        self.window.add_controller(controller);
    }

    /// Dragging the handle beside the story sets the width it has.
    fn follow_handle(self: &Rc<Self>, handle: &gtk::Box) {
        let drag = gtk::GestureDrag::new();
        let from = Rc::new(Cell::new(0));
        let weak = Rc::downgrade(self);
        let start = from.clone();
        drag.connect_drag_begin(move |_, _, _| {
            if let Some(book) = weak.upgrade() {
                start.set(book.frame.width());
            }
        });
        let weak = Rc::downgrade(self);
        drag.connect_drag_update(move |_, dx, _| {
            if let Some(book) = weak.upgrade() {
                let zoom = book.globals.borrow().number("zoom").max(100.0) / 100.0;
                let width = (from.get() as f64 + dx / zoom).round().max(16.0);
                book.set_global("width", &width.to_string());
            }
        });
        handle.add_controller(drag);
    }

    /// While measuring, the widget under the pointer is marked out, and
    /// the footer says what it is and how big.
    fn follow_measure(self: &Rc<Self>, scroller: &gtk::ScrolledWindow) {
        let weak = Rc::downgrade(self);
        self.overlay.connect_get_child_position(move |_, child| {
            let book = weak.upgrade()?;
            (child == book.measured.upcast_ref::<gtk::Widget>()).then(|| book.measuring.get()).flatten()
        });
        let motion = gtk::EventControllerMotion::new();
        let weak = Rc::downgrade(self);
        let pointed = scroller.downgrade();
        motion.connect_motion(move |_, x, y| {
            let (Some(book), Some(scroller)) = (weak.upgrade(), pointed.upgrade()) else { return };
            if !book.globals.borrow().on("measure") {
                return;
            }
            let picked = scroller.pick(x, y, gtk::PickFlags::DEFAULT).filter(|w| w.is_ancestor(&book.stage));
            let Some(picked) = picked else {
                book.measured.set_visible(false);
                return;
            };
            let Some(bounds) = picked.compute_bounds(&book.overlay) else { return };
            book.measuring.set(Some(gdk::Rectangle::new(
                bounds.x().round() as i32,
                bounds.y().round() as i32,
                bounds.width().round().max(1.0) as i32,
                bounds.height().round().max(1.0) as i32,
            )));
            book.measured.set_visible(true);
            book.measured.queue_resize();
            let classes: String = picked.css_classes().iter().map(|c| format!(".{c}")).collect();
            let name = picked.widget_name();
            let named = match name.as_str() == picked.type_().name() {
                true => String::new(),
                false => format!(" #{name}"),
            };
            book.status.set_label(&format!("{}{named}  {}{classes}", picked.type_().name(), picked.css_name()));
            book.size.set_label(&format!("{} × {}", picked.width(), picked.height()));
        });
        let weak = Rc::downgrade(self);
        motion.connect_leave(move |_| {
            if let Some(book) = weak.upgrade() {
                book.measured.set_visible(false);
                book.show_status();
            }
        });
        scroller.add_controller(motion);
    }

    /// The panel's pages count what came while they weren't in sight.
    fn follow_panel(self: &Rc<Self>, actions: &gtk::Box, log: &gtk::Box) {
        let weak = Rc::downgrade(self);
        let (actions, log) = (actions.clone(), log.clone());
        self.panel.connect_visible_child_notify(move |panel| {
            if let Some(child) = panel.visible_child() {
                let page = panel.page(&child);
                page.set_badge_number(0);
                page.set_needs_attention(false);
            }
            if let Some(book) = weak.upgrade() {
                book.keep();
            }
            let _ = (&actions, &log);
        });
    }

    fn acted(&self, what: &str) {
        let at = self.status.label();
        add_to_feed(&self.actions, None, what, &at);
        self.count_unseen("actions", false);
    }

    fn log(&self, how: Said, said: &str) {
        let icon = match how {
            Said::Note => "dialog-information-symbolic",
            Said::Warning => "dialog-warning-symbolic",
            Said::Error => "dialog-error-symbolic",
        };
        let component = &self.components[self.shown.get().component()];
        let at = match self.shown.get() {
            Shown::Docs(_) => component.id(),
            Shown::Story(_, s) => component.story_id(s),
        };
        add_to_feed(&self.logged, Some(icon), said, &at);
        if how != Said::Note {
            self.warned.borrow_mut().push(said.to_string());
            let shown = self.shown.get();
            let worst = self.marks.borrow().get(&shown).copied().max(Some(how));
            self.mark(shown, worst);
        }
        self.count_unseen("log", how != Said::Note);
    }

    /// Counts one more on page `name` of the panel, unless it's in sight.
    fn count_unseen(&self, name: &str, urgent: bool) {
        let Some(child) = self.panel.child_by_name(name) else { return };
        if self.panel.visible_child_name().as_deref() == Some(name) && self.sides[1].is_active() {
            return;
        }
        let page = self.panel.page(&child);
        page.set_badge_number(page.badge_number() + 1);
        if urgent {
            page.set_needs_attention(true);
        }
    }

    /// The controls of story `s` of component `c`, under its name and
    /// what its component is, with the button that sets them back.
    fn story_panel(self: &Rc<Self>, c: usize, s: usize) -> gtk::Widget {
        let component = &self.components[c];
        let story = &component.stories[s];
        let page = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(12)
            .css_classes(["storybook-panel"])
            .build();
        let head = gtk::Box::builder().spacing(6).build();
        head.append(
            &gtk::Label::builder()
                .label(story.name)
                .css_classes(["title-4"])
                .xalign(0.0)
                .hexpand(true)
                .wrap(true)
                .build(),
        );
        let reset = gtk::Button::builder()
            .icon_name("edit-undo-symbolic")
            .tooltip_text("Set the args back to what the story has")
            .css_classes(["flat"])
            .valign(gtk::Align::Center)
            .build();
        let weak = Rc::downgrade(self);
        reset.connect_clicked(move |_| {
            if let Some(book) = weak.upgrade() {
                let shown = book.shown.get();
                book.show(shown, &[]);
            }
        });
        head.append(&reset);
        page.append(&head);
        if !component.about.is_empty() {
            page.append(
                &gtk::Label::builder().label(component.about).wrap(true).xalign(0.0).css_classes(["dim-label"]).build(),
            );
        }
        let args = self.args.borrow().clone();
        let mut rows = Vec::new();
        let mut groups: Vec<(&str, adw::PreferencesGroup)> = Vec::new();
        for arg in &component.args {
            if groups.last().is_none_or(|(g, _)| *g != arg.group) {
                let group = adw::PreferencesGroup::builder()
                    .title(if arg.group.is_empty() { "Args" } else { arg.group })
                    .build();
                page.append(&group);
                groups.push((arg.group, group));
            }
            let weak = Rc::downgrade(self);
            let row = control(arg, &args, move |key, value| {
                if let Some(book) = weak.upgrade() {
                    book.args.borrow_mut().set(key, &value);
                    book.mark_rows();
                    book.refresh(key);
                }
            });
            if let Some((_, group)) = groups.last() {
                group.add(&row);
            }
            rows.push((arg.clone(), row));
        }
        if component.args.is_empty() {
            page.append(
                &gtk::Label::builder()
                    .label("It has no args of its own: the globals in the toolbar change it.")
                    .wrap(true)
                    .xalign(0.0)
                    .css_classes(["dim-label"])
                    .build(),
            );
        } else if story.render.is_some() {
            page.append(
                &gtk::Label::builder()
                    .label("This story shows several at once: some args may change none of them.")
                    .wrap(true)
                    .xalign(0.0)
                    .css_classes(["dim-label", "caption"])
                    .build(),
            );
        }
        // Filled once it's built (see `show_changes`).
        let changes =
            gtk::Label::builder().wrap(true).xalign(0.0).visible(false).css_classes(["dim-label", "caption"]).build();
        page.append(&changes);
        *self.changes.borrow_mut() = Some(changes);
        // The globals it sets, which the toolbar's then don't change.
        let globals = storybook_globals();
        let sets: Vec<String> = story
            .args
            .iter()
            .filter_map(|(key, value)| {
                let global = globals.iter().find(|g| g.key == *key)?;
                let value = match *value {
                    "true" => "on",
                    "false" => "off",
                    value => value,
                };
                Some(format!("{}: {value}", global.title))
            })
            .collect();
        if !sets.is_empty() {
            page.append(
                &gtk::Label::builder()
                    .label(format!("It sets these over the toolbar's:\n{}", sets.join("\n")))
                    .wrap(true)
                    .xalign(0.0)
                    .css_classes(["dim-label", "caption"])
                    .build(),
            );
        }
        *self.rows.borrow_mut() = rows;
        *self.reset.borrow_mut() = Some(reset);
        self.mark_rows();
        page.upcast()
    }

    /// Shows the controls that matter as the args are now, marks those
    /// set otherwise than the story has them, and whether there are any.
    fn mark_rows(&self) {
        let Shown::Story(c, s) = self.shown.get() else { return };
        let start = self.components[c].story_args(s);
        let args = self.args.borrow();
        let mut changed = false;
        for (arg, row) in self.rows.borrow().iter() {
            row.set_visible(arg.shown(&args));
            let differs = args.get(arg.key) != start.get(arg.key);
            changed |= differs;
            match differs {
                true => row.add_css_class("changed"),
                false => row.remove_css_class("changed"),
            }
        }
        if let Some(reset) = self.reset.borrow().as_ref() {
            reset.set_sensitive(changed);
        }
    }

    /// The panel beside a component's page: what its args are, and what
    /// they start at, as Storybook's docs list them.
    fn docs_panel(self: &Rc<Self>, c: usize) -> gtk::Widget {
        let component = &self.components[c];
        let page = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(12)
            .css_classes(["storybook-panel"])
            .build();
        page.append(&gtk::Label::builder().label(component.title).css_classes(["title-4"]).xalign(0.0).build());
        page.append(
            &gtk::Label::builder()
                .label("The page shows every story at once. Pick one to set its args.")
                .wrap(true)
                .xalign(0.0)
                .css_classes(["dim-label"])
                .build(),
        );
        let mut groups: Vec<(&str, adw::PreferencesGroup)> = Vec::new();
        for arg in &component.args {
            if groups.last().is_none_or(|(g, _)| *g != arg.group) {
                let group = adw::PreferencesGroup::builder()
                    .title(if arg.group.is_empty() { "Args" } else { arg.group })
                    .build();
                page.append(&group);
                groups.push((arg.group, group));
            }
            let row =
                adw::ActionRow::builder().title(arg.title).subtitle(described(arg)).subtitle_selectable(true).build();
            if let Some((_, group)) = groups.last() {
                group.add(&row);
            }
        }
        page.upcast()
    }

    /// A component's page: what it is, then each of its stories, named,
    /// with a button to it.
    fn docs_page(self: &Rc<Self>, c: usize, globals: &Args) -> gtk::Widget {
        let component = &self.components[c];
        let page = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(6)
            .hexpand(true)
            .css_classes(["storybook-docs"])
            .build();
        page.append(
            &gtk::Label::builder()
                .label(component.section)
                .xalign(0.0)
                .css_classes(["caption-heading", "dim-label"])
                .build(),
        );
        page.append(&gtk::Label::builder().label(component.title).xalign(0.0).css_classes(["title-1"]).build());
        if !component.about.is_empty() {
            page.append(
                &gtk::Label::builder()
                    .label(component.about)
                    .xalign(0.0)
                    .wrap(true)
                    .max_width_chars(90)
                    .margin_bottom(12)
                    .build(),
            );
        }
        // A grid has the stories that set args, each as small as its
        // widget; those that render themselves, being several widgets at
        // once, take the page's width under it.
        let grid = gtk::FlowBox::builder()
            .selection_mode(gtk::SelectionMode::None)
            .max_children_per_line(8)
            .column_spacing(12)
            .row_spacing(12)
            .valign(gtk::Align::Start)
            .build();
        let wide = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(12).build();
        for (s, story) in component.stories.iter().enumerate() {
            let card = gtk::Box::builder()
                .orientation(gtk::Orientation::Vertical)
                .css_classes(["card", "storybook-card"])
                .build();
            let head = gtk::Box::builder().spacing(6).css_classes(["head"]).build();
            head.append(
                &gtk::Label::builder().label(story.name).xalign(0.0).hexpand(true).css_classes(["heading"]).build(),
            );
            let go = gtk::Button::builder()
                .icon_name("go-next-symbolic")
                .tooltip_text("Open this story")
                .css_classes(["flat", "circular"])
                .build();
            let weak = Rc::downgrade(self);
            go.connect_clicked(move |_| {
                if let Some(book) = weak.upgrade() {
                    book.show(Shown::Story(c, s), &[]);
                }
            });
            if story.args.iter().any(|(key, _)| WINDOW_WIDE.contains(key)) {
                head.append(
                    &gtk::Label::builder()
                        .label("Its look shows once it's open")
                        .tooltip_text("It sets how the window draws panes, which this page draws as the toolbar says")
                        .css_classes(["caption", "dim-label"])
                        .build(),
                );
            }
            head.append(&go);
            card.append(&head);
            let well = gtk::Box::builder()
                .orientation(gtk::Orientation::Vertical)
                .css_classes(["storybook-well"])
                .vexpand(true)
                .build();
            set_backdrop(well.upcast_ref(), component.backdrop);
            let built = self.build(c, s, &component.story_args(s), globals);
            let in_grid = component.docs == Docs::Grid && story.render.is_none();
            // A story wider than the page scrolls in its card, where it
            // would widen the page past the stage.
            let shown = gtk::ScrolledWindow::builder()
                .vscrollbar_policy(gtk::PolicyType::Never)
                .propagate_natural_height(true)
                .propagate_natural_width(in_grid)
                .child(&built)
                .build();
            let centered = in_grid || component.frame == Frame::Centered;
            built.set_halign(if centered { gtk::Align::Center } else { gtk::Align::Start });
            built.set_valign(if centered { gtk::Align::Center } else { gtk::Align::Start });
            built.set_vexpand(true);
            well.append(&shown);
            card.append(&well);
            if in_grid {
                grid.append(&card);
                if let Some(child) = card.parent() {
                    child.set_focusable(false);
                }
            } else {
                card.set_halign(gtk::Align::Fill);
                wide.append(&card);
            }
            if let Some(play) = story.play {
                built.add_tick_callback(move |built, _| {
                    play(built);
                    glib::ControlFlow::Break
                });
            }
        }
        if grid.first_child().is_some() {
            page.append(&grid);
        }
        if wide.first_child().is_some() {
            page.append(&wide);
        }
        page.upcast()
    }

    /// The command that opens what's shown as it is now.
    pub(super) fn command(&self) -> String {
        let component = &self.components[self.shown.get().component()];
        let program = std::env::current_exe().map(|p| p.display().to_string()).unwrap_or("insulr-app".into());
        let mut words = vec![program, "--storybook".into()];
        match self.shown.get() {
            Shown::Docs(_) => words.push(component.id()),
            Shown::Story(_, s) => {
                words.push(component.story_id(s));
                let start = component.story_args(s);
                let args = self.args.borrow();
                let mut changed: Vec<(&String, &String)> =
                    args.0.iter().filter(|(k, v)| start.get(k) != v.as_str()).collect();
                changed.sort();
                for (key, value) in changed {
                    words.extend(["--set".into(), format!("{key}={value}")]);
                }
            }
        }
        let start = Args::of(&storybook_globals());
        let globals = self.globals.borrow();
        let mut changed: Vec<(&String, &String)> =
            globals.0.iter().filter(|(k, v)| start.get(k) != v.as_str()).collect();
        changed.sort();
        for (key, value) in changed {
            match (key.as_str(), value.as_str()) {
                ("dark", "true") => words.push("--dark".into()),
                _ => words.extend(["--set".into(), format!("{key}={value}")]),
            }
        }
        words.iter().map(|w| quoted(w)).collect::<Vec<_>>().join(" ")
    }

    fn copy_command(&self) {
        self.window.clipboard().set_text(&self.command());
        self.toasts.add_toast(adw::Toast::builder().title("Copied the command that opens this").timeout(2).build());
    }

    fn save_png(self: &Rc<Self>) {
        let shown: gtk::Widget = match self.shown.get() {
            Shown::Story(..) => self.frame.clone().upcast(),
            Shown::Docs(_) => self.stage.clone().upcast(),
        };
        let texture = match texture_of(&shown) {
            Ok(texture) => texture,
            Err(e) => {
                log(Said::Error, format!("Couldn't save it: {e}"));
                return;
            }
        };
        let id = self.status.label().replace('/', "--");
        let dialog = gtk::FileDialog::builder().title("Save as a PNG").initial_name(format!("{id}.png")).build();
        let toasts = self.toasts.clone();
        dialog.save(Some(&self.window), gio::Cancellable::NONE, move |file| {
            let Some(path) = file.ok().and_then(|f| f.path()) else { return };
            match texture.save_to_png(&path) {
                Ok(()) => toasts
                    .add_toast(crate::dialogs::plain_toast(&format!("Saved {}", path.display())).timeout(3).build()),
                Err(e) => log(Said::Error, format!("Couldn't save {}: {e}", path.display())),
            }
        });
    }

    /// Remembers what's shown, the globals and the sides, for the next
    /// time it opens.
    fn keep(&self) {
        if !self.keeps {
            return;
        }
        let component = &self.components[self.shown.get().component()];
        let [outer, inner] = &self.panes;
        let kept = Kept {
            shown: Some(match self.shown.get() {
                Shown::Docs(_) => component.id(),
                Shown::Story(_, s) => component.story_id(s),
            }),
            globals: self.globals.borrow().0.clone(),
            open: self.open.borrow().iter().map(|c| self.components[*c].id()).collect(),
            stories_hidden: !self.sides[0].is_active(),
            panel_hidden: !self.sides[1].is_active(),
            panel_page: self.panel.visible_child_name().map(|n| n.to_string()),
            list_width: Some(outer.position()).filter(|p| *p > 0),
            panel_width: Some(inner.width() - inner.position()).filter(|w| *w > 0 && inner.width() > 0),
        };
        kept.save();
    }
}

/// `word` as a shell reads it as one word.
fn quoted(word: &str) -> String {
    match word.chars().all(|c| c.is_ascii_alphanumeric() || "-_./=:,+%".contains(c)) && !word.is_empty() {
        true => word.to_string(),
        false => format!("'{}'", word.replace('\'', r"'\''")),
    }
}

/// What `arg` is and what it starts at, as a component's page lists it.
fn described(arg: &Arg) -> String {
    let can = match arg.kind {
        Kind::Choice(choices) => format!("one of {}", choices.join(", ")),
        Kind::Switch => "on or off".into(),
        Kind::Number(min, max) => format!("{min} to {max}"),
        Kind::Text => "text".into(),
        Kind::Color => "a color, or the theme's".into(),
    };
    let start = match (arg.kind, arg.start.as_str()) {
        (_, "") => "nothing".to_string(),
        (Kind::Switch, "true") => "on".into(),
        (Kind::Switch, _) => "off".into(),
        (_, start) => format!("“{start}”"),
    };
    let when = match arg.when {
        // Every count from one up reads as more than none.
        Some((key, values))
            if values.len() > 2 && values.iter().enumerate().all(|(i, v)| *v == (i + 1).to_string()) =>
        {
            format!(", while {key} is more than 0")
        }
        Some((key, values)) => format!(", while {key} is {}", values.join(" or ")),
        None => String::new(),
    };
    format!("{} · {can} · starts at {start}{when}", arg.key)
}

/// What a panic said, as `catch_unwind` caught it.
fn panicked(panic: &(dyn std::any::Any + Send)) -> String {
    panic
        .downcast_ref::<&str>()
        .map(|s| s.to_string())
        .or_else(|| panic.downcast_ref::<String>().cloned())
        .unwrap_or_else(|| "it panicked".into())
}

/// Puts `widget` on `backdrop`'s colors.
fn set_backdrop(widget: &gtk::Widget, backdrop: Backdrop) {
    for (class, on) in
        [("on-window", Backdrop::Window), ("on-sidebar", Backdrop::Sidebar), ("on-terminal", Backdrop::Terminal)]
    {
        match backdrop == on {
            true => widget.add_css_class(class),
            false => widget.remove_css_class(class),
        }
    }
}

/// The row that sets `arg`, as `args` has it now, calling `changed` with
/// its key and value as it's changed.
fn control(arg: &Arg, args: &Args, changed: impl Fn(&'static str, String) + 'static) -> gtk::Widget {
    let key = arg.key;
    match arg.kind {
        Kind::Choice(choices) => {
            let row = adw::ComboRow::builder().title(arg.title).model(&gtk::StringList::new(choices)).build();
            row.set_selected(choices.iter().position(|c| *c == args.get(key)).unwrap_or(0) as u32);
            row.connect_selected_notify(move |row| changed(key, choices[row.selected() as usize].to_string()));
            row.upcast()
        }
        Kind::Switch => {
            let row = adw::SwitchRow::builder().title(arg.title).active(args.on(key)).build();
            row.connect_active_notify(move |row| changed(key, row.is_active().to_string()));
            row.upcast()
        }
        Kind::Number(min, max) => {
            let row = adw::SpinRow::with_range(min, max, 1.0);
            row.set_title(arg.title);
            row.set_value(args.number(key));
            row.connect_value_notify(move |row| changed(key, row.value().to_string()));
            row.upcast()
        }
        Kind::Text => {
            let row = adw::EntryRow::builder().title(arg.title).text(args.get(key)).build();
            row.connect_changed(move |row| changed(key, row.text().to_string()));
            row.upcast()
        }
        Kind::Color => {
            let row = adw::ActionRow::builder().title(arg.title).build();
            let value = args.get(key);
            row.set_subtitle(if value.is_empty() { "The theme's" } else { value });
            let button = gtk::ColorDialogButton::new(Some(gtk::ColorDialog::new()));
            button.set_valign(gtk::Align::Center);
            if let Ok(rgba) = gdk::RGBA::parse(value) {
                button.set_rgba(&rgba);
            }
            let clear = gtk::Button::builder()
                .icon_name("edit-clear-symbolic")
                .tooltip_text("The theme's")
                .valign(gtk::Align::Center)
                .css_classes(["flat"])
                .build();
            row.add_suffix(&button);
            row.add_suffix(&clear);
            let changed = Rc::new(changed);
            let told = changed.clone();
            let subtitle = row.downgrade();
            button.connect_rgba_notify(move |button| {
                let rgba = button.rgba();
                let hex = |v: f32| (v * 255.0).round().clamp(0.0, 255.0) as u8;
                let value = format!("#{:02x}{:02x}{:02x}", hex(rgba.red()), hex(rgba.green()), hex(rgba.blue()));
                if let Some(row) = subtitle.upgrade() {
                    row.set_subtitle(&value);
                }
                told(key, value);
            });
            let subtitle = row.downgrade();
            clear.connect_clicked(move |_| {
                if let Some(row) = subtitle.upgrade() {
                    row.set_subtitle("The theme's");
                }
                changed(key, String::new());
            });
            row.upcast()
        }
    }
}

/// The storybook's keys, as its Keys menu lists them.
const KEYS: &[(&str, &str)] = &[
    ("<Control>f", "Find a component or story"),
    ("<Alt>Down", "The next in the list"),
    ("<Alt>Up", "The one before"),
    ("Left", "Close the component, or go up to it"),
    ("Right", "Open the component"),
    ("<Control>1", "Show or hide the list"),
    ("<Control>2", "Show or hide the panel"),
    ("<Control>d", "Light or dark"),
    ("<Control>l", "Outline every widget"),
    ("<Control>m", "Measure"),
    ("<Control>plus", "Zoom in"),
    ("<Control>minus", "Zoom out"),
    ("<Control>0", "Zoom to 100%"),
    ("<Control>r", "Build the story again"),
    ("<Control>s", "Save it as a PNG"),
    ("<Control><Shift>c", "Copy the command that opens it"),
    ("<Control><Shift>i", "GTK Inspector"),
];

/// All of `widget` as drawn, on the window's color as it shows.
pub(super) fn texture_of(widget: &gtk::Widget) -> Result<gdk::Texture, String> {
    let paintable = gtk::WidgetPaintable::new(Some(widget));
    let (width, height) = (widget.width() as f64, widget.height() as f64);
    if width < 1.0 || height < 1.0 {
        return Err("it has no size".into());
    }
    let snapshot = gtk::Snapshot::new();
    let background = if adw::StyleManager::default().is_dark() { "#222226" } else { "#fafafb" };
    let background = gdk::RGBA::parse(background).unwrap_or(gdk::RGBA::WHITE);
    let bounds = gtk::graphene::Rect::new(0.0, 0.0, width as f32, height as f32);
    snapshot.append_color(&background, &bounds);
    paintable.snapshot(&snapshot, width, height);
    let node = snapshot.to_node().ok_or("nothing was drawn")?;
    let renderer = widget.native().and_then(|n| n.renderer()).ok_or("no renderer")?;
    Ok(renderer.render_texture(&node, Some(&bounds)))
}
