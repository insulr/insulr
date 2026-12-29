//! The programs kept running for application panes, each by the process
//! that holds its windows while no Insulr shows them: a keeper (see the
//! `insulr-keeper` crate). Each keeper writes a record of itself in
//! [`dir`] as it starts and takes it away as it ends, so the records are
//! the list of keepers, which the app reads to show their windows again
//! and insulrd to list and close them.

use std::io::Write;
use std::os::unix::fs::DirBuilderExt;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};

use crate::{paths, signals, whole};

/// One of them.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Info {
    pub id: String,
    /// The process that holds its windows.
    pub pid: i32,
    /// What it runs.
    #[serde(default)]
    pub argv: Vec<String>,
    /// What the Insulr that started it wrote down to make its pane again.
    #[serde(default)]
    pub meta: String,
    /// Where a viewer connects to show its windows, or to close it.
    #[serde(default)]
    pub socket: PathBuf,
    /// Its Wayland socket's name in `XDG_RUNTIME_DIR`, which its programs
    /// have as `WAYLAND_DISPLAY`.
    #[serde(default)]
    pub wayland: String,
    /// The version of the messages it speaks to a viewer, which only a
    /// viewer that speaks the same can show. Closing it is the same in
    /// every version (see [`close`]).
    #[serde(default)]
    pub protocol: u32,
}

/// Where the records and the keepers' sockets are.
pub fn dir() -> PathBuf {
    paths::runtime_dir().join("apps")
}

/// Where keeper `id`'s record is.
pub fn record(id: &str) -> PathBuf {
    dir().join(format!("{id}.json"))
}

/// Where keeper `id` listens for a viewer.
pub fn socket(id: &str) -> PathBuf {
    dir().join(format!("{id}.sock"))
}

/// The Wayland socket's name keeper `id` listens on, which doesn't
/// depend on the process that started it.
pub fn wayland_name(id: &str) -> String {
    format!("insulr-wayland-{id}")
}

/// Makes [`dir`], which only this user can enter.
pub fn make_dir() -> Result<PathBuf> {
    paths::private_runtime_dir()?;
    let dir = dir();
    std::fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(&dir)
        .with_context(|| format!("making {}", dir.display()))?;
    Ok(dir)
}

/// Writes `info` as its record, whole or not at all.
pub fn write(info: &Info) -> Result<()> {
    if info.id.is_empty() || info.id.contains('/') || info.id.starts_with('.') {
        bail!("{:?} can't name a record", info.id);
    }
    make_dir()?;
    let path = record(&info.id);
    whole::write_private(&path, &serde_json::to_vec_pretty(info)?)
        .with_context(|| format!("writing {}", path.display()))
}

/// Takes keeper `id`'s record away, and its socket.
pub fn remove(id: &str) {
    let _ = std::fs::remove_file(record(id));
    let _ = std::fs::remove_file(socket(id));
}

/// The keepers running, oldest first. A record whose keeper has gone
/// without taking it away goes now.
pub fn list() -> Vec<Info> {
    list_in(&dir())
}

fn list_in(dir: &Path) -> Vec<Info> {
    let Ok(entries) = std::fs::read_dir(dir) else { return Vec::new() };
    let mut found: Vec<(std::time::SystemTime, Info)> = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path();
        if path.extension().is_none_or(|e| e != "json") {
            continue;
        }
        let Some(info) = std::fs::read(&path).ok().and_then(|bytes| serde_json::from_slice::<Info>(&bytes).ok()) else {
            continue;
        };
        if !signals::runs(info.pid) {
            let _ = std::fs::remove_file(&path);
            let _ = std::fs::remove_file(&info.socket);
            continue;
        }
        let made = entry.metadata().and_then(|m| m.modified()).unwrap_or(std::time::UNIX_EPOCH);
        found.push((made, info));
    }
    found.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.id.cmp(&b.1.id)));
    found.into_iter().map(|(_, info)| info).collect()
}

/// Keeper `id`, if it runs.
pub fn get(id: &str) -> Option<Info> {
    list().into_iter().find(|info| info.id == id)
}

/// The most of what a compositor's programs write that's kept: past it,
/// the older half goes.
pub const OUTPUT_MOST: u64 = 1 << 20;

/// Where what the programs of compositor `id` write to their standard
/// output and error is kept, the last [`OUTPUT_MOST`] bytes of it. A
/// keeper's compositor has the keeper's id; one in the app has an id of
/// its own.
pub fn output(id: &str) -> PathBuf {
    paths::runtime_dir().join("output").join(format!("{id}.log"))
}

/// Makes the directory [`output`] files are in, which only this user can
/// enter.
pub fn make_output_dir() -> Result<PathBuf> {
    paths::private_runtime_dir()?;
    let dir = paths::runtime_dir().join("output");
    std::fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(&dir)
        .with_context(|| format!("making {}", dir.display()))?;
    Ok(dir)
}

/// The last `most` bytes of the output at `path`, from the start of a
/// line; empty when there's none.
pub fn read_output(path: &Path, most: u64) -> String {
    use std::io::{Read, Seek, SeekFrom};
    let Ok(mut file) = std::fs::File::open(path) else { return String::new() };
    let len = file.metadata().map(|m| m.len()).unwrap_or(0);
    let from = len.saturating_sub(most);
    if file.seek(SeekFrom::Start(from)).is_err() {
        return String::new();
    }
    let mut bytes = Vec::new();
    let _ = file.take(most).read_to_end(&mut bytes);
    let start = match from {
        0 => 0,
        // In a longer line, from the start of a character.
        _ => bytes
            .iter()
            .position(|b| *b == b'\n')
            .map_or_else(|| bytes.iter().take(3).take_while(|b| **b & 0xc0 == 0x80).count(), |at| at + 1),
    };
    String::from_utf8_lossy(&bytes[start..]).into_owned()
}

/// The last `most` bytes of `text`, from the start of a line.
pub fn tail(text: &str, most: u64) -> &str {
    let most = usize::try_from(most).unwrap_or(usize::MAX);
    if text.len() <= most {
        return text;
    }
    let mut from = text.len() - most;
    match text.as_bytes()[from..].iter().position(|b| *b == b'\n') {
        Some(at) => from += at + 1,
        None => {
            while !text.is_char_boundary(from) {
                from += 1;
            }
        }
    }
    &text[from..]
}

/// What a viewer sends a keeper to have it close, framed as every message
/// to a keeper is: its length and its number of descriptors, as two
/// little-endian `u32`s, then the message.
pub const CLOSE: &[u8] = b"\"Close\"";

/// Has keeper `info` stop its programs and end, as closing its pane would.
pub fn close(info: &Info) -> Result<()> {
    let mut stream = std::os::unix::net::UnixStream::connect(&info.socket)
        .with_context(|| format!("reaching the keeper of {}", info.id))?;
    let mut frame = Vec::with_capacity(8 + CLOSE.len());
    frame.extend_from_slice(&(CLOSE.len() as u32).to_le_bytes());
    frame.extend_from_slice(&0u32.to_le_bytes());
    frame.extend_from_slice(CLOSE);
    stream.write_all(&frame).with_context(|| format!("telling the keeper of {} to close", info.id))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    // Records are listed oldest first, and one whose process has gone is
    // taken away.
    #[test]
    fn records_of_keepers_that_went_are_taken_away() {
        let dir = std::env::temp_dir().join(format!("insulr-apps-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let ours = Info { id: "a".into(), pid: std::process::id() as i32, ..Info::default() };
        // No process has this one.
        let gone = Info { id: "b".into(), pid: i32::MAX, ..Info::default() };
        for info in [&ours, &gone] {
            std::fs::write(dir.join(format!("{}.json", info.id)), serde_json::to_vec(info).unwrap()).unwrap();
        }
        std::fs::write(dir.join("c.json.part"), b"{").unwrap();
        assert_eq!(list_in(&dir), vec![ours]);
        assert!(!dir.join("b.json").exists());
        for name in ["a.json", "c.json.part"] {
            std::fs::remove_file(dir.join(name)).unwrap();
        }
        std::fs::remove_dir(&dir).unwrap();
    }

    // The end of the output is read from the start of a line.
    #[test]
    fn output_is_read_from_a_line() {
        let path = std::env::temp_dir().join(format!("insulr-output-test-{}.log", std::process::id()));
        std::fs::write(&path, "first line\nsecond line\nthird\n").unwrap();
        assert_eq!(read_output(&path, 1 << 20), "first line\nsecond line\nthird\n");
        assert_eq!(read_output(&path, 15), "third\n");
        assert_eq!(read_output(&path.with_extension("none"), 100), "");
        // One line that's longer is read from the start of a character.
        std::fs::write(&path, "é😀é").unwrap();
        for (most, read) in [(8, "é😀é"), (7, "😀é"), (6, "😀é"), (5, "é"), (3, "é"), (2, "é"), (1, "")] {
            assert_eq!(read_output(&path, most), read, "{most}");
        }
        std::fs::remove_file(&path).unwrap();
        assert_eq!(tail("first line\nsecond line\nthird\n", 15), "third\n");
        assert_eq!(tail("short", 15), "short");
        assert_eq!(tail("ééé", 3), "é");
    }
}
