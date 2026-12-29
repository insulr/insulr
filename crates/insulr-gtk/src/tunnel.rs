//! A workspace whose terminals connect to another machine has its browser
//! panes go through that machine, when the connection's source says how to
//! tunnel there (`Source::tunnel` in `insulr_core::connections`) and its
//! profile doesn't say otherwise: the source's tunnel command keeps a
//! SOCKS proxy on a port of this computer, and the workspace's own browser
//! profile uses it, so `localhost:5173` in its browser is the dev server
//! on that machine. Its other profiles (Shared, Private, containers)
//! aren't the workspace's alone, so they go straight out.
//!
//! The tunnel starts with the workspace's first browser pane and runs until
//! Insulr quits, or dies, in a process group of its own. Until it listens
//! the browser gets nowhere, so that nothing meant for that machine goes
//! straight out. Should the tunnel stop or not start, the browser goes
//! straight out, and a toast says so; the next browser pane tries again,
//! and so does a terminal of the workspace whose connection dropped and is
//! back.

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::time::{Duration, Instant};

use gtk::prelude::*;
use gtk::{gio, glib};
use insulr_core::child;
use insulr_core::signals::{self, Signal};

use crate::i18n::gettext;
use crate::launch::launcher;
use crate::piped::Lines;

/// How long a tunnel has to start listening.
const LISTENS_WITHIN: Duration = Duration::from_secs(20);

/// The proxy while a tunnel starts: a port that only root could listen on,
/// and where nothing does.
const NOWHERE: &str = "socks5://127.0.0.1:1";

/// A tunnel kept for a workspace.
struct Tunnel {
    /// The command it was started from, with `{port}` still in it.
    template: String,
    process: gio::Subprocess,
    /// The browser profile that goes through it.
    session: webkit::NetworkSession,
}

thread_local! {
    static TUNNELS: RefCell<HashMap<String, Tunnel>> = RefCell::default();
    /// The workspaces that have had one.
    static HAD: RefCell<HashSet<String>> = RefCell::default();
}

/// Sends `session`, the workspace's own browser profile, through the
/// tunnel `template` keeps (a source's tunnel command, with `{port}` for
/// the port to listen on), starting it when it isn't running, or `again`.
/// `settled` runs once it listens or has failed to, for pages that failed
/// meanwhile, and `toast` says what went wrong.
pub fn route(
    session: &webkit::NetworkSession,
    workspace: &str,
    template: &str,
    again: bool,
    settled: impl FnOnce() + 'static,
    toast: Rc<dyn Fn(&str)>,
) {
    let running = TUNNELS.with_borrow(|tunnels| tunnels.get(workspace).is_some_and(|t| t.template == template));
    if running && !again {
        return;
    }
    // Before the one there was goes, and never straight out in between.
    go_through(session, NOWHERE);
    if let Some(old) = TUNNELS.with_borrow_mut(|tunnels| tunnels.remove(workspace)) {
        end(&old.process);
    }
    let started = free_port().map_err(|e| e.to_string()).and_then(|port| {
        let command = insulr_core::connections::tunnel_on(template, port);
        let process = start(&command).map_err(|e| e.to_string())?;
        Ok((port, process))
    });
    let (port, process) = match started {
        Ok(started) => started,
        Err(e) => {
            go_straight_out(session);
            return toast(&gettext!(
                "Couldn't start the tunnel for the browser of {workspace}: {error}",
                workspace,
                error = e
            ));
        }
    };
    stop_at_quit();
    HAD.with_borrow_mut(|had| had.insert(workspace.to_string()));
    TUNNELS.with_borrow_mut(|tunnels| {
        let (template, process, session) = (template.into(), process.clone(), session.clone());
        tunnels.insert(workspace.into(), Tunnel { template, process, session })
    });
    // Once it listens, the workspace's browser goes through it. One that
    // takes too long is stopped, which has the browser go straight out.
    let since = Instant::now();
    let (kept, workspace, routed) = (process.clone(), workspace.to_string(), session.clone());
    let named = workspace.clone();
    let settled = Rc::new(Cell::new(Some(settled)));
    let listening = settled.clone();
    glib::timeout_add_local(Duration::from_millis(200), move || {
        if !keeps(&named, &kept) {
            return glib::ControlFlow::Break;
        }
        if std::net::TcpStream::connect(("127.0.0.1", port)).is_err() {
            if since.elapsed() <= LISTENS_WITHIN {
                return glib::ControlFlow::Continue;
            }
            end(&kept);
            return glib::ControlFlow::Break;
        }
        go_through(&routed, &format!("socks5://127.0.0.1:{port}"));
        if let Some(listening) = listening.take() {
            listening();
        }
        glib::ControlFlow::Break
    });
    // Should it stop, the browser goes straight out again, and says why.
    // One that was stopped can take its time to end, and another has its
    // place by then.
    glib::spawn_future_local(async move {
        let said = match process.stderr_pipe() {
            Some(err) => Lines::of(err).last().await,
            None => String::new(),
        };
        let _ = process.wait_future().await;
        if !keeps(&workspace, &process) {
            return;
        }
        forget(&workspace);
        toast(&match said {
            why if why.is_empty() => {
                gettext!("The browser of {workspace} no longer goes through its connection", workspace)
            }
            why => {
                gettext!(
                    "The browser of {workspace} no longer goes through its connection: {error}",
                    workspace,
                    error = why
                )
            }
        });
        if let Some(settled) = settled.take() {
            settled();
        }
    });
}

/// Has what `session` loads go through the proxy at `address`.
fn go_through(session: &webkit::NetworkSession, address: &str) {
    let proxy = webkit::NetworkProxySettings::new(Some(address), &[]);
    session.set_proxy_settings(webkit::NetworkProxyMode::Custom, Some(&proxy));
}

/// Has what `session` loads go out as everything else on this computer does.
fn go_straight_out(session: &webkit::NetworkSession) {
    session.set_proxy_settings(webkit::NetworkProxyMode::Default, None);
}

/// Starts `command` with sh, in a process group of its own, which is told
/// to stop should Insulr go without stopping it.
fn start(command: &str) -> Result<gio::Subprocess, glib::Error> {
    let launcher = launcher(gio::SubprocessFlags::STDERR_PIPE);
    launcher.set_child_setup(|| {
        child::lead_group();
        child::end_with_parent();
    });
    launcher.spawn(&["sh".as_ref(), "-c".as_ref(), command.as_ref()])
}

/// Stops `process` and what it started.
fn end(process: &gio::Subprocess) {
    if let Some(pid) = process.identifier().and_then(|pid| pid.parse::<i32>().ok()) {
        signals::send_group(pid, Signal::TERM);
    }
}

/// Whether `process` is the tunnel kept for `workspace` now.
fn keeps(workspace: &str, process: &gio::Subprocess) -> bool {
    TUNNELS.with_borrow(|tunnels| tunnels.get(workspace).is_some_and(|t| t.process == *process))
}

/// Keeps no tunnel for `workspace`, whose browser goes straight out from
/// now on: the one there was.
fn forget(workspace: &str) -> Option<Tunnel> {
    let tunnel = TUNNELS.with_borrow_mut(|tunnels| tunnels.remove(workspace))?;
    go_straight_out(&tunnel.session);
    Some(tunnel)
}

/// Stops the tunnel kept for `workspace`, if there is one, whose browser
/// isn't to go through one any more.
pub fn stop(workspace: &str) {
    if let Some(tunnel) = forget(workspace) {
        end(&tunnel.process);
    }
}

/// Whether `workspace` has had a tunnel.
pub fn had(workspace: &str) -> bool {
    HAD.with_borrow(|had| had.contains(workspace))
}

/// Stops every tunnel as Insulr quits.
fn stop_at_quit() {
    thread_local! {
        static HOOKED: Cell<bool> = const { Cell::new(false) };
    }
    if HOOKED.replace(true) {
        return;
    }
    if let Some(app) = gio::Application::default() {
        app.connect_shutdown(|_| {
            for (_, tunnel) in TUNNELS.with_borrow_mut(std::mem::take) {
                end(&tunnel.process);
            }
        });
    }
}

/// A port on this computer that nothing listens on now.
fn free_port() -> std::io::Result<u16> {
    Ok(std::net::TcpListener::bind(("127.0.0.1", 0))?.local_addr()?.port())
}
