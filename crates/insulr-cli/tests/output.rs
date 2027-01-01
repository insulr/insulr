//! What `insulr` does when what it prints can't be written.

use std::fs::{DirBuilder, File};
use std::os::unix::fs::DirBuilderExt;
use std::process::Command;

#[test]
fn a_full_disk_is_an_error_and_not_a_crash() {
    let dir = std::env::temp_dir().join(format!("insulr-output-{}", std::process::id()));
    DirBuilder::new().recursive(true).mode(0o700).create(&dir).unwrap();
    let asked: [&[&str]; 7] = [
        &["--version"],
        &["agent", "guide"],
        &["help"],
        &["help", "open"],
        &["--help"],
        &["-h"],
        &["terminal", "wait", "--help"],
    ];
    for args in asked {
        let mut insulr = Command::new(env!("CARGO_BIN_EXE_insulr"));
        insulr.args(args).env_clear().env("PATH", "/usr/bin:/bin").env("HOME", &dir).env("XDG_RUNTIME_DIR", &dir);
        // Each write there fails as on a full disk.
        let said = insulr.stdout(File::options().write(true).open("/dev/full").unwrap()).output().unwrap();
        let err = String::from_utf8(said.stderr).unwrap();
        assert_eq!(err, "insulr: couldn't write its output: No space left on device (os error 28)\n", "{args:?}");
        assert_eq!(said.status.code(), Some(1), "{args:?}");
    }
    assert!(!dir.join(".local/state/insulr/crashes").exists(), "it reported a crash");
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn help_has_colors_only_for_a_terminal() {
    for args in [&["help"][..], &["--help"], &["help", "open"], &["open", "--help"]] {
        let said = Command::new(env!("CARGO_BIN_EXE_insulr")).args(args).output().unwrap();
        assert!(said.status.success() && !said.stdout.is_empty(), "{args:?}");
        assert!(!said.stdout.contains(&0x1b), "{args:?}");
    }
}
