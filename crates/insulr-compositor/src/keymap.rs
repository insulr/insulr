//! The host's keymap and key repeat settings. Clients get the keymap GTK
//! itself uses, so a key means the same inside the widget as outside it,
//! dead keys and all.

use std::ffi::{CStr, c_char, c_void};

use gtk::glib::translate::ToGlibPtr;
use gtk::prelude::*;
use gtk::{gdk, gio};
use insulr_keeper::proto::Mods;

// SAFETY: as gdk/wayland/gdkwaylanddevice.h and xkbcommon.h, which GTK is
// built with, declare them.
unsafe extern "C" {
    fn gdk_wayland_device_get_xkb_keymap(device: *mut gdk::ffi::GdkDevice) -> *mut c_void;
    fn xkb_keymap_get_as_string(keymap: *mut c_void, format: u32) -> *mut c_char;
}

const XKB_KEYMAP_FORMAT_TEXT_V1: u32 = 1;
const KEYBOARD_SCHEMA: &str = "org.gnome.desktop.peripherals.keyboard";

/// The keymap the host compositor gave GTK, as xkb text. Only a Wayland
/// host shares it; elsewhere clients get xkbcommon's default, which honors
/// `XKB_DEFAULT_LAYOUT` and friends.
pub fn host_keymap(display: &gdk::Display) -> Option<String> {
    let keyboard = display.default_seat()?.keyboard()?;
    let device = keyboard.downcast_ref::<gdk_wayland::WaylandDevice>()?;
    // SAFETY: the device is a Wayland one, as the first takes. Its keymap is
    // GDK's and stays there, and the text made of it is a string of our
    // own, for `free` to free.
    unsafe {
        let keymap = gdk_wayland_device_get_xkb_keymap(device.upcast_ref::<gdk::Device>().to_glib_none().0);
        if keymap.is_null() {
            return None;
        }
        let text = xkb_keymap_get_as_string(keymap, XKB_KEYMAP_FORMAT_TEXT_V1);
        if text.is_null() {
            return None;
        }
        let out = CStr::from_ptr(text).to_string_lossy().into_owned();
        libc::free(text.cast());
        Some(out)
    }
}

/// The host keyboard's locks and the modifier keys held down on it, less
/// `released` as it's let go.
pub fn host_modifiers(display: &gdk::Display, released: Option<gdk::Key>) -> Option<Mods> {
    use gdk::ModifierType as M;
    let keyboard = display.default_seat()?.keyboard()?;
    let held = keyboard.modifier_state() - released.map_or(M::empty(), modifier_of);
    Some(Mods {
        caps_lock: keyboard.is_caps_locked(),
        num_lock: keyboard.is_num_locked(),
        shift: held.contains(M::SHIFT_MASK),
        ctrl: held.contains(M::CONTROL_MASK),
        alt: held.contains(M::ALT_MASK),
        logo: held.contains(M::SUPER_MASK),
    })
}

/// The modifier a modifier key gives.
fn modifier_of(key: gdk::Key) -> gdk::ModifierType {
    use gdk::ModifierType as M;
    match key {
        gdk::Key::Control_L | gdk::Key::Control_R => M::CONTROL_MASK,
        gdk::Key::Alt_L | gdk::Key::Alt_R | gdk::Key::Meta_L | gdk::Key::Meta_R => M::ALT_MASK | M::META_MASK,
        gdk::Key::Shift_L | gdk::Key::Shift_R => M::SHIFT_MASK,
        gdk::Key::Super_L | gdk::Key::Super_R => M::SUPER_MASK,
        _ => M::empty(),
    }
}

/// GNOME's keyboard settings, when the schema is installed.
pub fn keyboard_settings() -> Option<gio::Settings> {
    let source = gio::SettingsSchemaSource::default()?;
    source.lookup(KEYBOARD_SCHEMA, true)?;
    Some(gio::Settings::new(KEYBOARD_SCHEMA))
}

/// Key repeat delay (ms) and rate (keys per second, 0 for none).
pub fn repeat_info(settings: Option<&gio::Settings>) -> (i32, i32) {
    let Some(s) = settings else { return (500, 33) };
    let delay = s.uint("delay") as i32;
    let interval = s.uint("repeat-interval").max(1) as i32;
    let rate = if s.boolean("repeat") { (1000 / interval).max(1) } else { 0 };
    (delay.max(1), rate)
}
