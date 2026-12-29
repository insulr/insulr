//! Asks the user's service manager, over the session bus, for the scope
//! each program a compositor starts goes in (see `insulr_keeper::scope`).

use gtk::gio;
use gtk::glib::{self, prelude::ToVariant};
use insulr_keeper::scope::{self, PLACED_WITHIN};
use tracing::{info, warn};

pub use insulr_keeper::scope::Namer;

/// Starts every program from now on in a scope that `namer` names.
pub fn start_in_scopes(namer: Namer) {
    scope::start_in_scopes(namer, place);
}

/// Has the service manager make scope `name` of process `pid`. `None` when
/// there's no service manager to ask.
fn place(name: &str, description: &str, pid: u32) -> Option<bool> {
    let bus = match gio::bus_get_sync(gio::BusType::Session, None::<&gio::Cancellable>) {
        Ok(bus) => bus,
        Err(e) => {
            info!("programs stay in the app's own scope, with no session bus: {e}");
            return None;
        }
    };
    let properties: Vec<(String, glib::Variant)> = vec![
        ("Description".into(), description.to_variant()),
        ("Slice".into(), "app.slice".to_variant()),
        ("PIDs".into(), vec![pid].to_variant()),
    ];
    let auxiliary: Vec<(String, Vec<(String, glib::Variant)>)> = Vec::new();
    let call = bus.call_sync(
        Some("org.freedesktop.systemd1"),
        "/org/freedesktop/systemd1",
        "org.freedesktop.systemd1.Manager",
        "StartTransientUnit",
        Some(&(name, "fail", properties, auxiliary).to_variant()),
        Some(glib::VariantTy::new("(o)").unwrap()),
        gio::DBusCallFlags::NONE,
        PLACED_WITHIN.as_millis() as i32,
        None::<&gio::Cancellable>,
    );
    let Err(e) = call else { return Some(true) };
    let remote = gio::DBusError::remote_error(&e).map(|name| name.to_string());
    if remote.as_deref().is_some_and(|name| {
        matches!(name, "org.freedesktop.DBus.Error.ServiceUnknown" | "org.freedesktop.DBus.Error.NameHasNoOwner")
            || name.starts_with("org.freedesktop.DBus.Error.Spawn.")
    }) {
        info!("programs stay in the app's own scope, with no service manager: {e}");
        return None;
    }
    warn!("couldn't make {name}: {e}");
    Some(false)
}
