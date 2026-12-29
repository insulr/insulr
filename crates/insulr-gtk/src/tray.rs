//! Insulr's icon in the panel's tray, where the desktop has one: KDE
//! Plasma, GNOME Shell with the AppIndicator extension, Waybar and others
//! that show StatusNotifierItems, which libappindicator's AppIndicators
//! are too. The app answers on the session bus as
//! `org.kde.StatusNotifierItem` at `/StatusNotifierItem`, under a name of
//! its own that it gives the tray's `org.kde.StatusNotifierWatcher`, and
//! its menu as `com.canonical.dbusmenu` at `/MenuBar`. Letting the name go
//! takes the icon away. What the icon and menu show is the window's to say
//! (see `window::tray`): this only says it.

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

use gtk::prelude::*;
use gtk::{gdk_pixbuf, gio, glib};

/// Something in the menu.
pub enum Item {
    /// Does `run` when picked; with `enabled` false, a line that says
    /// something and does nothing. With `radio`, it's one of a set, picked
    /// or not.
    Action {
        label: String,
        enabled: bool,
        radio: Option<bool>,
        run: Option<Rc<dyn Fn()>>,
    },
    Submenu {
        label: String,
        items: Vec<Item>,
    },
    Separator,
}

impl Item {
    pub fn action(label: impl Into<String>, run: impl Fn() + 'static) -> Item {
        Item::Action { label: label.into(), enabled: true, radio: None, run: Some(Rc::new(run)) }
    }

    /// A line that does nothing.
    pub fn note(label: impl Into<String>) -> Item {
        Item::Action { label: label.into(), enabled: false, radio: None, run: None }
    }
}

/// What the icon shows: whether something needs attention, what its
/// tooltip says under Insulr's name, and its menu.
pub struct Shown {
    pub attention: bool,
    pub tip: String,
    pub items: Vec<Item>,
}

/// What the tray asks of Insulr: what to show, and what clicking the icon
/// does, and clicking it with the middle button.
struct Handlers {
    fill: Box<dyn Fn() -> Shown>,
    activate: Box<dyn Fn()>,
    secondary: Box<dyn Fn()>,
}

/// What each menu item that does something does, by its id.
type Runs = HashMap<i32, Rc<dyn Fn()>>;
/// An icon as pictures: each one's width and height, and its ARGB bytes.
type Pixmaps = Vec<(i32, i32, Vec<u8>)>;

/// A menu item as dbusmenu has it: its properties and its children's ids.
struct Node {
    props: HashMap<String, glib::Variant>,
    children: Vec<i32>,
}

struct Tray {
    connection: gio::DBusConnection,
    /// Takes the icon out when the connection closes.
    closed: glib::SignalHandlerId,
    registered: Vec<gio::RegistrationId>,
    /// Its claim on `ONE_ICON`, and while it has that, the icon's own name.
    claim: Option<gio::OwnerId>,
    owner: Option<gio::OwnerId>,
    /// Stops watching for the tray, whose id's type gio doesn't name.
    unwatch: Option<Box<dyn FnOnce()>>,
    handlers: Rc<Handlers>,
    attention: bool,
    tip: String,
    /// The menu, by id, the root's 0, and what each item does.
    nodes: Vec<Node>,
    runs: Runs,
    /// The menu's revision, which goes up with each change, and what it
    /// was made from, to tell whether it changed.
    revision: u32,
    made_from: String,
    /// What the tray gave for raising a window with the next click, on
    /// Wayland.
    token: Option<String>,
}

thread_local! {
    static TRAY: RefCell<Option<Tray>> = const { RefCell::new(None) };
    /// How many times the icon has been put in the tray, for a name of its
    /// own each time.
    static STARTS: std::cell::Cell<u32> = const { std::cell::Cell::new(0) };
}

const ITEM_PATH: &str = "/StatusNotifierItem";
const ITEM: &str = "org.kde.StatusNotifierItem";
const MENU_PATH: &str = "/MenuBar";
const MENU: &str = "com.canonical.dbusmenu";
const WATCHER: &str = "org.kde.StatusNotifierWatcher";
/// What only the Insulr that shows the icon owns, the same for every build,
/// so that two open at once, such as a release build and a debug one, put
/// one icon in the tray.
const ONE_ICON: &str = "dev.insulr.Insulr.TrayIcon";

/// The icons, written where the tray finds them by `IconThemePath`: Insulr's
/// own, and with a dot in its corner while something needs attention.
const ICON: &str = "insulr-tray";
const ATTENTION_ICON: &str = "insulr-tray-attention";
const APP_SVG: &str = include_str!("../data/dev.insulr.Insulr.svg");
const DOT: &str =
    r##"<circle cx="101" cy="27" r="27" fill="#241f31"/><circle cx="101" cy="27" r="21" fill="#ed333b"/>"##;

const ITEM_XML: &str = r#"<node>
  <interface name="org.kde.StatusNotifierItem">
    <property name="Category" type="s" access="read"/>
    <property name="Id" type="s" access="read"/>
    <property name="Title" type="s" access="read"/>
    <property name="Status" type="s" access="read"/>
    <property name="WindowId" type="i" access="read"/>
    <property name="IconThemePath" type="s" access="read"/>
    <property name="IconName" type="s" access="read"/>
    <property name="IconPixmap" type="a(iiay)" access="read"/>
    <property name="OverlayIconName" type="s" access="read"/>
    <property name="OverlayIconPixmap" type="a(iiay)" access="read"/>
    <property name="AttentionIconName" type="s" access="read"/>
    <property name="AttentionIconPixmap" type="a(iiay)" access="read"/>
    <property name="AttentionMovieName" type="s" access="read"/>
    <property name="ToolTip" type="(sa(iiay)ss)" access="read"/>
    <property name="ItemIsMenu" type="b" access="read"/>
    <property name="Menu" type="o" access="read"/>
    <method name="ContextMenu">
      <arg name="x" type="i" direction="in"/>
      <arg name="y" type="i" direction="in"/>
    </method>
    <method name="Activate">
      <arg name="x" type="i" direction="in"/>
      <arg name="y" type="i" direction="in"/>
    </method>
    <method name="SecondaryActivate">
      <arg name="x" type="i" direction="in"/>
      <arg name="y" type="i" direction="in"/>
    </method>
    <method name="Scroll">
      <arg name="delta" type="i" direction="in"/>
      <arg name="orientation" type="s" direction="in"/>
    </method>
    <method name="ProvideXdgActivationToken">
      <arg name="token" type="s" direction="in"/>
    </method>
    <signal name="NewTitle"/>
    <signal name="NewIcon"/>
    <signal name="NewAttentionIcon"/>
    <signal name="NewOverlayIcon"/>
    <signal name="NewToolTip"/>
    <signal name="NewStatus">
      <arg name="status" type="s"/>
    </signal>
  </interface>
</node>"#;

const MENU_XML: &str = r#"<node>
  <interface name="com.canonical.dbusmenu">
    <property name="Version" type="u" access="read"/>
    <property name="TextDirection" type="s" access="read"/>
    <property name="Status" type="s" access="read"/>
    <property name="IconThemePath" type="as" access="read"/>
    <method name="GetLayout">
      <arg type="i" name="parentId" direction="in"/>
      <arg type="i" name="recursionDepth" direction="in"/>
      <arg type="as" name="propertyNames" direction="in"/>
      <arg type="u" name="revision" direction="out"/>
      <arg type="(ia{sv}av)" name="layout" direction="out"/>
    </method>
    <method name="GetGroupProperties">
      <arg type="ai" name="ids" direction="in"/>
      <arg type="as" name="propertyNames" direction="in"/>
      <arg type="a(ia{sv})" name="properties" direction="out"/>
    </method>
    <method name="GetProperty">
      <arg type="i" name="id" direction="in"/>
      <arg type="s" name="name" direction="in"/>
      <arg type="v" name="value" direction="out"/>
    </method>
    <method name="Event">
      <arg type="i" name="id" direction="in"/>
      <arg type="s" name="eventId" direction="in"/>
      <arg type="v" name="data" direction="in"/>
      <arg type="u" name="timestamp" direction="in"/>
    </method>
    <method name="EventGroup">
      <arg type="a(isvu)" name="events" direction="in"/>
      <arg type="ai" name="idErrors" direction="out"/>
    </method>
    <method name="AboutToShow">
      <arg type="i" name="id" direction="in"/>
      <arg type="b" name="needUpdate" direction="out"/>
    </method>
    <method name="AboutToShowGroup">
      <arg type="ai" name="ids" direction="in"/>
      <arg type="ai" name="updatesNeeded" direction="out"/>
      <arg type="ai" name="idErrors" direction="out"/>
    </method>
    <signal name="ItemsPropertiesUpdated">
      <arg type="a(ia{sv})" name="updatedProps"/>
      <arg type="a(ias)" name="removedProps"/>
    </signal>
    <signal name="LayoutUpdated">
      <arg type="u" name="revision"/>
      <arg type="i" name="parent"/>
    </signal>
    <signal name="ItemActivationRequested">
      <arg type="i" name="id"/>
      <arg type="u" name="timestamp"/>
    </signal>
  </interface>
</node>"#;

/// Puts Insulr's icon in the tray, on `app`'s connection to the session bus,
/// showing what `fill` says, until `stop`. Clicking it runs `activate`, and
/// with the middle button `secondary`. Where there's no tray yet, the icon
/// goes in as one starts.
pub fn start(
    app: &impl IsA<gio::Application>,
    fill: impl Fn() -> Shown + 'static,
    activate: impl Fn() + 'static,
    secondary: impl Fn() + 'static,
) {
    if TRAY.with_borrow(|tray| tray.is_some()) {
        return;
    }
    let Some(connection) = app.dbus_connection().filter(|c| !c.is_closed()) else { return };
    write_icons();
    let mut registered = Vec::new();
    for (xml, name, path) in [(ITEM_XML, ITEM, ITEM_PATH), (MENU_XML, MENU, MENU_PATH)] {
        let interface = gio::DBusNodeInfo::for_xml(xml).ok().and_then(|node| node.lookup_interface(name));
        let Some(interface) = interface else { return };
        let item = name == ITEM;
        let built = connection
            .register_object(path, &interface)
            .method_call(move |_, _, _, _, method, parameters, invocation| match item {
                true => item_call(method, &parameters, invocation),
                false => menu_call(method, &parameters, invocation),
            })
            .property(move |_, _, _, _, property| match item {
                true => item_property(property),
                false => menu_property(property),
            })
            .build();
        match built {
            Ok(id) => registered.push(id),
            Err(e) => {
                eprintln!("insulr: couldn't put Insulr in the tray: {e}");
                for id in registered {
                    let _ = connection.unregister_object(id);
                }
                return;
            }
        }
    }
    let handlers =
        Rc::new(Handlers { fill: Box::new(fill), activate: Box::new(activate), secondary: Box::new(secondary) });
    // As the bus goes, GDBus tells what owns or watches a name that it's
    // lost, with no connection, which gio's bindings panic at. Handlers run
    // in the order they were connected, so this one, from before any name
    // is claimed, gives them all up first, and GDBus doesn't tell them.
    let closed = connection.connect_closed(|_, _, _| stop());
    TRAY.with_borrow_mut(|tray| {
        *tray = Some(Tray {
            connection: connection.clone(),
            closed,
            registered,
            claim: None,
            owner: None,
            unwatch: None,
            handlers,
            attention: false,
            tip: String::new(),
            nodes: Vec::new(),
            runs: HashMap::new(),
            revision: 0,
            made_from: String::new(),
            token: None,
        })
    });
    refresh();
    // The first Insulr to claim it shows the icon, and when that one goes
    // the next in line takes over.
    let claim = gio::bus_own_name_on_connection(
        &connection,
        ONE_ICON,
        gio::BusNameOwnerFlags::NONE,
        |connection, _| show(&connection),
        |_, _| hide(),
    );
    TRAY.with_borrow_mut(|tray| match tray {
        Some(tray) => tray.claim = Some(claim),
        None => gio::bus_unown_name(claim),
    });
}

/// Puts the icon in the tray under a name of its own, which the tray
/// watches: letting it go takes the icon away, whatever else the app has
/// on the bus.
fn show(connection: &gio::DBusConnection) {
    if TRAY.with_borrow(|tray| tray.as_ref().is_none_or(|tray| tray.owner.is_some())) {
        return;
    }
    let start = STARTS.with(|n| n.replace(n.get() + 1) + 1);
    let name = format!("org.kde.StatusNotifierItem-{}-{start}", std::process::id());
    let owner = gio::bus_own_name_on_connection(
        connection,
        &name,
        gio::BusNameOwnerFlags::NONE,
        |connection, name| {
            // Each tray that starts, then, takes the icon.
            let name = name.to_string();
            let watcher = gio::bus_watch_name_on_connection(
                &connection,
                WATCHER,
                gio::BusNameWatcherFlags::NONE,
                move |connection, _, _| register_with_watcher(&connection, &name),
                |_, _| {},
            );
            let unwatch: Box<dyn FnOnce()> = Box::new(move || gio::bus_unwatch_name(watcher));
            TRAY.with_borrow_mut(move |tray| match tray {
                Some(tray) if tray.owner.is_some() => tray.unwatch = Some(unwatch),
                _ => unwatch(),
            });
        },
        |_, _| {},
    );
    TRAY.with_borrow_mut(|tray| match tray {
        Some(tray) => tray.owner = Some(owner),
        None => gio::bus_unown_name(owner),
    });
}

/// Takes the icon out of the tray, keeping what would put it back.
fn hide() {
    let (unwatch, owner) = TRAY.with_borrow_mut(|tray| match tray {
        Some(tray) => (tray.unwatch.take(), tray.owner.take()),
        None => (None, None),
    });
    if let Some(unwatch) = unwatch {
        unwatch();
    }
    if let Some(owner) = owner {
        gio::bus_unown_name(owner);
    }
}

/// Takes the icon out of the tray.
pub fn stop() {
    hide();
    let Some(tray) = TRAY.with_borrow_mut(Option::take) else { return };
    tray.connection.disconnect(tray.closed);
    if let Some(claim) = tray.claim {
        gio::bus_unown_name(claim);
    }
    for id in tray.registered {
        let _ = tray.connection.unregister_object(id);
    }
}

/// Shows what's to be shown now, saying what changed.
pub fn refresh() {
    let Some(handlers) = TRAY.with_borrow(|tray| tray.as_ref().map(|t| t.handlers.clone())) else { return };
    let shown = (handlers.fill)();
    let changed = TRAY.with_borrow_mut(|tray| {
        let tray = tray.as_mut()?;
        let status = (tray.attention != shown.attention).then_some(shown.attention);
        tray.attention = shown.attention;
        let tip = tray.tip != shown.tip;
        tray.tip = shown.tip;
        let made_from = signature(&shown.items);
        let menu = tray.made_from != made_from;
        if menu {
            let (nodes, runs) = flatten(shown.items);
            tray.nodes = nodes;
            tray.runs = runs;
            tray.revision += 1;
            tray.made_from = made_from;
        }
        Some((tray.connection.clone(), status, tip, menu.then_some(tray.revision)))
    });
    let Some((connection, status, tip, menu)) = changed else { return };
    if let Some(attention) = status {
        let parameters = (status_name(attention),).to_variant();
        emit(&connection, ITEM_PATH, ITEM, "NewStatus", Some(&parameters));
    }
    if tip {
        emit(&connection, ITEM_PATH, ITEM, "NewToolTip", None);
    }
    if let Some(revision) = menu {
        emit(&connection, MENU_PATH, MENU, "LayoutUpdated", Some(&(revision, 0i32).to_variant()));
    }
}

/// Takes what the tray gave for raising a window with the next click, which
/// `window` is given before it's raised.
pub fn hand_token(window: &impl IsA<gtk::Window>) {
    if let Some(token) = TRAY.with_borrow_mut(|tray| tray.as_mut().and_then(|t| t.token.take())) {
        window.set_startup_id(&token);
    }
}

fn emit(
    connection: &gio::DBusConnection,
    path: &str,
    interface: &str,
    signal: &str,
    parameters: Option<&glib::Variant>,
) {
    if let Err(e) = connection.emit_signal(None, path, interface, signal, parameters) {
        eprintln!("insulr: couldn't tell the tray of a change: {e}");
    }
}

fn register_with_watcher(connection: &gio::DBusConnection, name: &str) {
    connection.call(
        Some(WATCHER),
        "/StatusNotifierWatcher",
        WATCHER,
        "RegisterStatusNotifierItem",
        Some(&(name,).to_variant()),
        None,
        gio::DBusCallFlags::NONE,
        -1,
        None::<&gio::Cancellable>,
        |result| {
            if let Err(e) = result {
                eprintln!("insulr: the tray didn't take Insulr's icon: {e}");
            }
        },
    );
}

fn status_name(attention: bool) -> &'static str {
    if attention { "NeedsAttention" } else { "Active" }
}

/// Runs `f` with the handlers once the call that asked has been answered,
/// as what it does may change what the tray shows.
fn later(f: impl FnOnce(&Handlers) + 'static) {
    let Some(handlers) = TRAY.with_borrow(|tray| tray.as_ref().map(|t| t.handlers.clone())) else { return };
    glib::idle_add_local_once(move || f(&handlers));
}

fn item_call(method: &str, parameters: &glib::Variant, invocation: gio::DBusMethodInvocation) {
    match method {
        "Activate" => later(|h| (h.activate)()),
        "SecondaryActivate" => later(|h| (h.secondary)()),
        "ProvideXdgActivationToken" => {
            let token = parameters.get::<(String,)>().map(|(token,)| token);
            TRAY.with_borrow_mut(|tray| {
                if let Some(tray) = tray {
                    tray.token = token;
                }
            });
        }
        // The tray shows the menu itself, and scrolling does nothing.
        _ => {}
    }
    invocation.return_value(None);
}

fn item_property(property: &str) -> glib::Variant {
    let (attention, tip) = TRAY.with_borrow(|tray| match tray {
        Some(tray) => (tray.attention, tray.tip.clone()),
        None => (false, String::new()),
    });
    let no_pixmaps: Pixmaps = Vec::new();
    match property {
        "Category" => "ApplicationStatus".to_variant(),
        "Id" => gio::Application::default().and_then(|a| a.application_id()).unwrap_or_default().to_variant(),
        "Title" => "Insulr".to_variant(),
        "Status" => status_name(attention).to_variant(),
        "WindowId" => 0i32.to_variant(),
        "IconThemePath" => icon_dir().unwrap_or_default().to_string_lossy().to_variant(),
        "IconName" => ICON.to_variant(),
        "IconPixmap" => pixmaps(false).to_variant(),
        "AttentionIconName" => ATTENTION_ICON.to_variant(),
        "AttentionIconPixmap" => pixmaps(true).to_variant(),
        "OverlayIconPixmap" => no_pixmaps.to_variant(),
        "ToolTip" => glib::Variant::tuple_from_iter([
            ICON.to_variant(),
            no_pixmaps.to_variant(),
            "Insulr".to_variant(),
            tip.to_variant(),
        ]),
        "ItemIsMenu" => false.to_variant(),
        "Menu" => glib::variant::ObjectPath::try_from(MENU_PATH).expect("a valid object path").to_variant(),
        _ => "".to_variant(),
    }
}

fn menu_property(property: &str) -> glib::Variant {
    match property {
        "Version" => 3u32.to_variant(),
        "TextDirection" => "ltr".to_variant(),
        "Status" => "normal".to_variant(),
        _ => Vec::<String>::new().to_variant(),
    }
}

fn menu_call(method: &str, parameters: &glib::Variant, invocation: gio::DBusMethodInvocation) {
    let reply = match method {
        "GetLayout" => parameters.get::<(i32, i32, Vec<String>)>().and_then(|(parent, depth, names)| {
            TRAY.with_borrow(|tray| {
                let tray = tray.as_ref()?;
                let layout = layout(&tray.nodes, parent, depth, &names)?;
                Some(glib::Variant::tuple_from_iter([tray.revision.to_variant(), layout]))
            })
        }),
        "GetGroupProperties" => parameters.get::<(Vec<i32>, Vec<String>)>().map(|(ids, names)| {
            TRAY.with_borrow(|tray| {
                let found: Vec<(i32, HashMap<String, glib::Variant>)> = match tray {
                    Some(tray) => {
                        ids.iter().filter_map(|&id| Some((id, chosen(&node(&tray.nodes, id)?.props, &names)))).collect()
                    }
                    None => Vec::new(),
                };
                (found,).to_variant()
            })
        }),
        "GetProperty" => parameters.get::<(i32, String)>().and_then(|(id, name)| {
            TRAY.with_borrow(|tray| {
                let value = node(&tray.as_ref()?.nodes, id)?.props.get(&name)?.clone();
                Some(glib::Variant::tuple_from_iter([glib::Variant::from_variant(&value)]))
            })
        }),
        "Event" => parameters.get::<(i32, String, glib::Variant, u32)>().map(|(id, event, _, _)| {
            clicked(id, &event);
            ().to_variant()
        }),
        "EventGroup" => parameters.get::<(Vec<(i32, String, glib::Variant, u32)>,)>().map(|(events,)| {
            let missing: Vec<i32> =
                events.into_iter().filter(|(id, event, _, _)| !clicked(*id, event)).map(|e| e.0).collect();
            (missing,).to_variant()
        }),
        "AboutToShow" => parameters.get::<(i32,)>().map(|(id,)| (about_to_show(id),).to_variant()),
        "AboutToShowGroup" => parameters.get::<(Vec<i32>,)>().map(|(ids,)| {
            let updated: Vec<i32> = ids.into_iter().filter(|&id| about_to_show(id)).collect();
            (updated, Vec::<i32>::new()).to_variant()
        }),
        _ => None,
    };
    match reply {
        Some(reply) => invocation.return_value(Some(&reply)),
        None => invocation.return_dbus_error("org.freedesktop.DBus.Error.InvalidArgs", "Insulr doesn't know that"),
    }
}

/// Runs what item `id` does, once the call has been answered, when `event`
/// is a click. False when there's no item `id`.
fn clicked(id: i32, event: &str) -> bool {
    let (known, run) = TRAY.with_borrow(|tray| match tray {
        Some(tray) => (node(&tray.nodes, id).is_some(), tray.runs.get(&id).cloned()),
        None => (false, None),
    });
    if event == "clicked"
        && let Some(run) = run
    {
        glib::idle_add_local_once(move || run());
    }
    known
}

/// Makes the menu afresh as it opens, and says whether it changed.
fn about_to_show(id: i32) -> bool {
    if id != 0 {
        return false;
    }
    let before = TRAY.with_borrow(|tray| tray.as_ref().map(|t| t.revision));
    refresh();
    TRAY.with_borrow(|tray| tray.as_ref().map(|t| t.revision)) != before
}

fn node(nodes: &[Node], id: i32) -> Option<&Node> {
    usize::try_from(id).ok().and_then(|i| nodes.get(i))
}

/// `props`, those named in `names`, or all of them with none named.
fn chosen(props: &HashMap<String, glib::Variant>, names: &[String]) -> HashMap<String, glib::Variant> {
    props.iter().filter(|(k, _)| names.is_empty() || names.contains(k)).map(|(k, v)| (k.clone(), v.clone())).collect()
}

/// Item `id` and its children `depth` levels down, all of them for one
/// below 0, as dbusmenu's `(ia{sv}av)`.
fn layout(nodes: &[Node], id: i32, depth: i32, names: &[String]) -> Option<glib::Variant> {
    let node = node(nodes, id)?;
    let children: Vec<glib::Variant> = match depth {
        0 => Vec::new(),
        _ => node
            .children
            .iter()
            .filter_map(|&child| layout(nodes, child, depth.saturating_sub(1), names))
            .map(|child| glib::Variant::from_variant(&child))
            .collect(),
    };
    Some(glib::Variant::tuple_from_iter([
        id.to_variant(),
        chosen(&node.props, names).to_variant(),
        glib::Variant::array_from_iter_with_type(glib::VariantTy::VARIANT, children),
    ]))
}

/// The menu `items` as dbusmenu's nodes, the root first, and what each
/// item that does something does, by its id.
fn flatten(items: Vec<Item>) -> (Vec<Node>, Runs) {
    fn add(items: Vec<Item>, nodes: &mut Vec<Node>, runs: &mut Runs) -> Vec<i32> {
        let mut ids = Vec::new();
        for item in items {
            let id = i32::try_from(nodes.len()).unwrap_or(i32::MAX);
            let mut props = HashMap::new();
            nodes.push(Node { props: HashMap::new(), children: Vec::new() });
            match item {
                Item::Action { label, enabled, radio, run } => {
                    props.insert("label".to_string(), mnemonic_free(&label).to_variant());
                    props.insert("enabled".to_string(), enabled.to_variant());
                    if let Some(on) = radio {
                        props.insert("toggle-type".to_string(), "radio".to_variant());
                        props.insert("toggle-state".to_string(), i32::from(on).to_variant());
                    }
                    if let Some(run) = run.filter(|_| enabled) {
                        runs.insert(id, run);
                    }
                }
                Item::Submenu { label, items } => {
                    props.insert("label".to_string(), mnemonic_free(&label).to_variant());
                    props.insert("children-display".to_string(), "submenu".to_variant());
                    let children = add(items, nodes, runs);
                    nodes[id as usize].children = children;
                }
                Item::Separator => {
                    props.insert("type".to_string(), "separator".to_variant());
                }
            }
            nodes[id as usize].props = props;
            ids.push(id);
        }
        ids
    }
    let mut nodes = vec![Node {
        props: HashMap::from([("children-display".to_string(), "submenu".to_variant())]),
        children: Vec::new(),
    }];
    let mut runs = HashMap::new();
    let children = add(items, &mut nodes, &mut runs);
    nodes[0].children = children;
    (nodes, runs)
}

/// What `items` show, to tell whether the menu changed.
fn signature(items: &[Item]) -> String {
    let mut out = String::new();
    for item in items {
        match item {
            Item::Action { label, enabled, radio, .. } => {
                out.push_str(&format!("a{label}\u{1}{enabled}{radio:?}\u{2}"));
            }
            Item::Submenu { label, items } => out.push_str(&format!("s{label}\u{1}{}\u{3}", signature(items))),
            Item::Separator => out.push_str("-\u{2}"),
        }
    }
    out
}

/// `label` with its underscores shown as they are, which dbusmenu would
/// take for mnemonics.
fn mnemonic_free(label: &str) -> String {
    label.replace('_', "__")
}

/// Where the icons are, unless someone else could put theirs there.
fn icon_dir() -> Option<std::path::PathBuf> {
    insulr_core::paths::private_runtime_dir().ok().map(|dir| dir.join("icons"))
}

/// Writes the icons where `IconThemePath` says, as a theme has them.
fn write_icons() {
    let Some(dir) = icon_dir() else { return };
    let apps = dir.join("hicolor/scalable/apps");
    let attention = APP_SVG.replace("</svg>", &format!("{DOT}</svg>"));
    let written = std::fs::create_dir_all(&apps).is_ok()
        && std::fs::write(apps.join(format!("{ICON}.svg")), APP_SVG).is_ok()
        && std::fs::write(apps.join(format!("{ATTENTION_ICON}.svg")), attention).is_ok();
    if !written {
        eprintln!("insulr: couldn't write the tray's icons to {}", apps.display());
    }
}

/// The icon as pictures, for trays that don't look icons up by name: ARGB
/// in network byte order, at the sizes trays draw them.
fn pixmaps(attention: bool) -> Pixmaps {
    thread_local! {
        static DRAWN: RefCell<HashMap<bool, Pixmaps>> = RefCell::default();
    }
    DRAWN.with_borrow_mut(|drawn| {
        drawn
            .entry(attention)
            .or_insert_with(|| {
                let svg = match attention {
                    true => APP_SVG.replace("</svg>", &format!("{DOT}</svg>")),
                    false => APP_SVG.to_string(),
                };
                [22, 32, 48].into_iter().filter_map(|size| draw(&svg, size)).collect()
            })
            .clone()
    })
}

fn draw(svg: &str, size: i32) -> Option<(i32, i32, Vec<u8>)> {
    let stream = gio::MemoryInputStream::from_bytes(&glib::Bytes::from(svg.as_bytes()));
    let pixbuf = gdk_pixbuf::Pixbuf::from_stream_at_scale(&stream, size, size, true, None::<&gio::Cancellable>).ok()?;
    let pixbuf = if pixbuf.has_alpha() { pixbuf } else { pixbuf.add_alpha(false, 0, 0, 0).ok()? };
    let (width, height, stride) = (pixbuf.width(), pixbuf.height(), pixbuf.rowstride() as usize);
    let bytes = pixbuf.read_pixel_bytes();
    let mut argb = Vec::with_capacity((width * height * 4) as usize);
    for y in 0..height as usize {
        for x in 0..width as usize {
            let at = y * stride + x * 4;
            let [r, g, b, a] = [bytes[at], bytes[at + 1], bytes[at + 2], bytes[at + 3]];
            argb.extend_from_slice(&[a, r, g, b]);
        }
    }
    Some((width, height, argb))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn menu() -> Vec<Item> {
        vec![
            Item::action("Show Insulr", || {}),
            Item::Separator,
            Item::Submenu {
                label: "Profiles".into(),
                items: vec![
                    Item::Action { label: "Work".into(), enabled: true, radio: Some(true), run: None },
                    Item::Action { label: "Home".into(), enabled: true, radio: Some(false), run: None },
                ],
            },
            Item::note("No panes need attention"),
        ]
    }

    #[test]
    fn the_menu_is_dbusmenus_tree() {
        let (nodes, runs) = flatten(menu());
        assert_eq!(nodes[0].children, vec![1, 2, 3, 6]);
        assert_eq!(nodes[3].children, vec![4, 5]);
        assert_eq!(nodes[2].props["type"].get::<String>().as_deref(), Some("separator"));
        assert_eq!(nodes[3].props["children-display"].get::<String>().as_deref(), Some("submenu"));
        assert_eq!(nodes[4].props["toggle-type"].get::<String>().as_deref(), Some("radio"));
        assert_eq!(nodes[4].props["toggle-state"].get::<i32>(), Some(1));
        assert_eq!(nodes[6].props["enabled"].get::<bool>(), Some(false));
        // Only what does something, and is enabled, runs.
        assert_eq!(runs.keys().copied().collect::<Vec<_>>(), vec![1]);
        let whole = layout(&nodes, 0, -1, &[]).unwrap();
        assert_eq!(whole.type_().as_str(), "(ia{sv}av)");
        assert_eq!(whole.child_value(2).n_children(), 4);
        // One level down, the children have no children of their own.
        let shallow = layout(&nodes, 0, 1, &[]).unwrap();
        let profiles = shallow.child_value(2).child_value(2).as_variant().unwrap();
        assert_eq!(profiles.child_value(2).n_children(), 0);
        // Only the properties asked for.
        let labels = layout(&nodes, 0, -1, &["label".to_string()]).unwrap();
        let first = labels.child_value(2).child_value(0).as_variant().unwrap();
        assert_eq!(first.child_value(1).n_children(), 1);
        // The tray sends the depth, which can be any number.
        let least = layout(&nodes, 0, i32::MIN, &[]).unwrap();
        assert_eq!(least.child_value(2).n_children(), 4);
    }

    #[test]
    fn a_change_in_what_it_shows_is_a_new_menu() {
        assert_eq!(signature(&menu()), signature(&menu()));
        let mut other = menu();
        other.pop();
        assert_ne!(signature(&menu()), signature(&other));
    }

    #[test]
    fn underscores_are_not_mnemonics() {
        assert_eq!(mnemonic_free("my_project"), "my__project");
    }
}
