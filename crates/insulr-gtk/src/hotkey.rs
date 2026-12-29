//! The key that shows Insulr from anywhere on the desktop, or hides it,
//! through the desktop's GlobalShortcuts portal, which GNOME and KDE
//! Plasma have. The desktop says which keys it is: it asks the first time
//! Insulr binds it, and its own settings change them after.
//!
//! The portal is asked over a connection of its own, the first thing on
//! which says which app is asking: a desktop that can't tell from the
//! process, as when Insulr was started from a terminal, would otherwise
//! have no app to keep the keys for. It takes the app's word only for an
//! app it has a desktop entry for, so an Insulr run from where it was
//! built, with none installed, can't have the key.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;

use gtk::gdk;
use gtk::gio;
use gtk::glib::{self, Variant, VariantTy, variant::ObjectPath};
use gtk::prelude::*;

use crate::i18n::{Text, gettext_noop};

const PORTAL: &str = "org.freedesktop.portal.Desktop";
const DESKTOP: &str = "/org/freedesktop/portal/desktop";
const SHORTCUTS: &str = "org.freedesktop.portal.GlobalShortcuts";
/// The shortcut's id, which the desktop keeps its keys by.
const ID: &str = "show-hide";
const DESCRIPTION: Text = gettext_noop("Show or hide Insulr");

/// What the portal has said.
#[derive(Default)]
struct Portal {
    connection: Option<gio::DBusConnection>,
    /// Its GlobalShortcuts interface's version: 0 with none, and 2 or more
    /// where it opens the desktop's settings for the keys.
    version: u32,
    session: Option<String>,
    /// Binding the key, which takes the desktop a while, and asking first.
    binding: Option<glib::JoinHandle<()>>,
    /// The keys, as the desktop says them.
    keys: Option<String>,
    /// To the key being pressed and the keys changing.
    subscriptions: Vec<gio::SignalSubscription>,
    /// The app id the desktop doesn't know, having no desktop entry for
    /// it, so that it gives Insulr no key.
    unknown: Option<String>,
}

/// What the key does, given the token that lets a window take the focus.
type Pressed = fn(Option<String>);

thread_local! {
    static STATE: RefCell<Portal> = RefCell::default();
    static PRESSED: Cell<Option<Pressed>> = const { Cell::new(None) };
    /// What wants to know of the keys changing, until it returns false.
    static WATCHING: RefCell<Vec<Box<dyn Fn() -> bool>>> = RefCell::default();
    static TOKENS: Cell<u32> = const { Cell::new(0) };
}

/// Whether the desktop has the portal.
pub fn available() -> bool {
    STATE.with_borrow(|portal| portal.version > 0)
}

/// Whether the desktop's own settings for the keys can be opened.
pub fn configurable() -> bool {
    STATE.with_borrow(|portal| portal.version >= 2 && portal.session.is_some())
}

/// Whether the key is bound, or being bound.
pub fn bound() -> bool {
    STATE.with_borrow(|portal| portal.session.is_some() || portal.binding.is_some())
}

/// The keys, as the desktop says them, once it has some.
pub fn keys() -> Option<String> {
    STATE.with_borrow(|portal| portal.keys.clone())
}

/// The desktop entry the desktop needs, and doesn't have, to give Insulr
/// the key.
pub fn missing_entry() -> Option<String> {
    STATE.with_borrow(|portal| portal.unknown.as_ref().map(|id| format!("{id}.desktop")))
}

/// Has `f` run when the keys change or the portal is found, until it
/// returns false.
pub fn watch(f: impl Fn() -> bool + 'static) {
    WATCHING.with_borrow_mut(|watching| watching.push(Box::new(f)));
}

fn changed() {
    let watching = WATCHING.take();
    let kept = watching.into_iter().filter(|f| f()).collect::<Vec<_>>();
    WATCHING.with_borrow_mut(|watching| {
        watching.splice(0..0, kept);
    });
}

/// Finds the portal, and binds the key, if it's `wanted` by then, for
/// `pressed` to run as it's pressed.
pub fn start(wanted: fn() -> bool, pressed: Pressed, refused: fn()) {
    PRESSED.set(Some(pressed));
    glib::spawn_future_local(async move {
        let Some((connection, unknown)) = connect().await else { return };
        let version = connection
            .call_future(
                Some(PORTAL),
                DESKTOP,
                "org.freedesktop.DBus.Properties",
                "Get",
                Some(&(SHORTCUTS, "version").to_variant()),
                Some(VariantTy::new("(v)").unwrap()),
                gio::DBusCallFlags::NONE,
                -1,
            )
            .await
            .ok()
            .and_then(|reply| reply.child_value(0).as_variant()?.get::<u32>())
            .unwrap_or(0);
        STATE.with_borrow_mut(|portal| {
            portal.connection = Some(connection);
            portal.version = version;
            portal.unknown = unknown;
        });
        changed();
        if version > 0 && wanted() {
            bind(refused);
        }
    });
}

/// A connection to the session bus of its own, which has said it's
/// Insulr's, and the app id the desktop wouldn't take, having no desktop
/// entry for it.
async fn connect() -> Option<(gio::DBusConnection, Option<String>)> {
    let address = gio::dbus_address_get_for_bus_sync(gio::BusType::Session, None::<&gio::Cancellable>).ok()?;
    let flags = gio::DBusConnectionFlags::AUTHENTICATION_CLIENT | gio::DBusConnectionFlags::MESSAGE_BUS_CONNECTION;
    let connection = gio::DBusConnection::for_address_future(&address, flags, None).await.ok()?;
    let Some(id) = app_id() else { return Some((connection, None)) };
    let options = HashMap::<&str, Variant>::new();
    let registered = connection
        .call_future(
            Some(PORTAL),
            DESKTOP,
            "org.freedesktop.host.portal.Registry",
            "Register",
            Some(&(id.as_str(), options).to_variant()),
            None,
            gio::DBusCallFlags::NONE,
            -1,
        )
        .await;
    // An older portal has no registry, and goes by the process.
    let unknown = registered.err().is_some_and(|e| refused_as(&e, "Failed")).then_some(id);
    Some((connection, unknown))
}

fn app_id() -> Option<String> {
    gio::Application::default().and_then(|app| app.application_id()).map(String::from)
}

/// Whether `e` is the portal's error `name`.
fn refused_as(e: &glib::Error, name: &str) -> bool {
    gio::DBusError::remote_error(e).is_some_and(|remote| remote == format!("org.freedesktop.portal.Error.{name}"))
}

/// Binds the key, which the desktop asks for the first time; `refused`
/// runs if it's turned down there.
pub fn bind(refused: fn()) {
    if missing_entry().is_some() {
        return say_unknown();
    }
    let connection = STATE
        .with_borrow(|portal| portal.connection.clone().filter(|_| portal.version > 0 && portal.binding.is_none()));
    let Some(connection) = connection else { return };
    let binding = glib::spawn_future_local(async move {
        let session = match STATE.with_borrow(|portal| portal.session.clone()) {
            Some(session) => Some(session),
            None => open_session(&connection).await,
        };
        let bound = match session.map(ObjectPath::try_from) {
            Some(Ok(path)) => {
                let shortcuts = vec![(ID, HashMap::from([("description", DESCRIPTION.get().to_variant())]))];
                request(&connection, "BindShortcuts", |token| {
                    (path, shortcuts, "", HashMap::from([("handle_token", token.to_variant())])).to_variant()
                })
                .await
            }
            _ => Err(None),
        };
        STATE.with_borrow_mut(|portal| portal.binding = None);
        match bound {
            Ok(results) => {
                set_keys(results.get("shortcuts"));
            }
            // Bound as Insulr starts once the desktop knows it.
            Err(_) if missing_entry().is_some() => {
                close();
                say_unknown();
            }
            Err(e) => {
                if let Some(e) = e {
                    eprintln!("insulr: the desktop couldn't bind the key to show or hide Insulr: {e}");
                }
                close();
                refused();
            }
        }
    });
    STATE.with_borrow_mut(|portal| portal.binding = Some(binding));
}

fn say_unknown() {
    if let Some(entry) = missing_entry() {
        eprintln!(
            "insulr: the desktop gives keys only to apps it has a desktop entry for, and it has no {entry}, so \
             Insulr has no key to show or hide it"
        );
    }
}

/// Opens the desktop's own settings for the keys, where it has them.
pub fn configure(window: Option<&gtk::Window>) {
    let Some((connection, session)) =
        STATE.with_borrow(|portal| Some((portal.connection.clone()?, portal.session.clone()?)))
    else {
        return;
    };
    let Ok(path) = ObjectPath::try_from(session) else { return };
    let mut options = HashMap::<&str, Variant>::new();
    let token = window.map(WidgetExt::display).or_else(gdk::Display::default).and_then(|display| {
        display.app_launch_context().startup_notify_id(None::<&gio::AppInfo>, &[]).map(String::from)
    });
    if let Some(token) = token {
        options.insert("activation_token", token.to_variant());
    }
    connection.call(
        Some(PORTAL),
        DESKTOP,
        SHORTCUTS,
        "ConfigureShortcuts",
        Some(&(path, "", options).to_variant()),
        None,
        gio::DBusCallFlags::NONE,
        -1,
        None::<&gio::Cancellable>,
        |reply| {
            if let Err(e) = reply {
                eprintln!("insulr: the desktop couldn't open its settings for the key: {e}");
            }
        },
    );
}

/// Lets go of the key, or stops binding it.
pub fn unbind() {
    if let Some(binding) = STATE.with_borrow_mut(|portal| portal.binding.take()) {
        binding.abort();
    }
    close();
}

/// Ends the session, whose key the desktop then stops passing on.
fn close() {
    let (connection, session) = STATE.with_borrow_mut(|portal| {
        portal.subscriptions.clear();
        portal.keys = None;
        (portal.connection.clone(), portal.session.take())
    });
    if let (Some(connection), Some(session)) = (connection, session) {
        connection.call(
            Some(PORTAL),
            &session,
            "org.freedesktop.portal.Session",
            "Close",
            None,
            None,
            gio::DBusCallFlags::NONE,
            -1,
            None::<&gio::Cancellable>,
            |_| {},
        );
    }
    changed();
}

/// A new session, the key's presses and changes followed in it.
async fn open_session(connection: &gio::DBusConnection) -> Option<String> {
    let results = request(connection, "CreateSession", |token| {
        (HashMap::from([("handle_token", token.to_variant()), ("session_handle_token", token.to_variant())]),)
            .to_variant()
    })
    .await
    .map_err(|e| match e {
        // A desktop that goes by the process, and couldn't tell which app
        // it is.
        Some(e) if refused_as(&e, "NotAllowed") && app_id().is_some() => {
            STATE.with_borrow_mut(|portal| portal.unknown = app_id());
        }
        Some(e) => eprintln!("insulr: the desktop couldn't open a session for the key to show or hide Insulr: {e}"),
        None => {}
    })
    .ok()?;
    let session = results.get("session_handle")?.str()?.to_string();
    let ours = session.clone();
    let pressed = connection.subscribe_to_signal(
        Some(PORTAL),
        Some(SHORTCUTS),
        Some("Activated"),
        Some(DESKTOP),
        None,
        gio::DBusSignalFlags::NONE,
        move |signal| {
            let p = signal.parameters;
            if p.n_children() < 4 || p.child_value(0).str() != Some(&ours) || p.child_value(1).str() != Some(ID) {
                return;
            }
            let options = p.child_value(3).get::<HashMap<String, Variant>>().unwrap_or_default();
            let token = options.get("activation_token").and_then(|t| t.str().map(String::from));
            if let Some(pressed) = PRESSED.get() {
                pressed(token);
            }
        },
    );
    let ours = session.clone();
    let rebound = connection.subscribe_to_signal(
        Some(PORTAL),
        Some(SHORTCUTS),
        Some("ShortcutsChanged"),
        Some(DESKTOP),
        None,
        gio::DBusSignalFlags::NONE,
        move |signal| {
            let p = signal.parameters;
            if p.n_children() == 2 && p.child_value(0).str() == Some(&ours) {
                set_keys(Some(&p.child_value(1)));
            }
        },
    );
    STATE.with_borrow_mut(|portal| {
        portal.session = Some(session.clone());
        portal.subscriptions = vec![pressed, rebound];
    });
    Some(session)
}

/// The keys from the portal's list of shortcuts, `a(sa{sv})`.
fn set_keys(shortcuts: Option<&Variant>) {
    let keys = shortcuts
        .and_then(|list| list.get::<Vec<(String, HashMap<String, Variant>)>>())
        .and_then(|list| list.into_iter().find(|(id, _)| id == ID))
        .and_then(|(_, about)| about.get("trigger_description")?.str().map(String::from))
        .filter(|keys| !keys.is_empty());
    STATE.with_borrow_mut(|portal| portal.keys = keys);
    changed();
}

/// Calls `method`, whose arguments `args` makes with a token for the
/// request, and waits for the portal's response: its results, or `None`
/// for the request turned down and the error for anything else.
async fn request(
    connection: &gio::DBusConnection,
    method: &str,
    args: impl FnOnce(&str) -> Variant,
) -> Result<HashMap<String, Variant>, Option<glib::Error>> {
    let failed = |message: &str| Some(glib::Error::new(gio::IOErrorEnum::Failed, message));
    let token = format!("insulr{}", TOKENS.get());
    TOKENS.set(TOKENS.get() + 1);
    let sender = connection.unique_name().ok_or_else(|| failed("no name on the bus"))?;
    let path = format!("{DESKTOP}/request/{}/{token}", sender.trim_start_matches(':').replace('.', "_"));
    let (send, receive) = async_channel::bounded(1);
    // Before the call, which the response can come straight after.
    let _response = connection.subscribe_to_signal(
        Some(PORTAL),
        Some("org.freedesktop.portal.Request"),
        Some("Response"),
        Some(&path),
        None,
        gio::DBusSignalFlags::NONE,
        move |signal| {
            let _ = send.try_send(signal.parameters.get::<(u32, HashMap<String, Variant>)>());
        },
    );
    connection
        .call_future(Some(PORTAL), DESKTOP, SHORTCUTS, method, Some(&args(&token)), None, gio::DBusCallFlags::NONE, -1)
        .await
        .map_err(Some)?;
    match receive.recv().await {
        Ok(Some((0, results))) => Ok(results),
        Ok(Some((1, _))) => Err(None),
        _ => Err(failed("the desktop said no")),
    }
}
