//! Browser panes: WebKit tabs, each in a browser profile (see
//! `browser_profiles`) that decides which cookie jar and storage it uses.
//! Tabs form a tree (see `tabtree`): Ctrl+. opens a child of the current
//! tab, Ctrl+, a sibling, and Ctrl+E a sibling in a new temporary container.

use std::cell::{Cell, RefCell};
use std::rc::{Rc, Weak};

use adw::prelude::*;
use gtk::{gio, glib};
use insulr_core::api::Status;
use webkit::prelude::*;

use crate::browser_profiles::{self, BrowserProfile, Sessions};
use crate::data::Key;
use crate::i18n::{Said, gettext, pgettext, said};
use crate::panes::{self, Command, Host, Kind};
use crate::settings::{BrowserTabs, Settings};
use crate::tablist::{self, TabList};
use crate::tabtree::Place;
use crate::{page_find, shortcuts, tabtitle, usage};

/// Listeners return false once their widget is gone.
pub type Listeners = Rc<RefCell<Vec<Box<dyn Fn(&Status) -> bool>>>>;

#[derive(Clone)]
pub struct Env {
    pub workspace: String,
    pub sessions: Rc<Sessions>,
    pub settings: Rc<RefCell<Settings>>,
    pub listeners: Listeners,
    pub host: Host,
    pub toast: Rc<dyn Fn(&str)>,
    /// Puts a new browser pane in a new tab of the workspace's, under the
    /// tab of the pane given, beside it or last, as the place says, or
    /// stacks it on the pane given, and shows it when told to. Panes
    /// without tabs of their own open tabs this way.
    pub open_pane: OpenPane,
}

/// See `Env::open_pane`: the pane asking, the new pane, where and whether
/// to show it, and whether it's stacked on the asking pane.
pub type OpenPane = Rc<dyn Fn(&gtk::Widget, &gtk::Widget, Place, bool, bool)>;

const HOME: &str = "about:blank";
const PANE_KEY: Key<Rc<Pane>> = Key::new("insulr-browser-pane");
const LANDING_KEY: Key<String> = Key::new("insulr-landing");
/// On a tab whose last page failed to load: its address.
const FAILED_KEY: Key<String> = Key::new("insulr-failed");
/// On a tab that a page opened.
const OPENED_KEY: Key<()> = Key::new("insulr-opened");
/// `Env::workspace` for browser panes of the host view.
pub const HOST_WORKSPACE: &str = "@host";

struct Pane {
    env: Env,
    leaf: glib::WeakRef<gtk::Box>,
    toolbar: gtk::ScrolledWindow,
    tabs: adw::TabView,
    tab_bar: adw::TabBar,
    sidebar: gtk::Box,
    /// The tab sidebar beside the page.
    split: gtk::Paned,
    tree: Rc<TabList>,
    entry: gtk::Entry,
    back: gtk::Button,
    forward: gtk::Button,
    profile_button: gtk::MenuButton,
    /// Steps through where the tabs show.
    tabs_button: gtk::Button,
    shown_tabs: Cell<BrowserTabs>,
    /// The new-tab dropdown's sections: the kinds of tab, and a tab in
    /// another profile.
    related_menu: gio::Menu,
    profiles_menu: gio::Menu,
    /// Checked while the current tab's web inspector is open.
    inspect: gio::SimpleAction,
    /// Checked while agents in the workspace's terminals may read and use
    /// the pane (see `browser_agents`): while the person lets them here,
    /// or in every browser pane of the profile, from Preferences, which
    /// leaves it checked and turns it off.
    agents: gio::SimpleAction,
    /// The person lets them here, from its menu or a prompt.
    agents_here: Cell<bool>,
    /// In the header while they may.
    agents_mark: gtk::Button,
    /// Checked while the tab sidebar is on the right of the page.
    /// On while the pane keeps fullscreen pages, which then fill the pane
    /// instead of the screen.
    fullscreen_in_pane: gio::SimpleAction,
    /// The tab whose page is fullscreen, if one is.
    fullscreen: RefCell<Option<Fullscreen>>,
    /// Browser profile for new tabs opened in this pane.
    profile: RefCell<BrowserProfile>,
    syncing: Cell<bool>,
    /// The user has typed in the address bar since it was last synced.
    editing: Cell<bool>,
}

const TAB_LIST_WIDTH: i32 = 180;
const MIN_TAB_LIST_WIDTH: i32 = 120;

/// The new-tab dropdown, shared by the tab bar's and the tab list's
/// buttons, and its two sections, of which the profiles are filled in as
/// it opens.
fn new_tab_menu() -> (gio::Menu, gio::Menu, gio::Menu) {
    let related = gio::Menu::new();
    for (label, action, id) in [
        // Translators: A child tab is indented under this one in the list of
        // tabs. This isn't about the next tab in the list.
        (gettext("New Child Tab"), "browser.new-child", "browser-new-child"),
        // Translators: A sibling tab is as far in as this one in the list of
        // tabs, under the same tab.
        (gettext("New Sibling Tab"), "browser.new-sibling", "browser-new-sibling"),
        (gettext("New Tab in a Temporary Container"), "browser.new-container", "browser-new-container"),
    ] {
        let item = gio::MenuItem::new(Some(&label), Some(action));
        // Shown beside the entry; the pane's own shortcuts do the work.
        if let Some(accel) = shortcuts::find(id).and_then(|s| shortcuts::accels(s).into_iter().next()) {
            item.set_attribute_value("accel", Some(&accel.to_variant()));
        }
        related.append_item(&item);
    }
    let profiles = gio::Menu::new();
    let menu = gio::Menu::new();
    menu.append_section(None, &related);
    menu.append_section(None, &profiles);
    (menu, related, profiles)
}

/// A page that's fullscreen.
struct Fullscreen {
    view: webkit::WebView,
    /// While it fills the screen: the fullscreen window its view is in, and
    /// the widget the view came from.
    screen: Option<(gtk::Window, gtk::Widget)>,
}

/// What a new tab is to the current one (see `Pane::new_related`).
#[derive(Clone, Copy)]
enum Relation {
    Child,
    Sibling,
    /// A sibling in a new temporary container.
    Container,
}

impl Drop for Pane {
    /// A pane closed with its tabs still open lets go of their containers,
    /// and of the window a page filled the screen with.
    fn drop(&mut self) {
        // GTK 4.24 never lets go of the sections of a menu it has shown.
        self.related_menu.remove_all();
        self.profiles_menu.remove_all();
        if let Some(Fullscreen { screen: Some((window, _)), .. }) = self.fullscreen.take() {
            window.destroy();
        }
        for i in 0..self.tabs.n_pages() {
            if let BrowserProfile::Container(id) =
                BrowserProfile::from_key(&self.tabs.nth_page(i).child().widget_name())
            {
                self.env.sessions.container_tab_removed(id);
            }
        }
    }
}

pub fn new(env: &Env, url: Option<&str>) -> gtk::Widget {
    let (leaf, pane) = build(env);
    pane.set_tabs(env.settings.borrow().browser_tabs);
    pane.open(url, true);
    // On a blank page, an address is typed first, as in a browser's new tab.
    if url.is_none() {
        panes::focus_first(&leaf, &pane.entry);
    }
    leaf
}

/// A pane, with tabs as `tabs` says, whose first tab shows `view`, a page
/// another pane opened.
fn adopt(env: &Env, view: &webkit::WebView, profile: &BrowserProfile, tabs: BrowserTabs) -> gtk::Widget {
    let (leaf, pane) = build(env);
    pane.set_tabs(tabs);
    *pane.profile.borrow_mut() = profile.clone();
    pane.add_tab(view, profile, Place::End, true);
    pane.sync_toolbar();
    leaf
}

/// A pane with no tabs yet.
fn build(env: &Env) -> (gtk::Widget, Rc<Pane>) {
    let button =
        |icon: &str, tip: &str| gtk::Button::builder().icon_name(icon).tooltip_text(tip).css_classes(["flat"]).build();
    let back = button("go-previous-symbolic", &pgettext("a browser's button", "Back"));
    back.set_sensitive(false);
    let forward = button("go-next-symbolic", &pgettext("a browser's button", "Forward"));
    forward.set_sensitive(false);
    let reload = button("view-refresh-symbolic", &pgettext("a browser's button", "Reload"));
    let home = button("go-home-symbolic", &gettext("Start page"));
    let placeholder = if env.workspace == HOST_WORKSPACE {
        gettext("Search or enter a URL")
    } else {
        gettext("Search, a URL, or a port like :5173 on localhost")
    };
    let entry = gtk::Entry::builder()
        .hexpand(true)
        .width_request(80)
        .placeholder_text(placeholder)
        .input_purpose(gtk::InputPurpose::Url)
        .build();
    crate::a11y::name(&entry, &pgettext("where a browser's address is typed", "Address"));
    let profile_button = gtk::MenuButton::builder().css_classes(["flat"]).build();
    let tabs_button = gtk::Button::builder().css_classes(["flat"]).build();
    let menu = gio::Menu::new();
    menu.append(Some(&gettext("Find in the Page…")), Some("browser.find"));
    menu.append(Some(&gettext("Open in Your Browser")), Some("browser.external"));
    menu.append(Some(&gettext("Web Inspector")), Some("browser.inspect"));
    let more = gtk::MenuButton::builder()
        .icon_name("view-more-symbolic")
        // Translators: A button with a menu, or a row with more fields in it.
        .tooltip_text(pgettext("an action", "More"))
        .css_classes(["flat"])
        .build();
    // With the keys its items have as it opens.
    more.set_create_popup_func(move |button| button.set_menu_model(Some(&shortcuts::with_keys(&menu))));

    let toolbar = gtk::Box::builder().spacing(2).css_classes(["browser-toolbar"]).build();
    for w in [back.upcast_ref::<gtk::Widget>(), forward.upcast_ref(), reload.upcast_ref(), home.upcast_ref()] {
        toolbar.append(w);
    }
    toolbar.append(&entry);
    toolbar.append(&profile_button);
    toolbar.append(&tabs_button);
    toolbar.append(&more);

    let tabs = adw::TabView::builder().hexpand(true).vexpand(true).build();
    tabs.remove_shortcuts(adw::TabViewShortcuts::all());
    // New tab, with the other kinds of tab in its dropdown.
    let (new_tab_menu, related_menu, profiles_menu) = new_tab_menu();
    let new_tab_tip = shortcuts::hinted(gettext("New tab"), "browser-new-tab");
    let new_tab = adw::SplitButton::builder()
        .icon_name(crate::window::NEW_TAB_ICON)
        .tooltip_text(&new_tab_tip)
        .dropdown_tooltip(gettext("Other kinds of tab"))
        .menu_model(&new_tab_menu)
        .css_classes(["flat"])
        .build();
    let tab_bar = adw::TabBar::builder().view(&tabs).autohide(false).end_action_widget(&new_tab).build();
    // Translators: What a screen reader calls a browser pane's own tabs.
    crate::a11y::name_tab_lists(&tab_bar, &pgettext("a browser", "Pages"));

    let tree = TabList::new(&tabs);
    let side_new_tab = adw::SplitButton::builder()
        .child(&adw::ButtonContent::builder().icon_name(crate::window::NEW_TAB_ICON).label(gettext("New tab")).build())
        .tooltip_text(&new_tab_tip)
        .dropdown_tooltip(gettext("Other kinds of tab"))
        .menu_model(&new_tab_menu)
        .halign(gtk::Align::Center)
        .margin_top(4)
        .margin_bottom(4)
        .css_classes(["flat"])
        .build();
    let sidebar = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .width_request(MIN_TAB_LIST_WIDTH)
        .css_classes(["tab-sidebar"])
        .visible(false)
        .build();
    sidebar.append(&tree.view);
    sidebar.append(&side_new_tab);

    // The tab list's edge drags to resize it, for every pane at once.
    let width = env.settings.borrow().browser_tab_width;
    let row = gtk::Paned::builder()
        .start_child(&sidebar)
        .end_child(&tabs)
        .resize_start_child(false)
        .shrink_start_child(false)
        .shrink_end_child(false)
        .position(if width > 0 { width } else { TAB_LIST_WIDTH })
        .css_classes(["tab-split"])
        .build();
    let settings = env.settings.clone();
    let toast = env.toast.clone();
    panes::on_divider_dragged(&row, move |width| {
        let mut settings = settings.borrow_mut();
        settings.browser_tab_width = width;
        if let Err(e) = settings.save() {
            drop(settings);
            toast(&e);
        }
    });
    // Let narrow panes clip the toolbar rather than force their width on
    // the neighboring panes.
    let toolbar_scroll = gtk::ScrolledWindow::builder()
        .child(&toolbar)
        .hscrollbar_policy(gtk::PolicyType::External)
        .vscrollbar_policy(gtk::PolicyType::Never)
        .propagate_natural_height(true)
        .build();
    let body = gtk::Box::new(gtk::Orientation::Vertical, 0);
    body.append(&toolbar_scroll);
    body.append(&tab_bar);
    body.append(&row);
    // On what a preview of the pane shows too, unlike the leaf's.
    body.add_controller(gtk::ShortcutController::for_model(&shortcuts::after_page_shortcuts()));
    let leaf = panes::new_leaf(Kind::Browser, &body, &env.host);
    let fullscreen_in_pane = panes::add_fullscreen_choice(leaf.upcast_ref(), &env.settings, env.toast.clone());
    let agents_menu = gio::Menu::new();
    agents_menu.append(Some(&gettext("Let Agents Use This Pane")), Some("browser.agents"));
    panes::add_menu_section(leaf.upcast_ref(), &agents_menu);
    let agents_mark = gtk::Button::builder()
        .icon_name("preferences-desktop-remote-desktop-symbolic")
        .visible(false)
        .css_classes(["flat", "pane-button", "agents-allowed"])
        .build();
    panes::add_tool(leaf.upcast_ref(), &agents_mark);

    let default_profile = env
        .settings
        .borrow()
        .workspace_browser_profiles
        .get(&env.workspace)
        .map(|k| BrowserProfile::from_key(k))
        .unwrap_or(BrowserProfile::Isolated);
    let pane = Rc::new(Pane {
        env: env.clone(),
        leaf: leaf.downgrade(),
        toolbar: toolbar_scroll,
        tabs,
        tab_bar,
        sidebar,
        split: row,
        tree,
        entry,
        back,
        forward,
        profile_button,
        tabs_button,
        shown_tabs: Cell::default(),
        related_menu,
        profiles_menu,
        inspect: gio::SimpleAction::new_stateful("inspect", None, &false.to_variant()),
        agents: gio::SimpleAction::new_stateful("agents", None, &false.to_variant()),
        agents_here: Cell::new(false),
        agents_mark,
        fullscreen_in_pane,
        fullscreen: RefCell::new(None),
        profile: RefCell::new(default_profile),
        syncing: Cell::new(false),
        editing: Cell::new(false),
    });
    // The leaf owns the pane state; everything else holds weak references.
    PANE_KEY.set(&leaf, pane.clone());

    pane.connect(&reload, &home, &new_tab, &side_new_tab);
    pane.show_agents();
    (leaf.upcast(), pane)
}

fn pane_of(leaf: &gtk::Widget) -> Option<Rc<Pane>> {
    PANE_KEY.get(leaf)
}

/// The address of the page the browser pane at `leaf` shows, if any.
pub fn uri(leaf: &gtk::Widget) -> Option<String> {
    let uri = pane_of(leaf)?.current_view()?.uri()?;
    Some(uri.to_string()).filter(|uri| uri != HOME)
}

/// One of a browser pane's own tabs, as `insulr pane list --json` lists it.
#[derive(Debug, serde::Serialize)]
pub struct ListedTab {
    /// The address of its page, as `uri` gives it.
    pub url: Option<String>,
    /// Its title, as the tab shows it.
    pub title: String,
    /// Whether it's the tab the pane shows.
    pub selected: bool,
}

/// The tabs of the browser pane at `leaf`, in their order.
pub fn tabs(leaf: &gtk::Widget) -> Option<Vec<ListedTab>> {
    let pane = pane_of(leaf)?;
    let selected = pane.tabs.selected_page();
    let listed = (0..pane.tabs.n_pages()).map(|i| pane.tabs.nth_page(i)).map(|page| ListedTab {
        url: view_in(&page).and_then(|view| view.uri()).map(|uri| uri.to_string()).filter(|uri| uri != HOME),
        title: tabtitle::of(&page).english,
        selected: selected.as_ref() == Some(&page),
    });
    Some(listed.collect())
}

/// Whether the browser pane at `leaf` lets agents read and use it: the
/// person lets them there, or in every browser pane of its profile.
pub fn lets_agents(leaf: &gtk::Widget) -> bool {
    pane_of(leaf).is_some_and(|pane| pane.lets_agents())
}

/// Lets agents read and use the browser pane at `leaf`, as its menu does,
/// once the person has said they may.
pub fn let_agents_in(leaf: &gtk::Widget) {
    if let Some(pane) = pane_of(leaf) {
        pane.let_agents(true);
    }
}

/// Shows again whether agents may use the browser pane at `leaf`, as its
/// profile's Preferences have changed.
pub fn show_agents(leaf: &gtk::Widget) {
    if let Some(pane) = pane_of(leaf) {
        pane.show_agents();
    }
}

/// The page the browser pane at `leaf` shows.
pub fn page_view(leaf: &gtk::Widget) -> Option<webkit::WebView> {
    pane_of(leaf)?.current_view()
}

/// Loads again each page the browser pane at `leaf` failed to load, as
/// once the proxy its workspace goes through listens.
pub fn retry_failed(leaf: &gtk::Widget) {
    let Some(pane) = pane_of(leaf) else { return };
    for view in pane.views() {
        // One gone from since is left.
        if let Some(uri) = FAILED_KEY.take(&view)
            && view.uri().as_deref() == Some(uri.as_str())
        {
            view.load_uri(&uri);
        }
    }
}

/// Closes the tab of `view`, which downloads a file, when a page opened it
/// for that and it has shown nothing.
pub fn close_if_blank(view: &webkit::WebView) {
    if !OPENED_KEY.is_set(view) {
        return;
    }
    let close = |view: &webkit::WebView| {
        if view.uri().is_none_or(|uri| uri.is_empty()) {
            view.try_close();
        }
    };
    close(view);
    // It has the file's address until WebKit says that it stopped loading
    // it, which can be after it says that it downloads it.
    view.connect_load_failed(move |view, _, _, _| {
        close(view);
        false
    });
}

/// Whether `leaf` is a built-in browser pane.
pub fn is_pane(leaf: &gtk::Widget) -> bool {
    pane_of(leaf).is_some()
}

/// Opens `url` in a new tab of an existing browser pane.
pub fn open_tab(leaf: &gtk::Widget, url: &str) -> bool {
    let Some(pane) = pane_of(leaf) else { return false };
    // A pane still on the start page it opened with shows the page there,
    // rather than in a tab beside it.
    match pane.current_view().filter(|view| view.uri().as_deref() == Some(HOME) && !view.can_go_back()) {
        Some(view) => view.load_uri(url),
        None => pane.open(Some(url), true),
    }
    true
}

/// Opens `url` in an existing browser pane in place of the page it shows,
/// or in a new tab when it shows none.
pub fn replace_page(leaf: &gtk::Widget, url: &str) -> bool {
    let Some(pane) = pane_of(leaf) else { return false };
    match pane.current_view() {
        Some(view) => view.load_uri(url),
        None => pane.open(Some(url), true),
    }
    true
}

pub fn zoom(leaf: &gtk::Widget, factor: Option<f64>) -> bool {
    let Some(view) = pane_of(leaf).and_then(|p| p.current_view()) else { return false };
    view.set_zoom_level(factor.map_or(1.0, |f| (view.zoom_level() * f).clamp(0.3, 5.0)));
    true
}

/// Opens the bar that finds text in the page the browser pane at `leaf`
/// shows. False if it isn't one.
pub fn find(leaf: &gtk::Widget) -> bool {
    page_view(leaf).inspect(page_find::open).is_some()
}

/// Opens that bar, or closes it when it's open.
pub fn toggle_find(leaf: &gtk::Widget) -> bool {
    page_view(leaf).inspect(page_find::toggle).is_some()
}

impl Pane {
    fn connect(
        self: &Rc<Self>,
        reload: &gtk::Button,
        home: &gtk::Button,
        new_tab: &adw::SplitButton,
        side_new: &adw::SplitButton,
    ) {
        let weak = Rc::downgrade(self);
        let with = move |f: fn(&Rc<Pane>)| {
            let weak = weak.clone();
            move || {
                if let Some(pane) = weak.upgrade() {
                    f(&pane)
                }
            }
        };
        let on = |b: &gtk::Button, f: fn(&Rc<Pane>)| {
            let f = with(f);
            b.connect_clicked(move |_| f());
        };
        on(&self.back, |p| p.current_view().iter().for_each(|v| v.go_back()));
        on(&self.forward, |p| p.current_view().iter().for_each(|v| v.go_forward()));
        // A mouse's side buttons go back and forward through the page's
        // history, as in other browsers: 8 and 9, or 11 and 10 from a mouse
        // with buttons named so.
        let sides = gtk::GestureClick::builder().button(0).propagation_phase(gtk::PropagationPhase::Capture).build();
        let weak = Rc::downgrade(self);
        sides.connect_pressed(move |click, _, _, _| {
            let back = match click.current_button() {
                8 | 11 => true,
                9 | 10 => false,
                _ => return,
            };
            let Some(view) = weak.upgrade().and_then(|p| p.current_view()) else { return };
            click.set_state(gtk::EventSequenceState::Claimed);
            match back {
                true => view.go_back(),
                false => view.go_forward(),
            }
        });
        self.tabs.add_controller(sides);
        on(reload, |p| p.current_view().iter().for_each(|v| v.reload()));
        on(home, |p| p.current_view().iter().for_each(|v| p.show_home(v)));
        for button in [new_tab, side_new] {
            let f = with(|p| p.new_tab());
            button.connect_clicked(move |_| f());
            // Profiles come and go, so list them as the dropdown opens.
            if let Some(popover) = button.popover() {
                let f = with(|p| p.fill_profiles_menu());
                popover.connect_show(move |_| f());
            }
        }

        let weak = Rc::downgrade(self);
        self.entry.connect_activate(move |entry| {
            let Some(pane) = weak.upgrade() else { return };
            pane.editing.set(false);
            let search = {
                let settings = pane.env.settings.borrow();
                settings.search_engine.template(&settings.custom_search)
            };
            let Some(uri) = resolve_input(&entry.text(), &search) else { return };
            match pane.current_view() {
                Some(view) => {
                    view.load_uri(&uri);
                    view.grab_focus();
                }
                None => pane.open(Some(&uri), true),
            }
        });

        // Typing in the address bar marks it as being edited, so tab and
        // page updates leave it alone until Enter or Escape.
        let weak = Rc::downgrade(self);
        self.entry.connect_changed(move |entry| {
            if let Some(pane) = weak.upgrade()
                && !pane.syncing.get()
                && focus_within(entry.upcast_ref())
            {
                pane.editing.set(true);
            }
        });
        let escape = gtk::EventControllerKey::new();
        let weak = Rc::downgrade(self);
        escape.connect_key_pressed(move |_, key, _, _| {
            if key == gtk::gdk::Key::Escape
                && let Some(pane) = weak.upgrade()
            {
                pane.editing.set(false);
                pane.sync_toolbar();
                if let Some(view) = pane.current_view() {
                    view.grab_focus();
                }
                return glib::Propagation::Stop;
            }
            glib::Propagation::Proceed
        });
        self.entry.add_controller(escape);

        let weak = Rc::downgrade(self);
        self.tabs_button.connect_clicked(move |_| {
            let Some(pane) = weak.upgrade() else { return };
            let tabs = pane.shown_tabs.get().next();
            pane.set_tabs(tabs);
            // The last choice becomes the default for new panes.
            let mut settings = pane.env.settings.borrow_mut();
            settings.browser_tabs = tabs;
            if let Err(e) = settings.save() {
                drop(settings);
                (pane.env.toast)(&e);
            }
        });

        let popover = gtk::Popover::new();
        self.profile_button.set_popover(Some(&popover));
        let weak = Rc::downgrade(self);
        popover.connect_show(move |popover| {
            if let Some(pane) = weak.upgrade() {
                popover.set_child(Some(&pane.profile_menu(popover)));
            }
        });

        // The tab list marks container tabs with their color, as the tab
        // bar does with each tab's indicator.
        let weak = Rc::downgrade(self);
        self.tree.set_decorate(Box::new(move |page, row| {
            let Some(pane) = weak.upgrade() else { return };
            let color = pane.container_color(page);
            page.set_indicator_icon(color.map(browser_profiles::container_dot).as_ref());
            page.set_indicator_tooltip(&if color.is_some() { gettext("Temporary container") } else { String::new() });
            set_container_class(row, color);
        }));
        self.tree.bind();
        let weak = Rc::downgrade(self);
        self.tabs.connect_selected_page_notify(move |_| {
            if let Some(pane) = weak.upgrade() {
                pane.sync_toolbar();
                pane.sync_bars();
            }
        });
        // Changed while a page is fullscreen, it moves there at once.
        let weak = Rc::downgrade(self);
        self.fullscreen_in_pane.connect_state_notify(move |_| {
            if let Some(pane) = weak.upgrade() {
                pane.place_fullscreen();
            }
        });
        let weak = Rc::downgrade(self);
        self.tabs.connect_n_pages_notify(move |tabs| {
            let Some(pane) = weak.upgrade() else { return };
            if tabs.n_pages() == 0
                && let Some(leaf) = pane.leaf.upgrade()
            {
                (pane.env.host)(leaf.upcast_ref(), Command::Ended);
            }
        });
        // Tabs also leave when dragged to another pane, and arrive from one.
        let weak = Rc::downgrade(self);
        self.tabs.connect_page_detached(move |_, page, _| {
            let Some(pane) = weak.upgrade() else { return };
            if let BrowserProfile::Container(id) = BrowserProfile::from_key(&page.child().widget_name()) {
                pane.env.sessions.container_tab_removed(id);
            }
        });
        let weak = Rc::downgrade(self);
        self.tabs.connect_page_attached(move |_, page, _| {
            let Some(pane) = weak.upgrade() else { return };
            if let BrowserProfile::Container(id) = BrowserProfile::from_key(&page.child().widget_name()) {
                pane.env.sessions.container_tab_added(id);
            }
        });

        let actions = gio::SimpleActionGroup::new();
        let simple = |name: &str, f: fn(&Rc<Pane>)| {
            let action = gio::SimpleAction::new(name, None);
            let f = with(f);
            action.connect_activate(move |_, _| f());
            actions.add_action(&action);
        };
        simple("new-tab", |p| p.new_tab());
        simple("close-tab", |p| {
            if let Some(page) = p.tabs.selected_page() {
                p.tabs.close_page(&page);
            }
        });
        simple("next-tab", |p| p.cycle(1));
        simple("previous-tab", |p| p.cycle(-1));
        simple("address", |p| p.focus_entry());
        simple("find", |p| p.current_view().iter().for_each(page_find::open));
        simple("find-next", |p| p.current_view().iter().for_each(|v| page_find::step(v, false)));
        simple("find-previous", |p| p.current_view().iter().for_each(|v| page_find::step(v, true)));
        let select_tab = gio::SimpleAction::new("select-tab", Some(glib::VariantTy::INT32));
        let weak = Rc::downgrade(self);
        select_tab.connect_activate(move |_, index| {
            let (Some(pane), Some(index)) = (weak.upgrade(), index.and_then(|i| i.get::<i32>())) else { return };
            if index < pane.tabs.n_pages() {
                pane.tabs.set_selected_page(&pane.tabs.nth_page(index));
            }
        });
        actions.add_action(&select_tab);
        let external = gio::SimpleAction::new("external", None);
        let weak = Rc::downgrade(self);
        external.connect_activate(move |_, _| {
            let Some(pane) = weak.upgrade() else { return };
            let Some(uri) = pane.current_view().and_then(|v| v.uri()).filter(|u| u != HOME) else { return };
            let window = pane.leaf.upgrade().and_then(|l| l.root()).and_downcast::<gtk::Window>();
            crate::launch::open_uri(&uri, window.as_ref());
        });
        actions.add_action(&external);
        for (name, relation) in
            [("new-child", Relation::Child), ("new-sibling", Relation::Sibling), ("new-container", Relation::Container)]
        {
            let action = gio::SimpleAction::new(name, None);
            let weak = Rc::downgrade(self);
            action.connect_activate(move |_, _| {
                if let Some(pane) = weak.upgrade() {
                    pane.new_related(relation);
                }
            });
            actions.add_action(&action);
        }
        let new_in = gio::SimpleAction::new("new-in", Some(glib::VariantTy::STRING));
        let weak = Rc::downgrade(self);
        new_in.connect_activate(move |_, key| {
            let (Some(pane), Some(key)) = (weak.upgrade(), key.and_then(|k| k.get::<String>())) else { return };
            pane.open_at(None, &BrowserProfile::from_key(&key), Place::End, true);
            pane.entry.grab_focus();
        });
        actions.add_action(&new_in);
        let weak = Rc::downgrade(self);
        self.inspect.connect_activate(move |_, _| {
            if let Some(view) = weak.upgrade().and_then(|p| p.current_view()) {
                toggle_inspector(&view);
            }
        });
        actions.add_action(&self.inspect);
        let weak = Rc::downgrade(self);
        self.agents.connect_activate(move |action, _| {
            let on = !action.state().and_then(|s| s.get::<bool>()).unwrap_or(false);
            if let Some(pane) = weak.upgrade() {
                pane.let_agents(on);
            }
        });
        actions.add_action(&self.agents);
        // The mark stops them, or while Preferences let them use every
        // browser pane, opens Preferences there.
        let weak = Rc::downgrade(self);
        self.agents_mark.connect_clicked(move |mark| {
            let Some(pane) = weak.upgrade() else { return };
            match pane.agents_everywhere() {
                true => crate::window::access::show_preferences(mark.upcast_ref(), "browsers"),
                false => pane.let_agents(false),
            }
        });

        let Some(leaf) = self.leaf.upgrade() else { return };
        panes::insert_actions(leaf.upcast_ref(), "browser", &actions);

        // Browser keys only while this pane has focus, as actions the
        // pane shortcuts activate (see `shortcuts`); capture phase so pages
        // can't take them, and local so terminals keep Ctrl+W.
        leaf.add_controller(shortcuts::page_keys());

        // Keep landing pages live as ports come and go. show_home skips
        // views whose page wouldn't change, so status updates don't reload
        // (and flicker) every few seconds.
        let weak = Rc::downgrade(self);
        self.env.listeners.borrow_mut().push(Box::new(move |_| {
            let Some(pane) = weak.upgrade() else { return false };
            for view in pane.views() {
                if view.uri().as_deref() == Some(HOME) && !view.is_loading() {
                    pane.show_home(&view);
                }
            }
            true
        }));
    }

    /// Whether the profile's Preferences let agents use every browser pane.
    fn agents_everywhere(&self) -> bool {
        self.env.settings.borrow().agents_use_browser_panes
    }

    fn lets_agents(&self) -> bool {
        self.agents_here.get() || self.agents_everywhere()
    }

    /// Lets agents read and use the pane, or stops them, here; a prompt
    /// asking for it is answered.
    fn let_agents(&self, on: bool) {
        self.agents_here.set(on);
        self.show_agents();
        if let Some(leaf) = self.leaf.upgrade().filter(|_| on) {
            crate::window::access::let_in(leaf.upcast_ref());
        }
    }

    /// Shows whether agents may read and use the pane, in its menu and its
    /// header, and catches what its pages log while they may.
    fn show_agents(&self) {
        let (on, everywhere) = (self.lets_agents(), self.agents_everywhere());
        self.agents.set_state(&on.to_variant());
        self.agents.set_enabled(!everywhere);
        self.agents_mark.set_visible(on);
        self.agents_mark.set_tooltip_text(Some(&match everywhere {
            true => gettext(
                // Translators: insulr browser is a command.
                "Agents in this workspace's terminals can read and use this pane, with insulr browser, as \
                 Preferences let them use every browser pane. Click to change that.",
            ),
            false => gettext(
                // Translators: insulr browser is a command.
                "Agents in this workspace's terminals can read and use this pane, with insulr browser. Click to \
                 stop them.",
            ),
        }));
        for view in self.views() {
            match on {
                true => crate::browser_agents::install(&view),
                false => crate::browser_agents::uninstall(&view),
            }
        }
    }

    fn views(&self) -> Vec<webkit::WebView> {
        (0..self.tabs.n_pages()).filter_map(|i| view_in(&self.tabs.nth_page(i))).collect()
    }

    fn current_view(&self) -> Option<webkit::WebView> {
        self.tabs.selected_page().as_ref().and_then(view_in)
    }

    fn page_of(&self, view: &webkit::WebView) -> Option<adw::TabPage> {
        (0..self.tabs.n_pages()).map(|i| self.tabs.nth_page(i)).find(|p| view_in(p).as_ref() == Some(view))
    }

    fn new_tab(self: &Rc<Self>) {
        self.open(None, true);
        self.entry.grab_focus();
    }

    /// A tab under the current one or beside it, in the current tab's
    /// profile, or beside it in a new temporary container.
    fn new_related(self: &Rc<Self>, relation: Relation) {
        let Some(current) = self.tabs.selected_page() else { return self.new_tab() };
        let at = self.tabs.page_position(&current) as usize;
        let (profile, place) = match relation {
            Relation::Child => (BrowserProfile::from_key(&current.child().widget_name()), Place::ChildOf(at)),
            Relation::Sibling => (BrowserProfile::from_key(&current.child().widget_name()), Place::SiblingOf(at)),
            Relation::Container => (self.env.sessions.new_container(), Place::SiblingOf(at)),
        };
        self.open_at(None, &profile, place, true);
        self.entry.grab_focus();
    }

    /// The dropdown's profiles: every one but the pane's own, which plain
    /// New tab uses.
    fn fill_profiles_menu(&self) {
        let own = self.profile.borrow().clone();
        let mut profiles =
            vec![BrowserProfile::Isolated, BrowserProfile::Shared(browser_profiles::DEFAULT_SHARED.into())];
        profiles.extend(
            self.env.settings.borrow().shared_browser_profiles.iter().map(|n| BrowserProfile::Shared(n.clone())),
        );
        profiles.push(BrowserProfile::Private);
        self.profiles_menu.remove_all();
        for profile in profiles.into_iter().filter(|p| *p != own) {
            let label = match &profile {
                BrowserProfile::Shared(name) if name != browser_profiles::DEFAULT_SHARED => {
                    // Translators: {name} is a browser profile.
                    gettext!("New Tab in {name}", name)
                }
                BrowserProfile::Isolated => gettext("New Isolated Tab"),
                BrowserProfile::Private => gettext("New Private Tab"),
                BrowserProfile::Shared(_) => gettext("New Shared Tab"),
                // Which a menu item of its own opens.
                BrowserProfile::Container(_) => gettext("New Tab in a Temporary Container"),
            };
            let item = gio::MenuItem::new(Some(&label), None);
            item.set_action_and_target_value(Some("browser.new-in"), Some(&profile.key().to_variant()));
            self.profiles_menu.append_item(&item);
        }
    }

    /// Opens a tab at the end in the pane's profile; `None` shows the
    /// landing page.
    fn open(self: &Rc<Self>, url: Option<&str>, select: bool) {
        let profile = self.profile.borrow().clone();
        self.open_at(url, &profile, Place::End, select);
    }

    fn open_at(self: &Rc<Self>, url: Option<&str>, profile: &BrowserProfile, place: Place, select: bool) {
        let view = self.make_view(profile);
        self.add_tab(&view, profile, place, select);
        match url {
            Some(url) => view.load_uri(url),
            None => self.show_home(&view),
        }
    }

    /// Marks container tabs with their color, in both tab layouts.
    fn refresh_tree(&self) {
        self.tree.refresh();
    }

    fn container_color(&self, page: &adw::TabPage) -> Option<usize> {
        match BrowserProfile::from_key(&page.child().widget_name()) {
            BrowserProfile::Container(id) => self.env.sessions.container_color(id),
            _ => None,
        }
    }

    fn sync_inspector(&self) {
        let open = self.current_view().is_some_and(|v| inspector_docked(&v));
        self.inspect.set_state(&open.to_variant());
    }

    fn make_view(self: &Rc<Self>, profile: &BrowserProfile) -> webkit::WebView {
        let session = self.env.sessions.get(&self.env.workspace, profile);
        let view = webkit::WebView::builder().network_session(&session).hexpand(true).vexpand(true).build();
        usage::follow_web_process(&view);
        crate::a11y::let_tab_leave(&view);
        view
    }

    /// Puts `view` in a tab of the pane, or without tabs of its own, once
    /// the pane has its page, in a pane of its own: in a tab of the
    /// workspace's, or stacked on this pane.
    fn add_tab(self: &Rc<Self>, view: &webkit::WebView, profile: &BrowserProfile, place: Place, select: bool) {
        let tabs = self.shown_tabs.get();
        if !tabs.in_pane()
            && self.tabs.n_pages() > 0
            && let Some(leaf) = self.leaf.upgrade()
        {
            let pane = adopt(&self.env, view, profile, tabs);
            (self.env.open_pane)(leaf.upcast_ref(), &pane, place, select, tabs == BrowserTabs::Stack);
            return;
        }
        self.setup_view(view);
        // The wrapper lets a tab swap its WebView when its profile changes.
        let wrapper = gtk::Box::builder().orientation(gtk::Orientation::Vertical).name(profile.key()).build();
        wrapper.append(&page_find::bar_for(view));
        wrapper.append(view);
        let page = self.tree.insert(&wrapper, place);
        tabtitle::set(&page, tab_title(view, &self.env.workspace));
        self.watch(view);
        if select {
            self.tabs.set_selected_page(&page);
        }
    }

    fn setup_view(self: &Rc<Self>, view: &webkit::WebView) {
        if let Some(settings) = WebViewExt::settings(view) {
            settings.set_enable_developer_extras(true);
        }
        offer_your_browser(view);
        if self.lets_agents() {
            crate::browser_agents::install(view);
        }
        view.connect_load_changed(|view, event| {
            if event == webkit::LoadEvent::Committed {
                crate::browser_agents::loaded(view, &view.uri().unwrap_or_default());
            }
        });
        // A file WebKit can't show is downloaded, where it would do nothing.
        view.connect_decide_policy(|_, decision, _| {
            let Some(response) = decision.downcast_ref::<webkit::ResponsePolicyDecision>() else { return false };
            // One with nothing in it has no type.
            let nothing = response.response().is_none_or(|r| r.status_code() == 204);
            if nothing || response.is_mime_type_supported() {
                return false;
            }
            decision.download();
            true
        });
        // Pages get no camera, microphone, screen, location, notifications,
        // clipboard or pointer lock. WebKit would refuse all but the last.
        view.connect_permission_request(|_, request| {
            request.deny();
            true
        });
        // To load again once a proxy it needed listens (see `retry_failed`).
        view.connect_load_failed(|view, _, uri, _| {
            FAILED_KEY.set(view, uri.to_string());
            false
        });
        // The inspector opens docked under the page, in the tab, instead of
        // in a window of its own.
        if let Some(inspector) = view.inspector() {
            let page_view = view.downgrade();
            let weak = Rc::downgrade(self);
            inspector.connect_open_window(move |inspector| {
                let (Some(view), Some(tools)) = (page_view.upgrade(), inspector.web_view()) else { return false };
                dock_inspector(&view, tools.upcast_ref());
                if let Some(pane) = weak.upgrade() {
                    pane.sync_inspector();
                }
                true
            });
            let page_view = view.downgrade();
            let weak = Rc::downgrade(self);
            inspector.connect_closed(move |_| {
                if let Some(view) = page_view.upgrade() {
                    undock_inspector(&view);
                }
                if let Some(pane) = weak.upgrade() {
                    pane.sync_inspector();
                }
            });
        }

        // window.open() and target=_blank open a related view in a child
        // tab, so window.opener and postMessage keep working for OAuth
        // popups. The related view shares the opener's session, container
        // or not.
        let weak = Rc::downgrade(self);
        view.connect_create(move |opener, _| {
            let pane = weak.upgrade()?;
            let opener_page = pane.page_of(opener);
            let profile = opener_page
                .as_ref()
                .map(|p| BrowserProfile::from_key(&p.child().widget_name()))
                .unwrap_or_else(|| pane.profile.borrow().clone());
            let place = opener_page.map_or(Place::End, |p| Place::ChildOf(pane.tabs.page_position(&p) as usize));
            let view = webkit::WebView::builder().related_view(opener).hexpand(true).vexpand(true).build();
            usage::follow_web_process(&view);
            crate::a11y::let_tab_leave(&view);
            pane.add_tab(&view, &profile, place, true);
            OPENED_KEY.set(&view, ());
            Some(view.upcast())
        });
        // A page going fullscreen (a video, say) fills the screen, or the
        // pane while it keeps them. Handled here, WebKit leaves Insulr's
        // window as it is rather than making it fullscreen.
        let weak = Rc::downgrade(self);
        view.connect_enter_fullscreen(move |view| {
            if let Some(pane) = weak.upgrade() {
                pane.enter_fullscreen(view);
            }
            true
        });
        // Back in the pane by then. WebKit takes the window out of
        // fullscreen unless this is handled, so it is when the window was
        // fullscreen already.
        let weak = Rc::downgrade(self);
        view.connect_leave_fullscreen(move |view| {
            if let Some(pane) = weak.upgrade() {
                pane.leave_fullscreen(view);
            }
            view.root().and_downcast::<gtk::Window>().is_some_and(|w| w.is_fullscreen())
        });
        let weak = Rc::downgrade(self);
        view.connect_close(move |view| {
            if let Some(pane) = weak.upgrade()
                && let Some(page) = pane.page_of(view)
            {
                pane.tabs.close_page(&page);
            }
        });
    }

    /// Keeps the tab and, for the selected tab, the toolbar in step with `view`.
    fn watch(self: &Rc<Self>, view: &webkit::WebView) {
        let weak = Rc::downgrade(self);
        let update = move |view: &webkit::WebView| {
            let Some(pane) = weak.upgrade() else { return };
            if let Some(page) = pane.page_of(view) {
                tabtitle::set(&page, tab_title(view, &pane.env.workspace));
                page.set_loading(view.is_loading());
            }
            if pane.current_view().as_ref() == Some(view) {
                pane.sync_toolbar();
            }
        };
        let u = update.clone();
        view.connect_uri_notify(move |v| u(v));
        let u = update.clone();
        view.connect_title_notify(move |v| u(v));
        let u = update.clone();
        view.connect_is_loading_notify(move |v| u(v));
        view.connect_load_changed(move |v, _| update(v));
        let weak = Rc::downgrade(self);
        view.connect_estimated_load_progress_notify(move |view| {
            let Some(pane) = weak.upgrade() else { return };
            if pane.current_view().as_ref() == Some(view) {
                let p = view.estimated_load_progress();
                pane.entry.set_progress_fraction(if p >= 1.0 { 0.0 } else { p });
            }
        });
    }

    fn focus_entry(&self) {
        self.entry.grab_focus();
        self.entry.select_region(0, -1);
    }

    fn sync_toolbar(&self) {
        let view = self.current_view();
        let uri = view.as_ref().and_then(|v| v.uri()).unwrap_or_default();
        let shown = if uri == HOME { "" } else { uri.as_str() };
        // Never overwrite what the user is typing.
        if !self.editing.get() && self.entry.text() != shown {
            self.syncing.set(true);
            self.entry.set_text(shown);
            self.syncing.set(false);
        }
        self.back.set_sensitive(view.as_ref().is_some_and(|v| v.can_go_back()));
        self.forward.set_sensitive(view.as_ref().is_some_and(|v| v.can_go_forward()));
        self.entry.set_progress_fraction(0.0);
        self.sync_inspector();
        let profile = self.current_profile();
        let color = match profile {
            BrowserProfile::Container(id) => self.env.sessions.container_color(id),
            _ => None,
        };
        set_container_class(self.profile_button.upcast_ref(), color);
        self.profile_button.set_icon_name(profile.icon());
        self.profile_button.set_tooltip_text(Some(&gettext!(
            "Browser profile: {profile} ({about})",
            profile = profile.label(),
            about = profile.description(&self.env.workspace),
        )));
        if let (Some(view), Some(leaf)) = (view, self.leaf.upgrade()) {
            panes::set_title(leaf.upcast_ref(), tab_title(&view, &self.env.workspace), &self.env.host);
        }
    }

    fn current_profile(&self) -> BrowserProfile {
        self.tabs
            .selected_page()
            .map(|p| BrowserProfile::from_key(&p.child().widget_name()))
            .unwrap_or_else(|| self.profile.borrow().clone())
    }

    fn cycle(&self, delta: i32) {
        let n = self.tabs.n_pages();
        let Some(page) = self.tabs.selected_page() else { return };
        let next = (self.tabs.page_position(&page) + delta).rem_euclid(n.max(1));
        self.tabs.set_selected_page(&self.tabs.nth_page(next));
    }

    /// Shows the tabs along the top, in a sidebar on either side, or not
    /// at all.
    fn set_tabs(&self, tabs: BrowserTabs) {
        self.shown_tabs.set(tabs);
        tablist::set_side(&self.split, tabs == BrowserTabs::Right);
        self.sync_bars();
        // The button says what pressing it does; without tabs of its own
        // there's nothing for it to do.
        let (icon, tip) = match tabs.next() {
            BrowserTabs::Top => ("view-reveal-symbolic", gettext("Show tabs on top")),
            BrowserTabs::Left => ("sidebar-show-symbolic", gettext("Show tabs in a sidebar on the left")),
            BrowserTabs::Right => ("sidebar-show-right-symbolic", gettext("Show tabs in a sidebar on the right")),
            BrowserTabs::Hidden => ("view-conceal-symbolic", gettext("Hide the tabs")),
            BrowserTabs::Off | BrowserTabs::Stack => ("", String::new()),
        };
        self.tabs_button.set_visible(tabs.in_pane());
        self.tabs_button.set_icon_name(icon);
        self.tabs_button.set_tooltip_text(Some(&tip));
    }

    fn enter_fullscreen(self: &Rc<Self>, view: &webkit::WebView) {
        if let Some(Fullscreen { view: old, screen: Some(screen) }) = self.fullscreen.take() {
            back_to_pane(&old, screen);
        }
        page_find::close(view);
        *self.fullscreen.borrow_mut() = Some(Fullscreen { view: view.clone(), screen: None });
        self.place_fullscreen();
    }

    fn leave_fullscreen(&self, view: &webkit::WebView) {
        if self.fullscreen.borrow().as_ref().is_none_or(|f| &f.view != view) {
            return;
        }
        if let Some(Fullscreen { view, screen: Some(screen) }) = self.fullscreen.take() {
            back_to_pane(&view, screen);
        }
        self.sync_bars();
    }

    /// Puts the fullscreen page where the pane's choice says: in its tab,
    /// or over the screen in a window of its own.
    fn place_fullscreen(self: &Rc<Self>) {
        let in_pane = self.fullscreen_in_pane.state().and_then(|s| s.get::<bool>()).unwrap_or(false);
        let shown = self.fullscreen.borrow().as_ref().map(|f| (f.view.clone(), f.screen.is_some()));
        match shown {
            Some((view, true)) if in_pane => {
                // Not borrowed while it's put back, which moves the focus.
                let screen = self.fullscreen.borrow_mut().as_mut().and_then(|f| f.screen.take());
                if let Some(screen) = screen {
                    back_to_pane(&view, screen);
                }
            }
            Some((view, false)) if !in_pane => {
                let screen = self.fill_screen(&view);
                if let Some(f) = self.fullscreen.borrow_mut().as_mut() {
                    f.screen = screen;
                }
            }
            _ => {}
        }
        self.sync_bars();
    }

    /// Moves `view` to a fullscreen window, returning that window and
    /// where the view was.
    fn fill_screen(self: &Rc<Self>, view: &webkit::WebView) -> Option<(gtk::Window, gtk::Widget)> {
        let main = self.leaf.upgrade().and_then(|l| l.root()).and_downcast::<gtk::Window>()?;
        let parent = view.parent()?;
        if let Some(paned) = parent.downcast_ref::<gtk::Paned>() {
            paned.set_start_child(gtk::Widget::NONE);
        } else {
            parent.downcast_ref::<gtk::Box>()?.remove(view);
        }
        let window = gtk::Window::builder().transient_for(&main).decorated(false).child(view).build();
        insulr_compositor::copies::watch(&window);
        if let Some(app) = main.application() {
            window.set_application(Some(&app));
        }
        let weak = Rc::downgrade(self);
        window.connect_close_request(move |_| {
            // Closed from outside: the page comes back to its tab and
            // leaves fullscreen there, as Escape would have it.
            if let Some(pane) = weak.upgrade() {
                let back = pane.fullscreen.borrow_mut().as_mut().and_then(|f| Some((f.view.clone(), f.screen.take()?)));
                if let Some((view, screen)) = back {
                    back_to_pane(&view, screen);
                    view.evaluate_javascript(
                        "document.exitFullscreen()",
                        None,
                        None,
                        None::<&gio::Cancellable>,
                        |_| {},
                    );
                }
            }
            glib::Propagation::Stop
        });
        window.fullscreen();
        window.present();
        view.grab_focus();
        Some((window, parent))
    }

    /// The pane's bars hide while the page shown is fullscreen in the pane.
    fn sync_bars(&self) {
        let hidden = self
            .fullscreen
            .borrow()
            .as_ref()
            .is_some_and(|f| f.screen.is_none() && self.current_view().as_ref() == Some(&f.view));
        let tabs = self.shown_tabs.get();
        self.toolbar.set_visible(!hidden);
        self.tab_bar.set_visible(!hidden && tabs == BrowserTabs::Top);
        self.sidebar.set_visible(!hidden && matches!(tabs, BrowserTabs::Left | BrowserTabs::Right));
    }

    fn show_home(&self, view: &webkit::WebView) {
        let html = landing(&self.env.workspace);
        let shown = view.uri().as_deref() == Some(HOME);
        let same = LANDING_KEY.get(view).is_some_and(|old| old == html);
        if shown && same {
            return;
        }
        LANDING_KEY.set(view, html.clone());
        view.load_html(&html, None);
    }

    /// Moves the selected tab into `profile` (a fresh WebView, same URL) and
    /// makes it the profile for new tabs in this pane.
    fn switch_profile(self: &Rc<Self>, profile: BrowserProfile) {
        *self.profile.borrow_mut() = profile.clone();
        let Some(page) = self.tabs.selected_page() else { return };
        let wrapper = page.child();
        if BrowserProfile::from_key(&wrapper.widget_name()) == profile {
            self.sync_toolbar();
            return;
        }
        let Some(wrapper) = wrapper.downcast_ref::<gtk::Box>() else { return };
        if let BrowserProfile::Container(id) = BrowserProfile::from_key(&wrapper.widget_name()) {
            self.env.sessions.container_tab_removed(id);
        }
        let uri = view_in(&page).and_then(|v| v.uri()).filter(|u| u != HOME);
        if let Some(old) = view_in(&page) {
            if let Some(inspector) = old.inspector() {
                inspector.close();
            }
            undock_inspector(&old);
        }
        // The page and its find bar.
        while let Some(child) = wrapper.first_child() {
            wrapper.remove(&child);
        }
        let view = self.make_view(&profile);
        self.setup_view(&view);
        wrapper.set_widget_name(&profile.key());
        wrapper.append(&page_find::bar_for(&view));
        wrapper.append(&view);
        self.watch(&view);
        match uri {
            Some(uri) => view.load_uri(&uri),
            None => self.show_home(&view),
        }
        self.refresh_tree();
        self.sync_toolbar();
        view.grab_focus();
    }

    fn profile_menu(self: &Rc<Self>, popover: &gtk::Popover) -> gtk::Widget {
        let current = self.current_profile();
        let workspace = self.env.workspace.clone();
        let mut profiles =
            vec![BrowserProfile::Isolated, BrowserProfile::Shared(browser_profiles::DEFAULT_SHARED.into())];
        profiles.extend(
            self.env.settings.borrow().shared_browser_profiles.iter().map(|n| BrowserProfile::Shared(n.clone())),
        );
        profiles.push(BrowserProfile::Private);

        let list = gtk::ListBox::builder().selection_mode(gtk::SelectionMode::None).css_classes(["boxed-list"]).build();
        // A container isn't one to pick; it only shows which this tab is in.
        if let BrowserProfile::Container(_) = current {
            let row = adw::ActionRow::builder()
                .title(current.label())
                .subtitle(glib::markup_escape_text(&current.description(&workspace)))
                .build();
            let icon = gtk::Image::from_icon_name(current.icon());
            let color = match current {
                BrowserProfile::Container(id) => self.env.sessions.container_color(id),
                _ => None,
            };
            if let Some(color) = color {
                icon.set_from_gicon(&browser_profiles::container_dot(color));
            }
            row.add_prefix(&icon);
            row.add_suffix(&gtk::Image::from_icon_name("object-select-symbolic"));
            list.append(&row);
        }
        for profile in profiles {
            let row = adw::ActionRow::builder()
                .title(profile.label())
                .subtitle(glib::markup_escape_text(&profile.description(&workspace)))
                .activatable(true)
                .build();
            row.add_prefix(&gtk::Image::from_icon_name(profile.icon()));
            let check = gtk::Image::from_icon_name("object-select-symbolic");
            check.set_opacity(if profile == current { 1.0 } else { 0.0 });
            row.add_suffix(&check);
            let weak = Rc::downgrade(self);
            let popover = popover.downgrade();
            row.connect_activated(move |_| {
                if let Some(popover) = popover.upgrade() {
                    popover.popdown();
                }
                if let Some(pane) = weak.upgrade() {
                    pane.switch_profile(profile.clone());
                }
            });
            list.append(&row);
        }

        let is_default =
            self.env.settings.borrow().workspace_browser_profiles.get(&workspace).map(|k| BrowserProfile::from_key(k))
                == Some(current.clone())
                || (current == BrowserProfile::Isolated
                    && !self.env.settings.borrow().workspace_browser_profiles.contains_key(&workspace));
        let scope = if workspace == HOST_WORKSPACE { "Host".to_string() } else { workspace.clone() };
        let default = gtk::CheckButton::builder()
            .label(gettext!("Default for new browsers in {workspace}", workspace = scope))
            .active(is_default)
            .sensitive(!is_default)
            .visible(!matches!(current, BrowserProfile::Container(_)))
            .build();
        let weak = Rc::downgrade(self);
        default.connect_toggled(move |check| {
            let Some(pane) = weak.upgrade() else { return };
            if !check.is_active() {
                return;
            }
            check.set_sensitive(false);
            let mut settings = pane.env.settings.borrow_mut();
            settings.workspace_browser_profiles.insert(pane.env.workspace.clone(), pane.current_profile().key());
            if let Err(e) = settings.save() {
                (pane.env.toast)(&e);
            }
        });

        let create = gtk::Button::builder().label(gettext("New Shared Browser Profile…")).css_classes(["flat"]).build();
        let weak = Rc::downgrade(self);
        let popover_weak = popover.downgrade();
        create.connect_clicked(move |_| {
            if let Some(popover) = popover_weak.upgrade() {
                popover.popdown();
            }
            if let Some(pane) = weak.upgrade() {
                pane.ask_new_profile();
            }
        });

        let body = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(10)
            .margin_top(6)
            .margin_bottom(6)
            .margin_start(6)
            .margin_end(6)
            .width_request(300)
            .build();
        body.append(&list);
        body.append(&default);
        body.append(&create);
        body.upcast()
    }

    fn ask_new_profile(self: &Rc<Self>) {
        let name = adw::EntryRow::builder().title(gettext("Browser profile name")).activates_default(true).build();
        let list = gtk::ListBox::builder().css_classes(["boxed-list"]).selection_mode(gtk::SelectionMode::None).build();
        list.append(&name);
        let dialog = adw::AlertDialog::new(
            Some(&gettext("New shared browser profile")),
            Some(&gettext("Workspaces in this profile that pick it share its cookies and storage.")),
        );
        dialog.add_responses(&[("cancel", &gettext("Cancel")), ("create", &gettext("Create"))]);
        dialog.set_response_appearance("create", adw::ResponseAppearance::Suggested);
        dialog.set_default_response(Some("create"));
        dialog.set_close_response("cancel");
        dialog.set_extra_child(Some(&list));
        let weak: Weak<Pane> = Rc::downgrade(self);
        let (parent, first) = (self.leaf.upgrade(), name.downgrade());
        crate::dialogs::choose(&dialog, parent.as_ref(), move |response| {
            let Some(pane) = weak.upgrade() else { return };
            let profile = browser_profiles::sanitize(&name.text());
            if response != "create" || profile.is_empty() {
                return;
            }
            {
                let mut settings = pane.env.settings.borrow_mut();
                if profile != browser_profiles::DEFAULT_SHARED && !settings.shared_browser_profiles.contains(&profile) {
                    settings.shared_browser_profiles.push(profile.clone());
                    if let Err(e) = settings.save() {
                        (pane.env.toast)(&e);
                    }
                }
            }
            pane.switch_profile(BrowserProfile::Shared(profile));
        });
        // Otherwise Cancel has the focus, and takes Enter.
        if let Some(first) = first.upgrade() {
            first.grab_focus();
        }
    }
}

fn set_container_class(widget: &gtk::Widget, color: Option<usize>) {
    for c in 0..browser_profiles::CONTAINER_COLORS.len() {
        widget.remove_css_class(&format!("container-{c}"));
    }
    if let Some(c) = color {
        widget.add_css_class(&format!("container-{c}"));
    }
}

/// Puts `view` back where it was before it filled the screen, and closes
/// the window it did so in.
fn back_to_pane(view: &webkit::WebView, (window, parent): (gtk::Window, gtk::Widget)) {
    window.set_child(gtk::Widget::NONE);
    if let Some(paned) = parent.downcast_ref::<gtk::Paned>() {
        paned.set_start_child(Some(view));
    } else if let Some(wrapper) = parent.downcast_ref::<gtk::Box>() {
        wrapper.append(view);
    }
    window.destroy();
    if let Some(main) = view.root().and_downcast::<gtk::Window>() {
        main.present();
    }
    view.grab_focus();
}

fn inspector_docked(view: &webkit::WebView) -> bool {
    view.parent().and_downcast::<gtk::Paned>().is_some()
}

/// The page's own WebView (the docked inspector's view comes after it).
fn view_in(page: &adw::TabPage) -> Option<webkit::WebView> {
    panes::find::<webkit::WebView>(&page.child())
}

/// Splits the tab: page above, inspector below.
fn dock_inspector(view: &webkit::WebView, tools: &gtk::Widget) {
    let Some(wrapper) = view.parent().and_downcast::<gtk::Box>() else { return };
    let height = view.height();
    wrapper.remove(view);
    let paned = gtk::Paned::builder()
        .orientation(gtk::Orientation::Vertical)
        .start_child(view)
        .end_child(tools)
        .shrink_start_child(false)
        .shrink_end_child(false)
        .hexpand(true)
        .vexpand(true)
        .build();
    wrapper.append(&paned);
    if height > 0 {
        paned.set_position(height * 3 / 5);
    }
}

fn undock_inspector(view: &webkit::WebView) {
    let Some(paned) = view.parent().and_downcast::<gtk::Paned>() else { return };
    let Some(wrapper) = paned.parent().and_downcast::<gtk::Box>() else { return };
    paned.set_start_child(gtk::Widget::NONE);
    paned.set_end_child(gtk::Widget::NONE);
    wrapper.remove(&paned);
    wrapper.append(view);
}

fn tab_title(view: &webkit::WebView, workspace: &str) -> Said {
    let start = start_title(workspace);
    match (view.title().filter(|t| !t.is_empty()), view.uri()) {
        (Some(title), _) if title != start.shown => title.to_string().into(),
        (None, Some(uri)) if uri != HOME => uri.to_string().into(),
        _ => start,
    }
}

/// What the address bar opens for `input`: `g`/`gh`/`w` prefixes search
/// Google, GitHub or Wikipedia; `:5173` or `5173` is that port on the
/// workspace (on localhost in the host view), and `:5173/api` a path
/// there; URLs and host-like input open as they are; anything else is a
/// search at `search`, a URL with `%s` where the words go.
fn resolve_input(input: &str, search: &str) -> Option<String> {
    let input = input.trim();
    if input.is_empty() {
        return None;
    }
    if let Some((prefix, rest)) = input.split_once(char::is_whitespace) {
        let query = escape(rest.trim());
        match prefix {
            "g" => return Some(format!("https://www.google.com/search?q={query}")),
            "gh" => return Some(format!("https://github.com/search?q={query}")),
            "w" => return Some(format!("https://en.wikipedia.org/w/index.php?search={query}")),
            _ => {}
        }
    }
    if input.contains("://") || input.starts_with("about:") {
        return Some(input.to_string());
    }
    // A port alone, or after a colon with a path, query or fragment.
    let (port, rest) = match input.strip_prefix(':') {
        Some(after) => after.split_at(after.find(['/', '?', '#']).unwrap_or(after.len())),
        None => (input, ""),
    };
    if port.parse::<u16>().is_ok() {
        return Some(format!("http://localhost:{port}/{}", rest.strip_prefix('/').unwrap_or(rest)));
    }
    if looks_like_host(input) {
        return Some(format!("http://{input}"));
    }
    Some(search.replacen("%s", &escape(input), 1))
}

/// What `insulr open browser` opens for `target`: a web or file address as it
/// is, a file that's there, relative to `cwd`, at its address, else what
/// the address bar opens for it, with `search` for words.
pub fn address(target: &str, cwd: &std::path::Path, search: &str) -> Result<String, String> {
    let target = target.trim();
    if let Some((scheme, _)) = target.split_once("://") {
        return match scheme.to_ascii_lowercase().as_str() {
            "http" | "https" | "file" => Ok(target.to_string()),
            other => Err(format!("the browser opens http, https, and file addresses, not {other}")),
        };
    }
    let path = cwd.join(target);
    if !target.is_empty() && path.exists() {
        return glib::filename_to_uri(&path, None).map(|uri| uri.to_string()).map_err(|e| e.to_string());
    }
    resolve_input(target, search).ok_or_else(|| "browse needs an address".to_string())
}

/// The address that searches for `query` with the search URL `template`,
/// which has `%s` where the words go.
pub fn search_url(template: &str, query: &str) -> String {
    template.replacen("%s", &escape(query), 1)
}

fn escape(query: &str) -> String {
    glib::Uri::escape_string(query, None, false).to_string()
}

/// `example.com/path`, `localhost:3000`, `app1.localhost`, `10.0.0.1`.
fn looks_like_host(input: &str) -> bool {
    if input.contains(char::is_whitespace) {
        return false;
    }
    let authority = input.split(['/', '?', '#']).next().unwrap_or_default();
    let host = match authority.rsplit_once(':') {
        Some((host, port)) if port.parse::<u16>().is_ok() => host,
        _ => authority,
    };
    let dotted = host.contains('.')
        && !host.starts_with('.')
        && !host.ends_with('.')
        && host.chars().all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '-');
    host == "localhost" || host.ends_with(".localhost") || dotted || host.parse::<std::net::IpAddr>().is_ok()
}

/// Opens the web inspector docked under the page, or closes it.
fn toggle_inspector(view: &webkit::WebView) {
    let Some(inspector) = view.inspector() else { return };
    if inspector.web_view().is_some_and(|v| v.is_mapped()) {
        inspector.close();
    } else {
        inspector.show();
    }
}

/// Whether keyboard focus is in `widget` or one of its children (a GtkEntry
/// keeps focus on its internal text widget).
fn focus_within(widget: &gtk::Widget) -> bool {
    widget.root().and_then(|r| r.focus()).is_some_and(|f| &f == widget || f.is_ancestor(widget))
}

/// What the start page of a browser pane is called: the workspace's name.
fn start_title(workspace: &str) -> Said {
    if workspace == HOST_WORKSPACE { said!("This computer") } else { workspace.to_string().into() }
}

/// The start page of a browser pane: the workspace's name and how to search.
fn landing(workspace: &str) -> String {
    let title = start_title(workspace).shown;
    let how = gettext(
        // Translators: g, gh, and w are typed before what's searched for.
        "Type a URL or a search above (<code>g</code>, <code>gh</code>, and <code>w</code> search Google, GitHub, and \
         Wikipedia), or a port such as <code>:5173</code> for that port on localhost.",
    );
    page(&title, &format!("<p class=dim dir=auto>{how}</p>"))
}

fn page(title: &str, body: &str) -> String {
    format!(
        "<!doctype html><meta charset=utf-8><title>{t}</title><style>\
         :root{{color-scheme:light dark;font:15px/1.5 system-ui,sans-serif}}\
         body{{margin:2rem auto;max-width:60rem;padding:0 1.5rem}}\
         h1{{margin-bottom:0}} h2{{font-size:1.05rem;margin-top:2rem}}\
         .dim{{opacity:.65;margin-top:.2rem}} table{{border-collapse:collapse;width:100%}}\
         td,th{{text-align:left;padding:.35rem .6rem;border-bottom:1px solid color-mix(in srgb,currentColor 15%,transparent)}}\
         th{{font-weight:600;opacity:.7}} a{{color:#3584e4}} code,kbd{{font-size:.9em}}\
         </style><h1>{t}</h1>{body}",
        t = esc(title)
    )
}

fn esc(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;")
}

/// Adds Open Link in Your Browser to the menu a right click on a web link
/// in `view` opens, after WebKit's own items for the link, for the
/// desktop's browser in a window of its own.
pub fn offer_your_browser(view: &webkit::WebView) {
    let action = gio::SimpleAction::new("open-link-elsewhere", Some(glib::VariantTy::STRING));
    action.connect_activate(glib::clone!(
        #[weak]
        view,
        move |_, uri| {
            let Some(uri) = uri.and_then(|uri| uri.str()) else { return };
            let window = view.root().and_downcast::<gtk::Window>();
            crate::launch::open_uri(uri, window.as_ref());
        }
    ));
    view.connect_context_menu(move |_, menu, hit| {
        let web = |uri: &str| glib::Uri::peek_scheme(uri).is_some_and(|s| s == "http" || s == "https");
        let Some(uri) = hit.link_uri().filter(|uri| web(uri)) else { return false };
        let item = webkit::ContextMenuItem::from_gaction(
            &action,
            &gettext("Open Link in Your Browser"),
            Some(&uri.to_variant()),
        );
        let links = [webkit::ContextMenuAction::OpenLink, webkit::ContextMenuAction::OpenLinkInNewWindow];
        let after = menu.items().iter().rposition(|i| links.contains(&i.stock_action()));
        menu.insert(&item, after.map_or(0, |at| at as i32 + 1));
        false
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::settings::SearchEngine;

    #[test]
    fn browse_takes_addresses_ports_and_files() {
        let google = SearchEngine::Google.template("");
        let here = std::env::current_dir().unwrap();
        let a = |target: &str| address(target, &here, &google);
        assert_eq!(a("https://example.com/a").unwrap(), "https://example.com/a");
        assert_eq!(a(":5173").unwrap(), "http://localhost:5173/");
        assert_eq!(a(":5173/api").unwrap(), "http://localhost:5173/api");
        assert_eq!(a("localhost:3000").unwrap(), "http://localhost:3000");
        assert!(a("Cargo.toml").unwrap().starts_with("file:///"));
        assert!(a("ftp://example.com").is_err());
        assert!(a("  ").is_err());
    }

    #[test]
    fn resolves_input() {
        let google = SearchEngine::Google.template("");
        let r = |input: &str| resolve_input(input, &google).unwrap();
        assert_eq!(r(":5173"), "http://localhost:5173/");
        assert_eq!(r("8080"), "http://localhost:8080/");
        assert_eq!(r(":5173/api/docs"), "http://localhost:5173/api/docs");
        assert_eq!(r(":5173?tab=2"), "http://localhost:5173/?tab=2");
        assert_eq!(r(":5173#top"), "http://localhost:5173/#top");
        assert_eq!(r("localhost:3000"), "http://localhost:3000");
        assert_eq!(r("app1.localhost:5173/x"), "http://app1.localhost:5173/x");
        assert_eq!(r("https://x.test/a"), "https://x.test/a");
        assert_eq!(r("example.com"), "http://example.com");
        assert_eq!(r("198.19.1.1:8080"), "http://198.19.1.1:8080");
        assert_eq!(r("rust borrow checker"), "https://www.google.com/search?q=rust%20borrow%20checker");
        assert_eq!(r("vite"), "https://www.google.com/search?q=vite");
        assert_eq!(r("g tokio select"), "https://www.google.com/search?q=tokio%20select");
        assert_eq!(r("gh insulr"), "https://github.com/search?q=insulr");
        assert_eq!(r("w Autarky"), "https://en.wikipedia.org/w/index.php?search=Autarky");
        assert_eq!(resolve_input("   ", &google), None);
        // a single word with a prefix-like start is still a search
        assert_eq!(r("github"), "https://www.google.com/search?q=github");
        // with the search engine chosen; g still searches Google
        let ddg = SearchEngine::DuckDuckGo.template("");
        assert_eq!(resolve_input("rust traits", &ddg).unwrap(), "https://duckduckgo.com/?q=rust%20traits");
        assert_eq!(resolve_input("g rust", &ddg).unwrap(), "https://www.google.com/search?q=rust");
        let own = SearchEngine::Custom.template("https://search.example/?q=%s&lang=en");
        assert_eq!(resolve_input("a b", &own).unwrap(), "https://search.example/?q=a%20b&lang=en");
        // Other without a %s searches Google
        assert_eq!(SearchEngine::Custom.template("https://search.example/"), google);
    }
}
