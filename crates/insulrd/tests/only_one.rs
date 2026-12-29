//! Runs insulrd itself, with directories of its own.

use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

/// A directory for this test, which goes with what runs there.
struct Place {
    dir: PathBuf,
    started: Vec<Child>,
}

impl Place {
    fn new() -> Place {
        let dir = std::env::temp_dir().join(format!("insulrd-only-one-{}", std::process::id()));
        std::fs::create_dir(&dir).unwrap();
        Place { dir, started: Vec::new() }
    }

    fn socket(&self) -> PathBuf {
        self.dir.join("insulr/daemon.sock")
    }

    fn start(&mut self, args: &[&str]) -> &mut Child {
        let mut insulrd = Command::new(env!("CARGO_BIN_EXE_insulrd"));
        insulrd.args(args).env_clear().env("DBUS_SESSION_BUS_ADDRESS", "unix:path=/nonexistent");
        for place in ["HOME", "XDG_CONFIG_HOME", "XDG_DATA_HOME", "XDG_STATE_HOME", "XDG_CACHE_HOME", "XDG_RUNTIME_DIR"]
        {
            insulrd.env(place, &self.dir);
        }
        // A sidecar goes once its stdin has closed.
        insulrd.stdin(Stdio::piped()).stdout(Stdio::null()).stderr(Stdio::null());
        self.started.push(insulrd.spawn().unwrap());
        self.started.last_mut().unwrap()
    }
}

impl Drop for Place {
    fn drop(&mut self) {
        for insulrd in &mut self.started {
            let _ = insulrd.kill();
            let _ = insulrd.wait();
        }
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn answers(socket: &Path) -> bool {
    std::os::unix::net::UnixStream::connect(socket).is_ok()
}

fn within(limit: Duration, mut so: impl FnMut() -> bool) -> bool {
    let until = Instant::now() + limit;
    while !so() {
        if Instant::now() > until {
            return false;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    true
}

#[test]
fn a_second_insulrd_leaves_the_first_its_socket() {
    let mut place = Place::new();
    let socket = place.socket();
    place.start(&[]);
    assert!(within(Duration::from_secs(10), || answers(&socket)));
    for args in [&[] as &[&str], &["--detached"], &["--sidecar"]] {
        let second = place.start(args);
        assert!(within(Duration::from_secs(10), || second.try_wait().unwrap().is_some()), "{args:?} stays");
    }
    assert!(place.started[0].try_wait().unwrap().is_none());
    assert!(answers(&socket));
}
