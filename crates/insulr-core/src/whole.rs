//! Files written whole: beside their place first, and then moved there, so
//! that whatever stops the writer leaves the file it was, or the new one.

use std::ffi::OsStr;
use std::fs;
use std::io::{ErrorKind, Result, Write};
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

/// Writes `contents` to `path`, which only you can read from then on
/// whoever could before, in directories only you can open where there are
/// none yet. A link there is replaced, not followed.
pub fn write_private(path: &Path, contents: &[u8]) -> Result<()> {
    if let Some(dir) = path.parent() {
        fs::DirBuilder::new().recursive(true).mode(0o700).create(dir)?;
    }
    replace(path, Some(0o600), contents)
}

/// Puts a file with `contents` at `file`, of `mode`, or without one of the
/// mode any new file has.
pub(crate) fn replace(file: &Path, mode: Option<u32>, contents: &[u8]) -> Result<()> {
    let (beside, mut out) = beside(file, mode.unwrap_or(0o666))?;
    let written = (|| {
        // The umask may have taken some of it away.
        if let Some(mode) = mode {
            out.set_permissions(fs::Permissions::from_mode(mode))?;
        }
        out.write_all(contents)?;
        out.sync_all()?;
        fs::rename(&beside, file)
    })();
    if let Err(e) = written {
        let _ = fs::remove_file(&beside);
        return Err(e);
    }
    // The rename reaches the disk with the directory.
    let dir = file.parent().filter(|dir| !dir.as_os_str().is_empty()).unwrap_or(Path::new("."));
    if let Ok(dir) = fs::File::open(dir) {
        let _ = dir.sync_all();
    }
    Ok(())
}

/// A new file beside `file` to write it in first: one no other writer has,
/// here or on another machine sharing the directory.
fn beside(file: &Path, mode: u32) -> Result<(PathBuf, fs::File)> {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let name = file.file_name().unwrap_or(OsStr::new("")).to_string_lossy();
    loop {
        let n = NEXT.fetch_add(1, Ordering::Relaxed);
        let beside = file.with_file_name(format!(".{name}.{}-{n}.new", std::process::id()));
        match fs::OpenOptions::new().write(true).create_new(true).mode(mode).open(&beside) {
            Ok(out) => return Ok((beside, out)),
            Err(e) if e.kind() == ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_private_file_is_replaced_whole_and_closed_to_others() {
        let dir = std::env::temp_dir().join(format!("insulr-whole-test-{}", std::process::id()));
        let (inner, path) = (dir.join("inner"), dir.join("inner/list.json"));
        let mode = |path: &Path| fs::metadata(path).unwrap().permissions().mode() & 0o777;
        write_private(&path, b"first").unwrap();
        assert_eq!((mode(&inner), mode(&path)), (0o700, 0o600));
        // One that others could read, and have open.
        fs::set_permissions(&path, fs::Permissions::from_mode(0o644)).unwrap();
        let open = fs::File::open(&path).unwrap();
        write_private(&path, b"second").unwrap();
        assert_eq!((fs::read(&path).unwrap(), mode(&path)), (b"second".to_vec(), 0o600));
        assert_eq!(std::io::read_to_string(open).unwrap(), "first");
        // What a link there leads to is left as it was.
        let other = dir.join("other");
        fs::write(&other, "theirs").unwrap();
        fs::remove_file(&path).unwrap();
        std::os::unix::fs::symlink(&other, &path).unwrap();
        write_private(&path, b"third").unwrap();
        assert_eq!((fs::read(&path).unwrap(), fs::read(&other).unwrap()), (b"third".to_vec(), b"theirs".to_vec()));
        // Nothing is left beside it, when it couldn't be put there either.
        assert_eq!(fs::read_dir(&inner).unwrap().count(), 1);
        fs::remove_file(&path).unwrap();
        fs::create_dir(&path).unwrap();
        assert!(write_private(&path, b"fourth").is_err());
        assert_eq!(fs::read_dir(&inner).unwrap().count(), 1);
        fs::remove_dir(&path).unwrap();
        fs::remove_dir(&inner).unwrap();
        fs::remove_file(&other).unwrap();
        fs::remove_dir(&dir).unwrap();
    }
}
