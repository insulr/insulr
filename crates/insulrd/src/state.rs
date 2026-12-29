//! The daemon's world model.

use std::collections::{BTreeMap, HashMap};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError};
use std::time::{SystemTime, UNIX_EPOCH};

use insulr_core::api::{EnvStatus, ProfileStatus, Reply, Status, WorkspaceStatus};
use insulr_core::{Config, DEFAULT_PROFILE, Profile, Workspace};
use tokio::sync::{Mutex as AsyncMutex, OwnedMutexGuard, broadcast};

use crate::events::Log;
use crate::links::Links;
use crate::secrets;
use crate::shown::Shown;
use crate::terminals::Terminals;
use crate::windows::Windows;

/// `Mutex::lock` that carries on after a panic while it was held: the
/// panic ends this insulrd under the service (see `main`), and until then,
/// or as the app's sidecar, what was being changed is left as it was.
pub trait Locked<T> {
    fn locked(&self) -> MutexGuard<'_, T>;
}

impl<T> Locked<T> for Mutex<T> {
    fn locked(&self) -> MutexGuard<'_, T> {
        self.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// A lock for each name, to do one thing at a time with what has it.
#[derive(Default)]
pub struct Locks(Mutex<HashMap<String, Arc<AsyncMutex<()>>>>);

impl Locks {
    /// Takes the locks of `names`, in order.
    pub async fn hold(&self, names: &[&str]) -> Vec<OwnedMutexGuard<()>> {
        let mut names = names.to_vec();
        names.sort_unstable();
        names.dedup();
        let locks: Vec<_> = {
            let mut all = self.0.locked();
            names.iter().map(|name| all.entry(name.to_string()).or_default().clone()).collect()
        };
        let mut held = Vec::new();
        for lock in locks {
            held.push(lock.lock_owned().await);
        }
        held
    }
}

pub struct Daemon {
    /// Where stored secret values are kept, as `config.toml` says.
    pub secrets: secrets::Store,
    world: Mutex<World>,
    /// Held for a workspace's key by what makes, renames or deletes one,
    /// until what's kept under the key has moved or gone too. A workspace
    /// made meanwhile would lose its own.
    pub keys: Locks,
    /// The status, to the connections following it, as it changes.
    statuses: broadcast::Sender<Reply>,
    /// What happened, for the connections reading events.
    pub events: Arc<Log>,
    pub terminals: Arc<Terminals>,
    /// How many connections the control socket has open.
    pub connections: AtomicUsize,
    /// How many of them each process has, by its pid.
    pub clients: Mutex<HashMap<Option<i32>, usize>>,
    /// What was wrong with the configuration it couldn't read as it
    /// started, when it couldn't. It then has none of it, keeps the
    /// terminals it has running and refuses the rest (see
    /// `api::refused_unread`).
    pub unread: OnceLock<String>,
    /// The Insulr windows that answer what's asked of the window.
    pub windows: Windows,
    /// The links an Insulr on another machine reaches this insulrd
    /// through.
    pub links: Links,
    /// What each Insulr's windows show, for those attached here.
    pub shown: Shown,
}

#[derive(Default)]
pub struct World {
    pub workspaces: BTreeMap<String, WorkspaceRt>,
    /// By id. The default profile is always here.
    pub profiles: BTreeMap<String, Profile>,
    /// The number of the last status sent (see `Status::number`). It starts
    /// at the time insulrd did, in microseconds, so that the next insulrd's
    /// go on above this one's.
    number: u64,
}

impl World {
    /// The default profile first, then the rest by name.
    pub fn profiles_in_order(&self) -> impl Iterator<Item = &Profile> {
        let mut profiles: Vec<&Profile> = self.profiles.values().collect();
        profiles.sort_by_key(|p| (p.id != DEFAULT_PROFILE, p.name.to_lowercase()));
        profiles.into_iter()
    }
}

pub struct WorkspaceRt {
    pub workspace: Workspace,
    /// Names of secret variables that have a value.
    pub stored_secrets: Vec<String>,
}

impl WorkspaceRt {
    pub fn new(workspace: Workspace) -> Self {
        Self { workspace, stored_secrets: Vec::new() }
    }
}

impl Daemon {
    pub fn new(config: Config, profiles: Vec<Profile>, workspaces: Vec<Workspace>) -> Arc<Self> {
        let (statuses, _) = broadcast::channel(256);
        let events = Log::new();
        let mut profiles: BTreeMap<String, Profile> = profiles.into_iter().map(|p| (p.id.clone(), p)).collect();
        profiles.entry(DEFAULT_PROFILE.into()).or_default();
        let world = World {
            workspaces: workspaces.into_iter().map(|p| (p.name.clone(), WorkspaceRt::new(p))).collect(),
            profiles,
            number: SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_micros() as u64,
        };
        Arc::new(Self {
            secrets: secrets::Store::new(config.secret_store),
            world: Mutex::new(world),
            keys: Locks::default(),
            statuses,
            terminals: Terminals::new(events.clone()),
            events,
            connections: AtomicUsize::new(0),
            clients: Mutex::default(),
            unread: OnceLock::new(),
            windows: Windows::default(),
            links: Links::new(agent_socket()),
            shown: Shown::default(),
        })
    }

    /// Whether anything needs this insulrd now: it keeps a terminal, what's
    /// left of one just closed is still to end, or something is connected
    /// to it.
    pub fn in_use(&self) -> bool {
        !self.terminals.is_empty() || self.terminals.ending_leftovers() || self.connections.load(Ordering::Relaxed) > 0
    }

    pub fn with_world<R>(&self, f: impl FnOnce(&mut World) -> R) -> R {
        f(&mut self.world.locked())
    }

    pub fn with_workspace<R>(&self, name: &str, f: impl FnOnce(&mut WorkspaceRt) -> R) -> Option<R> {
        self.with_world(|w| w.workspaces.get_mut(name).map(f))
    }

    pub fn subscribe(&self) -> broadcast::Receiver<Reply> {
        self.statuses.subscribe()
    }

    /// Broadcasts the new status. What changes the world does this before
    /// it replies, so that the window waits for that status before it
    /// answers what's asked next (see `Reply::Asked`).
    pub fn changed(self: &Arc<Self>) {
        // While nothing else can change it, so that they're sent in the
        // order of their numbers.
        self.with_world(|w| {
            w.number += 1;
            let _ = self.statuses.send(Reply::Status(Box::new(status_of(w))));
        });
    }

    /// The number of the last status sent.
    pub fn status_number(&self) -> u64 {
        self.with_world(|w| w.number)
    }

    /// Broadcasts the new status, and tells of the workspace `name` that
    /// it says something else of.
    pub fn workspace_changed(self: &Arc<Self>, name: &str) {
        self.changed();
        self.events.tell(insulr_core::events::WORKSPACE_CHANGED, None, Some(name), serde_json::Value::Null);
    }

    pub fn status(&self) -> Status {
        self.with_world(|w| status_of(w))
    }
}

/// What the terminals opened from another machine have as `SSH_AUTH_SOCK`
/// (see `Links`).
#[cfg(not(test))]
fn agent_socket() -> std::path::PathBuf {
    insulr_core::paths::agent_socket()
}

/// A name of its own for each daemon a test makes, away from the runtime
/// directory, where the insulrd of whoever runs the tests has its own.
#[cfg(test)]
fn agent_socket() -> std::path::PathBuf {
    use std::sync::atomic::AtomicU64;
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let dir = format!("insulrd-test-{}-{}", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed));
    std::env::temp_dir().join(dir).join("agent.sock")
}

fn status_of(w: &World) -> Status {
    let workspaces = w
        .workspaces
        .values()
        .map(|p| WorkspaceStatus {
            name: p.workspace.name.clone(),
            profile: p.workspace.profile.clone(),
            directory: p.workspace.directory.clone(),
            environment: p
                .workspace
                .environment
                .iter()
                .map(|def| EnvStatus { def: def.clone(), stored: p.stored_secrets.contains(&def.name) })
                .collect(),
            connection: p.workspace.connection.clone(),
        })
        .collect();
    let profiles = w.profiles_in_order().map(ProfileStatus::from).collect();
    Status { workspaces, profiles, number: w.number, ..Status::default() }
}
