//! Runs a test in a process of its own, with directories of its own, so
//! that what it saves doesn't end up among yours.

use std::future::Future;
use std::process::Command;

/// Set in the process `alone` runs a test in.
const HERE: &str = "INSULRD_ALONE_TEST";

/// Runs `part` of the test `name`, with its modules, in a process of its
/// own, which is the test run again. It has no session bus, and so no
/// keyring.
pub async fn alone(name: &str, part: impl Future<Output = ()>) {
    if std::env::var_os(HERE).is_some() {
        return part.await;
    }
    let dir = std::env::temp_dir().join(format!("insulrd-{}-{}", name.replace("::", "-"), std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let mut again = Command::new(std::env::current_exe().unwrap());
    again.args(["--exact", name, "--nocapture"]).env(HERE, "1").env_remove("HISTFILE");
    again.env("DBUS_SESSION_BUS_ADDRESS", "unix:path=/nonexistent");
    for place in ["HOME", "XDG_CONFIG_HOME", "XDG_DATA_HOME", "XDG_STATE_HOME", "XDG_CACHE_HOME", "XDG_RUNTIME_DIR"] {
        again.env(place, &dir);
    }
    let ended = again.output().unwrap();
    std::fs::remove_dir_all(&dir).unwrap();
    let said = String::from_utf8_lossy(&ended.stdout);
    let failed = String::from_utf8_lossy(&ended.stderr);
    assert!(ended.status.success() && said.contains("1 passed"), "{}\n{said}\n{failed}", ended.status);
}
