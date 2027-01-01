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

/// What the app and a keeper log while `INSULR_LOG` doesn't say: warnings,
/// but for the one smithay gives for each compositor with a GPU, that it
/// can't drive a screen with it, which none does.
pub const LOG_FILTER: &str = "warn,smithay::backend::drm::device::fd=error";

#[cfg(test)]
mod tests {
    use std::io::Read;
    use std::sync::Arc;

    use smithay::backend::drm::DrmDeviceFd;
    use tracing_subscriber::EnvFilter;

    use super::LOG_FILTER;

    #[test]
    fn a_gpu_that_drives_no_screen_isnt_warned_of() {
        let logged = |filter: &str| {
            let (mut read, write) = std::io::pipe().unwrap();
            let log = tracing_subscriber::fmt().with_env_filter(EnvFilter::new(filter)).with_writer(Arc::new(write));
            tracing::subscriber::with_default(log.finish(), || {
                DrmDeviceFd::new(std::os::fd::OwnedFd::from(std::fs::File::open("/dev/null").unwrap()).into());
                tracing::warn!("another");
            });
            let mut text = String::new();
            read.read_to_string(&mut text).unwrap();
            ["drm master", "another"].map(|warning| text.contains(warning))
        };
        assert_eq!(logged("warn"), [true, true]);
        assert_eq!(logged(LOG_FILTER), [false, true]);
    }
}
