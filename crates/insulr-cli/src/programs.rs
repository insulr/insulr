//! The programs `insulr host install` puts on another machine: this
//! machine's own, when that one has the same processor and they run there;
//! else static ones for its processor, which run whatever its C library,
//! as `make hosts` builds them here or a release publishes them.

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use anyhow::{Context, Result, anyhow, bail};
use minisign_verify::{PublicKey, Signature};
use sha2::{Digest, Sha256};

/// What a host needs of Insulr.
pub const PROGRAMS: [&str; 2] = ["insulr", "insulrd"];

/// Where a release's files are fetched from, by version and name, which
/// sends each on to the release's assets.
const RELEASES: &str = "https://insulr.dev/download";

/// The public half of the key that releases are signed with.
const KEY: &str = include_str!("../release.pub");

/// Programs to send from `dir`, and what they are, for the lines that say
/// so.
#[derive(Debug, PartialEq, Eq)]
pub struct Found {
    pub dir: PathBuf,
    pub what: String,
}

/// The Rust target that static programs for `machine`, as `uname -m` says
/// it, are built for, when Insulr has them.
pub fn target(machine: &str) -> Option<&'static str> {
    match machine {
        "x86_64" => Some("x86_64-unknown-linux-musl"),
        "aarch64" => Some("aarch64-unknown-linux-musl"),
        _ => None,
    }
}

/// Whether `dir` has both programs.
pub fn has_both(dir: &Path) -> bool {
    PROGRAMS.iter().all(|program| dir.join(program).is_file())
}

/// The static programs for `machine` here, given `here`, the directory
/// this insulr is in: installed in `../lib/insulr/hosts/MACHINE` from it,
/// or for a build in a checkout, in the cargo target directory beside it,
/// where `make hosts` builds them with the same profile.
pub fn built(here: &Path, machine: &str) -> Option<Found> {
    let target = target(machine)?;
    let mut dirs = vec![here.join("../lib/insulr/hosts").join(machine)];
    if let (Some(profile), Some(targets)) = (here.file_name(), here.parent()) {
        dirs.push(targets.join(target).join(profile));
    }
    let dir = dirs.into_iter().find(|dir| has_both(dir))?;
    let dir = dir.canonicalize().unwrap_or(dir);
    Some(Found { what: format!("the static programs for {machine} in {}", dir.display()), dir })
}

/// What to do here for a host whose processor is `machine` when there are
/// no programs for it.
pub fn how_to_build(machine: &str) -> String {
    match target(machine) {
        Some(target) => format!(
            "In Insulr's checkout, rustup target add {target}, then make hosts builds them, and insulr host install sends them"
        ),
        None => format!("Insulr has no programs for {machine}: build it there, or install its package there"),
    }
}

/// A release's static programs for `machine`, in `cache`
/// (`~/.cache/insulr/hosts`) under the version and processor: fetched from
/// insulr.dev unless they're there already, and checked against the
/// release's SHA256SUMS, which has to be signed with Insulr's key. Each
/// step is told to `say`.
pub fn fetched(version: &str, machine: &str, cache: &Path, say: &mut dyn FnMut(&str)) -> Result<Found> {
    if target(machine).is_none() {
        bail!("Insulr has no programs for {machine}");
    }
    let dir = cache.join(version).join(machine);
    let what = format!("Insulr {version}'s programs for {machine}");
    if has_both(&dir) {
        return Ok(Found { dir, what });
    }
    say(&format!("Fetching Insulr {version}'s programs for {machine} from insulr.dev"));
    fs::create_dir_all(&dir).with_context(|| format!("making {}", dir.display()))?;
    let sums = fetched_text(version, "SHA256SUMS", &dir)?;
    let signature = fetched_text(version, "SHA256SUMS.minisig", &dir)?;
    signed(KEY, version, &sums, &signature).context("the release's SHA256SUMS isn't used")?;
    for program in PROGRAMS {
        let file = asset(program, machine);
        let Some(wanted) = sum_of(&sums, &file) else { bail!("the release's SHA256SUMS doesn't list {file}") };
        let part = dir.join(format!("{program}.part"));
        fetch(&format!("{RELEASES}/{version}/{file}"), &part)?;
        if sha256(&part)? != wanted {
            let _ = fs::remove_file(&part);
            bail!("{file} from insulr.dev isn't what the release's SHA256SUMS says, so it isn't used");
        }
        fs::set_permissions(&part, fs::Permissions::from_mode(0o755))?;
        fs::rename(&part, dir.join(program))?;
    }
    Ok(Found { dir, what })
}

/// What the release's file `name` says, fetched by way of `dir`.
fn fetched_text(version: &str, name: &str, dir: &Path) -> Result<String> {
    let part = dir.join(format!("{name}.part"));
    fetch(&format!("{RELEASES}/{version}/{name}"), &part)?;
    let text = fs::read_to_string(&part).with_context(|| format!("reading the release's {name}"));
    let _ = fs::remove_file(&part);
    text
}

/// Checks that `signature` is that of `sums` by `key`, for `version`: an
/// older release's are signed as well, and its programs could be served in
/// place of this one's. The comment that names the version is part of what
/// is signed (see .github/workflows/release.yml).
fn signed(key: &str, version: &str, sums: &str, signature: &str) -> Result<()> {
    let key = PublicKey::decode(key).map_err(|e| anyhow!("reading Insulr's key: {e}"))?;
    let signature = Signature::decode(signature).map_err(|e| anyhow!("reading its signature: {e}"))?;
    key.verify(sums.as_bytes(), &signature, false).map_err(|_| anyhow!("Insulr's key didn't sign it"))?;
    let of = signature.trusted_comment();
    if of != format!("insulr {version}") {
        bail!("it's signed for {of}, and not for insulr {version}");
    }
    Ok(())
}

/// What a release calls `program` for `machine` among its assets.
pub fn asset(program: &str, machine: &str) -> String {
    format!("{program}-linux-{machine}")
}

/// The SHA-256 that `sums`, as `sha256sum` prints them, gives for `file`.
fn sum_of(sums: &str, file: &str) -> Option<String> {
    sums.lines().find_map(|line| {
        let (sum, name) = line.trim().split_once(char::is_whitespace)?;
        let name = name.trim_start();
        (name.strip_prefix('*').unwrap_or(name) == file).then(|| sum.to_ascii_lowercase())
    })
}

/// The SHA-256 of the file at `path`, in lower-case hex.
fn sha256(path: &Path) -> Result<String> {
    let bytes = fs::read(path).with_context(|| format!("reading {}", path.display()))?;
    Ok(Sha256::digest(&bytes).iter().map(|b| format!("{b:02x}")).collect())
}

/// Fetches `url` into `to` with curl, over https alone, or else with wget,
/// which has no option to keep to it when it's sent on. What comes is used
/// only once it's checked against the release's signature.
fn fetch(url: &str, to: &Path) -> Result<()> {
    let tries: [(&str, Vec<&str>); 2] =
        [("curl", vec!["-fsSL", "--proto", "=https", "--proto-redir", "=https", "-o"]), ("wget", vec!["-q", "-O"])];
    for (program, args) in tries {
        let ran = Command::new(program).args(args).arg(to).arg(url).stdin(Stdio::null()).output();
        match ran {
            Ok(out) if out.status.success() => return Ok(()),
            Ok(out) => {
                let _ = fs::remove_file(to);
                let said = String::from_utf8_lossy(&out.stderr);
                let said = said.trim();
                match said.is_empty() {
                    true => bail!("{program} couldn't fetch {url} ({})", out.status),
                    false => bail!("{program} couldn't fetch {url}: {said}"),
                }
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
            Err(e) => return Err(e).with_context(|| format!("running {program}")),
        }
    }
    bail!("fetching {url} needs curl or wget here")
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A key made for these tests, and what it signed as release 0.1.0.
    const TEST_KEY: &str = "untrusted comment: minisign public key 34156F759BFA9970\n\
         RWRwmfqbdW8VNMrBEzD/OhkMckCPkah0Z/SZMOSo5TrMO+KocD2z5e89\n";
    const SUMS: &str = "abc123  insulr-linux-aarch64\n";
    const SIGNATURE: &str = "untrusted comment: signature from minisign secret key\n\
         RURwmfqbdW8VNEeeeSYLxlCcuaEpsTLLdHOr0JuBanLZHl6KqJz798OGA8wXlu0xWYVGDu6WmxPEx6OZN8YjygBXSoSVz9qOYgA=\n\
         trusted comment: insulr 0.1.0\n\
         EECk3meebMvn2jNmnFI3QgGxr7AZx0EEtdsLWVQJxrxgYyAMaRBGz2wdHzt9r8L8Kx8xurn7JMt8N3PWaqBfDQ==\n";
    const OTHER_KEY: &str = "untrusted comment: minisign public key A5F4B132A6F80F0F\n\
         RWQPD/imMrH0pRmHG2/Vi0zfIT/jjZoOaxwjSsXLOb36sQxt8k/HG/Mf\n";

    #[test]
    fn static_programs_are_found_installed_or_in_the_target_directory() {
        let root = std::env::temp_dir().join(format!("insulr-programs-{}", std::process::id()));
        let installed = root.join("usr/lib/insulr/hosts/aarch64");
        let built = root.join("target/aarch64-unknown-linux-musl/debug");
        for dir in [&installed, &built, &root.join("usr/bin"), &root.join("target/debug")] {
            fs::create_dir_all(dir).unwrap();
        }
        assert_eq!(super::built(&root.join("usr/bin"), "aarch64"), None);
        for program in PROGRAMS {
            fs::write(installed.join(program), "").unwrap();
            fs::write(built.join(program), "").unwrap();
        }
        assert_eq!(super::built(&root.join("usr/bin"), "aarch64").unwrap().dir, installed.canonicalize().unwrap());
        assert_eq!(super::built(&root.join("target/debug"), "aarch64").unwrap().dir, built.canonicalize().unwrap());
        // Another profile's aren't this one's, and there are none for a
        // processor Insulr has no target for.
        assert_eq!(super::built(&root.join("target/release"), "aarch64"), None);
        assert_eq!(super::built(&root.join("usr/bin"), "riscv64"), None);
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn sums_are_read_as_sha256sum_prints_them() {
        let sums = "ABC123  insulr-linux-aarch64\n0f0f *insulrd-linux-aarch64\n\nbad\n";
        assert_eq!(sum_of(sums, "insulr-linux-aarch64").as_deref(), Some("abc123"));
        assert_eq!(sum_of(sums, "insulrd-linux-aarch64").as_deref(), Some("0f0f"));
        assert_eq!(sum_of(sums, "insulr-linux-x86_64"), None);
    }

    #[test]
    fn a_file_has_its_sha256() {
        let path = std::env::temp_dir().join(format!("insulr-sha-{}", std::process::id()));
        fs::write(&path, "abc").unwrap();
        assert_eq!(sha256(&path).unwrap(), "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad");
        fs::remove_file(&path).unwrap();
    }

    #[test]
    fn processors_without_programs_say_so() {
        assert!(how_to_build("aarch64").contains("rustup target add aarch64-unknown-linux-musl"));
        assert!(how_to_build("riscv64").starts_with("Insulr has no programs for riscv64"));
    }

    #[test]
    fn only_a_signature_by_the_key_for_the_version_will_do() {
        signed(TEST_KEY, "0.1.0", SUMS, SIGNATURE).unwrap();
        fn refused(key: &str, version: &str, sums: &str, signature: &str) -> String {
            format!("{:#}", signed(key, version, sums, signature).unwrap_err())
        }
        // An older release's sums, served for a newer one.
        assert_eq!(
            refused(TEST_KEY, "0.2.0", SUMS, SIGNATURE),
            "it's signed for insulr 0.1.0, and not for insulr 0.2.0"
        );
        let renamed = SIGNATURE.replace("insulr 0.1.0", "insulr 0.2.0");
        let unsigned = "Insulr's key didn't sign it";
        assert_eq!(refused(TEST_KEY, "0.2.0", SUMS, &renamed), unsigned);
        assert_eq!(refused(TEST_KEY, "0.1.0", &SUMS.replace("abc", "abd"), SIGNATURE), unsigned);
        assert_eq!(refused(OTHER_KEY, "0.1.0", SUMS, SIGNATURE), unsigned);
        assert!(refused(TEST_KEY, "0.1.0", SUMS, "<html>").starts_with("reading its signature: "));
    }

    #[test]
    fn insulrs_key_can_be_read() {
        PublicKey::decode(KEY).unwrap();
    }
}
