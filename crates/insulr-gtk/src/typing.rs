//! What Synchronize Input shares: what's typed in one terminal goes to the
//! others `panes::synced_with` has. VTE says what's typed in the built-in
//! terminal, and takes what's typed elsewhere. For Ghostty, Kitty and
//! Alacritty, `insulr terminal attach` does, which they run to show a shell
//! that insulrd keeps, over a connection of its own (see
//! `insulr_core::sharing`).

use std::cell::{Cell, OnceCell, RefCell};
use std::collections::HashMap;
use std::io;
use std::os::fd::{AsFd, AsRawFd};
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::PathBuf;
use std::rc::Rc;
use std::time::Duration;

use glib::{ControlFlow, IOCondition, SourceId};
use glib_unix::unix_fd_add_local;
use gtk::glib;
use gtk::prelude::*;
use insulr_core::sharing::{self, End, LOST, SHARED, THERE, TICKET, TYPED};
use insulr_core::typed::{PASTE_END, Typed};
use insulr_core::{fds, paths, terminals};
use vte::prelude::*;

use crate::data::Key;
use crate::i18n::gettext;
use crate::settings::Settings;
use crate::{app, panes, terminal};

/// How long what connects may take to show its ticket.
const SHOWN_WITHIN: Duration = Duration::from_secs(5);
/// Room kept, in what waits for an attach, for the end of a paste.
const TO_END: usize = 64;

/// Whether a terminal can take part in Synchronize Input.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Sharing {
    Can,
    /// Its shell isn't there yet, or insulrd or the link to it is away.
    Away,
    /// insulrd doesn't keep what runs in it, and nothing else reads what's
    /// typed there.
    Cannot,
}

/// What's shared with the attach a pane's terminal runs, from when the
/// terminal is asked for until the attach has gone.
struct Shared {
    ticket: String,
    /// The connection, once the ticket has been shown.
    end: RefCell<Option<End>>,
    reads: Cell<Option<SourceId>>,
    writes: Cell<Option<SourceId>>,
    shell: Cell<Shell>,
    /// Whether it was told to share what's typed there.
    on: Cell<bool>,
    /// What was typed there, and what it was sent, for whether they end
    /// inside a paste.
    said: RefCell<Typed>,
    sent: RefCell<Typed>,
    /// What was typed elsewhere while its shell is `Gone`.
    held: RefCell<Vec<u8>>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Shell {
    /// Not yet, or not for so long that it takes part no more.
    Absent,
    There,
    /// A moment ago: what's typed elsewhere waits for it. Which time it is
    /// that it went.
    Gone(u32),
}

impl Drop for Shared {
    fn drop(&mut self) {
        // Before the socket they watch closes.
        for watch in [self.reads.take(), self.writes.take()].into_iter().flatten() {
            watch.remove();
        }
        let _ = TICKETS.try_with(|tickets| tickets.borrow_mut().remove(&self.ticket));
    }
}

const SHARING: Key<Shared> = Key::new("insulr-shared-typing");

thread_local! {
    /// Where attach connects, once the first ticket was made. `None` when it
    /// can't.
    static SOCKET: OnceCell<Option<PathBuf>> = const { OnceCell::new() };
    /// The tickets nothing has shown yet, and the panes they're for.
    static TICKETS: RefCell<HashMap<String, glib::WeakRef<gtk::Widget>>> = RefCell::default();
    /// While a built-in terminal types what was typed in another, which
    /// its own `commit` says again.
    static FORWARDING: Cell<bool> = const { Cell::new(false) };
}

/// Whether what a built-in terminal says is typed in it now was typed in
/// another.
pub fn forwarding() -> bool {
    FORWARDING.get()
}

/// The variable that lets the attach which the terminal of the pane `leaf`
/// is about to run take part in Synchronize Input. What ran there before
/// takes no part any more.
pub fn ticket(leaf: &gtk::Widget) -> Option<(String, String)> {
    let path = SOCKET.with(|socket| {
        let listens = || listen().inspect_err(|e| eprintln!("insulr: can't share what's typed in terminals: {e}")).ok();
        socket.get_or_init(listens).clone()
    })?;
    let ticket = terminals::new_token().ok()?;
    SHARING.set(
        leaf,
        Shared {
            ticket: ticket.clone(),
            end: RefCell::default(),
            reads: Cell::default(),
            writes: Cell::default(),
            shell: Cell::new(Shell::Absent),
            on: Cell::default(),
            said: RefCell::default(),
            sent: RefCell::default(),
            held: RefCell::default(),
        },
    );
    let value = sharing::var_value(&ticket, &path);
    TICKETS.with_borrow_mut(|tickets| tickets.insert(ticket, leaf.downgrade()));
    Some((sharing::VAR.into(), value))
}

/// Insulr has closed: nothing connects any more.
pub fn stop() {
    if let Some(path) = SOCKET.with(|socket| socket.get().cloned().flatten()) {
        let _ = std::fs::remove_file(path);
    }
}

/// Listens for the attaches of this Insulr's terminals, and says where.
fn listen() -> io::Result<PathBuf> {
    let path = paths::private_runtime_dir().map_err(io::Error::other)?.join(format!("typing-{}", std::process::id()));
    let _ = std::fs::remove_file(&path);
    let listener = UnixListener::bind(&path)?;
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600))?;
    listener.set_nonblocking(true)?;
    let you = rustix::process::geteuid().as_raw();
    unix_fd_add_local(listener.as_raw_fd(), IOCondition::IN, move |_, _| {
        while let Ok((socket, _)) = listener.accept() {
            if fds::peer(&socket).is_ok_and(|peer| peer.uid == you)
                && let Err(e) = admit(socket)
            {
                eprintln!("insulr: can't share what's typed in a terminal: {e}");
            }
        }
        ControlFlow::Continue
    });
    Ok(path)
}

/// Waits for `socket` to show a ticket, for the pane it's of to take it on.
fn admit(socket: UnixStream) -> io::Result<()> {
    let fd = socket.as_raw_fd();
    let end = Rc::new(RefCell::new(Some(End::new(socket)?)));
    let late = end.clone();
    unix_fd_add_local(fd, IOCondition::IN, move |_, _| {
        let read = end.borrow_mut().as_mut().map(End::read);
        match read {
            Some(Ok(frames)) if frames.is_empty() => return ControlFlow::Continue,
            Some(Ok(frames)) => {
                if let Some(end) = end.take() {
                    welcome(end, frames);
                }
            }
            _ => drop(end.take()),
        }
        ControlFlow::Break
    });
    // Reading then says that it has gone.
    glib::timeout_add_local_once(SHOWN_WITHIN, move || {
        if let Some(end) = &*late.borrow() {
            let _ = rustix::net::shutdown(end, rustix::net::Shutdown::Both);
        }
    });
    Ok(())
}

/// Takes `end` on for the pane whose ticket is the first of `frames`. That
/// ticket is of no more use.
fn welcome(end: End, frames: Vec<(u8, Vec<u8>)>) {
    let mut frames = frames.into_iter();
    let Some((TICKET, ticket)) = frames.next() else { return };
    let taken = |ticket: &str| TICKETS.with_borrow_mut(|tickets| tickets.remove(ticket));
    let Some(leaf) = std::str::from_utf8(&ticket).ok().and_then(taken).and_then(|leaf| leaf.upgrade()) else { return };
    let Some(shared) = SHARING.shared(&leaf).filter(|shared| shared.ticket.as_bytes() == ticket) else { return };
    let (weak, pane) = (Rc::downgrade(&shared), leaf.downgrade());
    let reads = unix_fd_add_local(end.as_fd().as_raw_fd(), IOCondition::IN, move |_, _| {
        let Some((shared, leaf)) = weak.upgrade().zip(pane.upgrade()) else { return ControlFlow::Break };
        let read = shared.end.borrow_mut().as_mut().map(End::read);
        match read {
            Some(Ok(frames)) => {
                for (kind, payload) in frames {
                    shared.told(&leaf, kind, &payload);
                }
            }
            // It has ended, or runs its program in the terminal itself.
            _ => {
                if shared.said.borrow().in_paste() {
                    typed(&leaf, PASTE_END);
                }
                SHARING.remove(&leaf);
                panes::sync_soon(&leaf);
            }
        }
        ControlFlow::Continue
    });
    shared.reads.set(Some(reads));
    *shared.end.borrow_mut() = Some(end);
    for (kind, payload) in frames {
        shared.told(&leaf, kind, &payload);
    }
}

impl Shared {
    /// What the attach in the pane `leaf` says.
    fn told(self: &Rc<Self>, leaf: &gtk::Widget, kind: u8, payload: &[u8]) {
        match (kind, payload) {
            (TYPED, _) => {
                self.said.borrow_mut().take(payload);
                typed(leaf, payload);
            }
            (THERE, [1]) => {
                let took_part = self.can();
                self.shell.set(Shell::There);
                let held = self.held.take();
                if !held.is_empty() {
                    self.send(&held);
                }
                if !took_part {
                    panes::sync_soon(leaf);
                }
            }
            (THERE, _) => self.gone(leaf),
            (LOST, _) => self.left_out(leaf),
            _ => {}
        }
    }

    /// The shell is away. What's typed elsewhere waits for it, but not for
    /// long: typed late, it would come as a surprise.
    fn gone(self: &Rc<Self>, leaf: &gtk::Widget) {
        thread_local! {
            static TIMES: Cell<u32> = const { Cell::new(0) };
        }
        let gone = Shell::Gone(TIMES.replace(TIMES.get().wrapping_add(1)));
        self.shell.set(gone);
        let (shared, leaf) = (Rc::downgrade(self), leaf.downgrade());
        glib::timeout_add_local_once(sharing::WAITS, move || {
            let shared = shared.upgrade().filter(|shared| shared.shell.get() == gone);
            if let Some((shared, leaf)) = shared.zip(leaf.upgrade()) {
                shared.left_out(&leaf);
            }
        });
    }

    /// The shell is away for longer than what's typed elsewhere waits.
    fn left_out(self: &Rc<Self>, leaf: &gtk::Widget) {
        self.held.take();
        self.cut_off();
        self.shell.set(Shell::Absent);
        panes::sync_soon(leaf);
    }

    fn can(&self) -> bool {
        self.shell.get() != Shell::Absent
    }

    /// Has the shell get `bytes`, once it's there and has read what came
    /// before. False when too much waits already, for it to get none of
    /// this.
    fn takes(self: &Rc<Self>, bytes: &[u8]) -> bool {
        match self.shell.get() {
            Shell::Absent => true,
            Shell::There => {
                let room = self.end.borrow().as_ref().is_none_or(|end| bytes.len() + TO_END <= end.room());
                room && self.send(bytes)
            }
            Shell::Gone(_) => {
                let mut held = self.held.borrow_mut();
                let room = held.len() + bytes.len() + TO_END <= sharing::MOST;
                if room {
                    held.extend_from_slice(bytes);
                }
                room
            }
        }
    }

    /// Its shell gets no more of what's typed elsewhere. What it had of a
    /// paste has to end, or all that's typed there next would be of it.
    fn cut_off(self: &Rc<Self>) {
        let mut got = self.sent.borrow().clone();
        if let Shell::Gone(_) = self.shell.get() {
            let mut held = self.held.borrow_mut();
            got.take(&held);
            if got.in_paste() {
                held.extend_from_slice(PASTE_END);
            }
        } else if got.in_paste() {
            self.send(PASTE_END);
        }
    }

    fn send(self: &Rc<Self>, bytes: &[u8]) -> bool {
        let sent = self.tell(TYPED, bytes);
        if sent {
            self.sent.borrow_mut().take(bytes);
        }
        sent
    }

    /// Tells the attach `payload`, once it reads.
    fn tell(self: &Rc<Self>, kind: u8, payload: &[u8]) -> bool {
        let mut end = self.end.borrow_mut();
        let Some(end) = end.as_mut() else { return true };
        let told = end.send(kind, payload).is_ok();
        let writes = self.writes.take();
        let writes = writes.or_else(|| {
            let shared = Rc::downgrade(self);
            end.has_unsent().then(|| {
                unix_fd_add_local(end.as_fd().as_raw_fd(), IOCondition::OUT, move |_, _| {
                    let Some(shared) = shared.upgrade() else { return ControlFlow::Break };
                    if let Some(end) = &mut *shared.end.borrow_mut()
                        && end.flush().is_ok()
                        && end.has_unsent()
                    {
                        return ControlFlow::Continue;
                    }
                    shared.writes.take();
                    ControlFlow::Break
                })
            })
        });
        self.writes.set(writes);
        told
    }
}

/// Whether the terminal of the pane `leaf` can take part, for one that
/// isn't the built-in one.
pub fn sharing(leaf: &gtk::Widget) -> Sharing {
    match SHARING.shared(leaf) {
        Some(shared) if shared.can() => Sharing::Can,
        Some(_) => Sharing::Away,
        None => Sharing::Cannot,
    }
}

/// Has what's typed in the pane `leaf`, whose terminal isn't the built-in
/// one, be shared while `on`: it takes part in its tab's synchronized input.
pub fn share(leaf: &gtk::Widget, on: bool) {
    if let Some(shared) = SHARING.shared(leaf)
        && shared.end.borrow().is_some()
        && shared.on.replace(on) != on
    {
        shared.tell(SHARED, &[on.into()]);
    }
}

/// Types `bytes`, which were typed in the pane `leaf`, in the other
/// terminals taking part. One that hasn't read what came before for so long
/// that no more can wait is left out from then on.
pub fn typed(leaf: &gtk::Widget, bytes: &[u8]) {
    let Some(settings) = settings_of(leaf) else { return };
    let scope = settings.borrow().sync_scope;
    for other in panes::synced_with(leaf, scope, &|other| in_profile(other, &settings)) {
        if let Some(term) = panes::find::<vte::Terminal>(&other) {
            FORWARDING.set(true);
            term.feed_child(bytes);
            FORWARDING.set(false);
        } else if let Some(shared) = SHARING.shared(&other)
            && !shared.takes(bytes)
        {
            shared.cut_off();
            panes::leave_unsynced(&other);
            let said = match panes::number(&other) {
                Some(n) => {
                    gettext!("Pane {n} is left out of synchronized input, as it doesn't read what's typed.", n)
                }
                None => gettext("A pane is left out of synchronized input, as it doesn't read what's typed."),
            };
            app::toast(&other, &said);
        }
    }
}

/// Whether the pane `leaf` is of the profile whose settings `settings` are.
pub fn in_profile(leaf: &gtk::Widget, settings: &Rc<RefCell<Settings>>) -> bool {
    settings_of(leaf).is_some_and(|own| Rc::ptr_eq(&own, settings))
}

/// The settings of the profile of the terminal pane `leaf`.
fn settings_of(leaf: &gtk::Widget) -> Option<Rc<RefCell<Settings>>> {
    terminal::shared_of(leaf).map(|shared| shared.settings.clone()).or_else(|| app::settings_of(leaf))
}
