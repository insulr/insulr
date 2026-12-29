//! Copies that programs make, which the desktop may not take as they're
//! made. Mutter and others refuse a selection from any window but the one
//! with the keyboard. Mutter also passes over one, without a word, when the
//! last key or click in the window is older than the selection there is,
//! as after copying in another window and coming back with Alt+Tab. So a
//! copy that's refused is held until a window here has the keyboard, and
//! one made before a key or click there is made again at the first.
//! Something else copied meanwhile stays.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::Duration;

use gtk::prelude::*;
use gtk::{gdk, gio, glib};
use tracing::debug;

use crate::clipboard::TEXT;

/// How long the program or window that has a selection gets to say it.
const READ_WITHIN: Duration = Duration::from_secs(1);
/// How long the desktop gets to say what the selections are, once a window
/// has the keyboard, and to refuse one.
const TOLD_WITHIN: Duration = Duration::from_millis(50);
const REFUSED_WITHIN: Duration = Duration::from_millis(250);

/// What a clipboard has, as far as telling that it changed needs.
#[derive(Debug, PartialEq)]
enum Has {
    Nothing,
    Text(String),
    /// Something else, or what couldn't be read, which is never the same.
    Other,
}

impl Has {
    fn is_still(&self, now: &Has) -> bool {
        self == now && *self != Has::Other
    }
}

enum Until {
    /// A key or a click in the window that has the keyboard. It's on the
    /// clipboard, as far as GDK knows.
    Press,
    /// A window here has the keyboard, with this on the clipboard as it
    /// was before the copy.
    Focus(Rc<Has>),
}

struct Held {
    clipboard: gdk::Clipboard,
    content: gdk::ContentProvider,
    until: Until,
}

thread_local! {
    static HELD: RefCell<Vec<Held>> = RefCell::default();
    /// What each clipboard had at the first copy refused since a window
    /// here had the keyboard. GDK takes it as empty from then on.
    static BEFORE: RefCell<Vec<(gdk::Clipboard, Rc<Has>)>> = RefCell::default();
    /// Whether a key or a button was pressed in a window here since one had
    /// the keyboard.
    static PRESSED: Cell<bool> = const { Cell::new(false) };
    /// How many copies have been made to each clipboard, for a later one
    /// to win.
    static COPIES: RefCell<Vec<(gdk::Clipboard, u64)>> = RefCell::default();
}

/// Follows what `window` needs for the copies held: when it has the
/// keyboard, and the keys and clicks in it.
pub fn watch(window: &impl IsA<gtk::Window>) {
    let window = window.as_ref();
    window.connect_is_active_notify(|window| match window.is_active() {
        true => focused(),
        // Another window here may have it next.
        false => {
            glib::idle_add_local_once(|| {
                if !active() {
                    left();
                }
            });
        }
    });
    let presses = gtk::EventControllerLegacy::new();
    presses.set_propagation_phase(gtk::PropagationPhase::Capture);
    presses.connect_event(|_, event| {
        if matches!(
            event.event_type(),
            gdk::EventType::KeyPress | gdk::EventType::ButtonPress | gdk::EventType::TouchBegin
        ) {
            pressed();
        }
        glib::Propagation::Proceed
    });
    window.add_controller(presses);
}

/// Puts `content`, which a program copied, on `clipboard`, now or once the
/// desktop takes it.
pub fn copy(clipboard: &gdk::Clipboard, content: &impl IsA<gdk::ContentProvider>) {
    let content = content.as_ref();
    let copy = copies(clipboard) + 1;
    COPIES.with_borrow_mut(|copies| {
        copies.retain(|(c, _)| c != clipboard);
        copies.push((clipboard.clone(), copy));
    });
    drop_held(clipboard);
    if !clipboard.display().is::<gdk_wayland::WaylandDisplay>() || active() {
        return put(clipboard, content);
    }
    let (clipboard, content) = (clipboard.clone(), content.clone());
    glib::spawn_future_local(async move {
        let had = before(&clipboard).await;
        if copies(&clipboard) != copy {
            return;
        }
        put(&clipboard, &content);
        glib::timeout_future(REFUSED_WITHIN).await;
        if copies(&clipboard) != copy {
            return;
        }
        // GDK drops what the desktop refuses.
        if clipboard.content().as_ref() == Some(&content) {
            return forget(&clipboard);
        }
        // The program can go before it's wanted, and what it copied with it.
        let Some(content) = taken(&content).await else { return };
        if copies(&clipboard) != copy {
            return;
        }
        if active() {
            return put_unless_changed(&clipboard, &content, &had, copy).await;
        }
        drop_held(&clipboard);
        HELD.with_borrow_mut(|held| held.push(Held { clipboard, content, until: Until::Focus(had) }));
    });
}

fn copies(clipboard: &gdk::Clipboard) -> u64 {
    COPIES.with_borrow(|copies| copies.iter().find(|(c, _)| c == clipboard).map_or(0, |(_, count)| *count))
}

/// What `clipboard` had before the copies the desktop refused.
async fn before(clipboard: &gdk::Clipboard) -> Rc<Has> {
    let known = || BEFORE.with_borrow(|before| before.iter().find(|(c, _)| c == clipboard).map(|(_, had)| had.clone()));
    if let Some(had) = known() {
        return had;
    }
    let had = Rc::new(has(clipboard).await);
    if let Some(earlier) = known() {
        return earlier;
    }
    BEFORE.with_borrow_mut(|before| before.push((clipboard.clone(), had.clone())));
    had
}

fn forget(clipboard: &gdk::Clipboard) {
    BEFORE.with_borrow_mut(|before| before.retain(|(c, _)| c != clipboard));
}

/// Puts `content` on `clipboard`, now that a window here has the keyboard,
/// unless it has changed from what it `had`, or a copy after `copy` was
/// made.
async fn put_unless_changed(clipboard: &gdk::Clipboard, content: &gdk::ContentProvider, had: &Has, copy: u64) {
    glib::timeout_future(TOLD_WITHIN).await;
    if had.is_still(&has(clipboard).await) && copies(clipboard) == copy {
        put(clipboard, content);
    }
}

/// Puts `content` on `clipboard`, and has the first key or click do it
/// again when there's been none since a window had the keyboard.
fn put(clipboard: &gdk::Clipboard, content: &gdk::ContentProvider) {
    if let Err(e) = clipboard.set_content(Some(content)) {
        debug!("a program's copy couldn't be set: {e}");
        return;
    }
    if clipboard.display().is::<gdk_wayland::WaylandDisplay>() && !PRESSED.get() {
        let (clipboard, content) = (clipboard.clone(), content.clone());
        HELD.with_borrow_mut(|held| held.push(Held { clipboard, content, until: Until::Press }));
    }
}

fn drop_held(clipboard: &gdk::Clipboard) {
    HELD.with_borrow_mut(|held| held.retain(|held| held.clipboard != *clipboard));
}

/// Takes those held that `which` says out of `HELD`.
fn take(which: impl Fn(&Until) -> bool) -> Vec<Held> {
    HELD.with_borrow_mut(|held| held.extract_if(.., |held| which(&held.until)).collect())
}

fn active() -> bool {
    gtk::Window::list_toplevels().iter().filter_map(|w| w.downcast_ref::<gtk::Window>()).any(|w| w.is_active())
}

/// A window here has the keyboard: what was copied before then goes on its
/// clipboard, unless that has changed.
fn focused() {
    BEFORE.take();
    for Held { clipboard, content, until } in take(|until| matches!(until, Until::Focus(_))) {
        let Until::Focus(had) = until else { continue };
        let copy = copies(&clipboard);
        glib::spawn_future_local(async move { put_unless_changed(&clipboard, &content, &had, copy).await });
    }
}

/// No window here has the keyboard any more. A copy still to be made again
/// may have been taken or not, and there's no telling whether what's on
/// the clipboard next is newer.
fn left() {
    PRESSED.set(false);
    take(|until| matches!(until, Until::Press));
}

fn pressed() {
    if PRESSED.replace(true) {
        return;
    }
    for held in take(|until| matches!(until, Until::Press)) {
        // Unless another copy here took its place.
        if held.clipboard.content().as_ref() == Some(&held.content) {
            put(&held.clipboard, &held.content);
        }
    }
}

async fn has(clipboard: &gdk::Clipboard) -> Has {
    let formats = clipboard.formats();
    if formats.mime_types().is_empty() && formats.types().is_empty() {
        return Has::Nothing;
    }
    match glib::future_with_timeout(READ_WITHIN, clipboard.read_text_future()).await {
        Ok(Ok(Some(text))) if !text.is_empty() => Has::Text(text.into()),
        _ => Has::Other,
    }
}

/// `content` read from the program that offers it, as text when it's that,
/// else as the first type it offers.
async fn taken(content: &gdk::ContentProvider) -> Option<gdk::ContentProvider> {
    let formats = content.formats();
    let mimes = formats.mime_types();
    // Held here already.
    if mimes.is_empty() {
        return Some(content.clone());
    }
    let mime = mimes.iter().find(|m| m.as_str() == TEXT).or(mimes.first())?.clone();
    let stream = gio::MemoryOutputStream::new_resizable();
    let written = content.write_mime_type_future(&mime, &stream, glib::Priority::DEFAULT);
    if !matches!(glib::future_with_timeout(READ_WITHIN, written).await, Ok(Ok(()))) {
        debug!("a program's copy couldn't be read as {mime}");
        return None;
    }
    stream.close(gio::Cancellable::NONE).ok()?;
    let bytes = stream.steal_as_bytes();
    Some(match std::str::from_utf8(&bytes) {
        Ok(text) if mime == TEXT => gdk::ContentProvider::for_value(&text.to_value()),
        _ => gdk::ContentProvider::for_bytes(&mime, &bytes),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_copy_made_meanwhile_stays() {
        let text = |text: &str| Has::Text(text.into());
        assert!(text("a").is_still(&text("a")));
        assert!(Has::Nothing.is_still(&Has::Nothing));
        assert!(!text("a").is_still(&text("b")));
        assert!(!Has::Nothing.is_still(&text("b")));
        // A picture then and one now could be two.
        assert!(!Has::Other.is_still(&Has::Other));
    }
}
