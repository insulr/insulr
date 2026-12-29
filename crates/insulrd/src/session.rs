//! Secrets for one terminal session: a file of `export` lines the session's
//! shell sources and deletes, and optionally a `.env` file.

use std::ffi::OsStr;
use std::fs;
use std::io::{ErrorKind, Read, Write};
use std::os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt};
use std::path::{Component, Path, PathBuf};

use anyhow::{Context, Result, bail};
use insulr_core::{Workspace, paths};
use rustix::process::geteuid;

use crate::tracked;

/// Checks the session id (it names a file) and the variable names.
pub fn check(id: &str, vars: &[(String, String)]) -> Result<(), String> {
    if id.is_empty() || !id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-') {
        return Err("invalid session id".into());
    }
    for (name, _) in vars {
        let ok = name.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_')
            && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_');
        if !ok {
            return Err(format!("{name:?} isn't a valid environment variable name"));
        }
    }
    Ok(())
}

pub fn script(vars: &[(String, String)]) -> String {
    vars.iter().map(|(name, value)| format!("export {name}='{}'\n", value.replace('\'', r"'\''"))).collect()
}

/// The most links followed to a .env file, as many as Linux follows.
const MOST_LINKS: usize = 40;

/// Writes a terminal session's secrets where the session's shell finds
/// them: `$XDG_RUNTIME_DIR/insulr/sessions`.
pub fn stage(workspace: &Workspace, id: &str, vars: &[(String, String)], dotenv: Option<&str>) -> Result<()> {
    check(id, vars).map_err(anyhow::Error::msg)?;
    let dir = paths::sessions_dir();
    fs::create_dir_all(&dir)?;
    fs::set_permissions(&dir, fs::Permissions::from_mode(0o700))?;
    // First, so that one that's refused leaves nothing for a session that
    // doesn't start.
    if let Some(path) = dotenv {
        let home = PathBuf::from(std::env::var_os("HOME").unwrap_or_default());
        let (base, path) = match path.strip_prefix("~/") {
            Some(rest) => (home, rest),
            None => (workspace.directory.clone().unwrap_or(home), path),
        };
        let whole = base.join(path);
        if whole.components().any(|c| c.as_os_str() == OsStr::new("..")) {
            bail!("{} contains ..", whole.display());
        }
        write_dotenv(&base, Path::new(path), id, vars).context("writing the .env file")?;
    }
    write_private(&dir.join(format!("{id}.env")), &script(vars))
}

/// Writes a file that only you can read, which isn't there yet: neither one
/// that others can read nor a link is written to.
fn write_private(path: &Path, content: &str) -> Result<()> {
    let write = || {
        let mut file = fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(path)?;
        file.write_all(content.as_bytes())?;
        file.sync_all()
    };
    write().with_context(|| format!("writing {}", path.display()))
}

/// Puts `vars` in the .env file at `path` in `base`, or the one it's a link
/// to. A new file that only you can read takes its place, rather than the
/// file being written to: whoever could read it may have it open. `id` is
/// what the new one is called meanwhile, after the file's own name, so that
/// what keeps that out of a repository keeps this out too.
fn write_dotenv(base: &Path, path: &Path, id: &str, vars: &[(String, String)]) -> Result<()> {
    let you = geteuid().as_raw();
    let path = followed(base, path, you)?;
    let content = merge_dotenv(&read_yours(&path, you)?, vars);
    let mut new = path.clone().into_os_string();
    new.push(format!(".{id}"));
    let new = PathBuf::from(new);
    let replace = || fs::rename(&new, &path).with_context(|| format!("replacing {}", path.display()));
    write_private(&new, &content).and_then(|()| replace()).inspect_err(|_| {
        let _ = fs::remove_file(&new);
    })
}

/// Where `path` in `base` leads when it's a link, or goes through one, as to
/// a .env file that several checkouts share: one that `you` or root made.
/// Someone else's would have them choose which of your files is written, and
/// so would one that came with a repository. On the way to `base`, which you
/// chose, only the latter is refused.
fn followed(base: &Path, path: &Path, you: u32) -> Result<PathBuf> {
    let parts = |path: &Path| path.components().rev().map(|c| c.as_os_str().to_os_string()).collect::<Vec<_>>();
    // How much is left once it's at `base`.
    let inside = path.components().filter(|c| matches!(c, Component::Normal(_))).count();
    let path = base.join(path);
    let mut rest = parts(&std::path::absolute(&path)?);
    let mut entered = false;
    // Has no links in it.
    let mut at = PathBuf::new();
    let mut links = 0;
    while let Some(part) = rest.pop() {
        entered |= rest.len() < inside;
        if part == "." {
            continue;
        }
        if part == ".." {
            at.pop();
            continue;
        }
        let next = at.join(&part);
        let meta = match fs::symlink_metadata(&next) {
            Ok(meta) if meta.is_symlink() => meta,
            // What's wrong with it is said when it's read.
            _ => {
                at = next;
                continue;
            }
        };
        links += 1;
        if links > MOST_LINKS {
            bail!("{} is one of too many links", path.display());
        }
        if entered && meta.uid() != you && meta.uid() != 0 {
            bail!("{} is a link that someone else made", next.display());
        }
        let tracked = tracked::is_link(&at, &part);
        if tracked.with_context(|| format!("looking whether git tracks the link {}", next.display()))? {
            bail!("{} is a link that git tracks, so give the path it leads to instead", next.display());
        }
        let to = fs::read_link(&next).with_context(|| format!("reading the link {}", next.display()))?;
        rest.extend(parts(&to));
    }
    Ok(at)
}

/// What the file at `path` has, or nothing when there's none. Fails when
/// it isn't a file that `you` own and can write to.
fn read_yours(path: &Path, you: u32) -> Result<String> {
    // Opening a pipe would wait for its other end.
    let flags = libc::O_NOFOLLOW | libc::O_NONBLOCK;
    let mut file = match fs::OpenOptions::new().read(true).custom_flags(flags).open(path) {
        Ok(file) => file,
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(String::new()),
        Err(e) => return Err(e).with_context(|| format!("reading {}", path.display())),
    };
    let meta = file.metadata()?;
    if !meta.is_file() {
        bail!("{} isn't a file", path.display());
    }
    if meta.uid() != you {
        bail!("{} is someone else's", path.display());
    }
    if meta.mode() & 0o200 == 0 {
        bail!("{} is read-only", path.display());
    }
    let mut content = String::new();
    file.read_to_string(&mut content).with_context(|| format!("reading {}", path.display()))?;
    Ok(content)
}

/// Replaces the variables' lines in an existing .env file, keeping the rest.
pub fn merge_dotenv(existing: &str, vars: &[(String, String)]) -> String {
    let quote = |v: &str| format!("\"{}\"", v.replace('\\', r"\\").replace('"', "\\\"").replace('\n', r"\n"));
    let mut out = Vec::new();
    let mut done = Vec::new();
    for line in existing.lines() {
        let key = line.trim_start().trim_start_matches("export ").split('=').next().unwrap_or("").trim();
        match vars.iter().find(|(name, _)| name == key) {
            Some((name, value)) => {
                out.push(format!("{name}={}", quote(value)));
                done.push(name.clone());
            }
            None => out.push(line.to_string()),
        }
    }
    for (name, value) in vars.iter().filter(|(n, _)| !done.contains(n)) {
        out.push(format!("{name}={}", quote(value)));
    }
    out.join("\n") + "\n"
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn merges_dotenv() {
        let vars = vec![("TOKEN".to_string(), "a\"b".to_string()), ("NEW".to_string(), "x".to_string())];
        let merged = merge_dotenv("# comment\nTOKEN=old\nOTHER=1\n", &vars);
        assert_eq!(merged, "# comment\nTOKEN=\"a\\\"b\"\nOTHER=1\nNEW=\"x\"\n");
    }

    fn vars() -> Vec<(String, String)> {
        vec![("TOKEN".into(), "new".into())]
    }

    /// An empty directory for the test called `name`.
    fn dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("insulrd-dotenv-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir(&dir).unwrap();
        dir
    }

    fn mode(path: &Path) -> u32 {
        fs::symlink_metadata(path).unwrap().mode() & 0o777
    }

    #[test]
    fn a_dotenv_others_could_read_is_yours_alone_once_written() {
        let dir = dir("mode");
        let path = dir.join(".env");
        write_dotenv(&dir, &path, "s1", &vars()).unwrap();
        assert_eq!((fs::read_to_string(&path).unwrap().as_str(), mode(&path)), ("TOKEN=\"new\"\n", 0o600));

        fs::write(&path, "# mine\nTOKEN=old\nOTHER=1\n").unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o644)).unwrap();
        let mut open = fs::File::open(&path).unwrap();
        write_dotenv(&dir, &path, "s2", &vars()).unwrap();
        assert_eq!(fs::read_to_string(&path).unwrap(), "# mine\nTOKEN=\"new\"\nOTHER=1\n");
        assert_eq!(mode(&path), 0o600);
        // Nor does whoever had it open see the new one.
        let mut seen = String::new();
        open.read_to_string(&mut seen).unwrap();
        assert_eq!(seen, "# mine\nTOKEN=old\nOTHER=1\n");
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 1);
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_dotenv_that_is_a_link_of_yours_stays_one() {
        use std::os::unix::fs::symlink;
        let dir = dir("link");
        let (checkout, shared) = (dir.join("checkout"), dir.join("shared.env"));
        fs::create_dir(&checkout).unwrap();
        fs::write(&shared, "OTHER=1\n").unwrap();
        let (link, again) = (checkout.join(".env"), checkout.join(".env.local"));
        symlink("../shared.env", &link).unwrap();
        symlink(".env", &again).unwrap();
        write_dotenv(&dir, &again, "s1", &vars()).unwrap();
        assert!(fs::symlink_metadata(&link).unwrap().is_symlink());
        assert!(fs::symlink_metadata(&again).unwrap().is_symlink());
        assert_eq!(fs::read_to_string(&shared).unwrap(), "OTHER=1\nTOKEN=\"new\"\n");
        assert_eq!(mode(&shared), 0o600);

        // To a file that isn't there yet, too.
        fs::remove_file(&shared).unwrap();
        write_dotenv(&dir, &link, "s2", &vars()).unwrap();
        assert_eq!((fs::read_to_string(&shared).unwrap().as_str(), mode(&shared)), ("TOKEN=\"new\"\n", 0o600));

        // Someone else's isn't followed, nor is one on the way from the
        // workspace's directory: here it's you who's someone else.
        let through = dir.join("through");
        symlink("checkout", &through).unwrap();
        let other = checkout.join("other");
        fs::create_dir(&other).unwrap();
        symlink("../../through/new", other.join(".env")).unwrap();
        let someone = geteuid().as_raw() + 1;
        if !geteuid().is_root() {
            for (base, path) in [(&checkout, ".env"), (&dir, "through/new"), (&dir, "through/other/new")] {
                let refused = followed(base, Path::new(path), someone);
                assert!(refused.unwrap_err().to_string().contains("someone else made"), "{path}");
            }
            let refused = followed(&dir, &through.join("new"), someone);
            assert!(refused.unwrap_err().to_string().contains("someone else made"));
        }
        // The directory itself may be behind one.
        assert_eq!(followed(&through, Path::new("./other/new"), someone).unwrap(), other.join("new"));
        assert_eq!(followed(&through, Path::new("other/.env"), geteuid().as_raw()).unwrap(), checkout.join("new"));
        let round = dir.join("round");
        symlink("round", &round).unwrap();
        assert!(write_dotenv(&dir, &round, "s3", &vars()).unwrap_err().to_string().contains("too many links"));
        fs::remove_dir_all(&dir).unwrap();
    }

    // One that came with a repository leads where its author chose.
    #[test]
    fn a_dotenv_that_goes_through_a_link_git_tracks_is_refused() {
        use std::os::unix::fs::symlink;
        let dir = dir("tracked");
        let (repo, yours) = (dir.join("repo"), dir.join("yours"));
        fs::create_dir(&repo).unwrap();
        fs::create_dir(&yours).unwrap();
        if !tracked::tests::git(&repo, &["init", "-q"]) {
            return;
        }
        let file = yours.join(".env");
        fs::write(&file, "OTHER=1\n").unwrap();
        symlink(&file, repo.join(".env")).unwrap();
        symlink("../yours", repo.join("config")).unwrap();
        tracked::tests::git(&repo, &["add", "."]);
        symlink(".env", repo.join(".env.local")).unwrap();
        for path in [".env", "config/.env", ".env.local"] {
            let e = write_dotenv(&repo, Path::new(path), "s1", &vars()).unwrap_err().to_string();
            assert!(e.contains("a link that git tracks"), "{path}: {e}");
        }
        assert_eq!(fs::read_to_string(&file).unwrap(), "OTHER=1\n");

        // The same links, once they're yours.
        tracked::tests::git(&repo, &["rm", "-q", "--cached", ".env", "config"]);
        for path in [".env", "config/.env", ".env.local"] {
            write_dotenv(&repo, Path::new(path), "s1", &vars()).unwrap();
        }
        assert_eq!(fs::read_to_string(&file).unwrap(), "OTHER=1\nTOKEN=\"new\"\n");
        assert!(fs::symlink_metadata(repo.join(".env")).unwrap().is_symlink());
        fs::remove_dir_all(&dir).unwrap();
    }

    // Each is left as it was, with nothing beside it.
    #[test]
    fn a_dotenv_that_cant_be_yours_alone_is_refused() {
        let dir = dir("refused");
        let refused = |path: &Path, why: &str| {
            let e = format!("{:#}", write_dotenv(&dir, path, "s1", &vars()).unwrap_err());
            assert!(e.contains(why), "{e}");
            assert_eq!(fs::read_dir(&dir).unwrap().count(), 1);
        };
        let path = dir.join(".env");
        fs::create_dir(&path).unwrap();
        refused(&path, "isn't a file");
        fs::remove_dir(&path).unwrap();

        rustix::fs::mknodat(rustix::fs::CWD, &path, rustix::fs::FileType::Fifo, rustix::fs::Mode::RUSR, 0).unwrap();
        refused(&path, "isn't a file");
        fs::remove_file(&path).unwrap();

        // What isn't text can't be merged with, and is kept.
        fs::write(&path, b"A=\xff\n").unwrap();
        refused(&path, "reading");
        assert_eq!(fs::read(&path).unwrap(), b"A=\xff\n");

        fs::write(&path, "A=1\n").unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o444)).unwrap();
        refused(&path, "read-only");
        assert!(read_yours(&path, geteuid().as_raw() + 1).unwrap_err().to_string().contains("someone else's"));
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn staged_secrets_go_in_a_file_of_their_own() {
        use std::os::unix::fs::symlink;
        let dir = dir("staged");
        let (file, planted) = (dir.join("a.env"), dir.join("b.env"));
        write_private(&file, "export A='1'\n").unwrap();
        assert_eq!(mode(&file), 0o600);
        symlink(&file, &planted).unwrap();
        for there in [&file, &planted] {
            assert!(write_private(there, "export A='2'\n").is_err());
        }
        assert_eq!(fs::read_to_string(&file).unwrap(), "export A='1'\n");
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn quotes_for_the_shell() {
        assert_eq!(script(&[("A".into(), "it's".into())]), "export A='it'\\''s'\n");
        assert!(check("abc-1", &[("A_1".into(), String::new())]).is_ok());
        assert!(check("../x", &[]).is_err());
        assert!(check("x", &[("1A".into(), String::new())]).is_err());
    }
}
