//! Shared host-side model: configuration, connections and the daemon's
//! control API.

pub mod agents;
pub mod api;
pub mod apps;
pub mod asked;
pub mod child;
pub mod config;
pub mod connections;
pub mod crash;
pub mod events;
pub mod fds;
pub mod formats;
pub mod guide;
pub mod hosts;
pub mod integration;
pub mod keys;
pub mod limited;
pub mod paths;
pub mod printed;
pub mod reconnect;
pub mod remote;
pub mod report;
pub mod sharing;
pub mod signals;
pub mod terminals;
pub mod typed;
pub mod units;
pub mod whole;
pub mod windows;
pub mod wrapped;

pub use config::{Config, DEFAULT_PROFILE, EnvSource, EnvVar, Profile, SecretStore, Workspace};

/// Whether this is a release build, which CI and a package of a release
/// make with `INSULR_RELEASE` set, as build.rs does for a crate from
/// crates.io. Only a release's programs for other machines are published,
/// for `insulr host install` to fetch.
pub const RELEASE: bool = option_env!("INSULR_RELEASE").is_some();

/// This build's version as `insulr --version` says it, which names a
/// build that isn't a release.
pub fn version() -> String {
    match RELEASE {
        true => env!("CARGO_PKG_VERSION").to_string(),
        false => format!("{} (development build)", env!("CARGO_PKG_VERSION")),
    }
}
