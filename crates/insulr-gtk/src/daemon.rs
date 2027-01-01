//! Bridges the blocking insulrd client onto the GTK main loop.

use std::cell::RefCell;
use std::path::PathBuf;
use std::process::{Child, Command, ExitStatus, Stdio};
use std::time::{Duration, Instant};

use gtk::gio;
use insulr_core::api::{self, Client, Refused, Reply, Request, Status, WorkspaceStatus, code};
use insulr_core::child::Starts;
use insulr_core::signals::{self, Signal};
use insulr_core::{terminals, wrapped};

pub enum Event {
    /// What insulrd said of itself as the app connected.
    Hello(Hello),
    Status(Box<Status>),
    Disconnected(String),
    /// insulrd couldn't read its configuration, and says what it couldn't.
    UnreadConfig(String),
    /// insulrd sent what the app can't read, as a newer insulrd may: why.
    /// The app reads on, and takes up what it can, until insulrd goes away.
    Unreadable(String),
}

/// Which insulrd the app is connected to.
#[derive(Debug, Clone, Default)]
pub struct Hello {
    /// Its version.
    pub version: String,
    /// The requests this build knows that it doesn't. While there are any,
    /// it's older than the app and refuses some of what the app and its
    /// `insulr` ask.
    pub lacking: Vec<String>,
    /// It has refused something the app asked as one older than the app,
    /// whose requests it knows but whose fields or values it doesn't.
    pub refused: bool,
    /// The panic it carried on from, if it has had one.
    pub panicked: Option<insulr_core::crash::Panicked>,
}

/// How long after a connection to insulrd fails or drops the next is made.
pub const TRIES_AFTER: Duration = Duration::from_secs(1);

/// What insulrd says of itself, or `None` when it can't be asked.
pub fn hello() -> Option<Hello> {
    let mut client = Client::connect().ok()?;
    client.set_timeout(Duration::from_secs(5)).ok()?;
    let api::Greeting { version, requests, panicked } = client.greeting().ok()?;
    Some(Hello { version, lacking: api::unknown_to(&requests), refused: false, panicked })
}

/// Follows the daemon's event stream on a background thread, reconnecting
/// whenever it drops, and asks each insulrd it reaches which it is. What
/// it can't read is said once and passed over, rather than taken for a
/// connection that dropped: connecting again would only reach the same
/// insulrd, so it waits for that one to go away, as it does once it's
/// restarted.
pub fn subscribe() -> async_channel::Receiver<Event> {
    let (tx, rx) = async_channel::unbounded();
    std::thread::spawn(move || {
        loop {
            match Client::connect().and_then(Client::subscribe) {
                Ok(events) => {
                    if let Some(hello) = hello()
                        && tx.send_blocking(Event::Hello(hello)).is_err()
                    {
                        return;
                    }
                    let mut unreadable = false;
                    for event in events {
                        let event = match event {
                            Ok(Reply::Status(status)) => Event::Status(status),
                            Ok(Reply::Error { message, code }) if code == code::UNREAD_CONFIG => {
                                Event::UnreadConfig(message)
                            }
                            Ok(_) => continue,
                            Err(e) if api::unreadable_reply(&e) => {
                                if std::mem::replace(&mut unreadable, true) {
                                    continue;
                                }
                                Event::Unreadable(format!("{e:#}"))
                            }
                            Err(e) => Event::Disconnected(format!("{e:#}")),
                        };
                        let disconnected = matches!(event, Event::Disconnected(_) | Event::UnreadConfig(_));
                        if tx.send_blocking(event).is_err() {
                            return;
                        }
                        if disconnected {
                            break;
                        }
                    }
                }
                Err(e) => {
                    let why = match crate::far::shown() {
                        Some(host) => format!("{:#}", host.no_link()),
                        None => format!("{e:#}"),
                    };
                    if tx.send_blocking(Event::Disconnected(why)).is_err() {
                        return;
                    }
                }
            }
            std::thread::sleep(TRIES_AFTER);
        }
    });
    rx
}

/// insulrd's status and the terminals it keeps running, asked on the spot
/// for the first window to open with them, giving it `within` to answer.
/// Under the service, a connection to its socket starts insulrd when it
/// isn't running, and insulrd answers once it has taken its terminals
/// over. `None` when nothing listens there, or insulrd is slow to say.
pub fn kept_now(within: Duration) -> Option<(Status, Vec<terminals::Info>)> {
    let mut client = Client::connect().ok()?;
    client.set_timeout(within).ok()?;
    let kept = client.terminals().ok()?;
    Some((client.status().ok()?, kept))
}

/// The same from an insulrd that was only just started, given `within` to
/// be there.
pub fn kept_within(within: Duration) -> Option<(Status, Vec<terminals::Info>)> {
    let until = Instant::now() + within;
    loop {
        let left = until.saturating_duration_since(Instant::now());
        if let Some(kept) = kept_now(left.max(Duration::from_millis(100))) {
            return Some(kept);
        }
        if Instant::now() >= until {
            return None;
        }
        std::thread::sleep(Duration::from_millis(30));
    }
}

/// The windows insulrd keeps for this Insulr and their revision, asked on
/// the spot as it starts, giving insulrd `within` to answer.
pub fn windows_now(within: Duration) -> anyhow::Result<(u64, serde_json::Value)> {
    let mut client = Client::connect()?;
    client.set_timeout(within)?;
    client.windows(crate::APP_ID)
}

/// Puts `windows` in place of those of revision `base` on the spot, as
/// Insulr closes, giving insulrd `within` to take them. `Err` has the
/// refusal's code, when it's one (see `put_windows`).
pub fn put_windows_now(base: u64, windows: serde_json::Value, within: Duration) -> Result<u64, Unput> {
    let put = || {
        let mut client = Client::connect()?;
        client.set_timeout(within)?;
        client.put_windows(crate::APP_ID, base, windows)
    };
    put().map_err(|e| Unput::of(&e))
}

/// Why insulrd didn't take the windows put to it.
#[derive(Debug, Clone, PartialEq)]
pub enum Unput {
    /// Another Insulr put its own since the revision these were made from.
    Conflict,
    /// insulrd couldn't read its configuration, and keeps what it has.
    UnreadConfig,
    /// It refused them, or couldn't be asked: why.
    Failed(String),
}

impl Unput {
    fn of(e: &anyhow::Error) -> Unput {
        match Refused::code_of(e) {
            Some(code::CONFLICT) => Unput::Conflict,
            Some(code::UNREAD_CONFIG) => Unput::UnreadConfig,
            _ => Unput::Failed(format!("{e:#}")),
        }
    }
}

/// Puts `windows` in place of those of revision `base`, and says the
/// revision they then have.
pub async fn put_windows(base: u64, windows: serde_json::Value) -> Result<u64, Unput> {
    let put = move || Client::connect()?.put_windows(crate::APP_ID, base, windows);
    gio::spawn_blocking(move || put().map_err(|e| Unput::of(&e)))
        .await
        .unwrap_or_else(|_| Err(Unput::Failed("request thread panicked".into())))
}

/// The windows insulrd keeps for this Insulr, with their revision and the
/// terminals it keeps running, which says which of the panes in them are
/// still there to show.
#[derive(Debug, Clone)]
pub struct Windows {
    pub revision: u64,
    pub windows: serde_json::Value,
    pub terminals: Vec<terminals::Info>,
    /// When it was asked for the terminals: one it had only since isn't
    /// among them.
    pub asked: Instant,
}

fn windows_and_terminals(client: &mut Client) -> anyhow::Result<Windows> {
    let (revision, windows) = client.windows(crate::APP_ID)?;
    let asked = Instant::now();
    Ok(Windows { revision, windows, terminals: client.terminals()?, asked })
}

/// The windows insulrd keeps now, for an Insulr whose own were refused to
/// take first.
pub async fn windows() -> Result<Windows, String> {
    let ask = || windows_and_terminals(&mut Client::connect()?);
    gio::spawn_blocking(move || ask().map_err(|e| format!("{e:#}")))
        .await
        .unwrap_or_else(|_| Err("request thread panicked".into()))
}

/// How long a terminal that another Insulr's windows no longer show is
/// given to be gone from those insulrd lists: it hangs up on one whose
/// pane was closed as soon as it's asked to, but the windows can get here
/// first.
const CLOSES_WITHIN: Duration = Duration::from_millis(1500);

/// The ids of the terminals in `windows`.
fn terminals_in(windows: &serde_json::Value) -> Vec<String> {
    let windows = insulr_core::windows::Windows::of(windows.clone()).unwrap_or_default();
    windows.terminals().into_iter().map(String::from).collect()
}

/// Follows the windows insulrd keeps for this Insulr on a background
/// thread, reconnecting whenever the connection drops: those it has as it
/// connects, then each put, another Insulr's or this one's own, with the
/// terminals insulrd keeps then.
pub fn watch_windows() -> async_channel::Receiver<Windows> {
    let (tx, rx) = async_channel::unbounded();
    std::thread::spawn(move || {
        let mut shown: Vec<String> = Vec::new();
        loop {
            if let Ok(put) = Client::connect().and_then(|client| client.watch_windows(crate::APP_ID)) {
                for put in put {
                    let Ok((revision, windows)) = put else { break };
                    // Asked after the windows were put, so a terminal in
                    // them that isn't listed has ended since. One they
                    // had and no longer have was closed, or soon is.
                    let now = terminals_in(&windows);
                    let closed: Vec<&String> = shown.iter().filter(|id| !now.contains(id)).collect();
                    let until = Instant::now() + CLOSES_WITHIN;
                    let terminals = loop {
                        let asked = Instant::now();
                        let Ok(terminals) = Client::connect().and_then(|mut client| client.terminals()) else {
                            break None;
                        };
                        let closing = terminals.iter().any(|info| closed.contains(&&info.id));
                        if !closing || Instant::now() >= until {
                            break Some((terminals, asked));
                        }
                        std::thread::sleep(Duration::from_millis(50));
                    };
                    let Some((terminals, asked)) = terminals else { break };
                    shown = now;
                    if tx.send_blocking(Windows { revision, windows, terminals, asked }).is_err() {
                        return;
                    }
                }
            }
            if tx.is_closed() {
                return;
            }
            std::thread::sleep(Duration::from_secs(1));
        }
    });
    rx
}

/// Asks insulrd, saying what went wrong as `said` does. A refusal from an
/// insulrd older than the app has the banner say so.
pub async fn call(request: Request) -> Result<Reply, String> {
    match gio::spawn_blocking(move || Client::connect().and_then(|mut c| c.call(&request))).await {
        Ok(Ok(reply)) => Ok(reply),
        Ok(Err(e)) => {
            if Refused::code_of(&e) == Some(code::UNKNOWN_REQUEST) {
                crate::window::refused_as_older();
            }
            Err(said(&e))
        }
        Err(_) => Err("request thread panicked".into()),
    }
}

/// The workspace that had the key `was`, as insulrd has it now: with the
/// key `to` once it's been given that, unless another workspace had it.
pub async fn workspace_now(was: String, to: String) -> Option<WorkspaceStatus> {
    let status = gio::spawn_blocking(|| Client::connect().and_then(|mut client| client.status())).await.ok()?.ok()?;
    called_now(&status.workspaces, &was, &to).cloned()
}

fn called_now<'a>(workspaces: &'a [WorkspaceStatus], was: &str, to: &str) -> Option<&'a WorkspaceStatus> {
    let called = |key: &str| workspaces.iter().find(|w| w.name == key);
    called(was).or_else(|| called(to))
}

/// What `e` says, of the insulrd of the host this Insulr shows when it
/// shows one, which is upgraded there rather than restarted (see
/// `api::said_of_host`).
pub fn said(e: &anyhow::Error) -> String {
    match crate::far::shown() {
        Some(host) => api::said_of_host(e, &host.name, &host.destination),
        None => format!("{e:#}"),
    }
}

thread_local! {
    /// insulrd, when this app started it itself (see `start`).
    static SIDECAR: RefCell<Option<Child>> = const { RefCell::new(None) };
}

/// Starts insulrd: the user service where it's installed and can run
/// (`units::service`), else as this app's sidecar. For the service this
/// starts `insulrd.socket`, which starts insulrd as the app connects. A
/// sidecar runs until its stdin reaches end of file; the app holds the
/// other end of that pipe, which closes when the app exits, crashes
/// included, and never writes to it. There's one per process, however many
/// windows ask.
pub fn start() -> std::io::Result<()> {
    // An Insulr that shows a host uses the insulrd there, and none here.
    if let Some(host) = crate::far::shown() {
        return Err(std::io::Error::other(format!(
            "the link to {} is down, and it's tried again each second; insulr host connect {} brings it up",
            host.name, host.destination
        )));
    }
    if let Some(unit) = insulr_core::units::service() {
        Command::new("systemctl").args(["--user", "start", unit]).spawn()?;
        return Ok(());
    }
    SIDECAR.with(|sidecar| {
        let mut sidecar = sidecar.borrow_mut();
        if sidecar.as_mut().is_some_and(|c| matches!(c.try_wait(), Ok(None))) {
            return Ok(());
        }
        let mut command = Command::new(daemon_path());
        wrapped::undo(&mut command).arg("--sidecar").stdin(Stdio::piped()).lowers_file_limit();
        *sidecar = Some(command.spawn()?);
        Ok(())
    })
}

/// Whether insulrd is this app's sidecar, running.
pub fn is_sidecar() -> bool {
    SIDECAR.with(|sidecar| sidecar.borrow_mut().as_mut().is_some_and(|c| matches!(c.try_wait(), Ok(None))))
}

/// Ends this app's sidecar, and with it the terminals it keeps, and starts
/// another, which the app connects to as it does to one that came back.
pub async fn restart_sidecar() -> std::io::Result<()> {
    if let Some(mut child) = SIDECAR.with(|sidecar| sidecar.borrow_mut().take()) {
        // It gives what's left of the terminals a moment to end first.
        signals::send(child.id() as i32, Signal::TERM);
        gio::spawn_blocking(move || child.wait())
            .await
            .map_err(|_| std::io::Error::other("waiting for it failed"))??;
    }
    start()
}

/// How the sidecar ended, once it has.
pub fn sidecar_ended() -> Option<ExitStatus> {
    SIDECAR.with(|sidecar| sidecar.borrow_mut().as_mut().and_then(|c| c.try_wait().ok().flatten()))
}

/// Forgets this app's sidecar if it has ended, as another insulrd answers in
/// its place.
pub fn forget_ended_sidecar() {
    if sidecar_ended().is_some() {
        SIDECAR.with(|sidecar| sidecar.borrow_mut().take());
    }
}

/// insulrd next to this binary (a cargo build), else from PATH.
fn daemon_path() -> PathBuf {
    std::env::current_exe()
        .ok()
        .map(|exe| exe.with_file_name("insulrd"))
        .filter(|p| p.exists())
        .unwrap_or_else(|| PathBuf::from("insulrd"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_workspace_is_found_by_the_name_it_has_now() {
        let named = |names: &[&str]| -> Vec<WorkspaceStatus> {
            let one = |name: &&str| WorkspaceStatus {
                name: name.to_string(),
                profile: "default".into(),
                directory: None,
                environment: Vec::new(),
                connection: None,
            };
            names.iter().map(one).collect()
        };
        let now = |names: &[&str]| called_now(&named(names), "old", "new").map(|w| w.name.clone());
        assert_eq!(now(&["other", "new"]).as_deref(), Some("new"));
        assert_eq!(now(&["old", "other"]).as_deref(), Some("old"));
        // Refused, as the new name is another workspace's.
        assert_eq!(now(&["new", "old"]).as_deref(), Some("old"));
        assert_eq!(now(&["other"]), None);
    }
}
