//! Files and pictures pasted or dropped on a built-in terminal go in as
//! their paths, as a bracketed paste. In a terminal that connects to
//! another machine, they're copied there first, and the copies' paths go
//! in: the connection's `remote_sh` command runs sh there, reading what to run
//! from its input, which is a script with each file in it. A picture, as a
//! screenshot on the clipboard is, is saved as a PNG first.

use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::Duration;

use anyhow::Context;
use gtk::prelude::*;
use gtk::{gdk, gio, glib};
use insulr_core::connections::shell_quote;
use insulr_core::limited;
use vte::prelude::*;

use crate::i18n::{Said, gettext, said};

/// The most it copies to another machine at once.
const MOST: u64 = 64 << 20;
/// How long copying may take.
const TIMEOUT: Duration = Duration::from_secs(120);
/// What the script prints before each copy's path.
const COPIED: &str = "insulr-pasted:";
/// Where the script puts the copies, in a directory of their own made for
/// each paste, which nobody else can list.
const REMOTE_DIR: &str = r#""${TMPDIR:-/tmp}/insulr-pasted-$(id -u)""#;
/// The longest line of base64 the script has, as PEM's are.
const LINE: usize = 64;
/// The type of what a file dragged from Chromium holds, which has the
/// file's name after it on Wayland.
const FILE_CONTENTS: &str = "application/octet-stream";

/// What was pasted or dropped.
pub enum Item {
    File(PathBuf),
    /// A picture, as a PNG.
    Picture(glib::Bytes),
}

/// Says in the window that something went wrong.
pub type Toast = Rc<dyn Fn(&str)>;

/// Where a terminal's program is.
pub enum Place {
    /// On this computer.
    Here,
    /// On the machine the connection `name` reaches, where `sh` runs sh.
    There { name: String, sh: String },
}

/// What was dropped on a terminal.
pub enum Dropped {
    Items(Vec<Item>),
    Text(String),
}

/// What can be dropped: files, pictures and text.
pub fn formats() -> gdk::ContentFormats {
    gdk::ContentFormats::builder()
        .add_type(gdk::FileList::static_type())
        .add_type(gdk::Texture::static_type())
        .add_type(glib::Type::STRING)
        .build()
}

/// The files in `list` that are on this computer. `None` without any, as
/// when they're only addresses.
fn files_of(list: &gdk::FileList) -> Option<Vec<Item>> {
    let files: Vec<Item> = list.files().iter().filter_map(|f| f.path()).map(Item::File).collect();
    (!files.is_empty()).then_some(files)
}

/// Reads what `drop` brings: files first, then a picture whose only text is
/// an address, then text, then any other picture. Every picture dragged
/// from a web page brings its address, or the one it links to, as text or
/// as a file that isn't on this computer, and it's the picture that was
/// dragged. On the clipboard the address wins (see `clipboard_items`).
/// `None` when nothing it brings can be read.
pub async fn read_drop(drop: &gdk::Drop) -> Option<Dropped> {
    let formats = drop.formats();
    let mut text = None;
    if formats.contains_type(gdk::FileList::static_type())
        && let Ok(value) = drop.read_value_future(gdk::FileList::static_type(), glib::Priority::DEFAULT).await
        && let Ok(list) = value.get::<gdk::FileList>()
    {
        if let Some(items) = files_of(&list) {
            return Some(Dropped::Items(items));
        }
        text = Some(list.files().iter().map(|f| f.uri().to_string()).collect::<Vec<_>>().join("\n"));
    }
    if formats.contains_type(glib::Type::STRING)
        && let Ok(value) = drop.read_value_future(glib::Type::STRING, glib::Priority::DEFAULT).await
        && let Ok(said) = value.get::<String>()
    {
        text = Some(said);
    }
    let text = text.filter(|text| !text.is_empty());
    if text.as_deref().is_none_or(only_address)
        && let Some(picture) = picture_in(drop).await
    {
        return Some(Dropped::Items(vec![picture]));
    }
    text.map(Dropped::Text)
}

/// The picture `drop` brings, as a picture or as Chromium has it: what a
/// file holds, without saying it's a picture.
async fn picture_in(drop: &gdk::Drop) -> Option<Item> {
    let formats = drop.formats();
    let texture = if formats.contains_type(gdk::Texture::static_type()) {
        let value = drop.read_value_future(gdk::Texture::static_type(), glib::Priority::DEFAULT).await.ok()?;
        value.get::<gdk::Texture>().ok()?
    } else {
        let types = formats.mime_types();
        let contents = types.iter().find(|t| t.starts_with(FILE_CONTENTS))?;
        let (input, _) = drop.read_future(&[contents], glib::Priority::DEFAULT).await.ok()?;
        let bytes = gio::MemoryOutputStream::new_resizable();
        let close = gio::OutputStreamSpliceFlags::CLOSE_SOURCE | gio::OutputStreamSpliceFlags::CLOSE_TARGET;
        bytes.splice_future(&input, close, glib::Priority::DEFAULT).await.ok()?;
        gdk::Texture::from_bytes(&bytes.steal_as_bytes()).ok()?
    };
    Some(Item::Picture(texture.save_to_png_bytes()))
}

/// Whether `text` is an address and nothing else, as the text of a picture
/// dragged from a web page is.
fn only_address(text: &str) -> bool {
    let text = text.trim();
    let scheme = glib::Uri::peek_scheme(text);
    !text.contains(char::is_whitespace)
        && scheme.is_some_and(|scheme| ["http", "https", "file", "data", "blob"].contains(&scheme.as_str()))
}

/// Reads the files or the picture on `clipboard`, if it has them rather
/// than text. Files come first, then text, then a picture, so a picture
/// copied with its address pastes the address.
pub async fn clipboard_items(clipboard: &gdk::Clipboard) -> Option<Vec<Item>> {
    let formats = clipboard.formats().union_deserialize_types();
    if formats.contains_type(gdk::FileList::static_type()) {
        let value = clipboard.read_value_future(gdk::FileList::static_type(), glib::Priority::DEFAULT).await.ok()?;
        if let Some(items) = value.get().ok().as_ref().and_then(files_of) {
            return Some(items);
        }
    }
    if formats.contains_type(glib::Type::STRING) || !formats.contains_type(gdk::Texture::static_type()) {
        return None;
    }
    let texture = clipboard.read_texture_future().await.ok()??;
    Some(vec![Item::Picture(texture.save_to_png_bytes())])
}

/// Pastes the paths of `items` into `term`, copying them to where its
/// program is first. Says what went wrong with `toast`.
pub fn paste(term: &vte::Terminal, place: Place, items: Vec<Item>, toast: Toast) {
    let term = term.clone();
    glib::spawn_future_local(async move {
        if let Err(e) = paste_paths(&term, place, items).await {
            toast(&e.shown());
        }
    });
}

/// Pastes the paths of `items` into `term`, as `paste` does, once they're
/// where its program is.
pub async fn paste_paths(term: &vte::Terminal, place: Place, items: Vec<Item>) -> Result<(), Said> {
    let paths = match place {
        Place::Here => here(items)?,
        Place::There { name, sh } => there(&name, &sh, items).await?,
    };
    if !paths.is_empty() {
        let words: Vec<String> = paths.iter().map(|p| shell_quote(p)).collect();
        term.paste_text(&format!("{} ", words.join(" ")));
    }
    Ok(())
}

/// The items' paths on this computer, each picture saved to a file first.
fn here(items: Vec<Item>) -> Result<Vec<String>, Said> {
    items
        .into_iter()
        .map(|item| match item {
            Item::File(path) => Ok(path.to_string_lossy().into_owned()),
            Item::Picture(png) => save_picture(&png).map(|p| p.to_string_lossy().into_owned()),
        })
        .collect()
}

/// Saves a pasted picture in `$XDG_RUNTIME_DIR/insulr/pasted`, which only
/// you can open.
fn save_picture(png: &[u8]) -> Result<PathBuf, Said> {
    use std::io::Write;
    use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
    let failed = |e: &dyn std::fmt::Display| said!("Couldn't save the picture: {error}", error = e);
    let dir = insulr_core::paths::private_runtime_dir().map_err(|e| failed(&e))?.join("pasted");
    std::fs::DirBuilder::new().recursive(true).mode(0o700).create(&dir).map_err(|e| failed(&e))?;
    let stem = picture_stem();
    for n in 1.. {
        let name = if n == 1 { format!("{stem}.png") } else { format!("{stem}-{n}.png") };
        let path = dir.join(name);
        match std::fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(&path) {
            Ok(mut file) => return file.write_all(png).map(|_| path).map_err(|e| failed(&e)),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(failed(&e)),
        }
    }
    unreachable!()
}

/// A pasted picture's name, by when it was pasted.
fn picture_stem() -> String {
    let when = glib::DateTime::now_local().ok().and_then(|t| t.format("%Y%m%d-%H%M%S").ok());
    format!("pasted-{}", when.as_deref().unwrap_or("picture"))
}

/// Copies the items to the machine the connection `name` reaches, where
/// `sh` runs sh, and gives the copies' paths there.
async fn there(name: &str, sh: &str, items: Vec<Item>) -> Result<Vec<String>, Said> {
    let mut files = Vec::with_capacity(items.len());
    let mut total = 0;
    for item in items {
        let (file_name, bytes) = match item {
            Item::Picture(png) => {
                total += png.len() as u64;
                (format!("{}.png", picture_stem()), png)
            }
            Item::File(path) => {
                let unread = |e: &dyn std::fmt::Display| {
                    said!("Couldn't read {path}: {error}", path = path.display(), error = e)
                };
                let meta = std::fs::metadata(&path).map_err(|e| unread(&e))?;
                if !meta.is_file() {
                    return Err(said!(
                        "Only files can be copied to {name}, and {path} isn't one",
                        name,
                        path = path.display(),
                    ));
                }
                total += meta.len();
                if total > MOST {
                    break;
                }
                let (contents, _) = gio::File::for_path(&path).load_contents_future().await.map_err(|e| unread(&e))?;
                (file_name_of(&path), glib::Bytes::from_owned(contents))
            }
        };
        files.push((file_name, bytes));
    }
    if total > MOST {
        return Err(said!("That's more than {size} MB to copy to {name}", size = MOST >> 20, name));
    }
    let script = upload_script(&random_dir(), &files);
    let failed = |why: &str| said!("Couldn't copy to {name}: {why}", name, why);
    let ran = crate::piped::run(sh, script, TIMEOUT, limited::MOST).await.map_err(|e| failed(&e))?;
    let paths = copied(&ran.out);
    if ran.status.success() && paths.len() == files.len() {
        return Ok(paths);
    }
    Err(match ran.why() {
        Some(why) => failed(why),
        None => said!("Couldn't copy to {name}: its command failed", name),
    })
}

/// Copies `files` to the machine the connection `name` reaches, where `sh`
/// runs sh, for a program there that's given them: where each is there.
pub async fn give(name: &str, sh: &str, files: Vec<PathBuf>) -> Result<Vec<String>, String> {
    there(name, sh, files.into_iter().map(Item::File).collect()).await.map_err(Said::shown)
}

/// What the script that fetches files prints before each file's size, and
/// after its last line.
const FETCHED: &str = "insulr-fetched:";

/// Copies the files at `paths` on the machine the connection `name`
/// reaches, where `sh` runs sh, to a directory of their own here, for a
/// program there that offers them: where each is here.
pub async fn take(name: &str, sh: &str, paths: Vec<String>) -> Result<Vec<PathBuf>, String> {
    let failed = |why: &str| gettext!("Couldn't copy from {name}: {why}", name, why);
    // As base64 they're a third longer, and each has a line of its own.
    let most = MOST as usize / 2 * 3;
    let ran = crate::piped::run(sh, download_script(&paths), TIMEOUT, most).await.map_err(|e| failed(&e))?;
    let files = fetched(&ran.out);
    if !ran.status.success() || files.len() != paths.len() {
        return Err(match ran.why() {
            Some(why) => failed(why),
            None => gettext!("Couldn't copy from {name}: its command failed", name),
        });
    }
    let dir = std::env::temp_dir().join(format!("insulr-fetched-{}", rustix::process::getuid().as_raw()));
    keep(&dir, &paths, files).map_err(|e| failed(&format!("{e:#}")))
}

/// Writes `files`, which are copies of those at `paths`, to a directory of
/// their own in `dir`, which only you can reach: where each is. Fails when
/// someone else got to `dir` first, as they can in the temporary directory.
fn keep(dir: &Path, paths: &[String], files: Vec<Vec<u8>>) -> anyhow::Result<Vec<PathBuf>> {
    use std::io::Write;
    use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
    let make = |dir: &Path, unless_there| {
        let made = std::fs::DirBuilder::new().recursive(unless_there).mode(0o700).create(dir);
        made.with_context(|| format!("making {}", dir.display()))
    };
    make(dir, true)?;
    insulr_core::paths::check_private(dir)?;
    let dir = dir.join(random_dir());
    make(&dir, false)?;
    let mut here = Vec::with_capacity(files.len());
    for (i, (path, bytes)) in paths.iter().zip(files).enumerate() {
        // Two of one name each get a directory.
        let name = file_name_of(Path::new(path));
        let taken = here.iter().any(|other: &PathBuf| other.file_name().is_some_and(|n| n.to_string_lossy() == name));
        let file = if taken { dir.join(i.to_string()).join(&name) } else { dir.join(&name) };
        if taken {
            make(&dir.join(i.to_string()), false)?;
        }
        let made = std::fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(&file);
        made.and_then(|mut made| made.write_all(&bytes)).with_context(|| format!("writing {}", file.display()))?;
        here.push(file);
    }
    Ok(here)
}

/// The script that prints each of the files at `paths` as base64, between
/// a line with its size after `FETCHED` and one that ends it, unless they
/// are more than `MOST` together or one isn't a file.
fn download_script(paths: &[String]) -> String {
    let files: Vec<String> = paths.iter().map(|path| quoted_there(path)).collect();
    format!(
        "set -e\nt=0\nfor f in {files}; do\n  [ -f \"$f\" ] || {{ echo \"$f isn't a file\" >&2; exit 3; }}\n  \
         s=$(wc -c < \"$f\"); t=$((t + s))\ndone\n\
         [ \"$t\" -le {MOST} ] || {{ echo \"that's more than {mb} MB\" >&2; exit 4; }}\n\
         if command -v base64 >/dev/null 2>&1; then encode() {{ base64; }}; else encode() {{ openssl base64; }}; fi\n\
         for f in {files}; do\n  printf '{FETCHED}%s\\n' \"$(wc -c < \"$f\" | tr -d ' ')\"\n  encode < \"$f\"\n  \
         printf '{FETCHED}end\\n'\ndone\n",
        files = files.join(" "),
        mb = MOST >> 20,
    )
}

/// `path` quoted for sh there, with a `~/` at its start left for sh to
/// make the home directory there.
fn quoted_there(path: &str) -> String {
    match path.strip_prefix("~/") {
        Some(rest) => format!("\"$HOME\"/{}", shell_quote(rest)),
        None => shell_quote(path),
    }
}

/// The files the script printed, in its order.
fn fetched(out: &str) -> Vec<Vec<u8>> {
    let mut files = Vec::new();
    let mut encoded: Option<String> = None;
    for line in out.lines() {
        match (line.strip_prefix(FETCHED), &mut encoded) {
            (Some("end"), current) => {
                if let Some(encoded) = current.take() {
                    files.push(glib::base64_decode(&encoded));
                }
            }
            (Some(_), current) => *current = Some(String::new()),
            (None, Some(encoded)) => encoded.push_str(line.trim()),
            (None, None) => {}
        }
    }
    files
}

/// A name for a directory of its own for each paste.
fn random_dir() -> String {
    glib::uuid_string_random().replace('-', "")[..16].to_string()
}

/// `path`'s name as the copy's, with only what needs no quoting in a
/// shell's script or an agent's prompt.
fn file_name_of(path: &Path) -> String {
    let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let name: String =
        name.chars().map(|c| if c.is_ascii_alphanumeric() || "._-+".contains(c) { c } else { '_' }).collect();
    let name = name.trim_start_matches(['.', '-']);
    if name.is_empty() { "file".to_string() } else { name.to_string() }
}

/// The script that writes each of `files` to `dir` in the directory for
/// pasted files, and prints each one's path after `COPIED`. The files are
/// in it as base64, so it works through any sh, which may read its input a
/// block at a time. Anyone there can make the directory for pasted files
/// first, so one that's a link or someone else's is refused: `ls -ldn`
/// says which it is, and whose, of the one file.
fn upload_script(dir: &str, files: &[(String, glib::Bytes)]) -> String {
    let mut script = format!(
        "set -e\numask 022\np={REMOTE_DIR}\nd=$p/{dir}\nmkdir -p \"$p\"\n\
         ls -ldn \"$p\" | {{\n  read -r mode links owner rest\n  \
         case $mode in d*) [ \"$owner\" = \"$(id -u)\" ] ;; *) false ;; esac\n\
         }} || {{ echo \"$p is a link or someone else's\" >&2; exit 5; }}\n\
         chmod 711 \"$p\"\nmkdir -m 711 \"$d\"\n\
         if command -v base64 >/dev/null 2>&1; then decode() {{ base64 -d; }}; else decode() {{ openssl base64 -d; }}; fi\n"
    );
    for (name, bytes) in files {
        let path = format!("\"$d\"/{}", shell_quote(name));
        script.push_str(&format!("decode > {path} <<'INSULR_PASTED'\n"));
        let encoded = glib::base64_encode(bytes);
        for line in encoded.as_bytes().chunks(LINE) {
            script.push_str(std::str::from_utf8(line).unwrap_or_default());
            script.push('\n');
        }
        script.push_str(&format!("INSULR_PASTED\nprintf '{COPIED}%s\\n' {path}\n"));
    }
    script
}

/// The paths the script printed.
fn copied(out: &str) -> Vec<String> {
    out.lines().filter_map(|l| l.strip_prefix(COPIED)).map(String::from).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_picture_counts_toward_the_most_thats_copied() {
        let copy = |bytes: usize, sh: &str| {
            let picture = Item::Picture(glib::Bytes::from_owned(vec![0; bytes]));
            glib::MainContext::new().block_on(there("box", sh, vec![picture])).unwrap_err().shown()
        };
        assert_eq!(copy(MOST as usize + 1, "false"), "That's more than 64 MB to copy to box");
        assert_eq!(copy(10, "false"), "Couldn't copy to box: its command failed");
    }

    #[test]
    fn files_come_back_as_they_are() {
        let dir = std::env::temp_dir().join(format!("insulr-fetch-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let (text, bytes) = (dir.join("it's a file.txt"), dir.join("bytes.bin"));
        std::fs::write(&text, "hello\nthere\n").unwrap();
        let random: Vec<u8> = (0..70_000u32).map(|i| (i * 31 % 251) as u8).collect();
        std::fs::write(&bytes, &random).unwrap();
        let script = download_script(&[text.display().to_string(), bytes.display().to_string()]);
        let run = std::process::Command::new("sh").args(["-c", &script]).output().unwrap();
        assert!(run.status.success(), "{}", String::from_utf8_lossy(&run.stderr));
        let files = fetched(&String::from_utf8_lossy(&run.stdout));
        assert_eq!(files, [b"hello\nthere\n".to_vec(), random]);
        // one that's missing, or a directory, fails all of them
        let script = download_script(&[text.display().to_string(), dir.display().to_string()]);
        let run = std::process::Command::new("sh").args(["-c", &script]).output().unwrap();
        assert!(!run.status.success());
        assert!(String::from_utf8_lossy(&run.stderr).contains("isn't a file"));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_pictures_text_is_only_its_address() {
        for address in [
            "http://127.0.0.1:8000/pic.png",
            "https://example.com/a?b=c#d\n",
            "data:image/png;base64,iVBORw0KGgo=",
            "file:///home/me/pic.png",
        ] {
            assert!(only_address(address), "{address}");
        }
        for text in ["", "a cell", "https://example.com/ has it", "note: this", "/home/me/pic.png", "mailto:me@x.org"] {
            assert!(!only_address(text), "{text}");
        }
    }

    #[test]
    fn names_need_no_quoting() {
        assert_eq!(
            file_name_of(Path::new("/x/Screenshot from 2026-11-21 10:00.png")),
            "Screenshot_from_2026-11-21_10_00.png"
        );
        assert_eq!(file_name_of(Path::new("/x/.hidden")), "hidden");
        assert_eq!(file_name_of(Path::new("/x/-rf")), "rf");
        assert_eq!(file_name_of(Path::new("/x/ü.txt")), "_.txt");
        assert_eq!(file_name_of(Path::new("/")), "file");
    }

    #[test]
    fn copies_are_kept_where_only_you_can_reach() {
        use std::os::unix::fs::{PermissionsExt, symlink};
        let mode = |path: &Path| std::fs::symlink_metadata(path).unwrap().permissions().mode() & 0o777;
        let tmp = std::env::temp_dir().join(format!("insulr-keep-test-{}", std::process::id()));
        std::fs::create_dir_all(&tmp).unwrap();
        let paths = ["/far/a.txt".to_string(), "/far/b/a.txt".to_string()];
        let files = || vec![b"one".to_vec(), b"two".to_vec()];

        let dir = tmp.join("kept");
        // Made the first time, and there the next.
        for _ in 0..2 {
            let kept = keep(&dir, &paths, files()).unwrap();
            assert_eq!(kept.iter().map(|file| std::fs::read(file).unwrap()).collect::<Vec<_>>(), files());
            for made in [&dir, kept[0].parent().unwrap(), kept[1].parent().unwrap()] {
                assert_eq!(mode(made), 0o700, "{}", made.display());
            }
            assert_eq!((mode(&kept[0]), mode(&kept[1])), (0o600, 0o600));
        }

        // One that others can reach into, and a link to one of yours, are
        // refused with nothing put there.
        let theirs = tmp.join("theirs");
        std::fs::create_dir(&theirs).unwrap();
        std::fs::set_permissions(&theirs, std::fs::Permissions::from_mode(0o777)).unwrap();
        let (yours, link) = (tmp.join("yours"), tmp.join("link"));
        std::fs::create_dir(&yours).unwrap();
        std::fs::set_permissions(&yours, std::fs::Permissions::from_mode(0o700)).unwrap();
        symlink(&yours, &link).unwrap();
        for (planted, reached) in [(&theirs, &theirs), (&link, &yours)] {
            let refused = keep(planted, &paths, files()).unwrap_err();
            assert!(refused.to_string().contains("isn't yours alone"), "{refused:#}");
            assert_eq!(std::fs::read_dir(reached).unwrap().count(), 0);
        }
        std::fs::remove_dir_all(&tmp).unwrap();
    }

    /// Runs `script` as a `remote_sh` command's sh does, reading it from its
    /// input, where `tmp` is the temporary directory.
    fn run_there(script: &str, tmp: &Path, path: &str) -> std::process::Output {
        use std::io::Write;
        let mut child = std::process::Command::new("sh")
            .env("TMPDIR", tmp)
            .env("PATH", path)
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .spawn()
            .unwrap();
        // One that's refused doesn't read it all.
        let _ = child.stdin.take().unwrap().write_all(script.as_bytes());
        child.wait_with_output().unwrap()
    }

    // What someone else there may have made first, in the temporary
    // directory everyone there can write to.
    #[test]
    fn script_refuses_a_directory_that_is_a_link_or_someone_elses() {
        use std::os::unix::fs::symlink;
        let tmp = std::env::temp_dir().join(format!("insulr-planted-test-{}", std::process::id()));
        let (yours, bin) = (tmp.join("yours"), tmp.join("bin"));
        std::fs::create_dir_all(&yours).unwrap();
        std::fs::create_dir_all(&bin).unwrap();
        let script = upload_script("abc", &[("a.txt".to_string(), glib::Bytes::from_static(b"hello\n"))]);
        let path = std::env::var("PATH").unwrap();
        let pasted = tmp.join(format!("insulr-pasted-{}", rustix::process::geteuid().as_raw()));
        let refused = |path: &str, reached: &Path| {
            let out = run_there(&script, &tmp, path);
            assert_eq!(out.status.code(), Some(5), "{}", String::from_utf8_lossy(&out.stderr));
            assert!(String::from_utf8_lossy(&out.stderr).contains("is a link or someone else's"));
            assert!(copied(&String::from_utf8_lossy(&out.stdout)).is_empty());
            assert_eq!(std::fs::read_dir(reached).unwrap().count(), 0);
        };
        symlink(&yours, &pasted).unwrap();
        refused(&path, &yours);
        std::fs::remove_file(&pasted).unwrap();

        // Its owner isn't who runs this: here it's the one who runs it that
        // says it's someone else.
        // Written by another process, as one started meanwhile by another
        // test would hold it open for writing, and it couldn't be run.
        let write = "printf '#!/bin/sh\\necho 4294967\\n' > \"$0\" && chmod +x \"$0\"";
        let written = std::process::Command::new("sh").args(["-c", write]).arg(bin.join("id")).status().unwrap();
        assert!(written.success());
        let theirs = tmp.join("insulr-pasted-4294967");
        std::fs::create_dir(&theirs).unwrap();
        refused(&format!("{}:{path}", bin.display()), &theirs);
        std::fs::remove_dir_all(&tmp).unwrap();
    }

    /// The script writes the files and prints their paths, through sh and
    /// a shell reading it from its input as a `remote_sh` command's does.
    #[test]
    fn script_copies_files() {
        let tmp = std::env::temp_dir().join(format!("insulr-dropped-test-{}", std::process::id()));
        std::fs::create_dir_all(&tmp).unwrap();
        let big: Vec<u8> = (0..100_000u32).map(|i| (i * 7 % 256) as u8).collect();
        let files = vec![
            ("a.png".to_string(), glib::Bytes::from_owned(big.clone())),
            ("b c.txt".to_string(), glib::Bytes::from_static(b"hello\n")),
        ];
        let script = upload_script("abc", &files);
        let out = run_there(&script, &tmp, &std::env::var("PATH").unwrap());
        assert!(out.status.success());
        let paths = copied(&String::from_utf8_lossy(&out.stdout));
        assert_eq!(paths.len(), 2);
        assert!(paths[0].ends_with("/abc/a.png"), "{paths:?}");
        assert_eq!(std::fs::read(&paths[0]).unwrap(), big);
        assert_eq!(std::fs::read(&paths[1]).unwrap(), b"hello\n");
        for path in &paths {
            std::fs::remove_file(path).unwrap();
        }
        let dir = Path::new(&paths[0]).parent().unwrap();
        std::fs::remove_dir(dir).unwrap();
        std::fs::remove_dir(dir.parent().unwrap()).unwrap();
        std::fs::remove_dir(&tmp).unwrap();
    }
}
