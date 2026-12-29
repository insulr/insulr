//! How `insulr event wait` and `insulr terminal wait` end when insulrd
//! goes away or stops answering, or the terminal's program has ended.

use std::io::{BufRead, BufReader, Write};
use std::os::unix::fs::DirBuilderExt;
use std::os::unix::net::{UnixListener, UnixStream};
use std::process::Command;
use std::time::Duration;

/// Runs `insulr` with `args` at an insulrd that has each connection to it
/// answered by the next of `answers`, and is gone after the last: its exit
/// status, and what it said.
fn insulr(name: &str, args: &[&str], answers: Vec<fn(UnixStream)>) -> (Option<i32>, String) {
    let dir = std::env::temp_dir().join(format!("insulr-events-{name}-{}", std::process::id()));
    std::fs::DirBuilder::new().recursive(true).mode(0o700).create(dir.join("insulr")).unwrap();
    let listener = UnixListener::bind(dir.join("insulr/daemon.sock")).unwrap();
    std::thread::spawn(move || {
        for answer in answers {
            let (connection, _) = listener.accept().unwrap();
            // What it asks.
            BufReader::new(&connection).read_line(&mut String::new()).unwrap();
            std::thread::spawn(move || answer(connection));
        }
    });
    let mut command = Command::new("timeout");
    command.args(["--signal=KILL", "20", env!("CARGO_BIN_EXE_insulr")]).args(args);
    let ran = command.env_clear().env("PATH", "/usr/bin:/bin").env("HOME", &dir).env("XDG_RUNTIME_DIR", &dir);
    let ran = ran.output().unwrap();
    std::fs::remove_dir_all(&dir).unwrap();
    (ran.status.code(), String::from_utf8(ran.stderr).unwrap())
}

/// Sends an event of `kind`, with more `fields` as JSON has them.
fn send(mut to: &UnixStream, boot: &str, kind: &str, fields: &str) {
    let event = format!(r#"{{"v":1,"boot":"{boot}","seq":5,"time":"t","kind":"{kind}"{fields}}}"#);
    writeln!(to, r#"{{"type":"event","event":{event}}}"#).unwrap();
}

/// Says nothing for longer than any of these waits.
fn silent(connection: UnixStream) {
    std::thread::sleep(Duration::from_secs(60));
    drop(connection);
}

#[test]
fn events_lost_after_a_cursor_end_the_wait() {
    let wait = ["event", "wait", "pane.closed", "--after", "b1:4"];
    let (status, said) = insulr(
        "lost",
        &wait,
        vec![|first| send(&first, "b1", "heartbeat", ""), |next| {
            send(&next, "b2", "missed", r#","workspaces":[],"terminals":[]"#);
            send(&next, "b2", "pane.closed", r#","pane":3"#);
        }],
    );
    assert_eq!(status, Some(1), "{said}");
    assert!(said.contains("no longer has the events after b1:4"), "{said}");
    // Without a cursor, one that comes later will do.
    let (status, said) = insulr(
        "later",
        &wait[..3],
        vec![|first| send(&first, "b1", "heartbeat", ""), |next| {
            send(&next, "b2", "missed", r#","workspaces":[],"terminals":[]"#);
            send(&next, "b2", "pane.closed", r#","pane":3"#);
        }],
    );
    assert_eq!(status, Some(0), "{said}");
}

#[test]
fn a_wait_is_over_in_time_while_insulrd_is_away() {
    let wait = ["event", "wait", "pane.closed", "--timeout", "1"];
    let (status, said) = insulr("away", &wait, vec![|first| send(&first, "b1", "heartbeat", "")]);
    assert_eq!((status, said.as_str()), (Some(124), "insulr: no pane.closed in time\n"));
}

#[test]
fn a_wait_is_over_in_time_when_insulrd_stops_answering() {
    let wait = ["event", "wait", "terminal.exited", "--pane", "a1", "--timeout", "1"];
    let follows = |first: UnixStream| {
        send(&first, "b1", "heartbeat", "");
        silent(first);
    };
    let (status, said) = insulr("silent", &wait, vec![follows, silent]);
    assert_eq!((status, said.as_str()), (Some(124), "insulr: no terminal.exited in time\n"));
    let wait = ["terminal", "wait", "--pane", "a1", "--exit", "--timeout", "1"];
    let (status, said) = insulr("exit", &wait, vec![follows, silent, silent]);
    assert_eq!((status, said.as_str()), (Some(124), "insulr: no terminal.exited in time\n"));
}

#[test]
fn waits_in_a_terminal_are_over_in_time_when_insulrd_stops_answering() {
    let waits: [&[&str]; 4] = [
        &["wait", "--pane", "a1", "--match", "ready"],
        &["wait", "--pane", "a1", "--settled", "0.1"],
        &["wait", "--pane", "a1", "--prompt"],
        &["send", "--pane", "a1", "--when-idle", "--confirm", "0", "go"],
    ];
    std::thread::scope(|scope| {
        for (n, wait) in waits.into_iter().enumerate() {
            scope.spawn(move || {
                let args = [&["terminal"], wait, &["--timeout", "0.2"]].concat();
                let (status, said) = insulr(&format!("stuck{n}"), &args, vec![silent]);
                assert_eq!((status, said.as_str()), (Some(124), "insulr: insulrd didn't answer in time\n"), "{wait:?}");
            });
        }
    });
}

#[test]
fn a_wait_for_text_is_over_once_the_program_has_ended() {
    let wait = ["terminal", "wait", "--pane", "a1", "--match", "ready"];
    let shows = |mut to: UnixStream| {
        writeln!(to, r#"{{"type":"hello","version":"0.1.0","requests":["read"]}}"#).unwrap();
        for changed in [true, false] {
            writeln!(to, r#"{{"type":"screen","revision":3,"text":"failed","changed":{changed}}}"#).unwrap();
        }
        let ended = r#""pid":7,"argv":["sh"],"size":{"rows":24,"cols":80},"ended":256"#;
        writeln!(to, r#"{{"type":"terminals","terminals":[{{"id":"a1",{ended}}}]}}"#).unwrap();
        silent(to);
    };
    let (status, said) = insulr("ended", &wait, vec![shows]);
    assert_eq!((status, said.as_str()), (Some(3), "insulr: terminal a1 has ended\n"));
}
