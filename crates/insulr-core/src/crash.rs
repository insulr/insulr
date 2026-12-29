//! What a panic leaves behind: a report in `~/.local/state/insulr/crashes/`
//! with the message, where it happened and a backtrace, which the default
//! hook prints only when `RUST_BACKTRACE` asks for one. The hook before it
//! still prints the message on stderr, and then where the report is.

use std::backtrace::Backtrace;
use std::fs;
use std::io::{self, Write};
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};

use serde::{Deserialize, Serialize};

/// The most reports kept: writing one removes the oldest past this.
pub const KEPT: usize = 20;

/// The messages of the panics Rust follows another with, as it aborts.
const FOLLOWING: [&str; 2] = ["panic in a function that cannot unwind", "panic in a destructor during cleanup"];

/// `~/.local/state/insulr/crashes`.
pub fn dir() -> PathBuf {
    crate::paths::state_dir().join("crashes")
}

/// A panic as the process that had it keeps it: where it happened, what
/// it said, and where its report is, if it could be written.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Panicked {
    /// The file, line and column.
    pub at: String,
    pub message: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub report: Option<PathBuf>,
}

impl Panicked {
    /// What a command says of insulrd having had it: where, where its
    /// report is, and to restart insulrd.
    pub fn said_of_insulrd(&self) -> String {
        let report = match &self.report {
            Some(report) => format!(", and its report is in {}", report.display()),
            None => String::new(),
        };
        format!(
            "insulrd had an error at {}{report}, so it may not work as it should: restart it with insulr daemon \
             restart, or with Restart insulrd in Insulr's main menu, which ends the terminals it keeps",
            self.at
        )
    }
}

/// Has a panic anywhere in this process write a report for `program`,
/// then call `then` with what it keeps of it, on the thread that
/// panicked, before it unwinds or the process aborts.
pub fn install(program: &'static str, then: impl Fn(&Panicked) + Send + Sync + 'static) {
    let dir = dir();
    let before = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        before(info);
        let message = info.payload_as_str().unwrap_or("(a panic without a message)");
        // What the process aborts with when the panic before it, which was
        // reported, reached code that can't unwind, as a GLib callback is.
        if FOLLOWING.contains(&message) {
            return;
        }
        let thread = std::thread::current();
        let report = Report {
            program,
            thread: thread.name().unwrap_or("unnamed"),
            location: info.location().map(ToString::to_string).unwrap_or_default(),
            message,
            backtrace: Backtrace::force_capture().to_string(),
        };
        let written = match report.write(&dir) {
            Ok(path) => {
                eprintln!("{program}: the panic's report is in {}", path.display());
                Some(path)
            }
            Err(e) => {
                eprintln!("{program}: couldn't write the panic's report in {}: {e}", dir.display());
                None
            }
        };
        then(&Panicked { at: report.location.clone(), message: message.to_string(), report: written });
    }));
}

/// What a panic said, and where.
struct Report<'a> {
    program: &'a str,
    thread: &'a str,
    location: String,
    message: &'a str,
    backtrace: String,
}

impl Report<'_> {
    fn text(&self) -> String {
        let build = if cfg!(debug_assertions) { "debug" } else { "release" };
        format!(
            "{} ({build} build) panicked\nprocess: {}\nthread: {}\nat: {}\n\n{}\n\nbacktrace:\n{}",
            self.program,
            std::process::id(),
            self.thread,
            self.location,
            self.message,
            self.backtrace
        )
    }

    /// Writes it in `dir`, only you can read it, and removes the oldest
    /// reports past `KEPT`. Gives its path.
    fn write(&self, dir: &Path) -> io::Result<PathBuf> {
        static WRITTEN: AtomicU32 = AtomicU32::new(0);
        fs::DirBuilder::new().recursive(true).mode(0o700).create(dir)?;
        let secs = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_secs();
        let n = WRITTEN.fetch_add(1, Ordering::Relaxed);
        let path = dir.join(format!("{}-{secs}-{}-{n}.txt", self.program, std::process::id()));
        let mut file = fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(&path)?;
        file.write_all(self.text().as_bytes())?;
        prune(dir, KEPT);
        Ok(path)
    }
}

/// A report as it's read back.
#[derive(Debug, Clone, PartialEq)]
pub struct Written {
    pub path: PathBuf,
    /// The program that panicked: `insulr-app`, `insulrd` or `insulr`.
    pub program: String,
    /// It was a debug build's.
    pub debug: bool,
    pub pid: u32,
    /// When it was written, in seconds since 1970.
    pub time: u64,
    pub message: String,
    pub location: String,
}

/// The reports there are, oldest first.
pub fn written() -> Vec<Written> {
    written_in(&dir())
}

fn written_in(dir: &Path) -> Vec<Written> {
    let Ok(entries) = fs::read_dir(dir) else { return Vec::new() };
    let mut all: Vec<Written> = entries.filter_map(Result::ok).filter_map(|entry| read(&entry.path())).collect();
    all.sort_by(|a, b| (a.time, &a.path).cmp(&(b.time, &b.path)));
    all
}

/// The report at `path`, as `Report::text` wrote it.
fn read(path: &Path) -> Option<Written> {
    if path.extension()? != "txt" {
        return None;
    }
    let text = fs::read_to_string(path).ok()?;
    let (head, _) = text.rsplit_once("\n\nbacktrace:\n")?;
    let (fields, message) = head.split_once("\n\n")?;
    let mut lines = fields.lines();
    let (program, build) = lines.next()?.strip_suffix(" build) panicked")?.split_once(" (")?;
    let fields: Vec<(&str, &str)> = lines.filter_map(|line| line.split_once(": ")).collect();
    let field = |name: &str| fields.iter().find(|(n, _)| *n == name).map(|(_, value)| value.to_string());
    let modified = path.metadata().ok()?.modified().ok()?;
    Some(Written {
        path: path.to_path_buf(),
        program: program.to_string(),
        debug: build == "debug",
        pid: field("process")?.parse().ok()?,
        time: modified.duration_since(std::time::UNIX_EPOCH).ok()?.as_secs(),
        message: message.to_string(),
        location: field("at").unwrap_or_default(),
    })
}

/// Removes all but the newest `kept` reports in `dir`.
fn prune(dir: &Path, kept: usize) {
    let Ok(entries) = fs::read_dir(dir) else { return };
    let mut reports: Vec<(std::time::SystemTime, PathBuf)> = entries
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .filter(|path| path.extension().is_some_and(|e| e == "txt"))
        .filter_map(|path| Some((path.metadata().ok()?.modified().ok()?, path)))
        .collect();
    reports.sort();
    for (_, path) in reports.iter().rev().skip(kept) {
        let _ = fs::remove_file(path);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reports_are_private_and_the_oldest_go() {
        use std::os::unix::fs::PermissionsExt;
        let dir = std::env::temp_dir().join(format!("insulr-crash-test-{}", std::process::id()));
        let report = Report {
            program: "insulrd",
            thread: "main",
            location: "src/main.rs:1:1".into(),
            message: "it broke",
            backtrace: "0: main".into(),
        };
        let first = report.write(&dir).unwrap();
        let text = fs::read_to_string(&first).unwrap();
        assert!(text.starts_with("insulrd ("), "{text}");
        assert!(text.contains("\nat: src/main.rs:1:1\n\nit broke\n\nbacktrace:\n0: main"), "{text}");
        assert_eq!(first.metadata().unwrap().permissions().mode() & 0o777, 0o600);
        assert_eq!(dir.metadata().unwrap().permissions().mode() & 0o777, 0o700);

        let more: Vec<PathBuf> = (0..3).map(|_| report.write(&dir).unwrap()).collect();
        // All four were written within a moment: the first is made older.
        let old = std::time::SystemTime::now() - std::time::Duration::from_secs(60);
        fs::File::options().write(true).open(&first).unwrap().set_modified(old).unwrap();
        prune(&dir, 3);
        assert!(!first.exists());
        assert!(more.iter().all(|path| path.exists()));

        for path in &more {
            fs::remove_file(path).unwrap();
        }
        fs::remove_dir(&dir).unwrap();
    }

    #[test]
    fn reports_read_back() {
        let dir = std::env::temp_dir().join(format!("insulr-crash-read-test-{}", std::process::id()));
        let report = Report {
            program: "insulrd",
            thread: "tokio-rt-worker",
            location: "crates/insulrd/src/api.rs:12:5".into(),
            message: "first line\n\nbacktrace:\nfrom the message",
            backtrace: "0: main\n             at src/main.rs:1:1".into(),
        };
        let path = report.write(&dir).unwrap();
        fs::write(dir.join("told"), "not a report").unwrap();
        fs::write(dir.join("other.txt"), "not one either").unwrap();
        let written = written_in(&dir);
        assert_eq!(written.len(), 1, "{written:?}");
        let read = &written[0];
        assert_eq!(read.path, path);
        assert_eq!(read.program, "insulrd");
        assert_eq!(read.debug, cfg!(debug_assertions));
        assert_eq!(read.pid, std::process::id());
        assert_eq!(read.location, "crates/insulrd/src/api.rs:12:5");
        assert_eq!(read.message, "first line\n\nbacktrace:\nfrom the message");

        for name in ["told", "other.txt"] {
            fs::remove_file(dir.join(name)).unwrap();
        }
        fs::remove_file(&path).unwrap();
        fs::remove_dir(&dir).unwrap();
    }
}
