//! Insulr in GNOME Shell's search: the Activities overview lists the panes
//! and workspaces whose names match what's typed there, and picking one
//! goes to it (see `window::search`). The app answers on the session bus
//! as `org.gnome.Shell.SearchProvider2`, at its own object path with
//! `/SearchProvider` after it, while it's open. The Shell finds it by
//! `dev.insulr.Insulr.search-provider.ini`, which `scripts/install.sh`
//! puts where the Shell reads such files, with `AutoStart=false`, so a
//! search doesn't start Insulr.

use gtk::prelude::*;
use gtk::{gio, glib};

use crate::window::search;

const INTERFACE: &str = r#"<node>
  <interface name="org.gnome.Shell.SearchProvider2">
    <method name="GetInitialResultSet">
      <arg type="as" name="terms" direction="in"/>
      <arg type="as" name="results" direction="out"/>
    </method>
    <method name="GetSubsearchResultSet">
      <arg type="as" name="previous_results" direction="in"/>
      <arg type="as" name="terms" direction="in"/>
      <arg type="as" name="results" direction="out"/>
    </method>
    <method name="GetResultMetas">
      <arg type="as" name="identifiers" direction="in"/>
      <arg type="aa{sv}" name="metas" direction="out"/>
    </method>
    <method name="ActivateResult">
      <arg type="s" name="identifier" direction="in"/>
      <arg type="as" name="terms" direction="in"/>
      <arg type="u" name="timestamp" direction="in"/>
    </method>
    <method name="LaunchSearch">
      <arg type="as" name="terms" direction="in"/>
      <arg type="u" name="timestamp" direction="in"/>
    </method>
  </interface>
</node>"#;

/// Answers GNOME Shell's searches on `app`'s connection to the session
/// bus, from now until it quits.
pub fn register(app: &impl IsA<gio::Application>) {
    let (Some(connection), Some(path)) = (app.dbus_connection(), app.dbus_object_path()) else { return };
    let node = match gio::DBusNodeInfo::for_xml(INTERFACE) {
        Ok(node) => node,
        Err(e) => return eprintln!("insulr: GNOME Shell's search won't find Insulr: {e}"),
    };
    let Some(interface) = node.lookup_interface("org.gnome.Shell.SearchProvider2") else { return };
    let registered = connection
        .register_object(&format!("{path}/SearchProvider"), &interface)
        .method_call(|_, _, _, _, method, parameters, invocation| answer(method, &parameters, invocation))
        .build();
    if let Err(e) = registered {
        eprintln!("insulr: GNOME Shell's search won't find Insulr: {e}");
    }
}

fn answer(method: &str, parameters: &glib::Variant, invocation: gio::DBusMethodInvocation) {
    let reply = match method {
        "GetInitialResultSet" => {
            parameters.get::<(Vec<String>,)>().map(|(terms,)| (search::results(&terms),).to_variant())
        }
        "GetSubsearchResultSet" => {
            parameters.get::<(Vec<String>, Vec<String>)>().map(|(_, terms)| (search::results(&terms),).to_variant())
        }
        "GetResultMetas" => parameters.get::<(Vec<String>,)>().map(|(ids,)| (metas(&ids),).to_variant()),
        "ActivateResult" => parameters.get::<(String, Vec<String>, u32)>().map(|(id, _, timestamp)| {
            search::activate(&id, timestamp);
            ().to_variant()
        }),
        "LaunchSearch" => parameters.get::<(Vec<String>, u32)>().map(|(_, timestamp)| {
            search::launch(timestamp);
            ().to_variant()
        }),
        _ => None,
    };
    match reply {
        Some(reply) => invocation.return_value(Some(&reply)),
        None => invocation.return_dbus_error("org.freedesktop.DBus.Error.InvalidArgs", "Insulr doesn't know that"),
    }
}

/// What the Shell shows of each result: its name, where it is and an
/// icon, which it reads as `GIcon`'s string form.
fn metas(ids: &[String]) -> Vec<std::collections::HashMap<String, glib::Variant>> {
    search::metas(ids)
        .into_iter()
        .map(|(id, name, description, icon)| {
            std::collections::HashMap::from([
                ("id".to_string(), id.to_variant()),
                ("name".to_string(), name.to_variant()),
                ("description".to_string(), description.to_variant()),
                ("gicon".to_string(), icon.to_variant()),
            ])
        })
        .collect()
}
