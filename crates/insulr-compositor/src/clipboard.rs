//! The GTK side of the clipboard, the primary selection and drag data.
//! A client's offer becomes a `GdkContentProvider` that reads from the
//! client when GTK asks; the host's clipboard is offered to clients with its
//! MIME types and read through `GdkClipboard` when a client pastes.

use std::cell::RefCell;
use std::os::fd::OwnedFd;
use std::rc::{Rc, Weak};
use std::time::Duration;

use gtk::prelude::*;
use gtk::subclass::prelude::*;
use gtk::{gdk, gio, glib};
use insulr_keeper::proto::{Fd, Request, Target};
use tracing::debug;

use crate::copies;
use crate::files::{self, FileMap, HostFiles};
use crate::link::Link;

pub const TEXT: &str = "text/plain;charset=utf-8";
/// Names for UTF-8 text that older and X11-minded clients look for.
pub const TEXT_ALIASES: [&str; 4] = ["text/plain", "UTF8_STRING", "STRING", "TEXT"];

/// How long the desktop gets to say what its selections are as Insulr
/// starts.
const TOLD_WITHIN: Duration = Duration::from_secs(1);

/// Where a provider's data comes from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Origin {
    Selection(Target),
    Drag,
}

pub fn pipe() -> std::io::Result<(OwnedFd, OwnedFd)> {
    let (read, write) = std::io::pipe()?;
    Ok((read.into(), write.into()))
}

/// The MIME types to offer clients for host content.
pub fn host_mimes(formats: &gdk::ContentFormats) -> Vec<String> {
    let formats = formats.clone().union_serialize_mime_types();
    let mut mimes: Vec<String> = formats.mime_types().iter().map(|m| m.to_string()).collect();
    let text = mimes.iter().any(|m| m == TEXT || TEXT_ALIASES.contains(&m.as_str()))
        || formats.contains_type(glib::Type::STRING);
    if text {
        for m in std::iter::once(TEXT).chain(TEXT_ALIASES) {
            if !mimes.iter().any(|x| x == m) {
                mimes.push(m.to_string());
            }
        }
    }
    mimes
}

/// The type to ask GTK for when a client wants `mime`: an alias for text
/// becomes the canonical type when the host doesn't offer the alias itself.
pub fn host_mime_for(formats: &gdk::ContentFormats, mime: &str) -> String {
    if formats.contain_mime_type(mime) {
        return mime.to_string();
    }
    if TEXT_ALIASES.contains(&mime) || mime == TEXT {
        return TEXT.to_string();
    }
    mime.to_string()
}

/// The client type to read when GTK asks for `mime`.
fn client_mime_for(offered: &[String], mime: &str) -> Option<String> {
    if offered.iter().any(|m| m == mime) {
        return Some(mime.to_string());
    }
    if mime == TEXT || TEXT_ALIASES.contains(&mime) {
        return std::iter::once(TEXT)
            .chain(TEXT_ALIASES)
            .find(|alias| offered.iter().any(|m| m == alias))
            .map(str::to_string);
    }
    None
}

/// Copy `input` to the client's `fd`, then close both.
pub fn copy_to_fd(input: gio::InputStream, fd: OwnedFd) {
    let output = gio_unix::OutputStream::take_fd(fd);
    glib::spawn_future_local(async move {
        let flags = gio::OutputStreamSpliceFlags::CLOSE_SOURCE | gio::OutputStreamSpliceFlags::CLOSE_TARGET;
        if let Err(e) = output.splice_future(&input, flags, glib::Priority::DEFAULT).await {
            debug!("data transfer to a client failed: {e}");
        }
    });
}

mod imp {
    use super::*;

    #[derive(Default)]
    pub struct ClientProvider {
        pub link: RefCell<Weak<Link>>,
        pub origin: RefCell<Option<Origin>>,
        pub mimes: RefCell<Vec<String>>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for ClientProvider {
        const NAME: &'static str = "InsulrClientProvider";
        type Type = super::ClientProvider;
        type ParentType = gdk::ContentProvider;
    }

    impl ObjectImpl for ClientProvider {}

    impl ClientProvider {
        /// The formats of the client's types, with or without those that
        /// are keys into the document portal where it runs.
        pub fn formats_of(&self, portal: bool) -> gdk::ContentFormats {
            let mut builder = gdk::ContentFormatsBuilder::new();
            let mut mimes = self.mimes.borrow().clone();
            if !portal {
                mimes = files::without_portal(mimes);
            }
            for mime in mimes.iter() {
                builder = builder.add_mime_type(mime);
            }
            if client_mime_for(&mimes, TEXT).is_some() && !mimes.iter().any(|m| m == TEXT) {
                builder = builder.add_mime_type(TEXT);
            }
            builder.build()
        }

        /// Have the client write its data as `mime` into `fd`.
        pub fn request(&self, mime: &str, fd: OwnedFd) -> Result<(), &'static str> {
            let link = crate::link::live(&self.link.borrow()).ok_or("the program has gone")?;
            let origin = self.origin.borrow().ok_or("no origin")?;
            let mime = client_mime_for(&self.mimes.borrow(), mime).ok_or("type not offered")?;
            link.request(match origin {
                Origin::Selection(target) => Request::ReadSelection { target, mime, fd: Fd(fd) },
                Origin::Drag => Request::ReadDrag { mime, fd: Fd(fd) },
            });
            Ok(())
        }
    }

    impl ContentProviderImpl for ClientProvider {
        fn formats(&self) -> gdk::ContentFormats {
            // A key into the portal of another computer opens nothing here.
            let mapped = crate::link::live(&self.link.borrow()).is_some_and(|l| l.file_map().is_some());
            self.formats_of(!mapped)
        }

        fn write_mime_type_future(
            &self,
            mime: &str,
            stream: &gio::OutputStream,
            priority: glib::Priority,
        ) -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<(), glib::Error>> + 'static>> {
            let fail = |msg: &str| {
                let err = glib::Error::new(gio::IOErrorEnum::NotSupported, msg);
                Box::pin(async move { Err(err) }) as std::pin::Pin<Box<dyn std::future::Future<Output = _>>>
            };
            let Ok((read, write)) = pipe() else { return fail("no pipe") };
            if let Err(msg) = self.request(mime, write) {
                return fail(msg);
            }
            let input = gio_unix::InputStream::take_fd(read);
            let stream = stream.clone();
            // Text is the program's own, whatever paths it holds.
            let listed = files::Shape::of(mime).filter(|shape| *shape != files::Shape::Text);
            let map = crate::link::live(&self.link.borrow()).and_then(|l| l.file_map());
            Box::pin(async move {
                if let (Some(map), Some(shape)) = (map, listed) {
                    return files::take(&map, shape, input.upcast(), stream, priority).await;
                }
                stream.splice_future(&input, gio::OutputStreamSpliceFlags::CLOSE_SOURCE, priority).await.map(|_| ())
            })
        }
    }
}

glib::wrapper! {
    /// Data a client offers, read from it on demand.
    pub struct ClientProvider(ObjectSubclass<imp::ClientProvider>) @extends gdk::ContentProvider;
}

impl ClientProvider {
    pub fn new(link: &Rc<Link>, origin: Origin, mimes: Vec<String>) -> ClientProvider {
        let provider: ClientProvider = glib::Object::new();
        *provider.imp().link.borrow_mut() = Rc::downgrade(link);
        *provider.imp().origin.borrow_mut() = Some(origin);
        *provider.imp().mimes.borrow_mut() = mimes;
        provider
    }

    /// Whether a client of the compositor behind `link` offers it.
    pub fn is_from(&self, link: &Rc<Link>) -> bool {
        self.imp().link.borrow().upgrade().is_some_and(|l| Rc::ptr_eq(&l, link))
    }

    /// The formats of every type the client offers, as another client of
    /// its compositor can have them.
    pub fn client_formats(&self) -> gdk::ContentFormats {
        self.imp().formats_of(true)
    }

    /// Have the client write its data as `mime` straight into `fd`, which
    /// another client of its compositor reads.
    pub fn send(&self, mime: &str, fd: OwnedFd) {
        if let Err(e) = self.imp().request(mime, fd) {
            debug!("a client's data can't be read as {mime}: {e}");
        }
    }
}

/// Keeps one host clipboard and the clients' matching selection in step.
pub struct Bridge {
    target: Target,
    clipboard: gdk::Clipboard,
    link: Weak<Link>,
    changed: RefCell<Option<glib::SignalHandlerId>>,
    /// Where the programs have the files the host selection holds, for a
    /// compositor that maps them (see `FileMap`).
    files: RefCell<HostFiles>,
    /// Has a client's selection from before Insulr started offered here,
    /// unless the desktop turns out to have one.
    keeping: RefCell<Option<glib::SourceId>>,
}

impl Drop for Bridge {
    fn drop(&mut self) {
        self.stop_keeping();
        if let Some(id) = self.changed.take() {
            self.clipboard.disconnect(id);
        }
    }
}

impl Bridge {
    pub fn new(link: &Rc<Link>, clipboard: gdk::Clipboard, target: Target) -> Rc<Bridge> {
        let bridge = Rc::new(Bridge {
            target,
            clipboard: clipboard.clone(),
            link: Rc::downgrade(link),
            changed: RefCell::new(None),
            files: RefCell::default(),
            keeping: RefCell::default(),
        });
        let weak = Rc::downgrade(&bridge);
        let id = clipboard.connect_changed(move |_| {
            if let Some(bridge) = weak.upgrade() {
                bridge.host_changed();
            }
        });
        *bridge.changed.borrow_mut() = Some(id);
        bridge.host_changed();
        bridge
    }

    /// What a client of ours set the clipboard to, when one did.
    fn ours(&self, link: &Rc<Link>) -> Option<ClientProvider> {
        self.clipboard.content().and_downcast::<ClientProvider>().filter(|p| p.is_from(link))
    }

    /// The host clipboard changed: unless a client of ours set it, offer it
    /// to the clients.
    fn host_changed(&self) {
        self.files.take();
        let Some(link) = crate::link::live(&self.link) else { return };
        if self.ours(&link).is_some() {
            return;
        }
        let mut mimes = host_mimes(&self.clipboard.formats());
        if link.file_map().is_some() {
            mimes = files::without_portal(mimes);
        }
        if mimes.is_empty() {
            return;
        }
        if self.left_by_another() {
            return;
        }
        self.stop_keeping();
        link.request(Request::HostSelection { target: self.target, mimes });
    }

    /// What the clipboard has is a client's whose compositor has gone from
    /// here, as when its window was closed: there's nothing to read.
    fn left_by_another(&self) -> bool {
        let provider = self.clipboard.content().and_downcast::<ClientProvider>();
        provider.is_some_and(|p| crate::link::live(&p.imp().link.borrow()).is_none())
    }

    fn stop_keeping(&self) {
        if let Some(timer) = self.keeping.take() {
            timer.remove();
        }
    }

    /// A client took the selection before Insulr started, or before this
    /// profile was opened, and has it still. What the desktop has is newer:
    /// it takes the client's place (see `host_changed`). What that is isn't
    /// known at once.
    pub fn client_kept(self: &Rc<Self>, mimes: Vec<String>) {
        self.host_changed();
        let has = self.clipboard.formats();
        let nothing = has.mime_types().is_empty() && has.types().is_empty();
        if !nothing && !self.left_by_another() {
            return;
        }
        let weak = Rc::downgrade(self);
        let timer = glib::timeout_add_local_once(TOLD_WITHIN, move || {
            if let Some(bridge) = weak.upgrade() {
                bridge.keeping.take();
                bridge.client_set(mimes);
            }
        });
        if let Some(old) = self.keeping.replace(Some(timer)) {
            old.remove();
        }
    }

    /// A client took the selection.
    pub fn client_set(&self, mimes: Vec<String>) {
        self.stop_keeping();
        let Some(link) = crate::link::live(&self.link) else { return };
        let provider = ClientProvider::new(&link, Origin::Selection(self.target), mimes);
        copies::copy(&self.clipboard, &provider);
    }

    /// The client's selection went away; so does what GTK holds of it.
    pub fn client_gone(&self) {
        self.stop_keeping();
        let Some(link) = crate::link::live(&self.link) else { return };
        if self.ours(&link).is_some() {
            let _ = self.clipboard.set_content(None::<&gdk::ContentProvider>);
        }
    }

    /// The compositor began or stopped mapping files (see `FileMap`): what
    /// is offered, to the clients or to GTK, is offered again as it is to
    /// be now.
    pub fn remapped(&self) {
        let Some(link) = crate::link::live(&self.link) else { return };
        match self.ours(&link) {
            Some(provider) => provider.content_changed(),
            None => self.host_changed(),
        }
    }

    /// A client pastes the host's selection.
    pub fn read_host(&self, mime: String, fd: OwnedFd) {
        let map = crate::link::live(&self.link).and_then(|l| l.file_map());
        if let Some(map) = map
            && files::holds_files(&self.clipboard.formats())
            && files::Shape::of(&mime).is_some()
        {
            let (clipboard, plain) = (self.clipboard.clone(), self.clipboard.clone());
            let held = self.files.borrow().clone();
            held.send(mime, fd, move || host_files(clipboard, map), move |mime, fd| read_plain(&plain, mime, fd));
            return;
        }
        read_plain(&self.clipboard, mime, fd);
    }
}

/// Where the programs have the files `clipboard` holds, which is the host's.
async fn host_files(clipboard: gdk::Clipboard, map: Rc<FileMap>) -> files::Answer {
    let list = clipboard.read_value_future(gdk::FileList::static_type(), glib::Priority::DEFAULT).await;
    // A file manager's own list says whether it cut them. One from this
    // process isn't read: another compositor's programs would be asked for
    // their files a second time.
    let copied = match clipboard.is_local() {
        true => None,
        false => clipboard.read_future(&files::COPIED_FILES, glib::Priority::DEFAULT).await.ok(),
    };
    let cut = match copied {
        Some((input, _)) => files::cut(input).await,
        None => false,
    };
    files::give(&map, list, cut).await
}

/// Write the host's selection on `clipboard` to `fd` as `mime`, as it is.
fn read_plain(clipboard: &gdk::Clipboard, mime: String, fd: OwnedFd) {
    let formats = clipboard.formats();
    let wanted = host_mime_for(&formats, &mime);
    if wanted == TEXT && !formats.contain_mime_type(TEXT) {
        // GTK-local text has a type rather than a MIME type
        clipboard.read_text_async(None::<&gio::Cancellable>, move |text| {
            let text = text.ok().flatten().map(|t| t.to_string()).unwrap_or_default();
            let bytes = glib::Bytes::from_owned(text.into_bytes());
            copy_to_fd(gio::MemoryInputStream::from_bytes(&bytes).upcast(), fd);
        });
        return;
    }
    clipboard.read_async(
        &[wanted.as_str()],
        glib::Priority::DEFAULT,
        None::<&gio::Cancellable>,
        move |res| match res {
            Ok((input, _)) => copy_to_fd(input, fd),
            Err(e) => debug!("reading the host clipboard failed: {e}"),
        },
    );
}
