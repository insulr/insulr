//! Terminals that the insulrd of another machine keeps, which panes here
//! show through a link (see `insulr_core::hosts`): the shell of a
//! connection kept there, the panes opened beside one, and every terminal
//! of an Insulr that `insulr host open` started for a host. What runs in
//! them runs there, where this machine's `/proc` can't see it, so the
//! insulrd there is asked (`Request::Process`) every few seconds while the
//! pane is open, and what needs to know reads its last answer without
//! waiting on the link. While this Insulr shows terminals of a host, it
//! answers what's asked at that host's insulrd from them (see
//! `answers::listen_at`), and follows what their agents say there (see
//! `agents::follow_at`).

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::net::Shutdown;
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::rc::{Rc, Weak};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock, PoisonError};
use std::time::Duration;

use gtk::prelude::*;
use gtk::{gio, glib};
use insulr_core::api::{Client, Request};
use insulr_core::connections::Launch;
use insulr_core::hosts::{self, Host};
use insulr_core::terminals::{self, Process};

use crate::i18n::{Text, gettext, gettext_noop, pgettext};

/// How often what runs in a far terminal is asked for, while its pane is
/// open.
const LOOK_EVERY: Duration = Duration::from_secs(2);
/// How long the insulrd there has to say.
const SAYS_WITHIN: Duration = Duration::from_secs(3);

/// The host whose insulrd this Insulr uses in place of this machine's,
/// when `insulr host open` started it.
static SHOWN: OnceLock<Option<Host>> = OnceLock::new();

/// Learns from its environment whether `insulr host open` started this
/// Insulr, and for which host: before any other thread starts, as what
/// this machine keeps for the host goes under the host's name.
pub fn init() {
    let socket = std::env::var_os(insulr_core::paths::SOCKET_VAR).filter(|socket| !socket.is_empty());
    let shown = std::env::var(hosts::HOST_VAR)
        .ok()
        .filter(|name| !name.is_empty() && socket.is_some())
        .and_then(|name| Host::named(&name).ok());
    if let Some(host) = &shown {
        insulr_core::paths::set_machine_name(&host.machine().unwrap_or_else(|| host.name.clone()));
    }
    let _ = SHOWN.set(shown);
}

/// The host this Insulr shows, when `insulr host open` started it for one.
pub fn shown() -> Option<&'static Host> {
    SHOWN.get()?.as_ref()
}

/// Leaves out of `launch`, which a host's insulrd sent, what it would run
/// on this computer: its remote_sh, tunnel and forward commands, waypipe's
/// options and sound. What this computer's own sources say for the
/// connection's command is used instead (see
/// `insulr_core::connections::remote_sh_of`).
pub fn ours(launch: &mut Launch) {
    launch.remote_sh.clear();
    launch.tunnel.clear();
    launch.forward.clear();
    launch.waypipe.clear();
    launch.sound = false;
}

/// The application id this Insulr has on the desktop and the session bus:
/// one of its own for each host an Insulr shows, so that it's apart from
/// this machine's Insulr and from those of other hosts. The id it gives
/// insulrd, and its panes in `INSULR_APP_ID`, stays `crate::APP_ID`, which
/// is what `insulr` there asks for.
pub fn app_id() -> String {
    match shown() {
        Some(host) => {
            let name: String = host.name.chars().map(|c| if c.is_ascii_alphanumeric() { c } else { '_' }).collect();
            format!("{}.host_{name}", crate::APP_ID)
        }
        None => crate::APP_ID.to_string(),
    }
}

/// What the window calls this Insulr: with the host it shows, if it shows
/// one.
pub fn app_name() -> String {
    match shown() {
        Some(host) => gettext!("Insulr on {machine}", machine = host.name),
        None => "Insulr".into(),
    }
}

/// Where the Host view's terminals run, under its name in the sidebar.
pub fn host_detail() -> String {
    match shown() {
        Some(host) => host.name.clone(),
        // Translators: Under the name of the Host view.
        None => pgettext("under a name", "this computer"),
    }
}

/// What the meter of this machine's usage is called: Host, unless the Host
/// view shows another machine.
pub fn meter_name() -> String {
    if shown().is_some() { gettext("This computer") } else { "Host".into() }
}

/// What an Insulr that shows a host says of the panes that aren't
/// terminals, which run where it does.
// Translators: Its is the other machine's, and here is this computer.
pub const RUNS_HERE: Text = gettext_noop("Its terminals run there; applications, browsers, and viewers here");

/// The socket here that reaches the insulrd of `host`.
fn socket_for(host: &str) -> PathBuf {
    match shown() {
        Some(shown) if shown.name == host => insulr_core::paths::daemon_socket(),
        _ => Host::named(host).map(|host| host.socket()).unwrap_or_default(),
    }
}

/// A pane's terminal, which the insulrd of `host` keeps as `id`.
pub struct Far {
    pub host: String,
    pub id: String,
    socket: PathBuf,
    leaf: glib::WeakRef<gtk::Widget>,
    /// What runs in it, as the insulrd there last said.
    process: RefCell<Option<Process>>,
    looking: Cell<bool>,
    /// Whether the insulrd there answered when last asked; `None` until
    /// it's been asked.
    answered: Cell<Option<bool>>,
    /// What answers there for this Insulr while it shows the terminal.
    _held: Option<Rc<Held>>,
}

thread_local! {
    static SHOWING: RefCell<Vec<Weak<Far>>> = RefCell::default();
    static HELD: RefCell<HashMap<String, Weak<Held>>> = RefCell::default();
}

impl Far {
    /// Terminal `id` of `host`'s insulrd, which the pane `leaf` shows from
    /// now on.
    pub fn new(host: &str, id: &str, leaf: &gtk::Widget) -> Rc<Far> {
        let socket = socket_for(host);
        // An Insulr of a host answers at that host's insulrd already, as
        // its own.
        let held = shown().is_none().then(|| hold(host, &socket));
        let far = Rc::new(Far {
            host: host.to_string(),
            id: id.to_string(),
            socket,
            leaf: leaf.downgrade(),
            process: RefCell::default(),
            looking: Cell::new(false),
            answered: Cell::new(None),
            _held: held,
        });
        far.mark();
        SHOWING.with_borrow_mut(|showing| {
            showing.retain(|far| far.strong_count() > 0);
            showing.push(Rc::downgrade(&far));
        });
        far.look();
        let weak = Rc::downgrade(&far);
        glib::timeout_add_local(LOOK_EVERY, move || match weak.upgrade() {
            Some(far) => {
                far.look();
                glib::ControlFlow::Continue
            }
            None => glib::ControlFlow::Break,
        });
        far
    }

    /// Asks the insulrd there what runs in the terminal, unless it's
    /// being asked already. While it can't say, what it said last stands.
    fn look(self: &Rc<Self>) {
        if self.looking.replace(true) {
            return;
        }
        let (socket, id, weak) = (self.socket.clone(), self.id.clone(), Rc::downgrade(self));
        glib::spawn_future_local(async move {
            let looked = gio::spawn_blocking(move || {
                let mut client = Client::connect_at(&socket)?;
                client.set_timeout(SAYS_WITHIN)?;
                client.process(&id)
            })
            .await;
            let Some(far) = weak.upgrade() else { return };
            far.looking.set(false);
            let answered = matches!(looked, Ok(Ok(_)));
            if let Ok(Ok(process)) = looked {
                *far.process.borrow_mut() = Some(process);
            }
            if far.answered.replace(Some(answered)) != Some(answered) {
                far.mark();
            }
        });
    }

    /// Shows in its pane's header that the shell runs on the host, and
    /// whether the link to it is up, as last asked. An Insulr of a host
    /// says that of every terminal in its window instead.
    fn mark(&self) {
        let Some(leaf) = self.leaf.upgrade() else { return };
        if shown().is_some() {
            return;
        }
        let mark = match crate::panes::tool(&leaf, MARK) {
            Some(mark) => mark,
            None => {
                let image =
                    gtk::Image::builder().css_classes([MARK, "dim-label"]).margin_start(4).margin_end(4).build();
                crate::panes::add_tool(&leaf, &image);
                image.upcast()
            }
        };
        let Some(image) = mark.downcast_ref::<gtk::Image>() else { return };
        let (icon, tooltip) = match self.answered.get() {
            Some(false) => (
                "network-wired-disconnected-symbolic",
                gettext!(
                    "The link to {machine} is down. The shell there keeps running until it's back.",
                    machine = self.host
                ),
            ),
            _ => (
                crate::connection::KEPT_ICON,
                gettext!(
                    // Translators: Its is the pane's.
                    "Its shell runs on {host}, and keeps running when the connection drops. Closing the pane ends it.",
                    host = self.host
                ),
            ),
        };
        image.set_icon_name(Some(icon));
        image.set_tooltip_text(Some(&tooltip));
        image.set_visible(true);
    }

    /// What has the terminal while that isn't its shell (see
    /// `Process::busy_with`), as last said.
    pub fn busy(&self) -> Option<String> {
        self.process.borrow().as_ref()?.busy_with()
    }

    /// The name of the program the terminal was opened for, `words`, unless
    /// that's a shell, as last said.
    pub fn opened_program(&self, words: &[String]) -> Option<String> {
        self.process.borrow().as_ref()?.running().filter(|_| !terminals::is_shell(words))
    }

    /// The name of the program the terminal was started with, as it is
    /// now.
    pub fn program(&self) -> Option<String> {
        self.process.borrow().as_ref()?.name()
    }

    /// The directory there of its shell, or with `editor`, of the editor
    /// it runs.
    pub fn directory(&self, editor: bool) -> Option<String> {
        let process = self.process.borrow();
        let process = process.as_ref()?;
        let dir = if editor { process.editor_cwd.as_ref().or(process.cwd.as_ref()) } else { process.cwd.as_ref() };
        dir?.to_str().map(String::from)
    }

    /// Ends the terminal there, as its pane closing does. On a thread of
    /// its own, so that a link that has gone holds nothing up.
    pub fn close(&self) {
        let (socket, id) = (self.socket.clone(), self.id.clone());
        std::thread::spawn(move || {
            let Ok(mut client) = Client::connect_at(&socket) else { return };
            let _ = client.set_timeout(SAYS_WITHIN);
            let _ = client.call(&Request::CloseTerminal { id });
        });
    }

    /// Tells the insulrd there that someone has seen the terminal (see
    /// `agents::seen`).
    pub fn seen(&self) {
        let (socket, id) = (self.socket.clone(), self.id.clone());
        std::thread::spawn(move || {
            let Ok(mut client) = Client::connect_at(&socket) else { return };
            let _ = client.set_timeout(SAYS_WITHIN);
            let _ = client.call(&Request::Seen { id });
        });
    }
}

impl Drop for Far {
    /// Its pane's header stops saying that its shell runs there, unless the
    /// pane shows another terminal there now.
    fn drop(&mut self) {
        let Some(leaf) = self.leaf.upgrade() else { return };
        glib::idle_add_local_once(move || {
            if !showing().iter().any(|far| far.leaf.upgrade().as_ref() == Some(&leaf)) {
                crate::panes::show_tool(&leaf, MARK, false);
            }
        });
    }
}

/// The CSS class of what a pane's header shows while its terminal is one
/// that another machine keeps.
const MARK: &str = "far-mark";

/// The far terminals the panes here show, while they're open.
fn showing() -> Vec<Rc<Far>> {
    SHOWING.with_borrow(|showing| showing.iter().filter_map(Weak::upgrade).collect())
}

/// The pane that shows terminal `id` of `host`'s insulrd, if one here does.
pub fn pane_of(host: &str, id: &str) -> Option<gtk::Widget> {
    showing().into_iter().find(|far| far.host == host && far.id == id).and_then(|far| far.leaf.upgrade())
}

/// The far terminal `id`, when a pane here shows it.
pub fn terminal(id: &str) -> Option<Rc<Far>> {
    showing().into_iter().find(|far| far.id == id)
}

/// What keeps this Insulr answering at a host's insulrd, and following
/// its agents, for as long as a pane here shows a terminal kept there.
pub struct Held {
    stop: Stop,
}

impl Drop for Held {
    fn drop(&mut self) {
        self.stop.set();
    }
}

/// What the threads that keep connections to a host's insulrd for `Held`
/// look at to know when to stop, with those connections, which stopping
/// closes at once.
#[derive(Clone, Default)]
pub struct Stop {
    stopped: Arc<AtomicBool>,
    open: Arc<Mutex<HashMap<&'static str, UnixStream>>>,
}

impl Stop {
    pub fn is_set(&self) -> bool {
        self.stopped.load(Ordering::SeqCst)
    }

    fn set(&self) {
        self.stopped.store(true, Ordering::SeqCst);
        for stream in self.open.lock().unwrap_or_else(PoisonError::into_inner).drain().map(|(_, stream)| stream) {
            let _ = stream.shutdown(Shutdown::Both);
        }
    }

    /// Keeps `stream`, the connection of the thread called `name`, for
    /// closing when this is set, in place of the one it had before.
    pub fn keep(&self, name: &'static str, stream: &UnixStream) {
        let Ok(stream) = stream.try_clone() else { return };
        let mut open = self.open.lock().unwrap_or_else(PoisonError::into_inner);
        if self.is_set() {
            let _ = stream.shutdown(Shutdown::Both);
            return;
        }
        open.insert(name, stream);
    }
}

/// What answers at the insulrd of `host`, whose socket here is `socket`,
/// while what's returned is kept: one for each host, however many panes
/// show its terminals.
fn hold(host: &str, socket: &std::path::Path) -> Rc<Held> {
    if let Some(held) = HELD.with_borrow(|held| held.get(host).and_then(Weak::upgrade)) {
        return held;
    }
    let held = Rc::new(Held { stop: Stop::default() });
    crate::answers::listen_at(host, socket.to_path_buf(), held.stop.clone());
    crate::agents::follow_at(socket.to_path_buf(), held.stop.clone());
    HELD.with_borrow_mut(|all| {
        all.retain(|_, held| held.strong_count() > 0);
        all.insert(host.to_string(), Rc::downgrade(&held));
    });
    held
}

/// For the pane `leaf`: whether the insulrd of another machine keeps its
/// terminal, shown by the built-in terminal or another, and if so, the
/// host, by its name here, the terminal's id there, and what `restore`
/// makes the pane again from. The terminals of an Insulr that shows a
/// host are its own insulrd's, and aren't these.
pub fn far_of(leaf: &gtk::Widget) -> Option<(String, String, serde_json::Value)> {
    let (host, terminal, saved) = crate::terminal::far_saved(leaf).or_else(|| crate::app::far_saved(leaf))?;
    Some((host, terminal, serde_json::to_value(saved).ok()?))
}

/// The pane `far_of` described, made again where `env` says: showing
/// terminal `terminal` of `host` again, or once that has ended, a new one
/// there with its id, and for a connection kept there, as that
/// connection's. A link that's down comes up in the pane, which asks there
/// for what ssh needs.
pub fn restore(env: &crate::connection::Env, host: &str, terminal: &str, saved: &serde_json::Value) -> gtk::Widget {
    let saved = serde_json::from_value::<crate::terminal::Saved>(saved.clone()).ok();
    let launch = saved
        .as_ref()
        .and_then(|saved| saved.program.as_ref())
        .and_then(|program| (program.kind == crate::panes::Kind::Connection).then(|| program.launch.clone()).flatten());
    if let Some(launch) = launch {
        return crate::connection::restore_far(env, launch, terminal);
    }
    let there = crate::terminal::There { host: host.to_string(), id: Some(terminal.to_string()) };
    let saved = saved.unwrap_or_else(|| crate::terminal::Saved {
        app: crate::APP_ID.into(),
        view: env.terminal.view.clone(),
        program: None,
        env: None,
        dotenv: String::new(),
    });
    crate::terminal::restore_far(&env.terminal, there, &saved)
}

/// Whether pane number `number` shows a terminal of `host`'s insulrd.
pub fn shows_number(number: u64, host: &str) -> bool {
    showing()
        .into_iter()
        .any(|far| far.host == host && far.leaf.upgrade().is_some_and(|leaf| crate::panes::id(&leaf) == Some(number)))
}
