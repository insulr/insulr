//! Files that pages download. Each goes to your Downloads directory, under
//! the name the page or its server gave it, or a numbered one when there's
//! a file of that name. A toast in the page's window says where it is once
//! it's all there, with a button that shows it in the file manager, or why
//! there is none.

use std::io;
use std::path::{Path, PathBuf};

use insulr_core::agents::misleads;

use super::*;
use crate::i18n::{gettext, ngettext, pgettext};

/// The longest name a file gets, in bytes: file systems take 255, and a
/// number and WebKit's `.wkdownload` go after it.
const LONGEST: usize = 200;
/// The longest ending kept when a name is cut to that.
const LONGEST_ENDING: usize = 20;

/// Has what pages of `session` download go where this says. Panes share a
/// session, so it's asked for once, as the session is made. `save_as` gives
/// what to call a file, given what its page or server calls it, or why it
/// isn't saved.
pub fn follow(
    session: &webkit::NetworkSession,
    save_as: impl Fn(&webkit::Download, &str) -> Result<String, String> + Copy + 'static,
) {
    session.connect_download_started(move |_, download| {
        let view = download.web_view();
        // The window it's asked for in, for when the page's pane has closed
        // by the time the file is there.
        let window = view.as_ref().and_then(|view| Shared::get().app_of(view.upcast_ref()));
        let window = window.map(|app| Rc::downgrade(&app)).unwrap_or_default();
        if let Some(view) = &view {
            browser::close_if_blank(view);
        }
        let view = view.map(|view| view.downgrade()).unwrap_or_default();
        let failed: Rc<RefCell<Option<String>>> = Rc::default();
        // What it's called, for one that failed before it had a file.
        let called: Rc<RefCell<Option<String>>> = Rc::default();
        download.connect_decide_destination(glib::clone!(
            #[strong]
            failed,
            #[strong]
            called,
            move |download, suggested| {
                *called.borrow_mut() = Some(file_name(suggested));
                let name = match save_as(download, suggested) {
                    Ok(name) => name,
                    Err(why) => {
                        *failed.borrow_mut() = Some(why);
                        download.cancel();
                        return true;
                    }
                };
                let dir = directory();
                // WebKit deletes a file it finds in its way, so the file is
                // made here, where it can't be one that was there, and WebKit
                // writes over it.
                match make(&dir, &file_name(&name)) {
                    Ok(to) => {
                        download.set_allow_overwrite(true);
                        download.set_destination(&to.to_string_lossy());
                    }
                    Err(e) => {
                        *failed.borrow_mut() =
                            // Translators: Comes after a colon, in lower case
                            // if your language has it so there.
                            Some(gettext!("can't write in {directory}: {error}", directory = dir.display(), error = e));
                        download.cancel();
                    }
                }
                true
            }
        ));
        download.connect_failed(glib::clone!(
            #[strong]
            failed,
            move |_, error| {
                failed.borrow_mut().get_or_insert_with(|| error.message().to_string());
            }
        ));
        download.connect_finished(move |download| {
            let to = download.destination().map(PathBuf::from);
            let failed = failed.take();
            // WebKit leaves the file it was given when it fails before it
            // writes to it.
            if let Some(to) = to.as_ref().filter(|_| failed.is_some() && download.allows_overwrite())
                && to.symlink_metadata().is_ok_and(|there| there.len() == 0)
            {
                let _ = std::fs::remove_file(to);
            }
            let shared = Shared::get();
            let now = view.upgrade().and_then(|view| shared.app_of(view.upcast_ref()));
            let Some(app) = now.or_else(|| window.upgrade()).or_else(|| shared.last()) else { return };
            match (failed, to) {
                (None, Some(to)) => app.say_downloaded(to, cut_short(download)),
                (why, to) => {
                    let name = to.as_deref().map(name_of).or_else(|| called.take());
                    let name = name.unwrap_or_else(|| asked_for(download));
                    app.toast(&gettext!("Couldn't download {name}: {error}", name, error = why.unwrap_or_default()));
                }
            }
        });
    });
}

impl App {
    /// Says that the file at `path` was downloaded, or only as much of it
    /// as `short` says, with a button that shows it in the file manager.
    fn say_downloaded(self: &Rc<Self>, path: PathBuf, short: Option<String>) {
        let name = name_of(&path);
        let toast = message_toast(&match short {
            // Translators: {short} says how much came: 10 of 25 bytes came.
            Some(short) => gettext!("Only part of {name} was downloaded: {short}", name, short),
            None => gettext!("Downloaded {name}", name),
        });
        toast.set_button_label(Some(&pgettext("an action", "Show")));
        let weak = Rc::downgrade(self);
        toast.connect_button_clicked(move |_| {
            let Some(app) = weak.upgrade() else { return };
            let files = gtk::FileLauncher::new(Some(&gio::File::for_path(&path)));
            let weak = weak.clone();
            files.open_containing_folder(Some(&app.window), None::<&gio::Cancellable>, move |result| {
                if let (Err(e), Some(app)) = (result, weak.upgrade()) {
                    app.toast(&gettext!("Couldn't show it in the file manager: {error}", error = e.message()));
                }
            });
        });
        self.toasts.add_toast(toast);
    }
}

/// How much of a download came, when that's less than its server said it
/// has. WebKit takes one whose connection closed early for whole.
fn cut_short(download: &webkit::Download) -> Option<String> {
    let response = download.response()?;
    // The size a server gives is that of what it sends, packed or not.
    let packed = response.http_headers().is_some_and(|headers| headers.one("Content-Encoding").is_some());
    let (all, came) = (response.content_length(), download.received_data_length());
    (!packed && came < all)
        .then(|| ngettext!("{came} of {n} byte came", "{came} of {n} bytes came", all as usize, came))
}

/// Your Downloads directory: the one the desktop's settings name, else
/// Downloads in your home directory.
fn directory() -> PathBuf {
    glib::user_special_dir(glib::UserDirectory::Downloads).unwrap_or_else(|| glib::home_dir().join("Downloads"))
}

/// What `path`'s last part is called.
fn name_of(path: &Path) -> String {
    path.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_default()
}

/// What to call a download that failed before it had a file: the last part
/// of its address.
fn asked_for(download: &webkit::Download) -> String {
    let uri = download.request().and_then(|request| request.uri()).unwrap_or_default();
    let path = uri.split(['?', '#']).next().unwrap_or_default();
    let last = path.rsplit('/').next().unwrap_or_default();
    file_name(&unescaped(last))
}

/// `part` of an address without its percent codes, which can stand for any
/// bytes at all.
fn unescaped(part: &str) -> String {
    let bytes = glib::Uri::unescape_bytes(part, None::<&str>);
    bytes.map_or_else(|_| part.into(), |bytes| String::from_utf8_lossy(&bytes).into_owned())
}

/// The file name to give a download that a page or its server called
/// `suggested`: its last part, with no character that hides what the name
/// is, and no dot in front, which would hide the file.
pub fn file_name(suggested: &str) -> String {
    let last = suggested.rsplit(['/', '\\']).next().unwrap_or_default();
    let name: String = last.chars().map(|c| if c.is_control() || misleads(c) { '_' } else { c }).collect();
    let name = name.trim_start_matches(|c: char| c.is_whitespace() || matches!(c, '.' | '-'));
    let name = name.trim_end_matches(|c: char| c.is_whitespace() || c == '.');
    if name.is_empty() {
        return "download".into();
    }
    if name.len() <= LONGEST {
        return name.into();
    }
    let (stem, ending) = Some(parts(name)).filter(|(_, ending)| ending.len() <= LONGEST_ENDING).unwrap_or((name, ""));
    format!("{}{ending}", &stem[..stem.floor_char_boundary(LONGEST - ending.len())])
}

/// `name` in two, before the ending that says its type, both parts of one
/// such as `.tar.gz`.
fn parts(name: &str) -> (&str, &str) {
    let Some(dot) = name.rfind('.').filter(|dot| *dot > 0) else { return (name, "") };
    let dot = name[..dot].strip_suffix(".tar").filter(|stem| !stem.is_empty()).map_or(dot, str::len);
    name.split_at(dot)
}

/// Makes an empty file in `dir` called `name`, or `name (1)`, `name (2)`
/// and so on when there's one, with the number before its ending: where it
/// is. WebKit takes a path only as text, so `dir` has to be some.
fn make(dir: &Path, name: &str) -> io::Result<PathBuf> {
    if dir.to_str().is_none() {
        return Err(io::ErrorKind::InvalidFilename.into());
    }
    std::fs::create_dir_all(dir)?;
    let (stem, ending) = parts(name);
    let mut path = dir.join(name);
    let mut n = 0;
    loop {
        match std::fs::File::create_new(&path) {
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => n += 1,
            made => return made.map(|_| path),
        }
        path = dir.join(format!("{stem} ({n}){ending}"));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_are_plain_files() {
        assert_eq!(file_name("report.pdf"), "report.pdf");
        assert_eq!(file_name("Q3 report, final (2).pdf"), "Q3 report, final (2).pdf");
        assert_eq!(file_name("été 日本.txt"), "été 日本.txt");
        assert_eq!(file_name("../../.ssh/authorized_keys"), "authorized_keys");
        assert_eq!(file_name("..\\..\\run.bat"), "run.bat");
        assert_eq!(file_name(".zshenv"), "zshenv");
        assert_eq!(file_name("-rf"), "rf");
        assert_eq!(file_name(" .. .profile"), "profile");
        for nothing in ["", ".", "..", "/", "a/", "  ", "./.."] {
            assert_eq!(file_name(nothing), "download", "{nothing:?}");
        }
        assert_eq!(file_name("a\nb\u{1b}[31m\0.txt"), "a_b_[31m_.txt");
        assert_eq!(file_name("photo\u{202e}gnp.exe"), "photo_gnp.exe");
        assert_eq!(file_name("report.pdf . "), "report.pdf");
        assert_eq!(file_name("👩\u{200d}💻.png"), "👩\u{200d}💻.png");
    }

    #[test]
    fn names_in_addresses_can_be_any_bytes() {
        assert_eq!(unescaped("%C3%A9t%C3%A9.zip"), "été.zip");
        assert_eq!(unescaped("a%FF.zip"), "a\u{fffd}.zip");
        assert_eq!(unescaped("100%.zip"), "100%.zip");
    }

    #[test]
    fn long_names_keep_their_ending() {
        let long = file_name(&format!("{}.tar.gz", "é".repeat(300)));
        assert!(long.len() <= LONGEST && long.ends_with("é.tar.gz"), "{long}");
        assert_eq!(file_name(&format!("a.{}", "b".repeat(300))).len(), LONGEST);
    }

    #[test]
    fn a_directory_webkit_cant_be_told_of_is_refused() {
        use std::os::unix::ffi::OsStrExt;
        let tmp = std::env::temp_dir().join(format!("insulr-download-bytes-test-{}", std::process::id()));
        let dir = tmp.join(std::ffi::OsStr::from_bytes(b"T\xe9l\xe9chargements"));
        assert_eq!(make(&dir, "a.pdf").map_err(|e| e.kind()), Err(io::ErrorKind::InvalidFilename));
        assert!(!dir.exists());
    }

    #[test]
    fn a_name_in_use_gets_a_number() {
        let tmp = std::env::temp_dir().join(format!("insulr-download-test-{}", std::process::id()));
        let dir = tmp.join("Downloads");
        let make = |name| make(&dir, name).unwrap();
        assert_eq!(make("a.pdf"), dir.join("a.pdf"), "the directory is made too");
        std::fs::write(dir.join("a.pdf"), "yours").unwrap();
        assert_eq!(make("a.pdf"), dir.join("a (1).pdf"));
        assert_eq!(make("a.pdf"), dir.join("a (2).pdf"));
        assert_eq!(std::fs::read(dir.join("a.pdf")).unwrap(), b"yours");
        std::os::unix::fs::symlink("nowhere", dir.join("b.tar.gz")).unwrap();
        assert_eq!(make("b.tar.gz"), dir.join("b (1).tar.gz"));
        std::fs::create_dir(dir.join("Makefile")).unwrap();
        assert_eq!(make("Makefile"), dir.join("Makefile (1)"));
        assert!(super::make(&dir.join("a.pdf"), "c").is_err(), "in a file");
        std::fs::remove_dir_all(&tmp).unwrap();
    }
}
