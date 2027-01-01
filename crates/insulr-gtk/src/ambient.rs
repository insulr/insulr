//! Programs that terminals start, in application panes. Insulr listens on
//! a Wayland socket whose name its application id gives (`socket_name`),
//! the same each time it runs, and a program that has that name in
//! `WAYLAND_DISPLAY` connects to it rather than to the desktop. Nothing
//! shows until the program opens a window: then a pane opens for it beside
//! the pane of the terminal that started it, which the environment the
//! program started with names (`INSULR_TERMINAL` or `INSULR_PANE`), and
//! closes with its last window. Each connection gets a compositor of its
//! own, as a program an application pane starts does, so each program has a
//! pane to itself.
//!
//! Three things give a program that name. `insulr open app --here COMMAND` runs
//! the command with it, in the terminal it's typed in (`here`). `insulr open app
//! --env` prints it for a shell to take. And unless a profile's
//! preferences say otherwise (`Settings::programs_in_panes`), its
//! terminals start with it (`terminal_env`), so everything they start
//! does: with X11 left as it is, for programs that only use that and for
//! when Insulr isn't running.
//!
//! The program is the terminal's, not Insulr's: closing its pane asks its
//! windows to close, and one that keeps them open is hung up on, which
//! programs take as their display going. It reaches the clipboard without
//! a window, as `wl-copy` does, unless the profile of the pane it's from
//! says otherwise (`Settings::programs_clipboard`). The first time either
//! happens, a note says so (see `window::notes`).

use std::cell::{Cell, RefCell};
use std::io::Read;
use std::os::unix::net::UnixStream;
use std::os::unix::process::CommandExt;
use std::rc::Rc;
use std::time::{Duration, Instant};

use adw::prelude::*;
use gtk::{gio, glib};
use insulr_compositor::{Compositor, Listener};
use insulr_core::windows::Labels;

use crate::cli;
use crate::window::{self, From};

/// In a program's environment, where the pane for its windows opens: `tab`,
/// `window`, or a side of the pane it was started from (see `cli::Place`).
pub const PLACE: &str = "INSULR_OPEN_PLACE";
/// In a program's environment, what that pane is called.
pub const NAME: &str = "INSULR_OPEN_NAME";

/// What a program is started without when it's to show in a pane or not at
/// all, as those an application pane starts are.
const WITHOUT: [&str; 5] = ["DISPLAY", "XAUTHORITY", "DESKTOP_STARTUP_ID", "XDG_ACTIVATION_TOKEN", "WAYLAND_SOCKET"];

/// The socket's name in `XDG_RUNTIME_DIR` for the Insulr with the
/// application id `app_id`, which a debug build has its own of.
pub fn socket_name(app_id: &str) -> String {
    format!("insulr-apps-{}", app_id.replace('.', "-"))
}

/// What a program has in its environment to connect to `socket`. When
/// `only`, it uses Wayland or fails; otherwise each toolkit tries Wayland
/// first and then X11, which is still the desktop's.
pub fn env(socket: &str, only: bool) -> Vec<(String, String)> {
    let vars: &[(&str, &str)] = match only {
        true => &[
            ("XDG_SESSION_TYPE", "wayland"),
            ("GDK_BACKEND", "wayland"),
            ("QT_QPA_PLATFORM", "wayland"),
            ("SDL_VIDEODRIVER", "wayland"),
            ("CLUTTER_BACKEND", "wayland"),
            ("MOZ_ENABLE_WAYLAND", "1"),
            ("ELECTRON_OZONE_PLATFORM_HINT", "wayland"),
        ],
        false => &[
            ("GDK_BACKEND", "wayland,x11"),
            ("QT_QPA_PLATFORM", "wayland;xcb"),
            ("SDL_VIDEODRIVER", "wayland,x11"),
            ("MOZ_ENABLE_WAYLAND", "1"),
            ("ELECTRON_OZONE_PLATFORM_HINT", "auto"),
        ],
    };
    std::iter::once(("WAYLAND_DISPLAY", socket))
        .chain(vars.iter().copied())
        .map(|(k, v)| (k.into(), v.into()))
        .collect()
}

/// `value` quoted for a shell.
fn quoted(value: &str) -> String {
    format!("'{}'", value.replace('\'', r"'\''"))
}

/// What `insulr open app --env` prints: the variables for a shell to export.
fn exports(socket: &str) -> String {
    env(socket, false).iter().map(|(name, value)| format!("export {name}={}\n", quoted(value))).collect()
}

/// `insulr open app --here` and `--env`, which the `insulr` that's asked does
/// itself rather than hand to the Insulr that's running, whose application
/// id is `app_id`: runs the program in its place, with what makes its
/// windows show in a pane, or prints that.
pub fn here(app_id: &str, asked: cli::App) -> glib::ExitCode {
    let socket = socket_name(app_id);
    if asked.env {
        insulr_core::printed::out(&exports(&socket));
        return glib::ExitCode::SUCCESS;
    }
    let Some((program, args)) = asked.command.as_deref().and_then(|words| words.split_first()) else {
        eprintln!("insulr: --here needs a program to run");
        return glib::ExitCode::FAILURE;
    };
    let listening = std::env::var_os("XDG_RUNTIME_DIR")
        .map(|dir| std::path::Path::new(&dir).join(&socket))
        .and_then(|path| UnixStream::connect(path).ok());
    let Some(mut insulr) = listening else {
        eprintln!("insulr: Insulr isn't running, so there's no pane for {program} to show its windows in");
        return glib::ExitCode::FAILURE;
    };
    // Insulr reads where the pane was asked for from this command line
    // too, and hangs up once it has (see `asking`): a program that writes
    // over its environment, as Chromium does, can't say so once it runs.
    let env_asks = [cli::OPEN_FOCUS, cli::OPEN_LABELS].iter().any(|var| std::env::var_os(var).is_some());
    if asked.place.is_some() || asked.title.is_some() || env_asks {
        let _ = insulr.set_read_timeout(Some(HEARD));
        let _ = insulr.read(&mut [0]);
    }
    drop(insulr);
    let mut command = std::process::Command::new(program);
    insulr_core::wrapped::undo(&mut command).args(args);
    for var in WITHOUT {
        command.env_remove(var);
    }
    command.envs(env(&socket, true));
    if let Some(place) = asked.place.and_then(cli::PanePlace::as_place) {
        command.env(PLACE, place.name());
    }
    if let Some(title) = &asked.title {
        command.env(NAME, title);
    }
    if let Some(dir) = &asked.dir {
        command.current_dir(dir);
    }
    let error = command.exec();
    eprintln!("insulr: couldn't run {program}: {error}");
    glib::ExitCode::from(127)
}

/// Where a program that connected by itself was started, and what as.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Origin {
    /// The pane whose terminal started it.
    pub from: From,
    /// Where it asked for its pane, in `INSULR_OPEN_PLACE`.
    pub place: Option<cli::Place>,
    /// What it asked for its pane to be called, in `INSULR_OPEN_NAME`.
    pub title: Option<String>,
    /// Whether its pane takes the focus, when `insulr open app --here`
    /// said, in `INSULR_OPEN_FOCUS`.
    pub focus: Option<bool>,
    /// The labels its pane is given, in `INSULR_OPEN_LABELS`.
    pub labels: Labels,
    /// Its command line.
    pub command: String,
}

/// The origin of a process from the environment it started with and its
/// command line, as `/proc/<pid>/environ` and `cmdline` have them. As with
/// a command line `insulr` is given, a terminal insulrd keeps says which it
/// is, and its pane's number is from the Insulr that opened it.
fn origin(environ: &[u8], cmdline: &[u8]) -> Origin {
    let var = |name: &str| {
        let value = environ.split(|b| *b == 0).find_map(|v| v.strip_prefix(name.as_bytes())?.strip_prefix(b"="))?;
        String::from_utf8(value.to_vec()).ok().filter(|value| !value.is_empty())
    };
    let from = match var("INSULR_TERMINAL") {
        Some(terminal) => From::Terminal(terminal),
        None => From::Pane(var("INSULR_PANE").and_then(|pane| pane.parse().ok())),
    };
    let words: Vec<String> =
        cmdline.split(|b| *b == 0).filter(|w| !w.is_empty()).map(|w| String::from_utf8_lossy(w).into_owned()).collect();
    let command = match words.as_slice() {
        // A program that gave itself a title, as Chromium does, has its
        // whole command line there as one word.
        [title] if title.contains(' ') => title.clone(),
        words => crate::editor::command_line(words),
    };
    let focus = var(cli::OPEN_FOCUS).and_then(|focus| match focus.as_str() {
        "yes" => Some(true),
        "no" => Some(false),
        _ => None,
    });
    let labels = var(cli::OPEN_LABELS).map(|labels| cli::labels_of_line(&labels)).unwrap_or_default();
    Origin {
        from,
        place: var(PLACE).and_then(|place| cli::Place::named(&place)),
        title: var(NAME),
        focus,
        labels,
        command,
    }
}

/// How many of a program's parents are asked where it was started.
const PARENTS: usize = 8;

/// Where process `pid` was started. Chromium and what's built on it,
/// Electron's programs among them, write their title over the environment
/// they started with, so `/proc` has nothing of it; so does whatever else
/// sets a process title that way. A program whose own environment names
/// no pane is one of those, or was started by one, or outside Insulr: its
/// parents are asked in turn, as far as the first that names a pane, and
/// what they say of the place and the name counts where nearer ones said
/// nothing. `read` gives a file of a process in `/proc`, and `parent` a
/// process's parent; `host` is Insulr itself, whose own environment is of
/// wherever Insulr was started and says nothing of its panes.
fn started(pid: u32, host: u32, read: impl Fn(u32, &str) -> Vec<u8>, parent: impl Fn(u32) -> Option<u32>) -> Origin {
    let mut found = origin(&read(pid, "environ"), &read(pid, "cmdline"));
    let mut at = pid;
    for _ in 0..PARENTS {
        if found.from != From::Pane(None) {
            break;
        }
        let Some(above) = parent(at).filter(|above| *above > 1 && *above != host) else { break };
        let theirs = origin(&read(above, "environ"), &[]);
        found.from = theirs.from;
        found.place = found.place.or(theirs.place);
        found.title = found.title.or(theirs.title);
        found.focus = found.focus.or(theirs.focus);
        if found.labels.is_empty() {
            found.labels = theirs.labels;
        }
        at = above;
    }
    found
}

/// How long an `insulr open app --here` waits for Insulr to have read what it
/// asks before it runs its program regardless.
const HEARD: Duration = Duration::from_secs(2);

/// How long what an `insulr open app --here` asked for its pane is kept for the
/// program it turns into, which connects as it starts.
const ASKED_FOR: Duration = Duration::from_secs(60);

/// What an `insulr open app --here` asked for the pane of the program it was
/// about to turn into, which has its process id.
struct Asking {
    pid: u32,
    place: Option<cli::Place>,
    title: Option<String>,
    focus: Option<bool>,
    labels: Labels,
    at: Instant,
}

/// Where a process with this command line asks for its pane and what it
/// calls it, when it's an `insulr open app --here` that connected to see that
/// Insulr listens before running its program (see `here`).
fn asking(cmdline: &[u8]) -> Option<(Option<cli::Place>, Option<String>)> {
    let words: Vec<String> = cmdline
        .strip_suffix(b"\0")
        .unwrap_or(cmdline)
        .split(|b| *b == 0)
        .map(|w| String::from_utf8_lossy(w).into_owned())
        .collect();
    match cli::Asked::from_args(words.get(1..)?) {
        Ok(cli::Asked::App(asked)) if asked.here => Some((asked.place.and_then(cli::PanePlace::as_place), asked.title)),
        _ => None,
    }
}

/// Keeps what the `insulr open app --here` that is process `pid` asked for its
/// pane: its place and name on its command line, and in its environment,
/// as `env` has it, whether it takes the focus and its labels.
fn asked(pid: u32, place: Option<cli::Place>, title: Option<String>, env: Origin) {
    let Origin { focus, labels, .. } = env;
    ASKING.with(|asking| {
        let mut asking = asking.borrow_mut();
        asking.retain(|old| old.pid != pid && old.at.elapsed() < ASKED_FOR);
        if place.is_some() || title.is_some() || focus.is_some() || !labels.is_empty() {
            asking.push(Asking { pid, place, title, focus, labels, at: Instant::now() });
        }
    });
}

/// Gives `origin`, which is of process `pid`, what the `insulr open app --here`
/// that turned into it asked for its pane. That comes before what a
/// parent's environment says; the program's own says the same when it can
/// be read.
fn as_asked(pid: u32, origin: &mut Origin) {
    ASKING.with(|asking| {
        let asking = asking.borrow();
        let Some(asked) = asking.iter().find(|asked| asked.pid == pid && asked.at.elapsed() < ASKED_FOR) else {
            return;
        };
        origin.place = asked.place.or(origin.place);
        origin.title = asked.title.clone().or(origin.title.take());
        origin.focus = asked.focus.or(origin.focus);
        if !asked.labels.is_empty() {
            origin.labels = asked.labels.clone();
        }
    });
}

/// The parent of process `pid`, from `/proc/<pid>/status`.
fn parent_of(pid: u32) -> Option<u32> {
    let status = std::fs::read_to_string(format!("/proc/{pid}/status")).ok()?;
    status.lines().find_map(|line| line.strip_prefix("PPid:"))?.trim().parse().ok()
}

/// A program that connected by itself, while it's connected.
struct Guest {
    compositor: Compositor,
    origin: Origin,
    /// The pane made for its windows, while that's open.
    pane: RefCell<glib::WeakRef<gtk::Widget>>,
    /// A pane is about to be made for it.
    asked: Cell<bool>,
}

thread_local! {
    static LISTENER: RefCell<Option<Listener>> = const { RefCell::new(None) };
    static GUESTS: RefCell<Vec<Rc<Guest>>> = const { RefCell::new(Vec::new()) };
    static ASKING: RefCell<Vec<Asking>> = const { RefCell::new(Vec::new()) };
}

/// Starts listening for programs that terminals start, as Insulr starts,
/// until it shuts down.
pub fn listen(application: &adw::Application) {
    let Some(id) = application.application_id() else { return };
    let listener = Listener::bind(&socket_name(&id), |stream, pid| {
        let read = |pid: u32, file: &str| std::fs::read(format!("/proc/{pid}/{file}")).unwrap_or_default();
        let Some(pid) = pid else { return connected(stream, origin(&[], &[])) };
        // An `insulr open app --here` that runs its program once this hangs up.
        if let Some((place, title)) = asking(&read(pid, "cmdline")) {
            return asked(pid, place, title, origin(&read(pid, "environ"), &[]));
        }
        let mut origin = started(pid, std::process::id(), read, parent_of);
        as_asked(pid, &mut origin);
        connected(stream, origin);
    });
    match listener {
        Ok(listener) => LISTENER.with(|l| *l.borrow_mut() = Some(listener)),
        Err(e) => eprintln!("insulr: programs that terminals start can't show in panes: {e}"),
    }
    // The compositors go while GTK is still there, and the socket with them.
    application.connect_shutdown(|_| {
        drop(LISTENER.with(|l| l.take()));
        drop(GUESTS.with(|g| g.take()));
    });
}

/// What a terminal starts with so that the programs it starts show in
/// panes, once Insulr listens for them.
pub fn terminal_env() -> Vec<(String, String)> {
    LISTENER.with(|l| l.borrow().as_ref().map(|listener| env(listener.name(), false))).unwrap_or_default()
}

/// What a terminal that runs in an application pane, as Ghostty, Kitty and
/// Alacritty do, gives the programs it starts so that they show in panes
/// of their own: what a built-in terminal starts with, and the X11 display,
/// which the terminal itself is started without (see `Compositor::launch`).
/// The terminal keeps the display of its pane.
pub fn pane_terminal_env() -> Vec<(String, String)> {
    let mut env = terminal_env();
    if !env.is_empty() {
        let x11 = ["DISPLAY", "XAUTHORITY"].into_iter();
        env.extend(
            x11.filter_map(|name| Some((name.to_string(), std::env::var(name).ok().filter(|v| !v.is_empty())?))),
        );
    }
    env
}

/// A program connected. It gets a compositor of its own, kept while it's
/// connected, and a pane each time a window of it has none to show in.
fn connected(stream: UnixStream, origin: Origin) {
    let compositor = Compositor::new();
    let guest =
        Rc::new(Guest { compositor: compositor.clone(), origin, pane: RefCell::default(), asked: Cell::new(false) });
    let weak = Rc::downgrade(&guest);
    compositor.connect_unshown(move |_| {
        let Some(guest) = weak.upgrade() else { return };
        if guest.asked.replace(true) {
            return;
        }
        // Once the compositor has finished telling of it.
        glib::idle_add_local_once(move || {
            guest.asked.set(false);
            show(&guest);
        });
    });
    let weak = Rc::downgrade(&guest);
    compositor.connect_notify_local(Some("adopted"), move |compositor, _| {
        if compositor.adopted() > 0 {
            return;
        }
        // It went: so does its compositor, once that has finished saying so.
        let weak = weak.clone();
        glib::idle_add_local_once(move || {
            if let Some(guest) = weak.upgrade() {
                GUESTS.with(|g| g.borrow_mut().retain(|other| !Rc::ptr_eq(other, &guest)));
            }
        });
    });
    let weak = Rc::downgrade(&guest);
    compositor.connect_data_control(move |_| {
        if let Some(guest) = weak.upgrade() {
            let text = window::notes::used_clipboard(&guest.origin.command);
            window::notes::tell_from(window::notes::Note::Clipboard, &guest.origin.from, &text);
        }
    });
    GUESTS.with(|g| g.borrow_mut().push(guest.clone()));
    // `wl-copy` and the like reach the clipboard without a window while the
    // profile of the pane they're from says.
    let clipboard = window::settings_for(&guest.origin).is_some_and(|s| s.borrow().programs_clipboard);
    compositor.adopt(stream, clipboard);
    // A connection that couldn't be taken leaves nothing to wait for.
    if compositor.adopted() == 0 {
        GUESTS.with(|g| g.borrow_mut().retain(|other| !Rc::ptr_eq(other, &guest)));
    }
}

/// Opens a pane for the windows of `guest` that wait for one, unless one
/// is open for it already.
fn show(guest: &Rc<Guest>) {
    let open = guest.pane.borrow().upgrade().is_some_and(|pane| pane.root().is_some());
    if open || guest.compositor.adopted() == 0 || !guest.compositor.views().is_empty() {
        return;
    }
    let Some(application) = gio::Application::default().and_downcast::<adw::Application>() else { return };
    if let Some(pane) = window::adopt(&application, &guest.origin, &guest.compositor) {
        // The terminal it was started in opened it.
        let opener = match &guest.origin.from {
            From::Terminal(terminal) => Some(terminal.clone()),
            From::Pane(pane) => pane.and_then(window::control::opener_of_pane),
        };
        if let Some(opener) = opener {
            crate::panes::set_opener(&pane, Some(&opener));
        }
        if !guest.origin.labels.is_empty() {
            crate::panes::set_labels(&pane, guest.origin.labels.clone());
        }
        guest.pane.borrow().set(Some(&pane));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::panes::Direction;

    #[test]
    fn the_socket_is_named_after_the_application() {
        assert_eq!(socket_name("dev.insulr.Insulr"), "insulr-apps-dev-insulr-Insulr");
        assert_ne!(socket_name("dev.insulr.Insulr"), socket_name("dev.insulr.Insulr.Devel"));
        // nothing after a dot for a lock file's name to replace
        assert!(!socket_name("dev.insulr.Insulr.Devel").contains('.'));
    }

    #[test]
    fn a_program_says_where_it_was_started() {
        let environ = b"HOME=/h\0INSULR_PANE=12\0INSULR_OPEN_PLACE=down\0INSULR_OPEN_NAME=Plot\0SHELL=/bin/zsh\0";
        let started = origin(environ, b"python3\0plot.py\0two words\0");
        assert_eq!(started.from, From::Pane(Some(12)));
        assert_eq!(started.place, Some(cli::Place::Split(Direction::Down)));
        assert_eq!(started.title.as_deref(), Some("Plot"));
        assert_eq!(started.command, "python3 plot.py 'two words'");
        // a terminal insulrd keeps, whose pane's number is an older Insulr's
        let kept = origin(b"INSULR_PANE=3\0INSULR_TERMINAL=9a3f00112233aabb\0", b"gitg\0");
        assert_eq!(kept.from, From::Terminal("9a3f00112233aabb".into()));
        assert_eq!((kept.place, kept.title), (None, None));
        // started outside Insulr, or by a process that can't be read
        let unknown = origin(b"MY_INSULR_PANE=3\0INSULR_OPEN_PLACE=sideways\0", b"");
        assert_eq!(
            unknown,
            Origin {
                from: From::Pane(None),
                place: None,
                title: None,
                focus: None,
                labels: Labels::new(),
                command: String::new()
            }
        );
        let labeled = origin(b"INSULR_OPEN_LABELS=role=plot\nrun=7\nno key\0", b"");
        assert_eq!(labeled.labels, Labels::from([("role".into(), "plot".into()), ("run".into(), "7".into())]));
        // what insulr open app --here said of the focus
        assert_eq!(origin(b"INSULR_OPEN_FOCUS=no\0", b"").focus, Some(false));
        assert_eq!(origin(b"INSULR_OPEN_FOCUS=yes\0", b"").focus, Some(true));
        assert_eq!(origin(b"INSULR_OPEN_FOCUS=maybe\0", b"").focus, None);
    }

    #[test]
    fn a_program_without_its_environment_is_where_its_parents_say() {
        // 1 is init, 10 Insulr, 20 a shell in pane 4, 30 npm with a place, 40 an Electron program
        let read = |pid: u32, file: &str| -> Vec<u8> {
            match (pid, file) {
                (10, "environ") => b"INSULR_PANE=99\0".to_vec(),
                (20, "environ") => b"INSULR_PANE=4\0INSULR_OPEN_NAME=Shell\0".to_vec(),
                (30, "environ") => b"HOME=/h\0INSULR_OPEN_PLACE=tab\0".to_vec(),
                (40, "cmdline") => b"/usr/lib/electron/electron --inspect .\0\0\0".to_vec(),
                (50, "environ") => b"INSULR_TERMINAL=ab12\0INSULR_OPEN_PLACE=down\0".to_vec(),
                (50, "cmdline") => b"gitg\0--all\0".to_vec(),
                _ => Vec::new(),
            }
        };
        let parent = |pid: u32| match pid {
            40 => Some(30),
            30 => Some(20),
            20 | 60 => Some(10),
            50 => Some(20),
            10 | 70 => Some(1),
            _ => None,
        };
        let electron = started(40, 10, read, parent);
        assert_eq!(electron.from, From::Pane(Some(4)));
        assert_eq!(electron.place, Some(cli::Place::Tab), "the nearest parent that names one");
        assert_eq!(electron.title.as_deref(), Some("Shell"));
        assert_eq!(electron.command, "/usr/lib/electron/electron --inspect .", "its title, as it is");
        // one that says itself is taken at its word
        let own = started(50, 10, read, parent);
        assert_eq!((own.from, own.place), (From::Terminal("ab12".into()), Some(cli::Place::Split(Direction::Down))));
        assert_eq!((own.title, own.command.as_str()), (None, "gitg --all"));
        // Insulr's own environment is of where Insulr was started, and init's says nothing
        assert_eq!(started(60, 10, read, parent).from, From::Pane(None));
        assert_eq!(started(70, 10, read, parent).from, From::Pane(None));
        // a chain that never names a pane ends
        assert_eq!(started(80, 10, read, |pid| Some(pid + 1)).from, From::Pane(None));
    }

    #[test]
    fn here_says_where_its_program_goes_before_it_runs_it() {
        let cmdline = |asked: &cli::Asked| {
            let words = [vec!["/usr/bin/insulr-app".to_string()], asked.to_args()].concat();
            words.iter().flat_map(|w| [w.as_bytes(), b"\0"].concat()).collect::<Vec<u8>>()
        };
        let app = |place, title: Option<&str>, here| {
            cli::Asked::App(cli::App {
                place,
                pane: None,
                dir: None,
                title: title.map(String::from),
                workspace: None,
                command: Some(vec!["chromium".into()]),
                wait: false,
                here,
                env: false,
                connection: None,
            })
        };
        let asks = asking(&cmdline(&app(Some(cli::PanePlace::Open(cli::Place::Tab)), Some("Web page"), true)));
        assert_eq!(asks, Some((Some(cli::Place::Tab), Some("Web page".into()))));
        let down = cli::PanePlace::Open(cli::Place::Split(Direction::Down));
        let asks = asking(&cmdline(&app(Some(down), None, true)));
        assert_eq!(asks, Some((Some(cli::Place::Split(Direction::Down)), None)));
        assert_eq!(asking(&cmdline(&app(None, None, true))), Some((None, None)));
        // Insulr runs these itself, and the rest are programs
        assert_eq!(asking(&cmdline(&app(Some(cli::PanePlace::Open(cli::Place::Tab)), None, false))), None);
        assert_eq!(asking(b"chromium --here\0\0\0"), None);
        assert_eq!(asking(b"/usr/lib/chromium/chromium\0about:blank\0"), None);
        assert_eq!(asking(b""), None);
    }

    #[test]
    fn terminals_keep_x11_and_here_does_not() {
        let lenient = env("insulr-apps-x", false);
        assert_eq!(lenient[0], ("WAYLAND_DISPLAY".to_string(), "insulr-apps-x".to_string()));
        assert!(lenient.contains(&("GDK_BACKEND".into(), "wayland,x11".into())));
        let only = env("insulr-apps-x", true);
        assert!(only.contains(&("GDK_BACKEND".into(), "wayland".into())));
        assert!(WITHOUT.contains(&"DISPLAY") && !lenient.iter().any(|(name, _)| name == "DISPLAY"));
        assert_eq!(
            exports("insulr-apps-x").lines().next(),
            Some("export WAYLAND_DISPLAY='insulr-apps-x'"),
            "for eval in a shell"
        );
        assert!(exports("x").contains("export QT_QPA_PLATFORM='wayland;xcb'\n"));
    }
}
