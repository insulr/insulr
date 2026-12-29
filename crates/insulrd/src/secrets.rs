//! The values of workspaces' variables. Definitions live in the
//! workspace's config, with plain values; secrets' values in the desktop
//! keyring or a private file, and others come from a host command when a
//! session starts. They're written out only for the session that asked.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::future::Future;
use std::io::Write;
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
use std::path::PathBuf;
use std::process::Stdio;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result, anyhow, bail};
use insulr_core::api::{Refused, code};
use insulr_core::{Config, EnvSource, EnvVar, SecretStore, paths};
use oo7::dbus::{Collection, Item, Service, ServiceError};
use oo7::{Secret, zbus};
use tokio::process::Command;
use tokio::sync::Mutex as AsyncMutex;

use crate::state::{Daemon, Locks};

/// The Secret Service's name on the session bus.
const SECRET_SERVICE: &str = "org.freedesktop.secrets";
/// Where the Secret Service has its prompts.
const PROMPTS: &str = "/org/freedesktop/secrets/prompt/";
/// How long the keyring has to answer: long enough for the user to answer
/// an unlock prompt.
const KEYRING_WAITS: Duration = Duration::from_secs(120);
/// How long the session bus has to say whether there's a keyring.
const BUS_WAITS: Duration = Duration::from_secs(5);

/// Where stored values are kept, and the way to them.
pub struct Store {
    choice: SecretStore,
    files: Files,
    keyring: Keyring,
    /// Held for a workspace by what reads or changes its values, so that
    /// an unlock prompt is answered once.
    pub busy: Locks,
}

/// Where values go for now.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Using {
    Files,
    Keyring,
    /// The keyring, which `auto` found. Values still in files move into it
    /// as they're used, and are read from the files until they have.
    Found,
}

impl Store {
    pub fn new(choice: SecretStore) -> Store {
        Store::with(choice, paths::data_dir().join("secrets"), None)
    }

    /// With the files in `dir`, and the session bus at `bus` if given.
    fn with(choice: SecretStore, dir: PathBuf, bus: Option<String>) -> Store {
        Store { choice, files: Files { dir }, keyring: Keyring::new(bus), busy: Locks::default() }
    }

    async fn using(&self) -> Using {
        match self.choice {
            SecretStore::File => Using::Files,
            SecretStore::Keyring => Using::Keyring,
            SecretStore::Auto if self.keyring.on_bus().await => Using::Found,
            SecretStore::Auto => Using::Files,
        }
    }

    /// Stores a value for secret `name`, or with `None` deletes it.
    pub async fn set(&self, workspace: &str, name: &str, value: Option<&str>) -> Result<()> {
        let _held = self.busy.hold(&[workspace]).await;
        let using = self.using().await;
        if using == Using::Files {
            return self.files.change(workspace, name, value);
        }
        match value {
            Some(value) => self
                .keyring
                .run(self.keyring.set(workspace, name, value))
                .await
                .with_context(|| format!("the keyring didn't store {name}"))?,
            None => self
                .keyring
                .run(self.keyring.delete(&attributes(workspace, Some(name))))
                .await
                .with_context(|| format!("the keyring didn't delete {name}"))?,
        }
        // What's left in a file is older now.
        if using == Using::Found {
            self.files.change(workspace, name, None)?;
        }
        Ok(())
    }

    /// Gives secrets the values of those they were called before: `renamed`
    /// has the new name of each by its old one. One whose old name has no
    /// value keeps what it has: it was given it already, when what was saved
    /// with it failed and is saved again.
    pub async fn renamed(&self, workspace: &str, renamed: &BTreeMap<String, String>) -> Result<()> {
        let old: Vec<&str> = renamed.keys().map(String::as_str).collect();
        let values = self.values(workspace, &old).await?;
        let moved = async {
            for (old, new) in renamed {
                if let Some(value) = values.get(old) {
                    self.set(workspace, new, Some(value)).await?;
                }
            }
            // Only now, as the keyring may have stopped answering on the way.
            for old in renamed.keys().filter(|old| !renamed.values().any(|new| new == *old)) {
                self.set(workspace, old, None).await?;
            }
            anyhow::Ok(())
        };
        let moved = moved.await;
        if moved.is_err() {
            // One that took the name of another that's renamed too has
            // written over its value, which is only here now, and would be
            // given to both when it's asked for again.
            for (name, value) in &values {
                let _ = self.set(workspace, name, Some(value)).await;
            }
        }
        moved
    }

    /// Names of secrets that have a value. Looking in the keyring doesn't
    /// unlock it. When it can't be looked in, they all count, unless there's
    /// no keyring to hold them.
    pub async fn stored(&self, workspace: &str, defs: &[EnvVar]) -> Vec<String> {
        let names: Vec<&str> = defs.iter().filter(|d| d.source == EnvSource::Secret).map(|d| d.name.as_str()).collect();
        let using = self.using().await;
        let mut stored = BTreeSet::new();
        if using != Using::Keyring {
            match self.files.read(workspace) {
                Ok(file) => stored.extend(names.iter().copied().filter(|name| file.contains_key(*name))),
                Err(e) => tracing::warn!("{e:#}"),
            }
        }
        if using != Using::Files && names.iter().any(|name| !stored.contains(name)) {
            match self.keyring.run(self.keyring.which(workspace, &names)).await {
                Ok(found) => stored.extend(names.iter().copied().filter(|name| found.contains(*name))),
                Err(e) => {
                    tracing::warn!("looking for {workspace}'s secret values in the keyring: {e:#}");
                    if self.keyring.on_bus().await {
                        stored.extend(names.iter().copied());
                    }
                }
            }
        }
        names.into_iter().filter(|name| stored.contains(name)).map(String::from).collect()
    }

    /// Values for the named variables, running commands on the host as
    /// needed.
    pub async fn resolve(&self, workspace: &str, defs: &[EnvVar], names: &[String]) -> Result<Vec<(String, String)>> {
        let mut wanted = Vec::new();
        for name in names {
            let def = defs
                .iter()
                .find(|d| &d.name == name)
                .ok_or_else(|| Refused::new(code::NOT_FOUND, format!("{workspace} has no variable {name}")))?;
            if def.source == EnvSource::Secret {
                wanted.push(name.as_str());
            }
        }
        let mut values = self.values(workspace, &wanted).await?;
        let mut out = Vec::new();
        for name in names {
            let def = defs.iter().find(|d| &d.name == name).expect("checked above");
            let value = match &def.source {
                EnvSource::Value { value } => value.clone(),
                EnvSource::Secret => values
                    .remove(name)
                    .ok_or_else(|| Refused::new(code::NOT_FOUND, format!("no value stored for {name}")))?,
                EnvSource::Command { command } => {
                    let run = Command::new("sh").args(["-c", command]).stdin(Stdio::null()).kill_on_drop(true).output();
                    let out = tokio::time::timeout(Duration::from_secs(30), run)
                        .await
                        .with_context(|| format!("`{command}` for {name} took too long"))??;
                    // What it says on standard error can have the secret in
                    // it, as a trace of what it ran does, and this is shown
                    // and logged.
                    if !out.status.success() {
                        bail!(
                            "`{command}` for {name} failed ({}): run it in a terminal to see what it says",
                            out.status
                        );
                    }
                    String::from_utf8_lossy(&out.stdout).trim_end_matches(['\n', '\r']).to_string()
                }
            };
            out.push((name.clone(), value));
        }
        Ok(out)
    }

    /// The stored values there are of `names`.
    async fn values(&self, workspace: &str, names: &[&str]) -> Result<BTreeMap<String, String>> {
        let mut values = BTreeMap::new();
        if names.is_empty() {
            return Ok(values);
        }
        let _held = self.busy.hold(&[workspace]).await;
        let using = self.using().await;
        if using == Using::Found
            && let Err(e) = self.migrate(workspace).await
        {
            tracing::warn!("moving {workspace}'s secrets into the keyring: {e:#}");
        }
        let file = if using == Using::Keyring { BTreeMap::new() } else { self.files.read(workspace)? };
        for name in names {
            let value = match file.get(*name) {
                Some(value) => Some(value.clone()),
                None if using != Using::Files => self
                    .keyring
                    .run(self.keyring.get(workspace, name))
                    .await
                    .with_context(|| format!("the keyring didn't give {name}"))?,
                None => None,
            };
            if let Some(value) = value {
                values.insert(name.to_string(), value);
            }
        }
        Ok(values)
    }

    /// Moves the values in `workspace`'s file into the keyring, taking each
    /// out of the file once the keyring has it. Where the keyring's item
    /// changed after the file was written, the keyring's value stays.
    async fn migrate(&self, workspace: &str) -> Result<()> {
        let file = self.files.read(workspace)?;
        if file.is_empty() {
            return Ok(());
        }
        let written = self.files.written(workspace);
        for (name, value) in &file {
            let modified = self.keyring.run(self.keyring.modified(workspace, name)).await?;
            if modified.is_none_or(|modified| written.is_none_or(|written| modified <= written)) {
                self.keyring.run(self.keyring.set(workspace, name, value)).await?;
            }
            self.files.change(workspace, name, None)?;
        }
        tracing::info!("moved {workspace}'s secret values into the keyring");
        Ok(())
    }

    /// Moves workspace `from`'s stored values to `to`, which it was renamed
    /// to: its file, and in the keyring its items for `names`.
    pub async fn rename(&self, from: &str, to: &str, names: &[String]) -> Result<()> {
        let _held = self.busy.hold(&[from, to]).await;
        let using = self.using().await;
        if using != Using::Files {
            let moved = async {
                // A value in the file and an item of the same name are told
                // apart by when each changed, which moving the item changes:
                // such a file moves into the keyring first, or nothing moves.
                if using == Using::Found {
                    let collections = self.keyring.collections().await?;
                    for name in self.files.read(from)?.keys() {
                        if !search(&collections, &attributes(from, Some(name))).await?.is_empty() {
                            self.migrate(from).await?;
                            break;
                        }
                    }
                }
                let filed: BTreeSet<String> = self.files.read(from)?.into_keys().collect();
                let mut all: BTreeSet<&str> = names.iter().map(String::as_str).collect();
                all.extend(filed.iter().map(String::as_str));
                for name in all {
                    let collections = self.keyring.collections().await?;
                    let moving = search(&collections, &attributes(from, Some(name))).await?;
                    if moving.is_empty() && !filed.contains(name) {
                        continue;
                    }
                    // What a removed workspace of the new name left would
                    // otherwise stand beside the value that replaces it.
                    self.keyring.delete(&attributes(to, Some(name))).await?;
                    for item in &moving {
                        self.keyring.open(item).await?;
                        item.set_attributes(&attributes(to, Some(name))).await.map_err(told)?;
                        item.set_label(&label(to, name)).await.map_err(told)?;
                    }
                }
                anyhow::Ok(())
            };
            self.keyring
                .run(moved)
                .await
                .with_context(|| format!("the keyring didn't move its values, which stay under {from}"))?;
        }
        self.files.rename(from, to)
    }

    /// Deletes a removed workspace's stored values, wherever they are.
    pub async fn forget(&self, workspace: &str) -> Result<()> {
        let _held = self.busy.hold(&[workspace]).await;
        let removed = self.files.remove(workspace);
        if self.using().await != Using::Files {
            self.keyring
                .run(self.keyring.delete(&attributes(workspace, None)))
                .await
                .with_context(|| format!("{workspace}'s values stay in the keyring"))?;
        }
        removed
    }
}

/// What insulrd does with stored values once it has started. When `auto`
/// finds the keyring, and it's unlocked so that nothing asks, the values
/// in the workspaces' files move into it; a locked one has them move as
/// they're used. Then it finds which secrets have a value.
pub async fn settle(daemon: Arc<Daemon>) {
    let workspaces: Vec<(String, Vec<EnvVar>)> = daemon.with_world(|w| {
        w.workspaces.values().map(|p| (p.workspace.name.clone(), p.workspace.environment.clone())).collect()
    });
    let store = &daemon.secrets;
    if store.using().await == Using::Found && store.keyring.unlocked().await {
        for (name, _) in &workspaces {
            let _held = store.busy.hold(&[name.as_str()]).await;
            if let Err(e) = store.migrate(name).await {
                tracing::warn!("moving {name}'s secrets into the keyring: {e:#}");
            }
        }
    }
    for (name, defs) in &workspaces {
        let stored = store.stored(name, defs).await;
        daemon.with_workspace(name, |p| {
            if p.workspace.environment == *defs {
                p.stored_secrets = stored;
            }
        });
    }
    daemon.changed();
}

/// What an item is found by: what `secret-tool store` was given before
/// insulrd spoke to the Secret Service itself, so values stored then are
/// found.
fn attributes<'a>(workspace: &'a str, name: Option<&'a str>) -> Vec<(&'a str, &'a str)> {
    let mut attributes = vec![("app", "insulr"), ("workspace", workspace)];
    attributes.extend(name.map(|name| ("name", name)));
    attributes
}

fn label(workspace: &str, name: &str) -> String {
    format!("insulr: {workspace} {name}")
}

/// Says what went wrong in the keyring.
fn told(e: oo7::dbus::Error) -> anyhow::Error {
    match e {
        oo7::dbus::Error::Dismissed => anyhow!("its prompt was dismissed, or couldn't open"),
        oo7::dbus::Error::Service(ServiceError::IsLocked(_)) => anyhow!("it's locked"),
        e if prompt_is_gone(&e) => anyhow!(
            "the prompt it gave was closed already; if it doesn't ask again, the keyring has to be restarted, as \
             logging out and in does"
        ),
        e => anyhow!("{e}"),
    }
}

/// Whether `e` is that a prompt of the Secret Service isn't there.
/// oo7-daemon up to 0.7.3 goes on giving out a prompt to unlock a
/// collection after it was dismissed, until the daemon restarts.
fn prompt_is_gone(e: &oo7::dbus::Error) -> bool {
    use zbus::fdo::Error::UnknownObject;
    match e {
        oo7::dbus::Error::Service(ServiceError::ZBus(zbus::Error::FDO(e)))
        | oo7::dbus::Error::ZBus(zbus::Error::FDO(e)) => {
            matches!(&**e, UnknownObject(said) if said.contains(PROMPTS))
        }
        _ => false,
    }
}

/// Says why unlocking something in the keyring failed.
fn not_unlocked(e: oo7::dbus::Error) -> anyhow::Error {
    told(e).context("it's locked, and wasn't unlocked")
}

/// The items with `attributes` in `collections`.
async fn search(collections: &[Collection], attributes: &[(&str, &str)]) -> Result<Vec<Item>> {
    let mut items = Vec::new();
    for collection in collections {
        items.extend(collection.search_items(&attributes).await.map_err(told)?);
    }
    Ok(items)
}

/// Values in files, one for each workspace, readable only by you.
struct Files {
    dir: PathBuf,
}

impl Files {
    fn path(&self, workspace: &str) -> PathBuf {
        self.dir.join(format!("{workspace}.json"))
    }

    fn read(&self, workspace: &str) -> Result<BTreeMap<String, String>> {
        let path = self.path(workspace);
        match fs::read(&path) {
            Ok(bytes) => serde_json::from_slice(&bytes).with_context(|| format!("reading {}", path.display())),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(BTreeMap::new()),
            Err(e) => Err(e).with_context(|| format!("reading {}", path.display())),
        }
    }

    /// Writes the values beside the file and renames them over it, or
    /// removes it when there are none. The new one says it was written at
    /// `modified`, when given, rather than now.
    fn write(&self, workspace: &str, values: &BTreeMap<String, String>, modified: Option<SystemTime>) -> Result<()> {
        if values.is_empty() {
            return self.remove(workspace);
        }
        let path = self.path(workspace);
        let new = path.with_extension("json.new");
        let written = (|| -> std::io::Result<()> {
            fs::DirBuilder::new().recursive(true).mode(0o700).create(path.parent().unwrap())?;
            let _ = fs::remove_file(&new);
            let mut f = fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(&new)?;
            f.write_all(&serde_json::to_vec_pretty(values)?)?;
            if let Some(modified) = modified {
                let _ = f.set_modified(modified);
            }
            f.sync_all()?;
            fs::rename(&new, &path)
        })();
        written.with_context(|| format!("writing {}", path.display()))
    }

    fn change(&self, workspace: &str, name: &str, value: Option<&str>) -> Result<()> {
        let mut values = self.read(workspace)?;
        let changed = match value {
            Some(value) => values.insert(name.to_string(), value.to_string()).is_none_or(|old| old != value),
            None => values.remove(name).is_some(),
        };
        if !changed {
            return Ok(());
        }
        // The values left are as old as they were, which `migrate` goes by.
        let modified = value.is_none().then(|| self.modified(workspace)).flatten();
        self.write(workspace, &values, modified)
    }

    fn modified(&self, workspace: &str) -> Option<SystemTime> {
        fs::metadata(self.path(workspace)).ok()?.modified().ok()
    }

    /// When a value in the file last changed, in seconds since 1970.
    fn written(&self, workspace: &str) -> Option<u64> {
        self.modified(workspace)?.duration_since(UNIX_EPOCH).ok().map(|d| d.as_secs())
    }

    fn rename(&self, from: &str, to: &str) -> Result<()> {
        let (from, to) = (self.path(from), self.path(to));
        let moved = to
            .parent()
            .map_or(Ok(()), |dir| fs::DirBuilder::new().recursive(true).mode(0o700).create(dir))
            .and_then(|()| fs::rename(&from, &to));
        match moved {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
                Err(e).with_context(|| format!("moving {}", from.display()))
            }
            _ => Ok(()),
        }
    }

    fn remove(&self, workspace: &str) -> Result<()> {
        let path = self.path(workspace);
        match fs::remove_file(&path) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
                Err(e).with_context(|| format!("removing {}", path.display()))
            }
            _ => Ok(()),
        }
    }
}

/// The desktop keyring, over the Secret Service API on the session bus,
/// which is `DBUS_SESSION_BUS_ADDRESS`, or `$XDG_RUNTIME_DIR/bus` without
/// it.
struct Keyring {
    /// Another bus, in tests.
    address: Option<String>,
    bus: AsyncMutex<Option<zbus::Connection>>,
    /// The Secret Service, and who it was on the bus then.
    service: AsyncMutex<Option<(Arc<Service>, String)>>,
    /// A Secret Service has been on the bus.
    found: AtomicBool,
    /// Held while asking to unlock, so that prompts come one at a time.
    unlocking: AsyncMutex<()>,
}

impl Keyring {
    fn new(address: Option<String>) -> Keyring {
        Keyring {
            address,
            bus: AsyncMutex::default(),
            service: AsyncMutex::default(),
            found: AtomicBool::new(false),
            unlocking: AsyncMutex::default(),
        }
    }

    async fn bus(&self) -> Result<zbus::Connection> {
        let mut bus = self.bus.lock().await;
        if let Some(bus) = &*bus {
            return Ok(bus.clone());
        }
        let builder = match &self.address {
            Some(address) => zbus::connection::Builder::address(address.as_str()),
            None => zbus::connection::Builder::session(),
        };
        let made = tokio::time::timeout(BUS_WAITS, builder.method_timeout(Duration::from_secs(30)).build())
            .await
            .context("the session bus didn't answer")?
            .context("connecting to the session bus")?;
        *bus = Some(made.clone());
        Ok(made)
    }

    /// Whether a Secret Service is on the bus, running or one the bus
    /// starts when it's asked for. Once one has been, it counts as there.
    async fn on_bus(&self) -> bool {
        if self.found.load(Ordering::Relaxed) {
            return true;
        }
        let ask = async {
            let dbus = self.dbus().await?;
            if dbus.name_has_owner(zbus::names::BusName::from_static_str(SECRET_SERVICE)?).await? {
                return Ok(true);
            }
            let activatable = dbus.list_activatable_names().await?;
            anyhow::Ok(activatable.iter().any(|name| name.as_str() == SECRET_SERVICE))
        };
        match tokio::time::timeout(BUS_WAITS, ask).await {
            Ok(Ok(true)) => {
                if !self.found.swap(true, Ordering::Relaxed) {
                    tracing::info!("secret values are kept in the keyring, {SECRET_SERVICE} on the session bus");
                }
                true
            }
            Ok(Ok(false)) => false,
            Ok(Err(e)) => {
                tracing::debug!("looking for a keyring: {e:#}");
                *self.bus.lock().await = None;
                false
            }
            Err(_) => false,
        }
    }

    async fn dbus(&self) -> Result<zbus::fdo::DBusProxy<'static>> {
        let bus = self.bus().await?;
        Ok(zbus::fdo::DBusProxy::builder(&bus).cache_properties(zbus::proxy::CacheProperties::No).build().await?)
    }

    /// The Secret Service's unique name on the bus, while it runs.
    async fn owner(&self) -> Option<String> {
        let name = zbus::names::BusName::from_static_str(SECRET_SERVICE).ok()?;
        Some(self.dbus().await.ok()?.get_name_owner(name).await.ok()?.to_string())
    }

    /// The Secret Service, reached again when it has restarted since, as
    /// what it knew of this insulrd went with it.
    async fn service(&self) -> Result<Arc<Service>> {
        let mut service = self.service.lock().await;
        if let Some((made, by)) = &*service
            && self.owner().await.as_ref() == Some(by)
        {
            return Ok(made.clone());
        }
        if !self.on_bus().await {
            bail!(
                "there's no Secret Service, such as GNOME Keyring or KWallet, on the session bus; \
                 secret_store = \"file\" in {} keeps values in files instead",
                Config::path().display()
            );
        }
        let made = Arc::new(Service::new_with_connection(&self.bus().await?).await.map_err(told)?);
        *service = self.owner().await.map(|by| (made.clone(), by));
        Ok(made)
    }

    /// Runs `op` for as long as the keyring has to answer. When it fails,
    /// the next asks over a new connection, in case the bus restarted.
    async fn run<T>(&self, op: impl Future<Output = Result<T>>) -> Result<T> {
        let done =
            tokio::time::timeout(KEYRING_WAITS, op).await.unwrap_or_else(|_| Err(anyhow!("the keyring didn't answer")));
        if done.is_err() {
            *self.service.lock().await = None;
            *self.bus.lock().await = None;
        }
        done
    }

    /// Every collection, the default one first.
    async fn collections(&self) -> Result<Vec<Collection>> {
        let service = self.service().await?;
        let default = service.with_alias(Service::DEFAULT_COLLECTION).await.map_err(told)?;
        let default = default.map(|c| c.path().to_string());
        let mut collections = service.collections().await.map_err(told)?;
        collections.sort_by_key(|c| default.as_deref() != Some(c.path().as_str()));
        Ok(collections)
    }

    /// The default collection, made if there's none, and unlocked.
    async fn default_collection(&self) -> Result<Collection> {
        let service = self.service().await?;
        let collection = match service.with_alias(Service::DEFAULT_COLLECTION).await.map_err(told)? {
            Some(collection) => collection,
            None => service
                .create_collection("Default keyring", Some(Service::DEFAULT_COLLECTION), None)
                .await
                .map_err(told)
                .context("it has no default collection, and making one failed")?,
        };
        if collection.is_locked().await.map_err(told)? {
            let _one = self.unlocking.lock().await;
            if collection.is_locked().await.map_err(told)? {
                collection.unlock(None).await.map_err(not_unlocked)?;
            }
        }
        Ok(collection)
    }

    /// Whether the default collection is there and unlocked, so that
    /// storing in it asks nothing.
    async fn unlocked(&self) -> bool {
        let ask = async {
            let service = self.service().await?;
            match service.with_alias(Service::DEFAULT_COLLECTION).await.map_err(told)? {
                Some(collection) => Ok(!collection.is_locked().await.map_err(told)?),
                None => Ok(false),
            }
        };
        matches!(self.run(ask).await, Ok(true))
    }

    /// Unlocks the item if it's locked, which can ask.
    async fn open(&self, item: &Item) -> Result<()> {
        if item.is_locked().await.map_err(told)? {
            let _one = self.unlocking.lock().await;
            if item.is_locked().await.map_err(told)? {
                item.unlock(None).await.map_err(not_unlocked)?;
            }
        }
        Ok(())
    }

    async fn get(&self, workspace: &str, name: &str) -> Result<Option<String>> {
        let items = search(&self.collections().await?, &attributes(workspace, Some(name))).await?;
        let mut chosen = None;
        for item in &items {
            if !item.is_locked().await.map_err(told)? {
                chosen = Some(item);
                break;
            }
        }
        let Some(item) = chosen.or(items.first()) else { return Ok(None) };
        self.open(item).await?;
        let secret = item.secret().await.map_err(told)?;
        Ok(Some(String::from_utf8_lossy(secret.as_bytes()).into_owned()))
    }

    /// Stores `value` in the default collection, over what was there.
    async fn set(&self, workspace: &str, name: &str, value: &str) -> Result<()> {
        let collection = self.default_collection().await?;
        collection
            .create_item(&label(workspace, name), &attributes(workspace, Some(name)), Secret::text(value), true, None)
            .await
            .map_err(told)?;
        Ok(())
    }

    /// Deletes every item with `attributes`.
    async fn delete(&self, attributes: &[(&str, &str)]) -> Result<()> {
        for item in search(&self.collections().await?, attributes).await? {
            self.open(&item).await?;
            item.delete(None).await.map_err(told)?;
        }
        Ok(())
    }

    /// Which of `names` have an item, found without unlocking anything.
    async fn which(&self, workspace: &str, names: &[&str]) -> Result<BTreeSet<String>> {
        let collections = self.collections().await?;
        let mut found = BTreeSet::new();
        for name in names {
            if !search(&collections, &attributes(workspace, Some(name))).await?.is_empty() {
                found.insert(name.to_string());
            }
        }
        Ok(found)
    }

    /// When the item for `name` last changed, in seconds since 1970.
    async fn modified(&self, workspace: &str, name: &str) -> Result<Option<u64>> {
        let items = search(&self.collections().await?, &attributes(workspace, Some(name))).await?;
        let mut latest = None;
        for item in items {
            latest = latest.max(Some(item.modified().await.map_err(told)?.as_secs()));
        }
        Ok(latest)
    }
}

pub fn validate(defs: &[EnvVar]) -> Result<()> {
    for (i, def) in defs.iter().enumerate() {
        let ok = def.name.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_')
            && def.name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_');
        if !ok {
            bail!("{:?} isn't a valid environment variable name", def.name);
        }
        if defs[..i].iter().any(|d| d.name == def.name) {
            bail!("{} is defined twice", def.name);
        }
        if let EnvSource::Command { command } = &def.source
            && command.trim().is_empty()
        {
            bail!("{} needs a command", def.name);
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;
    use std::os::unix::fs::PermissionsExt;

    fn stored(name: &str) -> EnvVar {
        EnvVar { name: name.into(), source: EnvSource::Secret, default: true }
    }

    fn pair(name: &str, value: &str) -> (String, String) {
        (name.to_string(), value.to_string())
    }

    /// A bus address with nothing there, as on a machine without a bus.
    fn no_bus(dir: &std::path::Path) -> Option<String> {
        Some(format!("unix:path={}", dir.join("bus").display()))
    }

    #[test]
    fn items_are_found_as_secret_tool_stored_them() {
        assert_eq!(
            attributes("app1", Some("API_KEY")),
            [("app", "insulr"), ("workspace", "app1"), ("name", "API_KEY")]
        );
        assert_eq!(attributes("work/app1", None), [("app", "insulr"), ("workspace", "work/app1")]);
        assert_eq!(label("app1", "API_KEY"), "insulr: app1 API_KEY");
    }

    #[tokio::test]
    async fn a_command_that_fails_is_told_of_without_what_it_said() {
        let dir = std::env::temp_dir().join(format!("insulrd-command-test-{}", std::process::id()));
        let store = Store::with(SecretStore::File, dir, None);
        let from = |command: &str| {
            [EnvVar { name: "TOKEN".into(), source: EnvSource::Command { command: command.into() }, default: true }]
        };
        let names = ["TOKEN".to_string()];
        let printed = store.resolve("app1", &from("echo s3cret; echo noise >&2"), &names).await.unwrap();
        assert_eq!(printed, [pair("TOKEN", "s3cret")]);
        let command = "echo $((6 * 7))s3cret | tee /dev/stderr; exit 3";
        let failed = format!("{:#}", store.resolve("app1", &from(command), &names).await.unwrap_err());
        assert!(!failed.contains("42s3cret"), "{failed}");
        assert!(failed.contains(command) && failed.contains("for TOKEN"), "{failed}");
        assert!(failed.contains("exit status: 3"), "{failed}");
    }

    #[tokio::test]
    async fn files_keep_values_and_go_with_their_workspace() {
        let dir = std::env::temp_dir().join(format!("insulrd-secrets-test-{}", std::process::id()));
        let store = Store::with(SecretStore::File, dir.clone(), None);
        let defs = [stored("API_KEY"), stored("OTHER")];
        let names = ["API_KEY".to_string(), "OTHER".to_string()];
        store.set("app1", "API_KEY", Some("v1")).await.unwrap();
        let file = dir.join("app1.json");
        assert_eq!(file.metadata().unwrap().permissions().mode() & 0o777, 0o600);
        assert_eq!(dir.metadata().unwrap().permissions().mode() & 0o777, 0o700);
        assert_eq!(store.stored("app1", &defs).await, ["API_KEY"]);
        assert_eq!(store.resolve("app1", &defs, &names[..1]).await.unwrap(), [pair("API_KEY", "v1")]);
        let missing = store.resolve("app1", &defs, &names[1..]).await.unwrap_err();
        assert_eq!(missing.to_string(), "no value stored for OTHER");
        assert_eq!(Refused::code_of(&missing), Some(code::NOT_FOUND));

        store.rename("app1", "work/app2", &names).await.unwrap();
        assert!(!file.exists());
        assert_eq!(store.stored("work/app2", &defs).await, ["API_KEY"]);
        // The last value going takes the file with it.
        store.set("work/app2", "API_KEY", None).await.unwrap();
        assert!(!dir.join("work/app2.json").exists());
        store.set("work/app2", "OTHER", Some("v2")).await.unwrap();
        store.forget("work/app2").await.unwrap();
        assert!(store.stored("work/app2", &defs).await.is_empty());
        assert_eq!(fs::read_dir(dir.join("work")).unwrap().count(), 0);
        fs::remove_dir(dir.join("work")).unwrap();
        fs::remove_dir(&dir).unwrap();
    }

    // Which `migrate` goes by to tell which is newer, a value here or the
    // keyring's.
    #[test]
    fn a_file_that_loses_a_value_is_as_old_as_the_rest() {
        let dir = std::env::temp_dir().join(format!("insulrd-secrets-age-test-{}", std::process::id()));
        let files = Files { dir: dir.clone() };
        for name in ["A", "B"] {
            files.change("app1", name, Some("old")).unwrap();
        }
        let then = UNIX_EPOCH + Duration::from_secs(1_000_000_000);
        fs::File::options().write(true).open(files.path("app1")).unwrap().set_modified(then).unwrap();
        files.change("app1", "A", None).unwrap();
        assert_eq!(files.read("app1").unwrap().into_keys().collect::<Vec<_>>(), ["B"]);
        assert_eq!(files.written("app1"), Some(1_000_000_000));
        // One it gains is new.
        files.change("app1", "A", Some("new")).unwrap();
        assert!(files.written("app1").unwrap() > 1_000_000_000);
        files.remove("app1").unwrap();
        fs::remove_dir(&dir).unwrap();
    }

    #[tokio::test]
    async fn plain_values_come_from_their_definition() {
        let dir = std::env::temp_dir().join(format!("insulrd-secrets-plain-test-{}", std::process::id()));
        let store = Store::with(SecretStore::Keyring, dir.clone(), no_bus(&dir));
        let plain =
            EnvVar { name: "RUST_LOG".into(), source: EnvSource::Value { value: "debug".into() }, default: true };
        let names = ["RUST_LOG".to_string()];
        // Nothing is asked of a keyring, which isn't there.
        assert_eq!(
            store.resolve("app1", std::slice::from_ref(&plain), &names).await.unwrap(),
            [pair("RUST_LOG", "debug")]
        );
        assert!(store.stored("app1", &[plain]).await.is_empty());
        assert!(!dir.exists());
    }

    #[tokio::test]
    async fn auto_without_a_secret_service_keeps_files() {
        let dir = std::env::temp_dir().join(format!("insulrd-secrets-auto-test-{}", std::process::id()));
        let store = Store::with(SecretStore::Auto, dir.clone(), no_bus(&dir));
        assert_eq!(store.using().await, Using::Files);
        store.set("app1", "API_KEY", Some("v1")).await.unwrap();
        assert!(dir.join("app1.json").exists());
        let defs = [stored("API_KEY")];
        assert_eq!(store.stored("app1", &defs).await, ["API_KEY"]);
        let names = ["API_KEY".to_string()];
        assert_eq!(store.resolve("app1", &defs, &names).await.unwrap(), [pair("API_KEY", "v1")]);
        store.forget("app1").await.unwrap();
        fs::remove_dir(&dir).unwrap();
    }

    #[tokio::test]
    async fn a_renamed_secret_keeps_its_value() {
        let dir = std::env::temp_dir().join(format!("insulrd-secrets-renamed-test-{}", std::process::id()));
        let store = Store::with(SecretStore::File, dir.clone(), no_bus(&dir));
        for (name, value) in [("A", "a"), ("B", "b"), ("C", "c"), ("GONE", "old")] {
            store.set("app1", name, Some(value)).await.unwrap();
        }
        // Two that swap their names, one that takes the name of one that
        // was removed, and one that had no value.
        let renamed = [("A", "B"), ("B", "A"), ("C", "GONE"), ("NONE", "D")];
        let renamed = renamed.map(|(old, new)| (old.to_string(), new.to_string())).into();
        store.renamed("app1", &renamed).await.unwrap();
        let values = store.files.read("app1").unwrap();
        assert_eq!(values.into_iter().collect::<Vec<_>>(), [pair("A", "b"), pair("B", "a"), pair("GONE", "c")]);
        // Saved again, as after an error in what was saved with it.
        store.renamed("app1", &[("C".to_string(), "GONE".to_string())].into()).await.unwrap();
        assert_eq!(store.files.read("app1").unwrap().get("GONE").map(String::as_str), Some("c"));
        store.forget("app1").await.unwrap();
        fs::remove_dir(&dir).unwrap();
    }

    #[tokio::test]
    async fn keyring_without_a_secret_service_says_so() {
        let dir = std::env::temp_dir().join(format!("insulrd-secrets-keyring-test-{}", std::process::id()));
        let store = Store::with(SecretStore::Keyring, dir.clone(), no_bus(&dir));
        let e = store.set("app1", "API_KEY", Some("v1")).await.unwrap_err();
        assert!(format!("{e:#}").starts_with("the keyring didn't store API_KEY: there's no Secret Service"), "{e:#}");
        assert!(!dir.exists());
        assert!(store.stored("app1", &[stored("API_KEY")]).await.is_empty());
    }

    /// A Secret Service whose keyring is locked, with one item. It gives out
    /// its prompt again once that was dismissed, as oo7-daemon does.
    #[derive(Default)]
    struct Locked {
        asked: AtomicBool,
    }

    struct LockedCollection;
    struct LockedItem;
    struct Dismissed;

    const COLLECTION: &str = "/org/freedesktop/secrets/collection/login";
    const ITEM: &str = "/org/freedesktop/secrets/collection/login/1";
    const PROMPT: &str = "/org/freedesktop/secrets/prompt/p0";

    fn object(path: &str) -> zbus::wire::OwnedObjectPath {
        path.try_into().unwrap()
    }

    #[zbus::interface(name = "org.freedesktop.Secret.Service")]
    impl Locked {
        fn open_session(
            &self,
            algorithm: &str,
            _input: zbus::wire::OwnedVariant,
        ) -> zbus::fdo::Result<(zbus::wire::OwnedVariant, zbus::wire::OwnedObjectPath)> {
            match algorithm {
                "plain" => Ok((
                    zbus::wire::Variant::from("").try_into_owned().unwrap(),
                    object("/org/freedesktop/secrets/session/s0"),
                )),
                _ => Err(zbus::fdo::Error::NotSupported(algorithm.into())),
            }
        }

        fn read_alias(&self, _name: &str) -> zbus::wire::OwnedObjectPath {
            object(COLLECTION)
        }

        async fn unlock(
            &self,
            _objects: Vec<zbus::wire::OwnedObjectPath>,
            #[zbus(object_server)] server: &zbus::ObjectServer,
        ) -> zbus::fdo::Result<(Vec<zbus::wire::OwnedObjectPath>, zbus::wire::OwnedObjectPath)> {
            if !self.asked.swap(true, Ordering::Relaxed) {
                server.at(PROMPT, Dismissed).await?;
            }
            Ok((Vec::new(), object(PROMPT)))
        }

        #[zbus(property)]
        fn collections(&self) -> Vec<zbus::wire::OwnedObjectPath> {
            vec![object(COLLECTION)]
        }
    }

    #[zbus::interface(name = "org.freedesktop.Secret.Collection")]
    impl LockedCollection {
        fn search_items(&self, _attributes: HashMap<String, String>) -> Vec<zbus::wire::OwnedObjectPath> {
            vec![object(ITEM)]
        }

        #[zbus(property)]
        fn locked(&self) -> bool {
            true
        }
    }

    #[zbus::interface(name = "org.freedesktop.Secret.Item")]
    impl LockedItem {
        #[zbus(property)]
        fn locked(&self) -> bool {
            true
        }
    }

    #[zbus::interface(name = "org.freedesktop.Secret.Prompt")]
    impl Dismissed {
        fn prompt(&self, _window: &str, #[zbus(connection)] bus: &zbus::Connection) {
            let bus = bus.clone();
            tokio::spawn(async move {
                let prompt = bus.object_server().interface::<_, Dismissed>(PROMPT).await.unwrap();
                let none = zbus::wire::Variant::new(Vec::<zbus::wire::OwnedObjectPath>::new());
                prompt.completed(true, none.try_into_owned().unwrap()).await.unwrap();
                bus.object_server().remove::<Dismissed, _>(PROMPT).await.unwrap();
            });
        }

        #[zbus(signal)]
        async fn completed(
            emitter: &zbus::object_server::SignalEmitter<'_>,
            dismissed: bool,
            result: zbus::wire::OwnedVariant,
        ) -> zbus::Result<()>;
    }

    #[tokio::test]
    async fn a_keyring_that_stays_locked_says_so() {
        let dir = std::env::temp_dir().join(format!("insulrd-secrets-locked-test-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let (config, address) = (dir.join("bus.conf"), format!("unix:path={}", dir.join("bus").display()));
        let policy = r#"<allow send_destination="*"/><allow receive_sender="*"/><allow own="*"/>"#;
        let text = format!(
            "<busconfig><type>session</type><listen>{address}</listen><policy context=\"default\">{policy}</policy></busconfig>"
        );
        fs::write(&config, text).unwrap();
        let daemon = Command::new("dbus-daemon")
            .args(["--nofork", "--nopidfile", "--config-file"])
            .arg(&config)
            .kill_on_drop(true)
            .spawn();
        let Ok(_daemon) = daemon else {
            eprintln!("there's no dbus-daemon here to test with");
            return fs::remove_dir_all(&dir).unwrap();
        };
        let listening = async {
            while !dir.join("bus").exists() {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        };
        tokio::time::timeout(Duration::from_secs(30), listening).await.expect("dbus-daemon listens");
        let _keyring = zbus::connection::Builder::address(address.as_str())
            .serve_at("/org/freedesktop/secrets", Locked::default())
            .serve_at(COLLECTION, LockedCollection)
            .serve_at(ITEM, LockedItem)
            .name(SECRET_SERVICE)
            .build()
            .await
            .unwrap();

        let store = Store::with(SecretStore::Keyring, dir.join("secrets"), Some(address));
        let e = store.set("app1", "API_KEY", Some("v1")).await.unwrap_err();
        assert_eq!(
            format!("{e:#}"),
            "the keyring didn't store API_KEY: it's locked, and wasn't unlocked: its prompt was dismissed, or couldn't open"
        );
        // The prompt it gives now isn't there any more.
        let gone = "it's locked, and wasn't unlocked: the prompt it gave was closed already; if it doesn't ask again, \
                    the keyring has to be restarted, as logging out and in does";
        let e = store.set("app1", "API_KEY", Some("v1")).await.unwrap_err();
        assert_eq!(format!("{e:#}"), format!("the keyring didn't store API_KEY: {gone}"));
        let e = store.set("app1", "API_KEY", None).await.unwrap_err();
        assert_eq!(format!("{e:#}"), format!("the keyring didn't delete API_KEY: {gone}"));
        let e = store.resolve("app1", &[stored("API_KEY")], &["API_KEY".to_string()]).await.unwrap_err();
        assert_eq!(format!("{e:#}"), format!("the keyring didn't give API_KEY: {gone}"));
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn only_a_prompt_thats_gone_is_one() {
        let unknown = |said: &str| {
            oo7::dbus::Error::Service(ServiceError::ZBus(zbus::fdo::Error::UnknownObject(said.into()).into()))
        };
        assert!(prompt_is_gone(&unknown("Unknown object '/org/freedesktop/secrets/prompt/p0'")));
        assert!(!prompt_is_gone(&unknown("Unknown object '/org/freedesktop/secrets/collection/login'")));
        assert!(!prompt_is_gone(&oo7::dbus::Error::Dismissed));
    }

    #[tokio::test]
    async fn a_damaged_file_is_left_as_it_is() {
        let dir = std::env::temp_dir().join(format!("insulrd-secrets-damaged-test-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let file = dir.join("app1.json");
        fs::write(&file, "{\"API_KEY\": ").unwrap();
        let store = Store::with(SecretStore::File, dir.clone(), None);
        let e = store.set("app1", "OTHER", Some("v1")).await.unwrap_err();
        assert!(format!("{e:#}").starts_with("reading "), "{e:#}");
        assert_eq!(fs::read_to_string(&file).unwrap(), "{\"API_KEY\": ");
        fs::remove_file(&file).unwrap();
        fs::remove_dir(&dir).unwrap();
    }
}
