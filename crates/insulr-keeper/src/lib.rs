//! The Wayland compositor behind application panes, without a window. A
//! [`Server`] opens a Wayland socket, starts programs as clients of it and
//! keeps their windows; it draws nothing. What shows them, a view in the
//! app, is told what to draw and asks for the rest in messages (see
//! [`proto`]): passed as they are when both are in one process, and across
//! a socket when the server is kept by a process of its own, so the
//! programs outlive the app.
//!
//! Nothing here depends on GTK or GLib. What a server waits on is behind
//! one descriptor (see [`reactor`]), which GLib's main loop polls inside
//! the app and the keeper's own loop polls in a keeper.

mod apply;
mod data_control;
mod data_device;
mod dialog;
mod foreign;
pub mod keeper;
mod limits;
mod output;
pub mod proto;
pub mod reactor;
mod scene;
pub mod scope;
mod security;
mod server;
mod state;
#[cfg(test)]
mod testing;
mod text_input;
pub mod wire;
mod xwayland;

pub use limits::scarce;
pub use scene::monotonic_micros;
pub use security::Sandbox;
pub use server::{Options, Server};
pub use smithay::reexports::wayland_server::ListeningSocket;
pub use state::{BAR_HEIGHT, CLAIM_TIMEOUT};
