//! Viewers: a Markdown file shown as GitHub renders it, a CSV or TSV file
//! as a table, or an image, video, audio file or PDF as a browser shows it,
//! and shown again each time it changes. The pane opens on a launcher with the files it shows in the
//! folder it starts in: the shell's, when split from a terminal, else the
//! workspace's source folder or your home.
//!
//! Pages come from the `insulr-view:` scheme, whose URIs are file paths
//! (`insulr-view:///home/me/app/README.md`), so relative links and images
//! work as they do on GitHub. A Markdown file is rendered by `render`, or by
//! GitHub's API (`github`) when the pane is set to; a CSV or TSV file shows
//! as a table (`table`); a folder lists its files above its README; an
//! image, video or audio file gets a page of its own (`media`); other text
//! shows as highlighted source; anything else is
//! served as it is, or opened in its own app when WebKit can't show it. Web
//! links open in a browser pane.
//!
//! The view runs no scripts from pages, and each comes with a policy that
//! allows it none, should one get in all the same (`POLICY`). `page.js`, and
//! Mermaid and MathJax when a page has diagrams or math, run in a script
//! world of their own, which the policy leaves alone. PDFs are the
//! exception: WebKit shows them with PDF.js, which runs from the markup of
//! a frame of its own.

mod github;
mod media;
mod render;
mod server;
mod table;

use std::cell::{Cell, RefCell};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::rc::{Rc, Weak};
use std::sync::LazyLock;
use std::time::{Duration, Instant};

use adw::prelude::*;
use gtk::{gdk, gio, glib};
use insulr_core::api::Status;
use webkit::prelude::*;
use webkit::soup;

use media::Media;
use render::{Layout, is_markdown};

use crate::data::{Key, keep};
use crate::finder::{self, Finder, Want};
use crate::i18n::{self, Text, gettext, gettext_noop, pgettext, said};
use crate::panes::{self, Host, Kind};
use crate::settings::{MarkdownRenderer, Settings};
use crate::{page_find, shortcuts};

const SCHEME: &str = "insulr-view";
/// The script world `page.js` and the libraries it asks for run in.
const WORLD: &str = "insulr-view";
/// What a page can have: images, video and audio from anywhere, and styles
/// of its own, but no scripts, frames or forms.
const POLICY: &str = "default-src 'none'; img-src insulr-view: http: https: data:; \
    media-src insulr-view: http: https:; style-src 'unsafe-inline'; \
    base-uri 'none'; form-action 'none'; frame-ancestors 'none'";
const PDF: &str = "application/pdf";
/// What a PDF's page can have besides: its Save goes to a blob: address in
/// the frame PDF.js runs in, which counts as a frame's. The page is
/// WebKit's, with nothing of the file's in it.
const PDF_POLICY: &str = "; frame-src blob:";
/// What starts the address of PDF.js's own page.
const PDFJS: &str = "webkit-pdfjs-viewer:";
/// What starts the address of a file that PDF.js made. Only a script of
/// PDF.js's own origin can make one.
const PDFJS_BLOB: &str = "blob:webkit-pdfjs-viewer:";
/// What PDF.js calls a PDF whose name it doesn't know.
const UNNAMED: &str = "document.pdf";
/// Why a file attached to a PDF isn't saved.
// Translators: Comes after a colon, in lower case if your language has it so
// there.
const SAVES_ONLY: Text = gettext_noop("a viewer saves only the PDF it shows");
/// How long after a click or a key in a PDF its Save may come.
const SAVE_WITHIN: Duration = Duration::from_secs(60);
const PANE_KEY: Key<Rc<Pane>> = Key::new("insulr-viewer-pane");
/// On a pane's web view: the pane.
const VIEW_PANE_KEY: Key<Weak<Pane>> = Key::new("insulr-viewer-view-pane");
const PAGE_JS: &str = include_str!("viewer/page.js");
const FOCUS_JS: &str = include_str!("viewer/focus.js");
/// Every page's: Q closes the pane, as it quits `less`, unless it's typed
/// into something on the page.
const QUIT_JS: &str = "addEventListener('keydown', (event) => {\
    if (event.key !== 'q' || event.ctrlKey || event.altKey || event.metaKey || event.defaultPrevented) return;\
    const target = event.target;\
    if (target.isContentEditable || target.closest?.('input, textarea, select')) return;\
    event.preventDefault();\
    window.webkit.messageHandlers.quit.postMessage('');\
  }, true);";
const MERMAID_GZ: &[u8] = include_bytes!("../vendor/mermaid/mermaid.min.js.gz");
const MATHJAX_GZ: &[u8] = include_bytes!("../vendor/mathjax/tex-svg-full.js.gz");
/// How long a file has to stay unchanged before it's shown again: editors
/// save in several steps.
const SETTLE: Duration = Duration::from_millis(150);
/// The most files the launcher offers.
const OFFERED: usize = 12;
/// Larger files are served as they are rather than shown as source. Of
/// larger Markdown and tables, the start is shown.
const SOURCE_LIMIT: u64 = 4 << 20;
/// What's a long line, in bytes, where a file is cut.
const LONG_LINE: usize = 64 << 10;

#[derive(Clone)]
pub struct Env {
    /// `None` for the host view.
    pub workspace: Option<String>,
    pub host: Host,
    pub status: Rc<RefCell<Status>>,
    pub settings: Rc<RefCell<Settings>>,
    /// Opens a web link in a browser pane.
    pub open_url: Rc<dyn Fn(&str)>,
    pub toast: Rc<dyn Fn(&str)>,
    /// Shows a file with the viewer the preferences give for Other, when it
    /// takes that file: in place of the viewer pane given, or beside it.
    /// False when it doesn't.
    pub open_custom: Rc<OpenCustom>,
}

/// Shows a file with the viewer for Other, given the viewer pane, the file,
/// and whether it goes in the pane's place.
pub type OpenCustom = dyn Fn(&gtk::Widget, &Path, bool) -> bool;

struct Pane {
    env: Env,
    leaf: glib::WeakRef<gtk::Box>,
    stack: gtk::Stack,
    view: webkit::WebView,
    /// Says why a page isn't GitHub's rendering when that was asked for.
    banner: adw::Banner,
    back: gtk::Button,
    forward: gtk::Button,
    /// Checked while Markdown goes through GitHub's API. It starts as
    /// Preferences say, and the pane's menu switches it for this pane.
    github: gio::SimpleAction,
    /// Checked while a Markdown or tabular file shows as source.
    source: gio::SimpleAction,
    /// Checked while long lines of code and source wrap rather than scroll
    /// sideways. It starts as Preferences say, and the pane's menu switches
    /// it for this pane.
    wrap: gio::SimpleAction,
    /// Checked while pages fill the pane rather than keep to the page width
    /// Preferences give. It starts and switches as `wrap` does.
    full_width: gio::SimpleAction,
    /// What Preferences said of wrapping and full width when the pane last
    /// looked, so a change there reaches the pane and other changes leave
    /// its own switches be.
    preferred: Cell<(bool, bool)>,
    /// The style sheet that lays pages out as those say, and its rules (see
    /// `layout_css`).
    style: RefCell<Option<(String, webkit::UserStyleSheet)>>,
    /// Save the page shown as a file of its own; only pages of our own.
    export: [gio::SimpleAction; 2],
    /// The folder the launcher lists.
    folder: PathBuf,
    /// Why the page being loaded isn't GitHub's rendering, when it was
    /// asked for; shown once it has loaded.
    problem: RefCell<Option<String>>,
    /// Watches what the page shows, to show it again when it changes.
    monitor: RefCell<Option<gio::FileMonitor>>,
    settle: RefCell<Option<glib::SourceId>>,
    /// Counts refreshes, so a slow one doesn't replace a newer one.
    refreshes: Cell<u64>,
    /// When a button or a key was last pressed in the page shown.
    pressed: Cell<Option<Instant>>,
}

thread_local! {
    /// Every pane, so a theme change can show their pages again.
    static PANES: RefCell<Vec<Weak<Pane>>> = const { RefCell::new(Vec::new()) };
    /// Pages fetch remote images without cookies.
    static SESSION: webkit::NetworkSession = {
        let session = webkit::NetworkSession::new_ephemeral();
        crate::window::follow_downloads(&session, save_as);
        session
    };
}

/// A viewer on its launcher, listing `dir`; with `file`, showing it.
pub fn new(env: &Env, dir: Option<String>, file: Option<&Path>) -> gtk::Widget {
    register_scheme();
    let view = new_view();
    set_scrolling(&view, &env.settings.borrow());
    let (github, wrap, full_width) = {
        let settings = env.settings.borrow();
        (settings.markdown_renderer == MarkdownRenderer::GitHub, settings.viewer_wrap_lines, settings.viewer_full_width)
    };
    let banner = adw::Banner::builder().button_label(gettext("Render Locally")).use_markup(false).build();
    let stack = gtk::Stack::builder().hexpand(true).vexpand(true).hhomogeneous(false).vhomogeneous(false).build();
    let body = gtk::Box::new(gtk::Orientation::Vertical, 0);
    body.append(&banner);
    body.append(&stack);
    // On what a preview of the pane shows too, unlike the leaf's.
    body.add_controller(gtk::ShortcutController::for_model(&shortcuts::after_page_shortcuts()));
    let leaf = panes::new_leaf(Kind::Viewer, &body, &env.host);

    let tool = |icon: &str, tip: &str| {
        gtk::Button::builder()
            .icon_name(icon)
            .tooltip_text(tip)
            .css_classes(["flat", "pane-button"])
            .visible(false)
            .build()
    };
    let back = tool("go-previous-symbolic", &pgettext("a browser's button", "Back"));
    let forward = tool("go-next-symbolic", &pgettext("a browser's button", "Forward"));
    let file_menu = gio::Menu::new();
    file_menu.append(Some(&gettext("Open File…")), Some("viewer.open"));
    file_menu.append(Some(&gettext("Edit in an Editor")), Some("pane.edit-or-view"));
    file_menu.append(Some(&gettext("Open With Another App…")), Some("viewer.external"));
    file_menu.append(Some(&pgettext("a browser's button", "Reload")), Some("viewer.reload"));
    let page = gio::Menu::new();
    page.append(Some(&gettext("Find in the Page…")), Some("viewer.find"));
    page.append(Some(&gettext("Send Selection to a Terminal…")), Some("pane.send-selection"));
    page.append(Some(&gettext("Show Source")), Some("viewer.source"));
    page.append(Some(&gettext("Wrap Long Lines")), Some("viewer.wrap"));
    page.append(Some(&gettext("Full Width")), Some("viewer.full-width"));
    page.append(Some(&gettext("Render with GitHub")), Some("viewer.github"));
    let export = gio::Menu::new();
    export.append(Some(&gettext("Export as HTML…")), Some("viewer.export-html"));
    export.append(Some(&gettext("Export as PNG…")), Some("viewer.export-png"));
    panes::add_menu_section(leaf.upcast_ref(), &export);
    panes::add_menu_section(leaf.upcast_ref(), &file_menu);
    panes::add_menu_section(leaf.upcast_ref(), &page);
    panes::add_control(leaf.upcast_ref(), &back);
    panes::add_control(leaf.upcast_ref(), &forward);
    panes::set_title(leaf.upcast_ref(), Kind::Viewer.title(), &env.host);

    let folder =
        dir.map(PathBuf::from).filter(|d| d.is_dir()).or_else(|| source_folder(env)).unwrap_or_else(glib::home_dir);
    let pane = Rc::new(Pane {
        env: env.clone(),
        leaf: leaf.downgrade(),
        stack,
        view,
        banner,
        back,
        forward,
        github: gio::SimpleAction::new_stateful("github", None, &github.to_variant()),
        source: gio::SimpleAction::new_stateful("source", None, &false.to_variant()),
        wrap: gio::SimpleAction::new_stateful("wrap", None, &wrap.to_variant()),
        full_width: gio::SimpleAction::new_stateful("full-width", None, &full_width.to_variant()),
        preferred: Cell::new((wrap, full_width)),
        style: RefCell::default(),
        export: [gio::SimpleAction::new("export-html", None), gio::SimpleAction::new("export-png", None)],
        folder,
        problem: RefCell::default(),
        monitor: RefCell::default(),
        settle: RefCell::default(),
        refreshes: Cell::default(),
        pressed: Cell::default(),
    });
    // The leaf owns the pane state; everything else holds weak references.
    PANE_KEY.set(&leaf, pane.clone());
    VIEW_PANE_KEY.set(&pane.view, Rc::downgrade(&pane));
    PANES.with(|p| {
        let mut p = p.borrow_mut();
        p.retain(|w| w.upgrade().is_some());
        p.push(Rc::downgrade(&pane));
    });
    pane.stack.add_named(&pane.launcher(), Some("launcher"));
    let page = gtk::Box::new(gtk::Orientation::Vertical, 0);
    page.append(&page_find::bar_for(&pane.view));
    page.append(&pane.view);
    pane.stack.add_named(&page, Some("view"));
    pane.connect(&leaf);
    pane.restyle();
    match file {
        Some(file) => pane.show(file),
        None => pane.stack.set_visible_child_name("launcher"),
    }
    leaf.upcast()
}

/// What to call a file a page downloads, or why it isn't saved. PDF.js calls
/// the PDF it's given document.pdf, so that's called what the file shown is.
/// One picked with its own Open keeps its name. It asks for a file that's
/// attached to a PDF the same way, and that's the only other thing of the
/// document's that could go to Downloads.
fn save_as(download: &webkit::Download, suggested: &str) -> Result<String, String> {
    if !download.request().and_then(|r| r.uri()).is_some_and(|uri| uri.starts_with(PDFJS_BLOB)) {
        return Ok(suggested.into());
    }
    if download.response().and_then(|r| r.mime_type()).is_none_or(|mime| mime != PDF) {
        return Err(SAVES_ONLY.get());
    }
    if suggested != UNNAMED {
        return Ok(suggested.into());
    }
    let shown = download.web_view().and_then(|view| pane_of_view(&view)).and_then(|pane| pane.showing());
    let name = shown.and_then(|(path, _)| Some(path.file_name()?.to_string_lossy().into_owned()));
    Ok(name.unwrap_or_else(|| suggested.into()))
}

/// What a PDF that's attached to the one shown is called, when `uri` is of
/// the window PDF.js asks for to show it in. It doesn't ask to save one, as
/// it does for other files.
fn attached(uri: &str) -> Option<String> {
    let (page, query) = uri.split_once('?')?;
    let file = query.strip_prefix("file=").filter(|_| page.starts_with(PDFJS))?;
    let file = String::from_utf8(glib::Uri::unescape_bytes(file, None::<&str>).ok()?.to_vec()).ok()?;
    let (blob, name) = file.split_once('#')?;
    blob.starts_with(PDFJS_BLOB).then(|| name.to_string())
}

fn pane_of(leaf: &gtk::Widget) -> Option<Rc<Pane>> {
    PANE_KEY.get(leaf)
}

fn pane_of_view(view: &webkit::WebView) -> Option<Rc<Pane>> {
    VIEW_PANE_KEY.get(view).and_then(|kept| kept.upgrade())
}

/// What's selected in the viewer at `leaf`, as it's selected.
pub async fn selection(leaf: &gtk::Widget) -> Option<String> {
    let pane = pane_of(leaf)?;
    let value = pane.view.evaluate_javascript_future("insulr.selected()", Some(WORLD), None).await.ok()?;
    Some(value.to_str().to_string()).filter(|text| !text.trim().is_empty())
}

/// Shows `path` in the viewer at `leaf`; false if it isn't one.
pub fn open(leaf: &gtk::Widget, path: &Path) -> bool {
    open_at(leaf, path, None)
}

/// Shows `path` in the viewer at `leaf`, at `line` of it; false if it
/// isn't one.
pub fn open_at(leaf: &gtk::Widget, path: &Path, line: Option<u32>) -> bool {
    let Some(pane) = pane_of(leaf) else { return false };
    pane.show_at(path, line);
    true
}

/// The file or folder the viewer at `leaf` shows, else the folder its
/// launcher lists.
pub fn shown_path(leaf: &gtk::Widget) -> Option<PathBuf> {
    let pane = pane_of(leaf)?;
    Some(pane.showing().map_or_else(|| pane.folder.clone(), |(path, _)| path))
}

/// The folder of what the viewer at `leaf` shows, else the one its
/// launcher lists, for panes split from it.
pub fn directory(leaf: &gtk::Widget) -> Option<String> {
    let pane = pane_of(leaf)?;
    let dir = match pane.showing() {
        Some((path, _)) if path.is_dir() => path,
        Some((path, _)) => path.parent()?.to_owned(),
        None => pane.folder.clone(),
    };
    dir.to_str().map(String::from)
}

/// Applies the viewer's preferences to every pane, each from its own
/// profile's settings.
pub fn apply_all() {
    for pane in PANES.with(|p| p.borrow().iter().filter_map(Weak::upgrade).collect::<Vec<_>>()) {
        set_scrolling(&pane.view, &pane.env.settings.borrow());
        pane.follow_preferences();
    }
}

fn set_scrolling(view: &webkit::WebView, settings: &Settings) {
    if let Some(webkit_settings) = WebViewExt::settings(view) {
        webkit_settings.set_enable_smooth_scrolling(settings.viewer_smooth_scrolling);
    }
}

/// Whether a switch of the pane's menu is on.
fn checked(action: &gio::SimpleAction) -> bool {
    action.state().and_then(|s| s.get::<bool>()).unwrap_or(false)
}

/// The rules a pane's style sheet adds to `page.css`: pages as wide as
/// `width`, or as the pane when `full`, and long lines of code and source
/// wrapped when `wrap`. A user style sheet holds from a page's first
/// layout and changes the page shown in place, but its rules need
/// `!important` to win over the page's own.
fn layout_css(width: u32, full: bool, wrap: bool) -> String {
    let width = if full { "none".to_string() } else { format!("{width}px") };
    // A table is as wide as its columns (see `table`).
    let mut css = format!(".markdown-body:not(.insulr-wide) {{ max-width: {width} !important; }}");
    if wrap {
        // GitHub's rendering puts code straight in its `pre`.
        css.push_str(
            ".markdown-body pre, .markdown-body pre > code \
             { white-space: pre-wrap !important; overflow-wrap: anywhere !important; }",
        );
    } else {
        // WebKit's own page for a text file wraps its lines, and takes
        // minutes over one of some megabytes.
        css.push_str("body > pre:only-child { white-space: pre !important; }");
    }
    css
}

pub fn zoom(leaf: &gtk::Widget, factor: Option<f64>) -> bool {
    let Some(pane) = pane_of(leaf) else { return false };
    let view = &pane.view;
    view.set_zoom_level(factor.map_or(1.0, |f| (view.zoom_level() * f).clamp(0.3, 5.0)));
    true
}

/// Opens the bar that finds text in the page the viewer at `leaf` shows.
/// False if it shows none.
pub fn find(leaf: &gtk::Widget) -> bool {
    pane_of(leaf).is_some_and(|pane| pane.page().map(page_find::open).is_some())
}

/// Opens that bar, or closes it when it's open.
pub fn toggle_find(leaf: &gtk::Widget) -> bool {
    pane_of(leaf).is_some_and(|pane| pane.page().map(page_find::toggle).is_some())
}

fn source_folder(env: &Env) -> Option<PathBuf> {
    let workspace = env.workspace.as_ref()?;
    let status = env.status.borrow();
    status.workspaces.iter().find(|w| &w.name == workspace)?.directory.clone().filter(|s| s.is_dir())
}

/// A view that runs no scripts from its pages (see the module comment),
/// copies what `page.js`'s copy buttons send it, and closes its pane on Q.
fn new_view() -> webkit::WebView {
    let settings = webkit::Settings::new();
    settings.set_enable_javascript_markup(false);
    // WebKit's video and audio controls draw their icons from blob: URLs,
    // which pages of a local scheme can load only with this.
    settings.set_allow_file_access_from_file_urls(true);
    settings.set_enable_back_forward_navigation_gestures(true);
    let manager = webkit::UserContentManager::new();
    manager.register_script_message_handler("copy", Some(WORLD));
    manager.register_script_message_handler("quit", Some(WORLD));
    manager.add_script(&webkit::UserScript::for_world(
        QUIT_JS,
        webkit::UserContentInjectedFrames::TopFrame,
        webkit::UserScriptInjectionTime::Start,
        WORLD,
        &[],
        &[],
    ));
    manager.add_script(&webkit::UserScript::for_world(
        FOCUS_JS,
        webkit::UserContentInjectedFrames::TopFrame,
        webkit::UserScriptInjectionTime::End,
        WORLD,
        &[],
        &[],
    ));
    let view = webkit::WebView::builder()
        .network_session(&SESSION.with(|s| s.clone()))
        .settings(&settings)
        .user_content_manager(&manager)
        .hexpand(true)
        .vexpand(true)
        .build();
    set_background(&view);
    crate::a11y::let_tab_leave(&view);
    let weak = view.downgrade();
    manager.connect_script_message_received(Some("copy"), move |_, value| {
        if let Some(view) = weak.upgrade() {
            view.clipboard().set_text(&value.to_str());
        }
    });
    let weak = view.downgrade();
    manager.connect_script_message_received(Some("quit"), move |_, _| {
        if let Some(view) = weak.upgrade() {
            let _ = view.activate_action("pane.close", None);
        }
    });
    view
}

/// The page's background, so a view in the dark theme doesn't flash white
/// while it loads.
fn set_background(view: &webkit::WebView) {
    let color = if adw::StyleManager::default().is_dark() { render::DARK_BACKGROUND } else { render::LIGHT_BACKGROUND };
    if let Ok(rgba) = gdk::RGBA::parse(color) {
        view.set_background_color(&rgba);
    }
}

/// Serves `insulr-view:` pages to every view, once. Only pages of local
/// schemes can load or link to them, so websites in browser panes can't
/// reach your files through it.
fn register_scheme() {
    thread_local! {
        static DONE: Cell<bool> = const { Cell::new(false) };
    }
    if DONE.replace(true) {
        return;
    }
    let Some(context) = webkit::WebContext::default() else { return };
    if let Some(security) = context.security_manager() {
        security.register_uri_scheme_as_local(SCHEME);
    }
    context.register_uri_scheme(SCHEME, serve);
    // Pages carry the theme's stylesheet, so a new theme loads them again.
    adw::StyleManager::default().connect_dark_notify(|_| {
        for pane in PANES.with(|p| p.borrow().iter().filter_map(Weak::upgrade).collect::<Vec<_>>()) {
            set_background(&pane.view);
            if pane.view.uri().is_some_and(|u| u.starts_with(SCHEME)) {
                pane.view.reload();
            }
        }
    });
}

/// How a page shows its file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Mode {
    /// Markdown rendered, CSV and TSV as tables, a folder's files, other
    /// text as source, and anything else as it is.
    Plain,
    /// A Markdown or tabular file's source.
    Source,
    /// An image, video or audio file on a page of its own (see `media`).
    View,
}

impl Mode {
    /// How `path` shows when nothing else is asked for.
    fn of(path: &Path) -> Mode {
        if path.is_file() && Media::of(&media::mime(path)).is_some() { Mode::View } else { Mode::Plain }
    }

    fn query(self) -> &'static str {
        match self {
            Mode::Plain => "",
            Mode::Source => "?source",
            Mode::View => "?view",
        }
    }
}

/// Files viewers show: Markdown, CSV and TSV, and images, video, audio and
/// PDFs.
pub fn is_viewable(path: &Path) -> bool {
    if is_markdown(path) || table::is_tabular(path) {
        return true;
    }
    let mime = media::mime(path);
    Media::of(&mime).is_some() || mime == PDF
}

/// Whether a viewer shows what's at `path` when it's asked for by name, as
/// a terminal's link: a directory, a file `is_viewable` says it shows, or one
/// of text, which it shows as highlighted source.
pub fn shows(path: &Path) -> bool {
    path.is_dir() || (path.is_file() && (is_viewable(path) || is_text(path)))
}

/// Whether the file at `path` is text, small enough to show as source:
/// there's no NUL in its first few kilobytes.
fn is_text(path: &Path) -> bool {
    let Ok(meta) = std::fs::metadata(path) else { return false };
    if meta.len() > SOURCE_LIMIT {
        return false;
    }
    let mut start = [0u8; 8192];
    let read = std::fs::File::open(path).and_then(|mut file| file.read(&mut start));
    read.is_ok_and(|n| !start[..n].contains(&0))
}

/// The page for `path`, shown as `mode` says.
fn page_uri(path: &Path, mode: Mode) -> String {
    let file = glib::filename_to_uri(path, None).map(|u| u.to_string()).unwrap_or_default();
    let mut uri = format!("{SCHEME}{}", file.strip_prefix("file").unwrap_or_default());
    // A folder's page needs the slash for its relative links.
    if path.is_dir() && !uri.ends_with('/') {
        uri.push('/');
    }
    uri.push_str(mode.query());
    uri
}

/// The file a page's URI names, and how the page shows it.
fn path_of(uri: &str) -> Option<(PathBuf, Mode)> {
    let rest = uri.strip_prefix(SCHEME)?.strip_prefix(':')?;
    let (path, tail) = rest.split_at(rest.find(['?', '#']).unwrap_or(rest.len()));
    let (path, _) = glib::filename_from_uri(&format!("file:{path}")).ok()?;
    let query = tail.strip_prefix('?').and_then(|q| q.split('#').next()).unwrap_or_default();
    let mode = match query.split('&').next() {
        Some("source") => Mode::Source,
        Some("view") => Mode::View,
        _ => Mode::Plain,
    };
    Some((path, mode))
}

/// What a page shows.
enum Content {
    /// A page's title, body and layout, and why it isn't GitHub's
    /// rendering when that was asked for.
    Page { title: String, body: String, layout: Layout, problem: Option<String> },
    /// A file served as it is.
    File { path: PathBuf, mime: String },
}

fn serve(request: &webkit::URISchemeRequest) {
    let request = request.clone();
    let Some((path, mode)) = request.uri().and_then(|u| path_of(&u)) else {
        request.finish_error(&mut glib::Error::new(gio::IOErrorEnum::InvalidArgument, "Not a file's address"));
        return;
    };
    let pane = request.web_view().and_then(|v| pane_of_view(&v));
    let github = pane.as_ref().is_some_and(|p| p.github_on());
    let pane = pane.map(|p| Rc::downgrade(&p));
    glib::spawn_future_local(async move {
        match content(&path, mode, github).await {
            Content::Page { title, body, layout, problem } => {
                if let Some(pane) = pane.and_then(|p| p.upgrade()) {
                    *pane.problem.borrow_mut() = problem;
                }
                let html = render::page(&title, &body, adw::StyleManager::default().is_dark(), layout);
                let bytes = glib::Bytes::from_owned(html.into_bytes());
                let size = bytes.len() as i64;
                answer(&request, &gio::MemoryInputStream::from_bytes(&bytes), size, "text/html");
            }
            Content::File { path, mime } => {
                let size = std::fs::metadata(&path).map_or(-1, |m| m.len() as i64);
                match gio::File::for_path(&path).read_future(glib::Priority::DEFAULT).await {
                    Ok(stream) => answer(&request, &stream, size, &mime),
                    Err(mut e) => request.finish_error(&mut e),
                }
            }
        }
    });
}

/// Answers `request` with `stream`, `size` bytes of type `mime`, which can
/// load only what `POLICY` allows, and `PDF_POLICY` when it's a PDF.
fn answer(request: &webkit::URISchemeRequest, stream: &impl IsA<gio::InputStream>, size: i64, mime: &str) {
    let headers = soup::MessageHeaders::new(soup::MessageHeadersType::Response);
    let more = if mime == PDF { PDF_POLICY } else { "" };
    headers.append("Content-Security-Policy", &format!("{POLICY}{more}"));
    let response = webkit::URISchemeResponse::new(stream, size);
    response.set_content_type(mime);
    response.set_http_headers(headers);
    request.finish_with_response(&response);
}

async fn content(path: &Path, mode: Mode, github: bool) -> Content {
    let title = path.file_name().map_or_else(|| path.display().to_string(), |n| n.to_string_lossy().into_owned());
    if path.is_dir() {
        return folder(path, title, github).await;
    }
    let notice = |text: String| Content::Page {
        title: title.clone(),
        body: render::notice(&text),
        layout: Layout::Article,
        problem: None,
    };
    let Ok(meta) = std::fs::metadata(path) else {
        return notice(gettext!("There's no file at {path}.", path = path.display()));
    };
    let mime = media::mime(path);
    let kind = Media::of(&mime);
    if mode == Mode::View
        && let Some(kind) = kind
    {
        // It looks at the files beside it.
        let file = path.to_owned();
        let body = gio::spawn_blocking(move || media::body(&file, kind, &mime, &meta)).await.unwrap_or_default();
        return Content::Page { title, body, layout: Layout::Media, problem: None };
    }
    if table::is_tabular(path) && mode != Mode::Source {
        let file = path.to_owned();
        let body = gio::spawn_blocking(move || {
            let (text, cut) = start_of(&file, SOURCE_LIMIT)?;
            Ok::<_, std::io::Error>(table::table(&file, &text, cut))
        })
        .await;
        return match body {
            Ok(Ok(body)) => Content::Page { title, body, layout: Layout::Wide, problem: None },
            Ok(Err(e)) => notice(gettext!("Couldn't read {path}: {error}", path = path.display(), error = e)),
            Err(_) => notice(gettext!("Couldn't read {path}.", path = path.display())),
        };
    }
    let binary = ["image/", "audio/", "video/", "font/"].iter().any(|m| mime.starts_with(m)) || mime == PDF;
    if is_markdown(path) && !binary && mode != Mode::Source {
        return match markdown(path, github).await {
            Ok((body, problem)) => Content::Page { title, body, layout: Layout::Article, problem },
            Err(e) => notice(gettext!("Couldn't read {path}: {error}", path = path.display(), error = e)),
        };
    }
    if binary || meta.len() > SOURCE_LIMIT {
        return Content::File { path: path.to_owned(), mime };
    }
    let bytes = match gio::File::for_path(path).load_contents_future().await {
        Ok((bytes, _)) => bytes.to_vec(),
        Err(e) => return notice(gettext!("Couldn't read {path}: {error}", path = path.display(), error = e.message())),
    };
    match String::from_utf8(bytes) {
        Ok(text) if !text.contains('\0') => {
            let path = path.to_owned();
            let body = gio::spawn_blocking(move || render::source(&path, &text)).await.unwrap_or_default();
            Content::Page { title, body, layout: Layout::Article, problem: None }
        }
        _ => Content::File { path: path.to_owned(), mime },
    }
}

/// The text of the file at `path`, when it's longer than `most` bytes the
/// start of it that `end_of_start` picks, and whether it was.
fn start_of(path: &Path, most: u64) -> std::io::Result<(String, bool)> {
    let mut bytes = Vec::new();
    std::fs::File::open(path)?.take(most + 1).read_to_end(&mut bytes)?;
    let cut = bytes.len() as u64 > most;
    if cut {
        bytes.truncate(most as usize);
        bytes.truncate(end_of_start(&bytes));
    }
    Ok((String::from_utf8_lossy(&bytes).into_owned(), cut))
}

/// Where to end the text that starts with `bytes`: at the last line break,
/// or the last space when that line is a very long one. It leaves out all of
/// a picture that's written into the text, which would show as its letters.
fn end_of_start(bytes: &[u8]) -> usize {
    let after = |is: fn(&u8) -> bool| bytes.iter().rposition(is).map_or(0, |i| i + 1);
    let (line, word) = (after(|b| *b == b'\n'), after(u8::is_ascii_whitespace));
    match word {
        0 => bytes.len() - bytes.utf8_chunks().last().map_or(0, |chunk| chunk.invalid().len()),
        word if word - line > LONG_LINE => word,
        _ => line,
    }
}

/// The Markdown file at `path` as HTML: GitHub's when asked for and it
/// answers, else our own, with why. Of one over `SOURCE_LIMIT`, its start.
async fn markdown(path: &Path, github: bool) -> std::io::Result<(String, Option<String>)> {
    let file = path.to_owned();
    let read = gio::spawn_blocking(move || start_of(&file, SOURCE_LIMIT)).await;
    let (text, cut) = read.unwrap_or_else(|_| Err(std::io::ErrorKind::Other.into()))?;
    let start = cut.then(|| {
        render::notice(&gettext!(
            // Translators: Show Source is an item of the pane's menu.
            "This shows the first {size} MB. Show Source shows the whole file.",
            size = SOURCE_LIMIT >> 20
        ))
    });
    let start = start.unwrap_or_default();
    let mut problem = None;
    if github {
        match github::render(&text, github::repository(path).as_deref()).await {
            Ok(html) => return Ok((start + &html, None)),
            Err(e) => problem = Some(i18n::sentences(&[e, gettext("This is Insulr's own rendering.")])),
        }
    }
    let html = gio::spawn_blocking(move || render::markdown(&text)).await.unwrap_or_default();
    Ok((start + &html, problem))
}

/// A folder as GitHub shows one: its files, folders first, then its README.
async fn folder(dir: &Path, title: String, github: bool) -> Content {
    let listed = dir.to_owned();
    let (mut body, readme) = gio::spawn_blocking(move || files_in(&listed)).await.unwrap_or_default();
    let mut problem = None;
    if let Some(readme) = readme
        && let Ok((html, why)) = markdown(&readme, github).await
    {
        body.push_str(&html);
        problem = why;
    }
    Content::Page { title: format!("{title}/"), body, layout: Layout::Article, problem }
}

/// The files in `dir` as its page lists them, folders first, and its README.
fn files_in(dir: &Path) -> (String, Option<PathBuf>) {
    let mut entries: Vec<(String, bool)> = std::fs::read_dir(dir)
        .map(|entries| {
            entries
                .flatten()
                .filter_map(|e| {
                    let name = e.file_name().into_string().ok()?;
                    (name != ".git").then(|| (name, e.path().is_dir()))
                })
                .collect()
        })
        .unwrap_or_default();
    entries.sort_by(|(a, a_dir), (b, b_dir)| b_dir.cmp(a_dir).then_with(|| a.to_lowercase().cmp(&b.to_lowercase())));
    let mut body = String::from("<div class=\"insulr-files\">");
    if dir.parent().is_some() {
        body.push_str(&format!("<a href=\"../\">{}<span>..</span></a>", DIRECTORY_ICON));
    }
    for (name, is_dir) in &entries {
        let href = glib::Uri::escape_string(name, None, true);
        let (icon, slash) = if *is_dir { (DIRECTORY_ICON, "/") } else { (FILE_ICON, "") };
        body.push_str(&format!(
            "<a href=\"{}{slash}\">{icon}<span>{}</span></a>",
            render::escape(&href),
            render::escape(name)
        ));
    }
    body.push_str("</div>");
    let readme = entries
        .iter()
        .filter(|(name, is_dir)| !is_dir && name.to_lowercase().starts_with("readme") && is_markdown(Path::new(name)))
        .map(|(name, _)| dir.join(name))
        .next();
    (body, readme)
}

// Octicons 19.44.0 (MIT, GitHub Inc.).
const DIRECTORY_ICON: &str = "<svg class=\"octicon octicon-file-directory\" viewBox=\"0 0 16 16\" width=\"16\" height=\"16\" aria-hidden=\"true\"><path d=\"M0 2.75C0 1.784.784 1 1.75 1H5c.55 0 1.07.26 1.4.7l.9 1.2a.25.25 0 0 0 .2.1h6.75c.966 0 1.75.784 1.75 1.75v8.5A1.75 1.75 0 0 1 14.25 15H1.75A1.75 1.75 0 0 1 0 13.25Zm1.75-.25a.25.25 0 0 0-.25.25v10.5c0 .138.112.25.25.25h12.5a.25.25 0 0 0 .25-.25v-8.5a.25.25 0 0 0-.25-.25H7.5c-.55 0-1.07-.26-1.4-.7l-.9-1.2a.25.25 0 0 0-.2-.1Z\"/></svg>";
const FILE_ICON: &str = "<svg class=\"octicon octicon-file\" viewBox=\"0 0 16 16\" width=\"16\" height=\"16\" aria-hidden=\"true\"><path d=\"M2 1.75C2 .784 2.784 0 3.75 0h6.586c.464 0 .909.184 1.237.513l2.914 2.914c.329.328.513.773.513 1.237v9.586A1.75 1.75 0 0 1 13.25 16h-9.5A1.75 1.75 0 0 1 2 14.25Zm1.75-.25a.25.25 0 0 0-.25.25v12.5c0 .138.112.25.25.25h9.5a.25.25 0 0 0 .25-.25V6h-2.75A1.75 1.75 0 0 1 9 4.25V1.5Zm6.75.062V4.25c0 .138.112.25.25.25h2.688l-.011-.013-2.914-2.914-.013-.011Z\"/></svg>";

/// The files in `dir` the launcher offers: READMEs, other Markdown, then
/// the rest.
fn viewable_files(dir: &Path) -> Vec<PathBuf> {
    let mut files: Vec<PathBuf> = std::fs::read_dir(dir)
        .map(|entries| entries.flatten().map(|e| e.path()).filter(|p| p.is_file() && is_viewable(p)).collect())
        .unwrap_or_default();
    let key = |p: &PathBuf| {
        let name = p.file_name().map(|n| n.to_string_lossy().to_lowercase()).unwrap_or_default();
        (!name.starts_with("readme") || !is_markdown(p), !is_markdown(p), name)
    };
    files.sort_by_cached_key(key);
    files.truncate(OFFERED);
    files
}

/// The file chooser's filters: what viewers show, then everything.
fn file_filters() -> gio::ListStore {
    let viewable = gtk::FileFilter::new();
    viewable.set_name(Some(&gettext("Markdown, tables, images, video, audio, and PDFs")));
    for suffix in ["md", "markdown", "mdown", "mkd", "mkdn", "csv", "tsv", "tab"] {
        viewable.add_suffix(suffix);
    }
    for mime in ["image/*", "video/*", "audio/*", PDF] {
        viewable.add_mime_type(mime);
    }
    let all = gtk::FileFilter::new();
    all.set_name(Some(&gettext("All files")));
    all.add_pattern("*");
    let filters = gio::ListStore::new::<gtk::FileFilter>();
    filters.append(&viewable);
    filters.append(&all);
    filters
}

/// `path` with your home folder as `~`.
fn tilde(path: &Path) -> String {
    match path.strip_prefix(glib::home_dir()) {
        Ok(rest) if rest.as_os_str().is_empty() => "~".into(),
        Ok(rest) => format!("~/{}", rest.display()),
        Err(_) => path.display().to_string(),
    }
}

/// Mermaid and MathJax, unpacked the first time a page needs them.
fn library(name: &str) -> Option<&'static str> {
    fn gunzip(bytes: &[u8]) -> String {
        let mut text = String::new();
        let _ = flate2::read::GzDecoder::new(bytes).read_to_string(&mut text);
        text
    }
    static MERMAID: LazyLock<String> = LazyLock::new(|| gunzip(MERMAID_GZ));
    static MATHJAX: LazyLock<String> = LazyLock::new(|| gunzip(MATHJAX_GZ));
    match name {
        "mermaid" => Some(&MERMAID),
        "mathjax" => Some(&MATHJAX),
        _ => None,
    }
}

impl Pane {
    fn connect(self: &Rc<Self>, leaf: &gtk::Box) {
        let weak = Rc::downgrade(self);
        self.back.connect_clicked(glib::clone!(
            #[strong]
            weak,
            move |_| {
                if let Some(pane) = weak.upgrade() {
                    pane.view.go_back();
                }
            }
        ));
        self.forward.connect_clicked(glib::clone!(
            #[strong]
            weak,
            move |_| {
                if let Some(pane) = weak.upgrade() {
                    pane.view.go_forward();
                }
            }
        ));
        self.banner.connect_button_clicked(glib::clone!(
            #[strong]
            weak,
            move |_| {
                if let Some(pane) = weak.upgrade() {
                    pane.github.change_state(&false.to_variant());
                }
            }
        ));

        let actions = gio::SimpleActionGroup::new();
        self.github.connect_change_state(glib::clone!(
            #[strong]
            weak,
            move |action, value| {
                let (Some(pane), Some(on)) = (weak.upgrade(), value.and_then(|v| v.get::<bool>())) else { return };
                action.set_state(&on.to_variant());
                if on {
                    (pane.env.toast)(&gettext(
                        "Each Markdown file this pane shows now goes to GitHub's API to be rendered.",
                    ));
                }
                if pane.showing().is_some() {
                    pane.view.reload();
                }
            }
        ));
        actions.add_action(&self.github);
        self.source.set_enabled(false);
        self.source.connect_change_state(glib::clone!(
            #[strong]
            weak,
            move |action, value| {
                let (Some(pane), Some(on)) = (weak.upgrade(), value.and_then(|v| v.get::<bool>())) else { return };
                action.set_state(&on.to_variant());
                if let Some((path, mode)) = pane.showing()
                    && (mode == Mode::Source) != on
                {
                    pane.view.load_uri(&page_uri(&path, if on { Mode::Source } else { Mode::Plain }));
                }
            }
        ));
        actions.add_action(&self.source);
        for switch in [&self.wrap, &self.full_width] {
            switch.connect_change_state(glib::clone!(
                #[strong]
                weak,
                move |action, value| {
                    let (Some(pane), Some(on)) = (weak.upgrade(), value.and_then(|v| v.get::<bool>())) else { return };
                    action.set_state(&on.to_variant());
                    pane.restyle();
                }
            ));
            actions.add_action(switch);
        }
        let action = |name: &str, f: fn(&Rc<Pane>)| {
            let action = gio::SimpleAction::new(name, None);
            let weak = weak.clone();
            action.connect_activate(move |_, _| {
                if let Some(pane) = weak.upgrade() {
                    f(&pane);
                }
            });
            actions.add_action(&action);
        };
        action("open", |p| p.choose());
        for (action, format) in self.export.iter().zip([Export::Html, Export::Png]) {
            action.set_enabled(false);
            let weak = weak.clone();
            action.connect_activate(move |_, _| {
                if let Some(pane) = weak.upgrade() {
                    pane.export(format);
                }
            });
            actions.add_action(action);
        }
        action("external", |p| {
            if let Some((path, _)) = p.showing() {
                p.launch(&path, true);
            }
        });
        action("reload", |p| {
            if p.showing().is_some() {
                p.view.reload();
            }
        });
        action("find", |p| p.page().into_iter().for_each(page_find::open));
        action("find-next", |p| p.page().into_iter().for_each(|v| page_find::step(v, false)));
        action("find-previous", |p| p.page().into_iter().for_each(|v| page_find::step(v, true)));
        panes::insert_actions(leaf.upcast_ref(), "viewer", &actions);
        // Viewer keys as actions the pane shortcuts activate, as browser
        // panes have theirs; capture phase so pages can't take them.
        leaf.add_controller(shortcuts::page_keys());

        self.view.connect_load_changed(glib::clone!(
            #[strong]
            weak,
            move |_, event| {
                let Some(pane) = weak.upgrade() else { return };
                match event {
                    webkit::LoadEvent::Committed => pane.committed(),
                    webkit::LoadEvent::Finished => pane.finished(),
                    _ => {}
                }
            }
        ));
        self.view.connect_decide_policy(glib::clone!(
            #[strong]
            weak,
            move |_, decision, kind| weak.upgrade().is_some_and(|pane| pane.decide(decision, kind))
        ));
        // Links that would open a window open here instead (see `decide`).
        self.view.connect_create(glib::clone!(
            #[strong]
            weak,
            move |_, action| {
                let uri = action.clone().request().and_then(|r| r.uri());
                if let (Some(pane), Some(name)) = (weak.upgrade(), uri.as_deref().and_then(attached)) {
                    let name = crate::window::download_name(&name);
                    (pane.env.toast)(&gettext!("Couldn't download {name}: {error}", name, error = SAVES_ONLY.get()));
                }
                None
            }
        ));
        let input = gtk::EventControllerLegacy::builder().propagation_phase(gtk::PropagationPhase::Capture).build();
        input.connect_event(move |_, event| {
            use gdk::EventType::{ButtonPress, KeyPress, TouchBegin};
            if let Some(pane) =
                weak.upgrade().filter(|_| matches!(event.event_type(), ButtonPress | KeyPress | TouchBegin))
            {
                pane.pressed.set(Some(Instant::now()));
            }
            glib::Propagation::Proceed
        });
        self.view.add_controller(input);
        crate::browser::offer_your_browser(&self.view);
    }

    fn github_on(&self) -> bool {
        checked(&self.github)
    }

    /// Takes up what Preferences say of wrapping and the page's width.
    /// Each switch changes only when Preferences changed it, so the pane
    /// keeps its own otherwise.
    fn follow_preferences(&self) {
        let wanted = {
            let settings = self.env.settings.borrow();
            (settings.viewer_wrap_lines, settings.viewer_full_width)
        };
        let was = self.preferred.replace(wanted);
        if wanted.0 != was.0 {
            self.wrap.set_state(&wanted.0.to_variant());
        }
        if wanted.1 != was.1 {
            self.full_width.set_state(&wanted.1.to_variant());
        }
        self.restyle();
    }

    /// Lays pages out as the pane's switches and the page width in
    /// Preferences say, the page shown included.
    fn restyle(&self) {
        let Some(manager) = self.view.user_content_manager() else { return };
        let width = self.env.settings.borrow().viewer_page_width;
        let css = layout_css(width, checked(&self.full_width), checked(&self.wrap));
        if self.style.borrow().as_ref().is_some_and(|(now, _)| *now == css) {
            return;
        }
        let sheet = webkit::UserStyleSheet::new(
            &css,
            webkit::UserContentInjectedFrames::TopFrame,
            webkit::UserStyleLevel::User,
            &[],
            &[],
        );
        if let Some((_, old)) = self.style.replace(None) {
            manager.remove_style_sheet(&old);
        }
        manager.add_style_sheet(&sheet);
        *self.style.borrow_mut() = Some((css, sheet));
    }

    /// The view, unless the pane is on its launcher.
    fn page(&self) -> Option<&webkit::WebView> {
        (self.stack.visible_child_name().as_deref() == Some("view")).then_some(&self.view)
    }

    /// The file the view shows, and how.
    fn showing(&self) -> Option<(PathBuf, Mode)> {
        self.view.uri().and_then(|u| path_of(&u))
    }

    fn show(&self, path: &Path) {
        self.show_at(path, None);
    }

    /// Shows `path`, at `line` of it when that's given: a file shown as
    /// source goes to that line, as : does, and a rendered Markdown file to
    /// the part that shows it.
    fn show_at(&self, path: &Path, line: Option<u32>) {
        let path = std::path::absolute(path).unwrap_or_else(|_| path.to_owned());
        // A file for the viewer the preferences give for Other: in place of
        // this one while it's on its launcher, else beside it.
        let on_launcher = self.stack.visible_child_name().as_deref() == Some("launcher");
        if let Some(leaf) = self.leaf.upgrade().filter(|l| l.parent().is_some())
            && (self.env.open_custom)(leaf.upcast_ref(), &path, on_launcher)
        {
            return;
        }
        let focused = self.leaf.upgrade().is_some_and(|l| l.focus_child().is_some());
        self.stack.set_visible_child_name("view");
        let uri = page_uri(&path, Mode::of(&path));
        let shown = self.view.uri().is_some_and(|u| u.split('#').next() == Some(uri.as_str()));
        match line {
            // Already there: no new page, so no `page.js` to read the line.
            Some(line) if shown && !self.view.is_loading() => {
                let script = format!("window.insulr?.goToLine({line})");
                self.view.evaluate_javascript(&script, Some(WORLD), None, None::<&gio::Cancellable>, |_| {});
            }
            Some(line) => self.view.load_uri(&format!("{uri}#L{line}")),
            None => self.view.load_uri(&uri),
        }
        if focused {
            self.view.grab_focus();
        }
    }

    fn window(&self) -> Option<gtk::Window> {
        self.leaf.upgrade().and_then(|l| l.root()).and_downcast::<gtk::Window>()
    }

    /// The launcher: what's typed to find a file on top, with the button
    /// for the desktop's file chooser beside it, and under it the files
    /// here that viewers show, to pick from until something's typed.
    fn launcher(self: &Rc<Self>) -> gtk::Widget {
        let weak = Rc::downgrade(self);
        let skipped = self.env.settings.borrow().finder_skipped.clone();
        let finder = Finder::new(&self.folder, Want::Files, skipped, move |path| {
            if let Some(pane) = weak.upgrade() {
                pane.show(&path);
            }
        });
        let choose = gtk::Button::builder()
            .label(gettext("Browse…"))
            .tooltip_text(gettext("Open one with the file chooser"))
            .build();
        let weak = Rc::downgrade(self);
        choose.connect_clicked(move |_| {
            if let Some(pane) = weak.upgrade() {
                pane.browse();
            }
        });
        finder.bar.append(&choose);
        let shown = gettext(
            "Markdown shows as GitHub renders it, and images, video, audio, and PDFs as a browser shows them, each again \
             when it changes.",
        );
        let hints =
            gtk::Label::builder().label(&shown).wrap(true).xalign(0.0).css_classes(["caption", "dim-label"]).build();
        let (folder, offers, said) = (self.folder.clone(), Rc::downgrade(&finder), hints.downgrade());
        glib::spawn_future_local(async move {
            let dir = folder.clone();
            let files = gio::spawn_blocking(move || viewable_files(&dir)).await.unwrap_or_default();
            let (Some(finder), Some(hints)) = (offers.upgrade(), said.upgrade()) else { return };
            finder.offer(&files);
            let folder = tilde(&folder);
            let here = if files.is_empty() {
                // Translators: There are no files of these kinds in {directory}.
                gettext!("There are none in {directory}.", directory = folder)
            } else {
                // Translators: The files listed are in {directory}.
                gettext!("These are in {directory}.", directory = folder)
            };
            hints.set_label(&i18n::sentences(&[shown, here]));
        });
        let column = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(10).build();
        column.append(&finder.widget);
        column.append(&hints);
        // The launcher owns the finder; everything else holds weak
        // references.
        keep(&column, "insulr-finder", finder);
        let clamp = adw::Clamp::builder().maximum_size(760).child(&column).vexpand(true).build();
        let launcher = gtk::Box::builder().orientation(gtk::Orientation::Vertical).css_classes(["picker"]).build();
        launcher.append(&clamp);
        // A file dropped on the launcher opens.
        let drop = gtk::DropTarget::new(gdk::FileList::static_type(), gdk::DragAction::COPY);
        let weak = Rc::downgrade(self);
        drop.connect_drop(move |_, value, _, _| {
            let Some(path) = value.get::<gdk::FileList>().ok().and_then(|l| l.files().first().and_then(|f| f.path()))
            else {
                return false;
            };
            weak.upgrade().inspect(|pane| pane.show(&path)).is_some()
        });
        launcher.add_controller(drop);
        launcher.upcast()
    }

    /// The folder of the file shown, else the launcher's.
    fn current_folder(&self) -> PathBuf {
        match self.showing() {
            Some((path, _)) if path.is_dir() => path,
            Some((path, _)) => path.parent().map_or_else(|| self.folder.clone(), Path::to_owned),
            None => self.folder.clone(),
        }
    }

    /// Asks for a file to show by typing, under the folder of the one
    /// shown, with the desktop's file chooser a button away.
    fn choose(self: &Rc<Self>) {
        let Some(leaf) = self.leaf.upgrade() else { return };
        let weak = Rc::downgrade(self);
        let skipped = self.env.settings.borrow().finder_skipped.clone();
        let filters = file_filters();
        finder::pick(
            &leaf,
            said!("Open a File"),
            &self.current_folder(),
            Want::Files,
            Some(&filters),
            skipped,
            move |path| {
                if let Some(pane) = weak.upgrade() {
                    pane.show(&path);
                }
            },
        );
    }

    /// Asks for a file to show with the desktop's file chooser, starting in
    /// the folder of the one shown.
    fn browse(self: &Rc<Self>) {
        let filters = file_filters();
        let dialog = gtk::FileDialog::builder()
            .title(gettext("Open a File"))
            .filters(&filters)
            .default_filter(&filters.item(0).and_downcast::<gtk::FileFilter>().expect("a filter"))
            .initial_folder(&gio::File::for_path(self.current_folder()))
            .build();
        let weak = Rc::downgrade(self);
        dialog.open(self.window().as_ref(), None::<&gio::Cancellable>, move |result| {
            if let (Ok(file), Some(pane)) = (result, weak.upgrade())
                && let Some(path) = file.path()
            {
                pane.show(&path);
            }
        });
    }

    /// Opens `path` in its own app; `ask` lets you pick the app.
    fn launch(&self, path: &Path, ask: bool) {
        let launcher = gtk::FileLauncher::new(Some(&gio::File::for_path(path)));
        launcher.set_always_ask(ask);
        let toast = self.env.toast.clone();
        launcher.launch(self.window().as_ref(), None::<&gio::Cancellable>, move |result| {
            if let Err(e) = result
                && !e.matches(gtk::DialogError::Dismissed)
            {
                toast(e.message());
            }
        });
    }

    /// Links to files show here, web links open in a browser pane, mail
    /// links in your mail app, and nothing else goes anywhere. Files WebKit
    /// can't show open in their own app.
    fn decide(&self, decision: &webkit::PolicyDecision, kind: webkit::PolicyDecisionType) -> bool {
        if kind == webkit::PolicyDecisionType::Response {
            let Some(response) = decision.downcast_ref::<webkit::ResponsePolicyDecision>() else { return false };
            if !response.is_main_frame_main_resource() {
                return false;
            }
            self.allow_markup(response.response().and_then(|r| r.mime_type()).as_deref());
            if response.is_mime_type_supported() {
                return false;
            }
            if let Some((path, _)) = response.response().and_then(|r| r.uri()).and_then(|u| path_of(&u)) {
                self.launch(&path, false);
            }
            decision.ignore();
            return true;
        }
        let Some(action) =
            decision.downcast_ref::<webkit::NavigationPolicyDecision>().and_then(|d| d.navigation_action())
        else {
            return false;
        };
        let Some(uri) = action.request().and_then(|r| r.uri()) else { return false };
        let new_window = kind == webkit::PolicyDecisionType::NewWindowAction;
        // A file for the viewer the preferences give for Other opens there.
        if let Some((path, _)) = path_of(&uri).filter(|(path, _)| path.is_file())
            && let Some(leaf) = self.leaf.upgrade()
            && (self.env.open_custom)(leaf.upcast_ref(), &path, false)
        {
            decision.ignore();
            return true;
        }
        if let Some((path, mode)) = path_of(&uri) {
            let needs_slash = path.is_dir() && !uri.split(['?', '#']).next().is_some_and(|u| u.ends_with('/'));
            // Links to images, video and audio go to their pages, not the
            // files themselves.
            let needs_page = mode == Mode::Plain && Mode::of(&path) == Mode::View;
            if !new_window && !needs_slash && !needs_page {
                return false;
            }
            decision.ignore();
            let mode = if needs_page { Mode::View } else { mode };
            self.view.load_uri(&if needs_slash || needs_page { page_uri(&path, mode) } else { uri.to_string() });
            return true;
        }
        // PDF.js shows PDFs in a frame of its own.
        if (uri.starts_with("about:") || uri.starts_with(PDFJS)) && !new_window {
            return false;
        }
        // Its Save, which the session puts in Downloads (see `save_as`). A
        // script in the PDF can ask for one too, so each takes a press.
        // WebKit forgets the press after a second, and a large PDF takes
        // longer.
        if uri.starts_with(PDFJS_BLOB) && !new_window && self.page_mime().is_some_and(|m| m == PDF) {
            let pressed = self.pressed.take().is_some_and(|at| at.elapsed() < SAVE_WITHIN);
            if pressed || action.is_user_gesture() {
                decision.download();
                return true;
            }
        }
        decision.ignore();
        // A page can't lead anywhere else by itself, as one that refreshes
        // or has a frame would.
        if action.navigation_type() != webkit::NavigationType::LinkClicked {
            return true;
        }
        let scheme = glib::Uri::peek_scheme(&uri).map(|s| s.to_string()).unwrap_or_default();
        match scheme.as_str() {
            "http" | "https" => (self.env.open_url)(&uri),
            "mailto" => crate::launch::open_uri(&uri, self.window().as_ref()),
            "file" => {
                if let Ok((path, _)) = glib::filename_from_uri(&uri) {
                    self.view.load_uri(&page_uri(&path, Mode::of(&path)));
                }
            }
            _ => {}
        }
        true
    }

    /// Lets pages run scripts from their markup only while a PDF shows:
    /// PDF.js, which shows them, runs from its page's markup. Set when a
    /// page's response arrives, and again when it's shown, as one coming
    /// back from history has none.
    fn allow_markup(&self, mime: Option<&str>) {
        if let Some(settings) = WebViewExt::settings(&self.view) {
            settings.set_enable_javascript_markup(mime == Some(PDF));
        }
    }

    /// The type of what the view shows.
    fn page_mime(&self) -> Option<glib::GString> {
        self.view.main_resource().and_then(|r| r.response()).and_then(|r| r.mime_type())
    }

    /// A new page: its title, the source switch and the file to watch.
    fn committed(self: &Rc<Self>) {
        self.sync_history();
        self.pressed.take();
        self.allow_markup(self.page_mime().as_deref());
        let Some((path, mode)) = self.showing() else { return };
        let title = match path.file_name() {
            Some(name) if path.is_dir() => format!("{}/", name.to_string_lossy()),
            Some(name) => name.to_string_lossy().into_owned(),
            None => path.display().to_string(),
        };
        if let Some(leaf) = self.leaf.upgrade() {
            panes::set_title(leaf.upcast_ref(), title.into(), &self.env.host);
        }
        self.source.set_enabled(is_markdown(&path) || table::is_tabular(&path));
        self.source.set_state(&(mode == Mode::Source).to_variant());
        self.watch(&path);
    }

    fn finished(self: &Rc<Self>) {
        self.sync_history();
        if self.showing().is_none() {
            return;
        }
        let problem = self.problem.borrow().clone();
        self.show_problem(problem);
        // Only pages of our own have anything for `page.js`; PDFs have
        // PDF.js.
        let ours = self.page_mime().is_some_and(|m| m == "text/html");
        if ours {
            self.decorate(format!("globalThis.insulrWords = {};\n{PAGE_JS}", page_words()));
        }
        for action in &self.export {
            action.set_enabled(ours);
        }
    }

    fn sync_history(&self) {
        let (back, forward) = (self.view.can_go_back(), self.view.can_go_forward());
        self.back.set_sensitive(back);
        self.forward.set_sensitive(forward);
        self.back.set_visible(back || forward);
        self.forward.set_visible(back || forward);
    }

    fn show_problem(&self, problem: Option<String>) {
        self.banner.set_title(problem.as_deref().unwrap_or_default());
        self.banner.set_revealed(problem.is_some());
    }

    /// Runs `script` (`page.js`, or a call into it) in the page's script
    /// world, then the libraries it says the page needs, then the parts of
    /// it that use them.
    fn decorate(&self, script: String) {
        let view = self.view.clone();
        glib::spawn_future_local(async move {
            let needs = match view.evaluate_javascript_future(&script, Some(WORLD), Some("insulr-view:page.js")).await {
                Ok(value) if value.is_string() => value.to_str().to_string(),
                _ => return,
            };
            for name in needs.split_whitespace() {
                if let Some(library) = library(name) {
                    let _ = view.evaluate_javascript_future(library, Some(WORLD), Some(name)).await;
                }
            }
            let _ = view.evaluate_javascript_future("insulr.extras()", Some(WORLD), None).await;
        });
    }

    /// Saves the page shown as a file of its own, asking where: as HTML,
    /// its diagrams, math and the images beside it included, or as a PNG
    /// of the whole page.
    fn export(self: &Rc<Self>, format: Export) {
        let Some((path, _)) = self.showing() else { return };
        let stem = path.file_stem().map_or_else(|| "page".into(), |s| s.to_string_lossy().into_owned());
        let dir = if path.is_dir() { path.clone() } else { path.parent().map_or_else(glib::home_dir, Path::to_owned) };
        let dialog = gtk::FileDialog::builder()
            .title(match format {
                Export::Html => gettext("Export as HTML"),
                Export::Png => gettext("Export as PNG"),
            })
            .initial_folder(&gio::File::for_path(&dir))
            .initial_name(format!("{stem}.{}", format.extension()))
            .build();
        let weak = Rc::downgrade(self);
        dialog.save(self.window().as_ref(), None::<&gio::Cancellable>, move |result| {
            let (Ok(file), Some(pane)) = (result, weak.upgrade()) else { return };
            let Some(to) = file.path() else { return };
            glib::spawn_future_local(async move {
                let saved = match format {
                    Export::Html => pane.export_html(&to).await,
                    Export::Png => pane.export_png(&to).await,
                };
                match saved {
                    Ok(()) => (pane.env.toast)(&gettext!("Saved {file}", file = tilde(&to))),
                    Err(e) => {
                        (pane.env.toast)(&gettext!("Couldn't save {file}: {error}", file = tilde(&to), error = e))
                    }
                }
            });
        });
    }

    /// The page as it shows, diagrams and math drawn, as wide and wrapped
    /// as the pane has it, without its copy buttons, and with the images it
    /// shows from files in it.
    async fn export_html(&self, to: &Path) -> Result<(), String> {
        let value = self
            .view
            .evaluate_javascript_future(EXPORT_JS, Some(WORLD), Some("insulr-view:export.js"))
            .await
            .map_err(|e| e.message().to_string())?;
        let layout = self.style.borrow().as_ref().map(|(css, _)| format!("<style>{css}</style></head>"));
        let pieces: Vec<String> = serde_json::from_str(&value.to_str()).map_err(|e| e.to_string())?;
        let mut html = embed_images(&pieces);
        if let Some(layout) = layout {
            html = html.replacen("</head>", &layout, 1);
        }
        std::fs::write(to, html).map_err(|e| e.to_string())
    }

    async fn export_png(&self, to: &Path) -> Result<(), String> {
        let texture = self
            .view
            .snapshot_future(webkit::SnapshotRegion::FullDocument, webkit::SnapshotOptions::NONE)
            .await
            .map_err(|e| e.message().to_string())?;
        texture.save_to_png(to).map_err(|e| e.to_string())
    }

    /// Watches `path` (a file, or a folder and its README), to show it
    /// again when it changes.
    fn watch(self: &Rc<Self>, path: &Path) {
        let file = gio::File::for_path(path);
        let monitor = if path.is_dir() {
            file.monitor_directory(gio::FileMonitorFlags::WATCH_MOVES, None::<&gio::Cancellable>)
        } else {
            file.monitor_file(gio::FileMonitorFlags::WATCH_MOVES, None::<&gio::Cancellable>)
        };
        let monitor = monitor.ok();
        if let Some(monitor) = &monitor {
            let weak = Rc::downgrade(self);
            monitor.connect_changed(move |_, _, _, event| {
                if matches!(
                    event,
                    gio::FileMonitorEvent::AttributeChanged
                        | gio::FileMonitorEvent::PreUnmount
                        | gio::FileMonitorEvent::Unmounted
                ) {
                    return;
                }
                if let Some(pane) = weak.upgrade() {
                    pane.refresh_soon();
                }
            });
        }
        if let Some(old) = self.monitor.replace(monitor) {
            old.cancel();
        }
    }

    fn refresh_soon(self: &Rc<Self>) {
        if let Some(id) = self.settle.take() {
            id.remove();
        }
        let weak = Rc::downgrade(self);
        let id = glib::timeout_add_local_once(SETTLE, move || {
            if let Some(pane) = weak.upgrade() {
                pane.settle.take();
                pane.refresh();
            }
        });
        *self.settle.borrow_mut() = Some(id);
    }

    /// Shows the page's file again in place, keeping the scroll position.
    fn refresh(self: &Rc<Self>) {
        let Some(shown) = self.showing() else { return };
        let count = self.refreshes.get() + 1;
        self.refreshes.set(count);
        let github = self.github_on();
        let weak = Rc::downgrade(self);
        glib::spawn_future_local(async move {
            let content = content(&shown.0, shown.1, github).await;
            let Some(pane) = weak.upgrade().filter(|p| p.refreshes.get() == count) else { return };
            // The view may have gone on to another page meanwhile.
            if pane.showing().as_ref() != Some(&shown) {
                return;
            }
            match content {
                Content::Page { body, problem, .. } => {
                    pane.show_problem(problem);
                    let body = serde_json::to_string(&body).unwrap_or_default();
                    pane.decorate(format!("insulr.replace({body})"));
                }
                Content::File { .. } => pane.view.reload(),
            }
        });
    }
}

/// What a page can be exported as.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Export {
    Html,
    Png,
}

impl Export {
    fn extension(self) -> &'static str {
        match self {
            Export::Html => "html",
            Export::Png => "png",
        }
    }
}

/// What `page.js` says, in the user's language, by the names it has there:
/// each has `ABOUT` where what it's about goes.
fn page_words() -> serde_json::Value {
    const ABOUT: &str = "\u{1}";
    let words = [
        // Translators: A link to the heading {heading} of a page.
        ("permalink", gettext!("Permalink: {heading}", heading = ABOUT)),
        ("copy", pgettext("an action", "Copy")),
        // Translators: Mermaid is a program that draws diagrams.
        ("undrawn", gettext!("Mermaid couldn't draw this: {error}", error = ABOUT)),
        (
            "unplayable",
            gettext(
                // Translators: Open With Another App is an item of the menu.
                "This file can't be played here; GStreamer may have no plugin for its format. Open With Another App, \
                 in the pane's menu, plays it elsewhere.",
            ),
        ),
        ("notFound", gettext!("Not found: {text}", text = ABOUT)),
        ("notALine", gettext!("Not a line number: {text}", text = ABOUT)),
        ("noLines", gettext("This page has no line numbers")),
    ];
    words.into_iter().map(|(name, word)| (name.to_string(), word.into())).collect::<serde_json::Map<_, _>>().into()
}

/// The page's markup for exporting, run in `page.js`'s world: as it shows,
/// without the copy buttons, with images at their full addresses. It's cut
/// in pieces around the addresses of images, which are every second one:
/// what the page says can look like one.
const EXPORT_JS: &str = "(() => {
  const root = document.documentElement.cloneNode(true);
  const mark = crypto.getRandomValues(new Uint32Array(4)).join('-');
  root.querySelectorAll('.insulr-copy, .insulr-vi-line, script').forEach(e => e.remove());
  root.querySelectorAll('img[src]').forEach(img =>
    img.setAttribute('src', mark + new URL(img.getAttribute('src'), document.baseURI).href + mark));
  return JSON.stringify(('<!doctype html>\\n' + root.outerHTML).split(mark));
})()";

/// The largest image put into an exported page; larger ones keep their
/// address.
const EMBEDDED_LIMIT: u64 = 16 << 20;

/// The page in `pieces`, as `EXPORT_JS` cuts it, with the images it shows
/// from `insulr-view:` files put into it as `data:` URIs, so the page shows
/// them wherever it's saved.
fn embed_images(pieces: &[String]) -> String {
    let piece = |(i, piece): (usize, &String)| match i % 2 {
        0 => piece.clone(),
        _ => embedded(&piece.replace("&amp;", "&")).unwrap_or_else(|| piece.clone()),
    };
    pieces.iter().enumerate().map(piece).collect()
}

/// The image at the `insulr-view:` address `uri` as a `data:` URI. None for
/// a file that isn't an image, whatever its name: a document can name any as
/// one, or link to it, and its author may be who gets the exported page.
fn embedded(uri: &str) -> Option<String> {
    let (path, _) = path_of(uri)?;
    if !std::fs::metadata(&path).is_ok_and(|m| m.is_file() && m.len() <= EMBEDDED_LIMIT) {
        return None;
    }
    let bytes = std::fs::read(&path).ok()?;
    let mime = media::image_of(&bytes)?;
    Some(format!("data:{mime};base64,{}", glib::base64_encode(&bytes)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn attached_pdfs_are_told_by_their_window() {
        let window = |file: &str| attached(&format!("webkit-pdfjs-viewer://pdfjs/web/viewer.html?file={file}"));
        let blob = "blob%3Awebkit-pdfjs-viewer%3A%2F%2Fpdfjs%2F45760c33";
        assert_eq!(window(&format!("{blob}%23inner.pdf")).as_deref(), Some("inner.pdf"));
        assert_eq!(window(&format!("{blob}%23%C3%A9t%C3%A9%20%231.pdf")).as_deref(), Some("été #1.pdf"));
        assert_eq!(window(blob), None);
        assert_eq!(window(&format!("{blob}%23%FF.pdf")), None);
        assert_eq!(window("https%3A%2F%2Fexample.com%2F%23inner.pdf"), None);
        assert_eq!(attached(&format!("https://example.com/?file={blob}%23inner.pdf")), None);
    }

    #[test]
    fn exported_pages_carry_their_images() {
        let dir = std::env::temp_dir().join(format!("insulr-export-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let image = dir.join("a b.png");
        std::fs::write(&image, b"\x89PNG\r\n\x1a\n").unwrap();
        let with = |src: &str| embed_images(&["<img src=\"".into(), src.into(), "\" alt=\"\">".into()]);
        let src = page_uri(&image, Mode::Plain);
        assert_eq!(with(&src), "<img src=\"data:image/png;base64,iVBORw0KGgo=\" alt=\"\">");
        // others keep their address, as missing files do, and those that
        // aren't images, whatever they're named as
        let kept = |src: &str| assert_eq!(with(src), format!("<img src=\"{src}\" alt=\"\">"));
        kept("https://example.com/x.png");
        kept(&page_uri(&dir.join("gone.png"), Mode::Plain));
        for name in ["id_key", "logo.png", "logo.jpg", "logo.gif", "logo.svg", "logo.webp", "logo.ico", "logo.avif"] {
            let secret = dir.join(name);
            std::fs::write(&secret, "-----BEGIN KEY-----\n").unwrap();
            kept(&page_uri(&secret, Mode::Plain));
        }
        // and what the page says stays as it is
        let said = format!("<p>src=\"{src}\"</p>");
        assert_eq!(embed_images(std::slice::from_ref(&said)), said);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_start_of_a_large_file_ends_well() {
        let ends = |text: &str| end_of_start(text.as_bytes());
        assert_eq!(ends("one\ntwo thr"), "one\n".len());
        let words = format!("# Doc\n{}", "word ".repeat(LONG_LINE));
        assert_eq!(ends(&format!("{words}wo")), words.len());
        // a picture that's cut goes whole
        let data = "A".repeat(2 * LONG_LINE);
        assert_eq!(ends(&format!("# Doc\nand ![a](data:image/png;base64,{data}")), "# Doc\n".len());
        // and so does a character, with no space to end at
        assert_eq!(end_of_start(&"é漢".as_bytes()[..4]), "é".len());
        assert_eq!(ends("é漢"), "é漢".len());
    }

    #[test]
    fn page_uris_are_paths() {
        let path = Path::new("/home/me/my app/docs?/#1.md");
        let uri = page_uri(path, Mode::Plain);
        assert_eq!(uri, "insulr-view:///home/me/my%20app/docs%3F/%231.md");
        assert_eq!(path_of(&uri), Some((path.to_owned(), Mode::Plain)));
        assert_eq!(page_uri(path, Mode::Source), format!("{uri}?source"));
        assert_eq!(path_of(&format!("{uri}?source#intro")), Some((path.to_owned(), Mode::Source)));
        assert_eq!(path_of(&format!("{uri}#intro")), Some((path.to_owned(), Mode::Plain)));
        assert_eq!(path_of(&format!("{uri}?view")), Some((path.to_owned(), Mode::View)));
        // Images on media pages ask for a version, which isn't a mode.
        assert_eq!(path_of(&format!("{uri}?v=1a-2b")), Some((path.to_owned(), Mode::Plain)));
        assert_eq!(path_of("https://example.com/a.md"), None);
    }
}
