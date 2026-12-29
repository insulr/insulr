"""The keyboard and mouse of the desktop that sandbox.sh starts, mutter's
headless one, by its interface for remote desktops. What's pressed goes to
the window as it would from a keyboard and mouse of the desktop's own.
"""

import time

import gi

gi.require_version("Gdk", "4.0")
from gi.repository import Gdk, Gio, GLib  # noqa: E402

DISPLAYS = "org.gnome.Mutter.DisplayConfig"
NAME = "org.gnome.Mutter.RemoteDesktop"
SESSION = f"{NAME}.Session"
# evdev's codes for the mouse's buttons, by the numbers they go by.
BUTTONS = {1: 0x110, 2: 0x112, 3: 0x111}
MODIFIERS = {"ctrl": "Control_L", "alt": "Alt_L", "shift": "Shift_L"}


class Desktop:
    def __init__(self):
        self.bus = Gio.bus_get_sync(Gio.BusType.SESSION)
        for _ in range(100):
            try:
                self.path = self.ask(NAME, "/org/gnome/Mutter/RemoteDesktop", NAME, "CreateSession")[0]
                break
            except GLib.Error:
                time.sleep(0.1)
        else:
            raise SystemExit("desktop: mutter doesn't answer")
        self.unscaled()
        self.do("Start")
        time.sleep(1)
        self.at = None
        # The desktop has no keyboard until a key is pressed, and a window
        # misses the key that brings it one.
        self.key("shift")

    def unscaled(self):
        """Has the screen drawn at a scale of 1, whatever mutter picked."""
        path = "/org/gnome/Mutter/DisplayConfig"
        serial, monitors, *_ = self.ask(DISPLAYS, path, DISPLAYS, "GetCurrentState")
        (connector, *_), modes, _ = monitors[0]
        mode = next(mode[0] for mode in modes if mode[6].get("is-current"))
        screen = (0, 0, 1.0, 0, True, [(connector, mode, {})])
        config = GLib.Variant("(uua(iiduba(ssa{sv}))a{sv})", (serial, 1, [screen], {}))
        self.bus.call_sync(DISPLAYS, path, DISPLAYS, "ApplyMonitorsConfig", config, None, Gio.DBusCallFlags.NONE, -1)

    def ask(self, name, path, interface, method, *args):
        given = GLib.Variant.new_tuple(*args) if args else None
        return self.bus.call_sync(name, path, interface, method, given, None, Gio.DBusCallFlags.NONE, -1).unpack()

    def do(self, method, *args):
        self.ask(NAME, self.path, SESSION, method, *args)

    def press(self, key, down):
        """Presses the key by a GDK name, or lets it go."""
        value = Gdk.keyval_from_name(key)
        if value == Gdk.KEY_VoidSymbol:
            raise SystemExit(f"desktop: no key is called {key}")
        self.do("NotifyKeyboardKeysym", GLib.Variant("u", value), GLib.Variant("b", down))
        time.sleep(0.005)

    def down(self, *keys):
        for key in keys:
            self.press(key, True)

    def up(self, *keys):
        for key in keys:
            self.press(key, False)

    def key(self, combination):
        """Presses keys such as ctrl+alt+r together, and lets them go."""
        keys = [MODIFIERS.get(key, key) for key in combination.split("+")]
        self.down(*keys)
        self.up(*reversed(keys))

    def type(self, text, delay=0.015):
        for c in text:
            value = GLib.Variant("u", Gdk.unicode_to_keyval(ord(c)))
            self.do("NotifyKeyboardKeysym", value, GLib.Variant("b", True))
            self.do("NotifyKeyboardKeysym", value, GLib.Variant("b", False))
            time.sleep(delay)

    def move(self, x, y):
        """Moves the pointer to x, y on the screen."""
        if self.at is None:
            # Into the corner first, as it can only be moved from where it is.
            self.move_by(-10000, -10000)
            self.at = (0, 0)
        self.move_by(x - self.at[0], y - self.at[1])
        self.at = (x, y)

    def move_by(self, dx, dy):
        self.do("NotifyPointerMotionRelative", GLib.Variant("d", dx), GLib.Variant("d", dy))
        time.sleep(0.01)

    def click(self, button=1):
        for down in (True, False):
            self.do("NotifyPointerButton", GLib.Variant("i", BUTTONS[button]), GLib.Variant("b", down))
            time.sleep(0.02)

    def scroll_down(self):
        """Turns the wheel by a click."""
        self.do("NotifyPointerAxisDiscrete", GLib.Variant("u", 0), GLib.Variant("i", 1))
