//! Whether git tracks a link. One that came with a repository leads where
//! whoever wrote that chose, though git makes it as your own. The index is
//! read as git keeps it, not by running git, which a repository's
//! configuration can have run other programs.

use std::ffi::OsStr;
use std::fs;
use std::io::{ErrorKind, Read};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};

/// The mode a link has in an index.
const LINK: u32 = 0o120000;

/// Whether a repository that `dir` is in tracks `name` there as a link.
/// `dir` has no links in it itself. Fails when an index can't be read.
pub fn is_link(dir: &Path, name: &OsStr) -> Result<bool> {
    for top in dir.ancestors() {
        let Some(git_dir) = git_dir(top)? else { continue };
        let index = git_dir.join("index");
        let Some(content) = read(&index)? else { continue };
        let path = dir.strip_prefix(top)?.join(name);
        let found = [20, 32].into_iter().find_map(|hash| look(&content, hash, path.as_os_str().as_bytes()));
        let Some(found) = found.filter(|found| found.link || found.whole) else {
            bail!("{} is of a kind Insulr can't read", index.display());
        };
        if found.link {
            return Ok(true);
        }
    }
    Ok(false)
}

/// Where the repository whose files start at `top` is kept, if one is: for
/// a worktree or a submodule, `.git` is a file that says.
fn git_dir(top: &Path) -> Result<Option<PathBuf>> {
    let dot_git = top.join(".git");
    if dot_git.is_dir() {
        return Ok(Some(dot_git));
    }
    if !dot_git.is_file() {
        return Ok(None);
    }
    let said = read(&dot_git)?.unwrap_or_default();
    Ok(said.strip_prefix(b"gitdir:").map(|dir| top.join(OsStr::from_bytes(dir.trim_ascii()))))
}

/// What the file at `path` has, if there's one.
fn read(path: &Path) -> Result<Option<Vec<u8>>> {
    let reading = || format!("reading {}", path.display());
    // Opening a pipe would wait for its other end.
    let mut file = match fs::OpenOptions::new().read(true).custom_flags(libc::O_NONBLOCK).open(path) {
        Ok(file) => file,
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e).with_context(reading),
    };
    if !file.metadata().with_context(reading)?.is_file() {
        bail!("{} isn't a file", path.display());
    }
    let mut content = Vec::new();
    file.read_to_end(&mut content).with_context(reading)?;
    Ok(Some(content))
}

/// What an index says of a path.
struct Found {
    /// It's tracked, as a link.
    link: bool,
    /// The index has every path: a split one has the rest in another file.
    whole: bool,
}

/// Looks for `path` in `index`, whose hashes have `hash` bytes: 20 for
/// SHA-1 and 32 for SHA-256, which nothing in it says. `None` when it isn't
/// an index with those (see git's gitformat-index).
fn look(index: &[u8], hash: usize, path: &[u8]) -> Option<Found> {
    let mut rest = &index[..index.len().checked_sub(hash)?];
    if take(&mut rest, 4)? != b"DIRC" {
        return None;
    }
    let version = number(&mut rest)?;
    if !(2..=4).contains(&version) {
        return None;
    }
    let mut found = Found { link: false, whole: true };
    let mut name = Vec::new();
    for _ in 0..number(&mut rest)? {
        // Times, device and inode, then the mode, owner, size and hash.
        take(&mut rest, 24)?;
        let mode = number(&mut rest)?;
        take(&mut rest, 12 + hash)?;
        let flags = u16::from_be_bytes(take(&mut rest, 2)?.try_into().ok()?);
        let more = if flags & 0x4000 != 0 { take(&mut rest, 2)?.len() } else { 0 };
        // Version 4 says how much of the name before to leave off, and what
        // to add to it.
        match version {
            4 => name.truncate(name.len().checked_sub(offset(&mut rest)?)?),
            _ => name.clear(),
        }
        let added = rest.iter().position(|b| *b == 0)?;
        name.extend_from_slice(take(&mut rest, added)?);
        if usize::from(flags & 0xfff) != name.len().min(0xfff) {
            return None;
        }
        let ends = if version == 4 { 1 } else { 8 - (42 + hash + more + added) % 8 };
        if take(&mut rest, ends)?.iter().any(|b| *b != 0) {
            return None;
        }
        found.link |= mode == LINK && name == path;
    }
    while !rest.is_empty() {
        let kind = take(&mut rest, 4)?;
        let size = number(&mut rest)?;
        take(&mut rest, size as usize)?;
        // Those in capitals can be passed over. A sparse index's only says
        // that directories with nothing checked out have one entry each.
        found.whole &= kind[0].is_ascii_uppercase() || kind == b"sdir";
    }
    Some(found)
}

fn take<'a>(rest: &mut &'a [u8], n: usize) -> Option<&'a [u8]> {
    let (taken, after) = rest.split_at_checked(n)?;
    *rest = after;
    Some(taken)
}

fn number(rest: &mut &[u8]) -> Option<u32> {
    Some(u32::from_be_bytes(take(rest, 4)?.try_into().ok()?))
}

/// A number as git's packs have offsets: seven bits to a byte, the most
/// significant first, with one added for each byte that follows.
fn offset(rest: &mut &[u8]) -> Option<usize> {
    let mut byte = take(rest, 1)?[0];
    let mut n = usize::from(byte & 0x7f);
    while byte & 0x80 != 0 {
        byte = take(rest, 1)?[0];
        n = n.checked_add(1)?.checked_mul(0x80)? + usize::from(byte & 0x7f);
    }
    Some(n)
}

#[cfg(test)]
pub mod tests {
    use std::os::unix::fs::symlink;
    use std::process::Command;

    use super::*;

    /// Runs git in `dir` with none of your configuration, or returns
    /// `false` when it isn't installed.
    pub fn git(dir: &Path, args: &[&str]) -> bool {
        let mut git = Command::new("git");
        for (name, _) in std::env::vars_os().filter(|(name, _)| name.as_bytes().starts_with(b"GIT_")) {
            git.env_remove(name);
        }
        git.env("GIT_CONFIG_GLOBAL", "/dev/null").env("GIT_CONFIG_NOSYSTEM", "1").current_dir(dir);
        // Yours may ignore .env files.
        git.args(["-c", "core.excludesFile=/dev/null", "-c", "user.name=t", "-c", "user.email=t@localhost"]).args(args);
        match git.output() {
            Ok(out) => {
                assert!(out.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&out.stderr));
                true
            }
            Err(e) if e.kind() == ErrorKind::NotFound => false,
            Err(e) => panic!("{e}"),
        }
    }

    fn dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("insulrd-tracked-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir(&dir).unwrap();
        dir.canonicalize().unwrap()
    }

    /// Adds files and links to the repository at `top`, and then links it
    /// doesn't track: `.env` and `app/.env` are tracked, `mine` isn't.
    fn fill(top: &Path) {
        fs::create_dir_all(top.join("app/deep")).unwrap();
        for file in ["a", "app/.env.example", "app/deep/file", "app/envs", "z"] {
            fs::write(top.join(file), file).unwrap();
        }
        symlink("/elsewhere", top.join(".env")).unwrap();
        symlink("../a", top.join("app/.env")).unwrap();
        assert!(git(top, &["add", "."]));
        symlink("a", top.join("mine")).unwrap();
        symlink("a", top.join("app/deep/mine")).unwrap();
    }

    fn tells_them_apart(top: &Path) {
        let link = |dir: &str, name: &str| is_link(&top.join(dir), OsStr::new(name)).unwrap();
        assert!(link("", ".env") && link("app", ".env"));
        assert!(!link("", "mine") && !link("app/deep", "mine"));
        // Tracked, but not as links.
        assert!(!link("", "a") && !link("app", ".env.example"));
    }

    #[test]
    fn links_a_repository_tracks_are_told_from_yours() {
        let dir = dir("kinds");
        for (kind, init, index) in [
            ("sha1", "--object-format=sha1", "2"),
            ("compressed", "--object-format=sha1", "4"),
            ("sha256", "--object-format=sha256", "2"),
            ("both", "--object-format=sha256", "4"),
        ] {
            let top = dir.join(kind);
            fs::create_dir(&top).unwrap();
            if !git(&top, &["init", "-q", init]) {
                return;
            }
            assert!(!is_link(&top, OsStr::new(".env")).unwrap(), "nothing is tracked yet");
            fill(&top);
            git(&top, &["update-index", "--index-version", index]);
            assert_eq!(fs::read(top.join(".git/index")).unwrap()[7], index.as_bytes()[0] - b'0');
            tells_them_apart(&top);
            // Version 3, for the flags that a file to be added later has.
            if index == "2" {
                fs::write(top.join("later"), "").unwrap();
                git(&top, &["add", "-N", "later"]);
                assert_eq!(fs::read(top.join(".git/index")).unwrap()[7], 3);
                tells_them_apart(&top);
            }
        }
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_worktrees_own_index_is_read() {
        let dir = dir("worktree");
        let (top, tree) = (dir.join("repo"), dir.join("tree"));
        fs::create_dir(&top).unwrap();
        if !git(&top, &["init", "-q"]) {
            return;
        }
        fill(&top);
        git(&top, &["commit", "-qm", "one"]);
        git(&top, &["worktree", "add", "-q", tree.to_str().unwrap()]);
        assert!(tree.join(".git").is_file());
        assert!(is_link(&tree, OsStr::new(".env")).unwrap());
        symlink("a", tree.join("mine")).unwrap();
        assert!(!is_link(&tree, OsStr::new("mine")).unwrap());
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn an_index_that_cant_be_read_is_an_error() {
        let dir = dir("unread");
        assert!(!is_link(&dir, OsStr::new(".env")).unwrap(), "in no repository");
        fs::create_dir(dir.join(".git")).unwrap();
        assert!(!is_link(&dir, OsStr::new(".env")).unwrap(), "with no index");
        fs::write(dir.join(".git/index"), "DIRC, or so it says, and then something else").unwrap();
        assert!(is_link(&dir, OsStr::new(".env")).is_err());
        fs::remove_file(dir.join(".git/index")).unwrap();
        fs::remove_dir(dir.join(".git")).unwrap();
        // A split one has only what changed since the other was written.
        if git(&dir, &["init", "-q"]) {
            fill(&dir);
            git(&dir, &["update-index", "--split-index"]);
            assert!(is_link(&dir, OsStr::new("mine")).is_err());
        }
        fs::remove_dir_all(&dir).unwrap();
    }
}
