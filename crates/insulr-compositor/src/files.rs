//! Files that pass between this computer and the one a compositor's
//! programs run on, when that is another. A list of files names them by
//! path, and a path of one computer opens nothing on the other. So the host
//! says where each file is on the other side (see [`FileMap`]), and the
//! lists are rewritten as they pass: the host's as a program reads them from
//! the clipboard, the primary selection or a drop, and a program's as GTK
//! reads them. What one of the compositor's programs gives another passes
//! as it is, since both run on the same computer.

use std::cell::RefCell;
use std::future::Future;
use std::os::fd::OwnedFd;
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::rc::Rc;

use gtk::prelude::*;
use gtk::{gdk, gio, glib};
use tracing::debug;

use crate::clipboard;

/// What a [`FileMap`] answers with, on the GLib main thread: where each of
/// the files it was asked about is, in the same order, or `None`.
pub type Mapped<T> = Pin<Box<dyn Future<Output = Option<Vec<T>>>>>;

/// How files cross between this computer and where a compositor's programs
/// run, when that is elsewhere. Each is asked when files are read: `give`
/// once for a host selection or a drag over a view, the first time a program
/// reads its files (some do while the drag is still over them), and `take`
/// each time GTK reads the files a program copied or drags.
pub struct FileMap {
    /// Files on this computer about to be given to a program: where each is
    /// for the program (an absolute path there), in the same order. `None`
    /// when they can't be given.
    pub give: Box<dyn Fn(Vec<PathBuf>) -> Mapped<String>>,
    /// Absolute paths a program names, where it runs: where each is on this
    /// computer, in the same order. `None` when they can't be had.
    pub take: Box<dyn Fn(Vec<String>) -> Mapped<PathBuf>>,
}

const URI_LIST: &str = "text/uri-list";
/// What file managers copy and cut files as: `copy` or `cut`, then a URI a
/// line.
pub const COPIED_FILES: [&str; 2] = ["x-special/gnome-copied-files", "x-special/mate-copied-files"];
/// Keys into a computer's document portal, which open nothing on another.
const PORTAL: [&str; 2] = ["application/vnd.portal.filetransfer", "application/vnd.portal.files"];
/// A program's list of files longer than this passes as it is.
const LONGEST_LIST: usize = 1 << 20;

/// `mimes` without the types that are of no use on another computer.
pub fn without_portal(mut mimes: Vec<String>) -> Vec<String> {
    mimes.retain(|m| !PORTAL.contains(&m.as_str()));
    mimes
}

/// Whether host content of these formats holds files.
pub fn holds_files(formats: &gdk::ContentFormats) -> bool {
    formats.clone().union_serialize_mime_types().contain_mime_type(URI_LIST)
}

/// The form a type passes a list of files in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Shape {
    /// `text/uri-list`: a URI a line, each ended with CRLF.
    UriList,
    /// A file manager's: `copy` or `cut`, then a URI a line.
    Copied,
    /// Text: a path a line.
    Text,
}

impl Shape {
    /// The form `mime` has, when it's a type files pass as.
    pub fn of(mime: &str) -> Option<Shape> {
        if mime == URI_LIST {
            Some(Shape::UriList)
        } else if COPIED_FILES.contains(&mime) {
            Some(Shape::Copied)
        } else if mime == clipboard::TEXT || clipboard::TEXT_ALIASES.contains(&mime) {
            Some(Shape::Text)
        } else {
            None
        }
    }
}

/// The URI of the file at `path`, escaped as GLib does it. `None` unless
/// the path is absolute.
fn file_uri(path: &Path) -> Option<String> {
    if !path.is_absolute() || path.as_os_str().as_bytes().contains(&0) {
        return None;
    }
    glib::filename_to_uri(path, None).ok().map(String::from)
}

// ---- the host's files, for a program

/// The host's files as a program is to have them.
pub struct Given {
    /// Each one's URI, and for a file of this computer its path where the
    /// program runs.
    files: Vec<(String, Option<String>)>,
    /// The host cut them rather than copied them.
    cut: bool,
}

impl Given {
    /// `held` is the host's list, a file of this computer by its path and
    /// anything else by its URI, and `there` where the program has each of
    /// the former. `None` unless it has every one, at an absolute path.
    fn new(held: Vec<Result<PathBuf, String>>, there: Vec<String>, cut: bool) -> Option<Given> {
        if there.len() != held.iter().filter(|h| h.is_ok()).count() {
            return None;
        }
        let mut there = there.into_iter();
        let files = held
            .into_iter()
            .map(|held| match held {
                Ok(_) => {
                    let path = there.next()?;
                    Some((file_uri(Path::new(&path))?, Some(path)))
                }
                Err(uri) => Some((uri, None)),
            })
            .collect::<Option<_>>()?;
        Some(Given { files, cut })
    }

    fn write(&self, shape: Shape) -> Vec<u8> {
        let uris = self.files.iter().map(|(uri, _)| uri.as_str());
        match shape {
            Shape::UriList => uris.flat_map(|uri| [uri, "\r\n"]).collect::<String>(),
            Shape::Copied => {
                let action = if self.cut { "cut" } else { "copy" };
                std::iter::once(action).chain(uris).collect::<Vec<_>>().join("\n")
            }
            Shape::Text => {
                let paths = self.files.iter().map(|(uri, path)| path.as_deref().unwrap_or(uri));
                paths.collect::<Vec<_>>().join("\n")
            }
        }
        .into_bytes()
    }
}

/// What came of asking where a program has the host's files.
#[derive(Clone)]
pub enum Answer {
    Given(Rc<Given>),
    /// None of them is a file of this computer: the host's own data serves.
    Plain,
    /// They can't be given: the program reads nothing.
    Refused,
}

impl Answer {
    /// Answer a program that reads the files as `mime` into `fd`, with
    /// `plain` reading the host's own data.
    fn send(&self, mime: String, fd: OwnedFd, plain: &dyn Fn(String, OwnedFd)) {
        match (self, Shape::of(&mime)) {
            (Answer::Given(given), Some(shape)) => {
                let bytes = glib::Bytes::from_owned(given.write(shape));
                clipboard::copy_to_fd(gio::MemoryInputStream::from_bytes(&bytes).upcast(), fd);
            }
            (Answer::Plain, _) => plain(mime, fd),
            // `fd` closes with nothing written
            _ => {}
        }
    }
}

/// Ask `map` where the programs have the host's files, which GTK read as
/// `list` (a `GdkFileList`). `cut` says the host cut them.
pub async fn give(map: &FileMap, list: Result<glib::Value, glib::Error>, cut: bool) -> Answer {
    // A list of no files is no list at all to GLib.
    let files = match list.map(|value| value.get::<Option<gdk::FileList>>()) {
        Ok(Ok(list)) => list.map(|list| list.files()).unwrap_or_default(),
        Ok(Err(e)) => {
            debug!("the host's files aren't a list of files: {e}");
            return Answer::Refused;
        }
        Err(e) => {
            debug!("reading the host's files failed: {e}");
            return Answer::Refused;
        }
    };
    let held: Vec<_> = files.iter().map(|file| file.path().ok_or_else(|| file.uri().to_string())).collect();
    let here: Vec<PathBuf> = held.iter().filter_map(|held| held.as_ref().ok().cloned()).collect();
    if here.is_empty() {
        return Answer::Plain;
    }
    match (map.give)(here).await.and_then(|there| Given::new(held, there, cut)) {
        Some(given) => Answer::Given(Rc::new(given)),
        None => {
            debug!("the host's files can't be given to the programs");
            Answer::Refused
        }
    }
}

/// Whether a file manager's list, which the host writes to `input`, says
/// its files were cut.
pub async fn cut(input: gio::InputStream) -> bool {
    // Read to its end, so the program that writes it isn't stopped short.
    read_list(&input, glib::Priority::DEFAULT).await.is_ok_and(|(list, _)| list.starts_with(b"cut\n"))
}

/// The files of one host selection or drop for the programs: asked about
/// once, however many types and times they're read as. A new one takes its
/// place when the selection changes or another drop comes.
#[derive(Default, Clone)]
pub struct HostFiles(Rc<RefCell<Asked>>);

#[derive(Default)]
enum Asked {
    #[default]
    No,
    /// What the programs wait to read meanwhile, by type.
    Waiting(Vec<(String, OwnedFd)>),
    Answered(Answer),
}

impl HostFiles {
    /// A program reads the files as `mime` into `fd`. `ask` finds where it
    /// has them, when nothing has yet, and `plain` reads the host's own
    /// data when none of them is a file of this computer.
    pub fn send<A: Future<Output = Answer> + 'static>(
        &self,
        mime: String,
        fd: OwnedFd,
        ask: impl FnOnce() -> A,
        plain: impl Fn(String, OwnedFd) + 'static,
    ) {
        let mut asked = self.0.borrow_mut();
        match &mut *asked {
            Asked::Answered(answer) => {
                let answer = answer.clone();
                drop(asked);
                answer.send(mime, fd, &plain);
            }
            Asked::Waiting(waiting) => waiting.push((mime, fd)),
            Asked::No => {
                *asked = Asked::Waiting(vec![(mime, fd)]);
                let (shared, ask) = (self.0.clone(), ask());
                glib::spawn_future_local(async move {
                    let answer = ask.await;
                    let waiting = std::mem::replace(&mut *shared.borrow_mut(), Asked::Answered(answer.clone()));
                    if let Asked::Waiting(waiting) = waiting {
                        for (mime, fd) in waiting {
                            answer.send(mime, fd, &plain);
                        }
                    }
                });
            }
        }
    }
}

// ---- a program's files, for GTK

/// A line of a program's list of files.
#[derive(Debug, PartialEq)]
enum Line {
    /// A file, by its path where the program runs.
    File(String),
    /// Anything else, kept as it is: the URI of something that isn't a
    /// file, a comment, `copy` or `cut`.
    Other(Vec<u8>),
}

/// A program's list of files, in either form.
#[derive(Debug, PartialEq)]
struct List(Vec<Line>);

impl List {
    /// `None` when a file's URI holds no path that can be told the host.
    fn parse(data: &[u8]) -> Option<List> {
        let lines = data.split(|b| matches!(b, b'\n' | b'\r')).map(<[u8]>::trim_ascii).filter(|line| !line.is_empty());
        lines
            .map(|line| {
                if !line.get(..5).is_some_and(|scheme| scheme.eq_ignore_ascii_case(b"file:")) {
                    return Some(Line::Other(line.to_vec()));
                }
                let uri = std::str::from_utf8(line).ok().filter(|uri| !uri.contains('\0'))?;
                let (path, _host) = glib::filename_from_uri(uri).ok()?;
                Some(Line::File(path.into_os_string().into_string().ok()?))
            })
            .collect::<Option<_>>()
            .map(List)
    }

    /// The files' paths where the program runs.
    fn paths(&self) -> Vec<String> {
        let files = self.0.iter().filter_map(|line| match line {
            Line::File(path) => Some(path.clone()),
            Line::Other(_) => None,
        });
        files.collect()
    }

    /// The list in the form of `shape`, with each file at its path on this
    /// computer, which `here` has in the order of `paths`. `None` unless it
    /// has every one, at an absolute path.
    fn write(&self, shape: Shape, here: &[PathBuf]) -> Option<Vec<u8>> {
        if here.len() != self.0.iter().filter(|line| matches!(line, Line::File(_))).count() {
            return None;
        }
        let mut here = here.iter();
        let lines: Vec<Vec<u8>> = self
            .0
            .iter()
            .map(|line| match line {
                Line::File(_) => Some(file_uri(here.next()?)?.into_bytes()),
                Line::Other(other) => Some(other.clone()),
            })
            .collect::<Option<_>>()?;
        Some(match shape {
            Shape::UriList => lines.iter().flat_map(|line| line.iter().chain(b"\r\n")).copied().collect(),
            Shape::Copied | Shape::Text => lines.join(&b'\n'),
        })
    }
}

/// Read `input` to its end, or until it's longer than a list of files gets,
/// which `false` says.
async fn read_list(input: &gio::InputStream, priority: glib::Priority) -> Result<(Vec<u8>, bool), glib::Error> {
    let mut data = Vec::new();
    loop {
        let chunk = input.read_bytes_future(1 << 16, priority).await?;
        if chunk.is_empty() {
            return Ok((data, true));
        }
        data.extend_from_slice(&chunk);
        if data.len() > LONGEST_LIST {
            return Ok((data, false));
        }
    }
}

async fn write(output: &gio::OutputStream, data: Vec<u8>, priority: glib::Priority) -> Result<(), glib::Error> {
    let data = gio::MemoryInputStream::from_bytes(&glib::Bytes::from_owned(data));
    output.splice_future(&data, gio::OutputStreamSpliceFlags::CLOSE_SOURCE, priority).await.map(|_| ())
}

/// Pass a program's list of files, which it writes to `input` in the form
/// of `shape`, to GTK's `output`, with each file where `map` has it on this
/// computer. A list that names no file passes as it is.
pub async fn take(
    map: &FileMap,
    shape: Shape,
    input: gio::InputStream,
    output: gio::OutputStream,
    priority: glib::Priority,
) -> Result<(), glib::Error> {
    let (data, whole) = read_list(&input, priority).await?;
    if !whole {
        write(&output, data, priority).await?;
        let rest = output.splice_future(&input, gio::OutputStreamSpliceFlags::CLOSE_SOURCE, priority).await;
        return rest.map(|_| ());
    }
    drop(input);
    let fail = |msg: &str| Err(glib::Error::new(gio::IOErrorEnum::Failed, msg));
    let Some(list) = List::parse(&data) else { return fail("the program's list of files can't be read") };
    let there = list.paths();
    if there.is_empty() {
        return write(&output, data, priority).await;
    }
    let here = (map.take)(there).await;
    match here.and_then(|here| list.write(shape, &here)) {
        Some(data) => write(&output, data, priority).await,
        None => fail("the program's files can't be had on this computer"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn other(line: &str) -> Line {
        Line::Other(line.as_bytes().to_vec())
    }

    fn file(path: &str) -> Line {
        Line::File(path.to_string())
    }

    #[test]
    fn types_that_carry_files_have_a_shape() {
        assert_eq!(Shape::of("text/uri-list"), Some(Shape::UriList));
        assert_eq!(Shape::of("x-special/gnome-copied-files"), Some(Shape::Copied));
        assert_eq!(Shape::of("x-special/mate-copied-files"), Some(Shape::Copied));
        for text in ["text/plain;charset=utf-8", "text/plain", "UTF8_STRING", "STRING", "TEXT"] {
            assert_eq!(Shape::of(text), Some(Shape::Text));
        }
        for other in ["image/png", "text/html", "application/vnd.portal.filetransfer", "text/x-moz-url"] {
            assert_eq!(Shape::of(other), None);
        }
    }

    #[test]
    fn portal_keys_are_left_out() {
        let mimes = [
            "application/vnd.portal.filetransfer",
            "application/vnd.portal.files",
            "text/uri-list",
            "text/plain;charset=utf-8",
        ];
        let kept = without_portal(mimes.map(String::from).to_vec());
        assert_eq!(kept, ["text/uri-list", "text/plain;charset=utf-8"]);
        assert!(without_portal(mimes[..2].iter().map(|m| m.to_string()).collect()).is_empty());
    }

    #[test]
    fn a_uri_list_is_read_line_by_line() {
        let list =
            List::parse(b"# from a file manager\r\nfile:///tmp/one.txt\r\nhttps://example.org/a%20b\r\n").unwrap();
        assert_eq!(list.0, [other("# from a file manager"), file("/tmp/one.txt"), other("https://example.org/a%20b")]);
        assert_eq!(list.paths(), ["/tmp/one.txt"]);
        // bare line feeds, blank lines and space around a line
        let list = List::parse(b"file:///a\n\n  file:///b  \nfile:///c").unwrap();
        assert_eq!(list.paths(), ["/a", "/b", "/c"]);
        assert_eq!(List::parse(b"").unwrap().paths(), [] as [&str; 0]);
    }

    #[test]
    fn paths_are_decoded() {
        let list =
            List::parse("file:///tmp/a%20file%23%25.txt\r\nfile:///tmp/caf%C3%A9/na\u{ef}ve\r\n".as_bytes()).unwrap();
        assert_eq!(list.paths(), ["/tmp/a file#%.txt", "/tmp/caf\u{e9}/na\u{ef}ve"]);
        // the scheme in any case, and a host before the path
        let list = List::parse(b"FILE:///tmp/x\r\nfile://localhost/tmp/y\r\nfile:/tmp/z\r\n").unwrap();
        assert_eq!(list.paths(), ["/tmp/x", "/tmp/y", "/tmp/z"]);
    }

    #[test]
    fn a_file_without_a_path_fails_the_list() {
        // a bad escape, no path, a path that isn't text
        for bad in ["file:///tmp/%zz", "file:", "file:relative", "file:///tmp/%ff"] {
            assert_eq!(List::parse(bad.as_bytes()), None, "{bad}");
        }
        assert_eq!(List::parse(b"file:///tmp/\xff"), None);
        // what isn't a file's is kept, whatever it holds
        assert_eq!(List::parse(b"\xff\xfe").unwrap().0, [Line::Other(vec![0xff, 0xfe])]);
    }

    #[test]
    fn a_file_managers_list_is_read() {
        let list = List::parse(b"cut\nfile:///home/u/a%20b\nfile:///home/u/c").unwrap();
        assert_eq!(list.0, [other("cut"), file("/home/u/a b"), file("/home/u/c")]);
        let here: [PathBuf; 2] = ["/mnt/there/a b".into(), "/mnt/there/c".into()];
        let written = list.write(Shape::Copied, &here).unwrap();
        assert_eq!(written, b"cut\nfile:///mnt/there/a%20b\nfile:///mnt/there/c");
    }

    #[test]
    fn a_programs_list_is_written_with_the_hosts_paths() {
        let list = List::parse(b"# two files\r\nfile:///r/one\r\nsftp://host/two\r\nfile:///r/thr%C3%A9e\r\n").unwrap();
        let here: [PathBuf; 2] = ["/run/user/1000/x/one".into(), "/tmp/a b/thr\u{e9}e".into()];
        let written = list.write(Shape::UriList, &here).unwrap();
        let expected =
            "# two files\r\nfile:///run/user/1000/x/one\r\nsftp://host/two\r\nfile:///tmp/a%20b/thr%C3%A9e\r\n";
        assert_eq!(String::from_utf8(written).unwrap(), expected);
        // one path for each file, and each absolute
        assert_eq!(list.write(Shape::UriList, &here[..1]), None);
        assert_eq!(list.write(Shape::UriList, &["/a".into(), "/b".into(), "/c".into()]), None);
        assert_eq!(list.write(Shape::UriList, &["/a".into(), "b".into()]), None);
    }

    fn held() -> Vec<Result<PathBuf, String>> {
        vec![Ok("/home/u/a b.txt".into()), Err("sftp://host/c".into()), Ok("/home/u/\u{e9}".into())]
    }

    #[test]
    fn the_hosts_files_are_written_in_each_form() {
        let there = vec!["/there/a b.txt".to_string(), "/there/\u{e9}".to_string()];
        let given = Given::new(held(), there.clone(), false).unwrap();
        let text = |shape| String::from_utf8(given.write(shape)).unwrap();
        assert_eq!(text(Shape::UriList), "file:///there/a%20b.txt\r\nsftp://host/c\r\nfile:///there/%C3%A9\r\n");
        assert_eq!(text(Shape::Copied), "copy\nfile:///there/a%20b.txt\nsftp://host/c\nfile:///there/%C3%A9");
        assert_eq!(text(Shape::Text), "/there/a b.txt\nsftp://host/c\n/there/\u{e9}");
        let cut = Given::new(held(), there, true).unwrap();
        assert!(cut.write(Shape::Copied).starts_with(b"cut\nfile:///there/a%20b.txt\n"));
    }

    #[test]
    fn every_file_of_the_host_needs_a_path_there() {
        assert!(Given::new(held(), vec!["/there/a".to_string()], false).is_none());
        assert!(Given::new(held(), vec!["/a".to_string(), "/b".to_string(), "/c".to_string()], false).is_none());
        assert!(Given::new(held(), vec!["/there/a".to_string(), "relative".to_string()], false).is_none());
        assert!(Given::new(held(), vec!["/there/a".to_string(), "/nul\0".to_string()], false).is_none());
    }
}
