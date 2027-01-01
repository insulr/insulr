//! A GTK 4 widget that is a Wayland compositor. [`AppView`] shows a
//! [`Compositor`], which opens a Wayland socket of its own, starts programs as
//! clients of it and shows their windows inside the widget. Firefox, Chromium
//! and other Wayland programs run unmodified and keep their own process.
//!
//! The widget bridges what a desktop compositor would otherwise provide:
//!
//! * buffers become `GdkTexture`s (shared memory is copied, dmabufs are
//!   imported without a copy) and are drawn in the widget's snapshot;
//! * GTK input goes to the client through `wl_seat`, with the host's own
//!   keymap and key repeat settings;
//! * the clipboard, the primary selection and drag and drop pass both ways
//!   between clients and GTK, with the files they name mapped by the host
//!   when the programs run on another computer ([`FileMap`]);
//! * input methods reach clients through `zwp_text_input_v3`, driven by a
//!   `GtkIMMulticontext`;
//! * popups are GTK popovers, placed by the host, so menus can extend past
//!   the widget;
//! * `xdg_foreign` hands out the host window's own handle, so portal dialogs a
//!   client opens are parented to the GTK window;
//! * idle inhibitors become GTK application inhibitors;
//! * presentation feedback comes from GTK's frame timings, explicit sync
//!   waits on acquire points from GLib's main loop, and a program that asks
//!   for every key has them once the host allows it;
//! * pointer locks and confinement, and relative motion, are the desktop's,
//!   through Insulr's own objects on GDK's connection (`host`);
//! * Flatpak's security contexts make sandboxed clients, which see only the
//!   globals for their own windows;
//! * X11 programs get an X display that xwayland-satellite serves, started
//!   when the first connects, while the host allows them.
//!
//! One parentless window fills the widget at a time. Dialogs are centered over
//! it, picture-in-picture windows float in a corner, and floating windows
//! that ask for server-side decorations get a title bar.
//!
//! Several views can show one compositor, each showing some of its windows:
//! a browser's windows can be spread over several panes. A view can ask for
//! a window from a program already running ([`AppView::expect_window`]), and
//! windows can be moved between views.
//!
//! A program the host didn't start can be shown too. It connects to a
//! [`Listener`], a socket whose name it was given in `WAYLAND_DISPLAY`, and
//! the host hands the connection to a compositor ([`Compositor::adopt`]),
//! whose windows wait for a view to show them.

mod clipboard;
mod compositor;
pub mod copies;
mod dnd;
mod files;
mod host;
mod keymap;
mod link;
mod listener;
mod popup;
mod render;
mod scope;
mod type_ahead;
mod view;

pub use compositor::Compositor;
pub use files::{FileMap, Mapped};
pub use host::blurs;
pub use insulr_keeper::{LOG_FILTER, Sandbox};
pub use link::Unattached;
pub use listener::{Listener, listen};
pub use scope::{Namer, start_in_scopes};
pub use view::{AppView, WindowInfo};
