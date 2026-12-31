//! What insulrd keeps of workspaces, profiles and their variables, and the
//! profiles' connections and layouts: `insulr workspace`, `profile`,
//! `env`, `connection` and `layout list`, which need no window open.

use std::io::Read;
use std::os::unix::process::CommandExt;
use std::process::Command;

use anyhow::{Context, Result, bail};
use insulr_core::api::{Client, Refused, Reply, Request, Status, code};
use insulr_core::connections::{self, Item, Keep, Launch, Listing, Place};
use insulr_core::printed::{Stdout, Table};
use insulr_core::{DEFAULT_PROFILE, EnvSource, EnvVar, Workspace, formats, integration, paths};
use serde_json::{Value, json};

use crate::cli::{ConnectionCmd, ConnectionList, EnvCmd, EnvList, ProfileCmd, Shell, WorkspaceCmd, WorkspaceList};

/// `insulr workspace` and its commands that insulrd answers.
pub fn workspace(command: Option<WorkspaceCmd>, list: WorkspaceList) -> Result<()> {
    match command {
        None => list_workspaces(&list),
        Some(WorkspaceCmd::List(list)) => list_workspaces(&list),
        Some(WorkspaceCmd::Create { name, directory, profile, connection, keep }) => {
            let mut client = Client::connect()?;
            let profile = match profile {
                Some(wanted) => Some(find_profile(&client.status()?, &wanted)?),
                None => None,
            };
            let in_profile = profile.as_deref().unwrap_or(DEFAULT_PROFILE);
            let connection = connection.map(|command| kept(Launch::typed(&command), keep, in_profile)).transpose()?;
            let key = Workspace::key(in_profile, &name);
            client.call(&Request::Create { name, directory, profile, environment: Vec::new(), connection })?;
            // A script takes the key alone.
            match Stdout::here().is_piped() {
                true => println!("{key}"),
                false => println!("created {key}; open a shell in it with: insulr workspace shell {key}"),
            }
            Ok(())
        }
        Some(WorkspaceCmd::Directory { name, dir, clear }) => {
            let name = resolve(&name)?;
            let mut client = Client::connect()?;
            if dir.is_some() || clear {
                client.call(&Request::SetDirectory { name, directory: dir })?;
                return Ok(());
            }
            match &found(&client.status()?, &name)?.directory {
                Some(directory) => println!("{}", directory.display()),
                None => println!("the home directory"),
            }
            Ok(())
        }
        Some(WorkspaceCmd::Connection { name, command, keep, clear }) => {
            let name = resolve(&name)?;
            let mut client = Client::connect()?;
            if clear {
                client.call(&Request::SetConnection { name, connection: None })?;
                return Ok(());
            }
            let status = client.status()?;
            let workspace = found(&status, &name)?;
            if command.is_some() || keep.is_some() {
                let launch = match command {
                    Some(command) => Launch::typed(&command),
                    None => workspace.connection.clone().with_context(|| {
                        format!("{name}'s terminals run on this computer; give the command that connects them, too")
                    })?,
                };
                let connection = Some(kept(launch, keep, &workspace.profile)?);
                client.call(&Request::SetConnection { name, connection })?;
                return Ok(());
            }
            match &workspace.connection {
                Some(launch) => println!("{}", launch.shown()),
                None => println!("a shell on this computer"),
            }
            Ok(())
        }
        Some(WorkspaceCmd::Rename { name, new_name, yes }) => {
            closes(&mut Client::connect()?, &Request::RenameWorkspace { name: resolve(&name)?, new_name, close: yes })
        }
        Some(WorkspaceCmd::Move { name, profile, yes }) => {
            let name = resolve(&name)?;
            let mut client = Client::connect()?;
            let profile = find_profile(&client.status()?, &profile)?;
            closes(&mut client, &Request::SetWorkspaceProfile { name, profile, close: yes })
        }
        Some(WorkspaceCmd::Delete { name, everything, yes }) => {
            let request = Request::Remove { name: resolve(&name)?, purge: everything, close: yes };
            closes(&mut Client::connect()?, &request)
        }
        Some(WorkspaceCmd::Shell(asked)) => shell(asked),
        Some(WorkspaceCmd::Show { .. } | WorkspaceCmd::Archive { .. } | WorkspaceCmd::Unarchive { .. }) => {
            unreachable!("the window answers these")
        }
    }
}

/// Asks insulrd for `request`, which closes what's open in a workspace or a
/// Host view. It refuses that unasked, and what it says then goes on with how
/// to ask.
fn closes(client: &mut Client, request: &Request) -> Result<()> {
    match client.call(request) {
        Err(e) if Refused::code_of(&e) == Some(code::OPEN) => bail!("{e:#}; or run it with --yes to close that"),
        done => done.map(|_| ()),
    }
}

/// The workspaces a profile has archived, which its window settings keep.
/// Settings from a newer Insulr are read as the app reads them: for the
/// keys this one knows.
fn archived(profile: &str) -> Vec<String> {
    let path = paths::profile_dir(profile).join("gui.toml");
    let Ok(text) = std::fs::read_to_string(&path) else { return Vec::new() };
    let Ok(settings) = formats::lenient::<toml::Table>(&formats::PROFILE_GUI, &path, &text).map(|read| read.value)
    else {
        return Vec::new();
    };
    let Some(names) = settings.get("archived_workspaces").and_then(|names| names.as_array()) else {
        return Vec::new();
    };
    names.iter().filter_map(|name| name.as_str().map(String::from)).collect()
}

/// `insulr workspace list`: each workspace, its profile when there's more
/// than one, its directory, its variables and what it connects to. Piped,
/// a line each, with tabs between its key, its profile, its directory and
/// whether it's archived.
fn list_workspaces(list: &WorkspaceList) -> Result<()> {
    let status = Client::connect()?.status()?;
    for name in &status.unreadable {
        if let Some(said) = status.unreadable_said(name) {
            eprintln!("insulr: {said}. It's left out");
        }
    }
    // Which are archived is in the window settings of the Insulr of this
    // machine, which says nothing of a host's workspaces.
    let archived: Vec<String> = match crate::host::current() {
        Some(_) => Vec::new(),
        None => status.profiles.iter().flat_map(|p| archived(&p.id)).collect(),
    };
    let listed: Vec<_> = status.workspaces.iter().filter(|w| !list.archived || archived.contains(&w.name)).collect();
    if list.json {
        let listed: Vec<Value> = listed
            .iter()
            .map(|w| {
                json!({
                    "name": Workspace::short(&w.name),
                    "key": w.name,
                    "profile": w.profile,
                    "directory": w.directory,
                    "environment": w.environment.iter().map(|s| s.def.name.as_str()).collect::<Vec<_>>(),
                    "connection": w.connection.as_ref().map(|c| c.command.as_str()),
                    "keep": w.connection.as_ref().map(|c| c.keep.name()),
                    "archived": archived.contains(&w.name),
                })
            })
            .collect();
        print!("{}", Stdout::here().json(&listed));
        return Ok(());
    }
    if Stdout::here().is_piped() {
        let mut table = Table::new(&["KEY", "PROFILE", "DIRECTORY", "ARCHIVED"]);
        for w in listed {
            let directory = w.directory.as_ref().map(|d| d.display().to_string()).unwrap_or_default();
            let archived = if archived.contains(&w.name) { "archived" } else { "" };
            table.row([w.name.clone(), w.profile.clone(), directory, archived.to_string()]);
        }
        print!("{}", Stdout::Piped.table(&table));
        return Ok(());
    }
    for w in listed {
        let profile = match status.profiles.len() {
            ..=1 => String::new(),
            _ => format!("  ({})", status.profile_name(&w.profile)),
        };
        let note = if archived.contains(&w.name) { "  archived" } else { "" };
        println!("\n{}{profile}{note}", w.name);
        if let Some(src) = &w.directory {
            println!("  directory  {}", src.display());
        }
        if !w.environment.is_empty() {
            let names: Vec<&str> = w.environment.iter().map(|s| s.def.name.as_str()).collect();
            println!("  env        {}", names.join(", "));
        }
        if let Some(launch) = &w.connection {
            let there = if launch.keep == Keep::There { ", and terminals are kept there" } else { "" };
            println!("  connects   {}{there}", launch.shown());
        }
    }
    Ok(())
}

/// `insulr profile` and its commands that insulrd answers.
pub fn profile(command: Option<ProfileCmd>, json: bool) -> Result<()> {
    match command {
        None => list_profiles(json),
        Some(ProfileCmd::List(list)) => list_profiles(list.json),
        Some(ProfileCmd::Create { name }) => match Client::connect()?.call(&Request::CreateProfile { name })? {
            Reply::Profile { id } => {
                println!("{id}");
                Ok(())
            }
            other => bail!("unexpected reply {other:?}"),
        },
        Some(ProfileCmd::Rename { profile, new_name }) => {
            let mut client = Client::connect()?;
            let id = find_profile(&client.status()?, &profile)?;
            client.call(&Request::RenameProfile { id, name: new_name })?;
            Ok(())
        }
        Some(ProfileCmd::Delete { profile, yes }) => {
            let mut client = Client::connect()?;
            let id = find_profile(&client.status()?, &profile)?;
            closes(&mut client, &Request::RemoveProfile { id, close: yes })
        }
        Some(ProfileCmd::Show { .. }) => unreachable!("the window answers this"),
    }
}

fn list_profiles(json: bool) -> Result<()> {
    let status = Client::connect()?.status()?;
    let workspaces = |id: &str| -> Vec<&str> {
        status.workspaces.iter().filter(|w| w.profile == id).map(|w| w.name.as_str()).collect()
    };
    let stdout = Stdout::here();
    if json {
        let listed: Vec<Value> = status
            .profiles
            .iter()
            .map(|p| json!({ "id": p.id, "name": p.name, "workspaces": workspaces(&p.id) }))
            .collect();
        print!("{}", stdout.json(&listed));
        return Ok(());
    }
    let mut table = Table::new(&["ID", "NAME", "WORKSPACES"]);
    for profile in &status.profiles {
        let names = workspaces(&profile.id);
        let names = if names.is_empty() { "-".to_string() } else { names.join(", ") };
        table.row([profile.id.clone(), profile.name.clone(), names]);
    }
    print!("{}", stdout.table(&table));
    Ok(())
}

/// The workspace `--workspace` names, or the one this runs in.
fn workspace_named(given: Option<String>) -> Result<String> {
    let name = given
        .or_else(|| std::env::var("INSULR_WORKSPACE").ok().filter(|w| !w.is_empty()))
        .context("say which workspace with --workspace NAME; run in one of its terminals, it's that one")?;
    resolve(&name)
}

/// `insulr env` and its commands.
pub fn env(command: Option<EnvCmd>, list: EnvList) -> Result<()> {
    let (workspace, change) = match command {
        None => (list.workspace.workspace, None),
        Some(EnvCmd::List(list)) => {
            return list_env(&workspace_named(list.workspace.workspace)?, list.json);
        }
        Some(EnvCmd::Create { var, workspace, value, secret: _, command, off }) => {
            let source = match (value, command) {
                (Some(value), _) => EnvSource::Value { value },
                (None, Some(command)) => EnvSource::Command { command },
                (None, None) => EnvSource::Secret,
            };
            (workspace.workspace, Some(Change::Add(EnvVar { name: var, source, default: !off })))
        }
        Some(EnvCmd::Set { var, workspace }) => (workspace.workspace, Some(Change::Set(var))),
        Some(EnvCmd::Delete { var, workspace }) => (workspace.workspace, Some(Change::Remove(var))),
    };
    let name = workspace_named(workspace)?;
    let Some(change) = change else { return list_env(&name, list.json) };
    let mut client = Client::connect()?;
    let environment = found(&client.status()?, &name)?.environment.clone();
    let mut defs: Vec<EnvVar> = environment.iter().map(|s| s.def.clone()).collect();
    // A secret's value goes once the variable is saved as one no more, or
    // without it.
    let forget_value = |client: &mut Client, secret: String| -> Result<()> {
        let stored = environment.iter().any(|s| s.def.name == secret && s.stored);
        let what = format!("{secret} is changed, but the value it had as a secret is still stored");
        match client.call(&Request::SetSecretValue { name: name.clone(), secret, value: None }) {
            Err(e) if stored => Err(e.context(what)),
            _ => Ok(()),
        }
    };
    match change {
        Change::Add(def) => {
            let was_secret = defs.iter().any(|d| d.name == def.name && d.source == EnvSource::Secret);
            let gone = (was_secret && def.source != EnvSource::Secret).then(|| def.name.clone());
            match defs.iter_mut().find(|d| d.name == def.name) {
                Some(old) => *old = def,
                None => defs.push(def),
            }
            client.call(&Request::SetEnvironment { name: name.clone(), environment: defs })?;
            if let Some(secret) = gone {
                forget_value(&mut client, secret)?;
            }
        }
        Change::Remove(var) => {
            if !defs.iter().any(|d| d.name == var) {
                bail!("{name} has no variable {var}");
            }
            defs.retain(|d| d.name != var);
            client.call(&Request::SetEnvironment { name: name.clone(), environment: defs })?;
            forget_value(&mut client, var)?;
        }
        Change::Set(var) => {
            let Some(def) = defs.iter_mut().find(|d| d.name == var) else {
                bail!("{name} has no variable {var}; insulr env create {var} defines it");
            };
            let mut value = String::new();
            std::io::stdin().read_to_string(&mut value)?;
            let value = value.trim_end_matches(['\n', '\r']).to_string();
            match &mut def.source {
                EnvSource::Secret => {
                    client.call(&Request::SetSecretValue { name, secret: var, value: Some(value) })?;
                }
                EnvSource::Value { value: was } => {
                    *was = value;
                    client.call(&Request::SetEnvironment { name, environment: defs })?;
                }
                EnvSource::Command { command } => bail!(
                    "{var} takes its value from `{command}`; insulr env create {var} --value or --secret gives it \
                     one of its own"
                ),
            }
        }
    }
    Ok(())
}

/// What `insulr env` changes.
enum Change {
    Add(EnvVar),
    Set(String),
    Remove(String),
}

fn list_env(name: &str, json: bool) -> Result<()> {
    let status = Client::connect()?.status()?;
    let environment = &found(&status, name)?.environment;
    let stdout = Stdout::here();
    if json {
        let listed: Vec<Value> = environment
            .iter()
            .map(|s| {
                let mut listed = json!({ "name": s.def.name, "default": s.def.default });
                let source = match &s.def.source {
                    EnvSource::Value { value } => json!({ "source": "value", "value": value }),
                    EnvSource::Secret => json!({ "source": "secret", "stored": s.stored }),
                    EnvSource::Command { command } => json!({ "source": "command", "command": command }),
                };
                if let (Some(listed), Value::Object(source)) = (listed.as_object_mut(), source) {
                    listed.extend(source);
                }
                listed
            })
            .collect();
        print!("{}", stdout.json(&listed));
        return Ok(());
    }
    let mut table = Table::new(&["NAME", "SOURCE", "VALUE", "DEFAULT"]);
    for s in environment {
        let (source, value) = match &s.def.source {
            EnvSource::Value { value } => ("value", value.as_str()),
            EnvSource::Secret if s.stored => ("secret", "stored"),
            EnvSource::Secret => ("secret", "no value yet"),
            EnvSource::Command { command } => ("command", command.as_str()),
        };
        let default = if s.def.default { "on" } else { "off" };
        table.row([s.def.name.as_str(), source, value, default]);
    }
    print!("{}", stdout.table(&table));
    Ok(())
}

/// `insulr connection` and its commands.
pub fn connection(command: Option<ConnectionCmd>, list: ConnectionList) -> Result<()> {
    let (profile, change) = match command {
        None => return list_connections(list),
        Some(ConnectionCmd::List(list)) => return list_connections(list),
        Some(ConnectionCmd::Save {
            name,
            command,
            detail,
            keep,
            color,
            clear_color,
            file_links,
            clear_file_links,
            profile,
        }) => {
            if let Some(color) = color.as_deref().filter(|c| !insulr_core::windows::is_color(c)) {
                bail!("{color} isn't a color: give an accent color's name, such as teal, or #rrggbb");
            }
            let changes = Changes {
                detail,
                keep: keep.as_deref().and_then(connections::Keep::named),
                color: if clear_color { Some(String::new()) } else { color },
                file_links: match clear_file_links {
                    true => Some(None),
                    false => file_links.as_deref().and_then(connections::FileLinks::named).map(Some),
                },
            };
            match command {
                Some(command) => {
                    let saved = changes.apply(connections::Connection { name, command, ..Default::default() });
                    (profile.profile, Saved::Save(Box::new(saved)))
                }
                None => (profile.profile, Saved::Change(name, changes)),
            }
        }
        Some(ConnectionCmd::Delete { name, profile }) => (profile.profile, Saved::Forget(name)),
        Some(ConnectionCmd::Enable { source, profile }) => (profile.profile, Saved::Enable(source, true)),
        Some(ConnectionCmd::Disable { source, profile }) => (profile.profile, Saved::Enable(source, false)),
        Some(ConnectionCmd::Run { .. }) => unreachable!("insulr runs it itself"),
    };
    change_connections(profile, change)
}

fn list_connections(list: ConnectionList) -> Result<()> {
    let ConnectionList { profile, workspace, directory, json } = list;
    let found = workspace.as_deref().map(find_workspace).transpose()?;
    let profile = match (profile, &found) {
        (Some(profile), _) => find_profile(&Client::connect()?.status()?, &profile)?,
        (None, Some(found)) => found.profile.clone(),
        (None, None) => DEFAULT_PROFILE.to_string(),
    };
    // Commands as a pane there runs them, passing on its default variables.
    let names: Vec<String> =
        found.iter().flat_map(|w| w.environment.iter().filter(|s| s.default).map(|s| s.name.clone())).collect();
    let start = connections::ShellStart::default();
    let file = connections::File::load(&profile)?;
    let mut listed: Vec<(String, String, String)> = file
        .connections
        .iter()
        .map(|c| ("Saved".to_string(), c.name.clone(), Item::saved(c).launch().command_with(&names, start)))
        .collect();
    let place = Place { workspace, dir: directory };
    let insulr = std::env::current_exe()?.display().to_string();
    for source in file.sources().into_iter().filter(|s| s.enabled) {
        match connections::list(&source, &place, &insulr, source.list_timeout()) {
            Listing::Items(items, left_out) => {
                for why in left_out {
                    eprintln!("{}: {why}", source.title);
                }
                // One that's saved is listed once, as in a connection pane.
                for item in items.into_iter().filter(|item| file.saved_running(&item.command).is_none()) {
                    let command = item.launch().command_with(&names, start);
                    listed.push((source.title.clone(), item.name.clone(), command));
                }
            }
            Listing::Missing => {}
            Listing::Failed(why) => eprintln!("{}: {why}", source.title),
        }
    }
    let stdout = Stdout::here();
    if json {
        let listed: Vec<Value> = listed
            .iter()
            .map(|(source, name, command)| json!({ "source": source, "name": name, "command": command }))
            .collect();
        print!("{}", stdout.json(&listed));
        return Ok(());
    }
    let mut table = Table::new(&["SOURCE", "NAME", "COMMAND"]);
    for (source, name, command) in listed {
        table.row([source, name, connections::shown(&command)]);
    }
    print!("{}", stdout.table(&table));
    Ok(())
}

/// What `insulr connection` changes in a profile's connections.toml.
enum Saved {
    /// Saves this connection, in place of one called the same.
    Save(Box<connections::Connection>),
    /// Changes what's given of the connection called this: a saved one, or
    /// else one a source lists, which is saved so.
    Change(String, Changes),
    /// Deletes the saved connection called this.
    Forget(String),
    /// Turns a source on or off.
    Enable(String, bool),
}

/// What `insulr connection save` gives besides a name and a command.
struct Changes {
    detail: Option<String>,
    keep: Option<connections::Keep>,
    color: Option<String>,
    /// `Some(None)` leaves it to its source and the profile's preferences.
    file_links: Option<Option<connections::FileLinks>>,
}

impl Changes {
    fn apply(self, connection: connections::Connection) -> connections::Connection {
        connections::Connection {
            detail: self.detail.unwrap_or(connection.detail),
            keep: self.keep.unwrap_or(connection.keep),
            color: self.color.unwrap_or(connection.color),
            file_links: self.file_links.unwrap_or(connection.file_links),
            ..connection
        }
    }
}

/// The connection called `name` that a source of `file` lists, as a pane
/// on this computer lists it.
fn listed_connection(file: &connections::File, name: &str) -> Result<Option<connections::Connection>> {
    let insulr = std::env::current_exe()?.display().to_string();
    let place = Place::default();
    for source in file.sources().into_iter().filter(|s| s.enabled) {
        if let Listing::Items(items, _) = connections::list(&source, &place, &insulr, source.list_timeout())
            && let Some(item) = items.into_iter().find(|item| item.name == name)
        {
            return Ok(Some(item.to_saved()));
        }
    }
    Ok(None)
}

/// Changes a profile's connections.toml, read again first. A file that
/// can't be read is left as it is, as Insulr leaves it.
fn change_connections(profile: Option<String>, change: Saved) -> Result<()> {
    let profile = match profile {
        Some(profile) => find_profile(&Client::connect()?.status()?, &profile)?,
        None => DEFAULT_PROFILE.to_string(),
    };
    let load = || connections::File::load(&profile).context("fix connections.toml first");
    let mut file = load()?;
    match change {
        Saved::Save(connection) => {
            if connection.name.trim().is_empty() || connection.command.trim().is_empty() {
                bail!("a saved connection needs a name and a command");
            }
            file.keep_connection(*connection);
        }
        Saved::Change(name, changes) => {
            let saved = |file: &connections::File| file.connections.iter().find(|c| c.name == name).cloned();
            let found = match saved(&file) {
                Some(saved) => saved,
                None => {
                    let listed = listed_connection(&file, &name)?.with_context(|| {
                        format!("there's no connection called {name}; give --command to save a new one, or see insulr connection list")
                    })?;
                    // The sources took their time, and it may be another
                    // file by now.
                    file = load()?;
                    saved(&file).unwrap_or(listed)
                }
            };
            file.keep_connection(changes.apply(found));
        }
        Saved::Forget(name) => {
            if !file.forget_connection(&name) {
                bail!("there's no saved connection called {name}");
            }
        }
        Saved::Enable(source, enabled) => {
            file.enable_source(&source, enabled)?;
        }
    }
    file.save(&profile)
}

/// `insulr layout list`: the layouts in ~/.config/insulr/layouts.
pub fn list_layouts(json: bool) -> Result<()> {
    let names = layout_names();
    let stdout = Stdout::here();
    if json {
        let listed: Vec<Value> = names.iter().map(|name| json!({ "name": name })).collect();
        print!("{}", stdout.json(&listed));
        return Ok(());
    }
    let mut table = Table::new(&["NAME"]);
    for name in names {
        table.row([name]);
    }
    print!("{}", stdout.table(&table));
    Ok(())
}

/// The layouts' names, from their files, in order.
pub fn layout_names() -> Vec<String> {
    let mut names: Vec<String> = match std::fs::read_dir(paths::layouts_dir()) {
        Ok(entries) => entries
            .flatten()
            .map(|entry| entry.path())
            .filter(|path| path.is_file() && path.extension().is_some_and(|e| e == "toml"))
            .filter_map(|path| path.file_stem()?.to_str().map(String::from))
            .filter(|name| !name.starts_with('.'))
            .collect(),
        Err(_) => Vec::new(),
    };
    names.sort_by_key(|name| name.to_lowercase());
    names
}

/// `launch`, for a workspace of `profile`, with its shells kept where `keep`
/// says, when it does. Only a machine that a source names can keep them.
fn kept(launch: Launch, keep: Option<String>, profile: &str) -> Result<Launch> {
    let Some(keep) = keep.as_deref().and_then(Keep::named) else { return Ok(launch) };
    if keep == Keep::There && connections::host_of(&launch, &connections::File::load(profile)?.sources()).is_none() {
        bail!("{} doesn't reach a machine over ssh, which is what can keep terminals", launch.shown());
    }
    Ok(Launch { keep, ..launch })
}

/// `insulr workspace shell`: the program its command names, with its
/// arguments, in the workspace's directory with its variables in the
/// environment, in place of this one.
fn shell(asked: Shell) -> Result<()> {
    let Shell { name, env, no_env, dotenv, directory, login, integration, command } = asked;
    let name = resolve(&name)?;
    let env = if no_env { Some(Vec::new()) } else { (!env.is_empty()).then_some(env) };
    // Tried after the usual directory, which stays if it fails.
    let cd = directory.map(|dir| format!("cd {} 2>/dev/null; ", shell_quote(&dir))).unwrap_or_default();
    let command = match command.is_empty() {
        true => {
            let shell = std::env::var("SHELL").ok().filter(|s| !s.is_empty());
            integration::start_words(shell.as_deref().unwrap_or("/bin/sh"), login, integration)
        }
        false => command,
    };
    let status = Client::connect()?.status()?;
    let p = found(&status, &name)?;
    let staged = Client::connect()?.call(&Request::StageSession { name: name.clone(), env, dotenv })?;
    let session = match staged {
        Reply::Session { id: Some(id) } => paths::sessions_dir().join(format!("{id}.env")).display().to_string(),
        _ => String::new(),
    };
    let dir = p.directory.clone().or_else(std::env::home_dir).unwrap_or_else(|| "/".into());

    // Source the staged variables and delete them, then run the command,
    // which follows the file in sh's arguments.
    let mut cmd = Command::new("sh");
    cmd.current_dir(&dir).args([
        "-c",
        &format!("f=\"$1\"; shift; if [ -f \"$f\" ]; then set -a; . \"$f\"; set +a; rm -f \"$f\"; fi; {cd}exec \"$@\""),
        "insulr",
        &session,
    ]);
    cmd.args(&command);
    if std::env::var_os("SHELL").is_none() {
        cmd.env("SHELL", "/bin/sh");
    }
    cmd.env("INSULR_WORKSPACE", &name);
    Err(cmd.exec()).context("running the shell")
}

fn shell_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', r"'\''"))
}

/// The workspace with key `name` in what insulrd says.
fn found<'a>(status: &'a Status, name: &str) -> Result<&'a insulr_core::api::WorkspaceStatus> {
    if let Some(said) = status.unreadable_said(name) {
        bail!(said);
    }
    status.workspaces.iter().find(|p| p.name == name).with_context(|| format!("no workspace named {name}"))
}

/// A profile's id, from its id or its name.
pub fn find_profile(status: &Status, wanted: &str) -> Result<String> {
    status
        .profiles
        .iter()
        .find(|p| p.id == wanted)
        .or_else(|| status.profiles.iter().find(|p| p.name.eq_ignore_ascii_case(wanted.trim())))
        .map(|p| p.id.clone())
        .with_context(|| format!("no profile {wanted}; insulr profile list shows them"))
}

/// The key of the workspace `name` names, which has to be there.
pub fn existing(name: &str) -> Result<String> {
    let key = resolve(name)?;
    workspace_keys()?.into_iter().find(|known| *known == key).with_context(|| format!("no workspace named {name}"))
}

/// The keys of the workspaces there are: those of the files here, or with
/// a host named, those its insulrd says it has, whose files are on that
/// machine, those this insulr can't read included.
fn workspace_keys() -> Result<Vec<String>> {
    if crate::host::current().is_some() {
        return Ok(keys_in(Client::connect()?.status()?));
    }
    Ok(Workspace::load_all()?.into_iter().map(|w| w.name).collect())
}

/// The keys of the workspaces in what insulrd says.
fn keys_in(status: Status) -> Vec<String> {
    status.workspaces.into_iter().map(|w| w.name).chain(status.unreadable).collect()
}

fn find_workspace(name: &str) -> Result<Workspace> {
    let key = resolve(name)?;
    Workspace::load_all()?.into_iter().find(|p| p.name == key).with_context(|| format!("no workspace named {name}"))
}

/// The key of the workspace `name` names: its key, or its name when no
/// other profile has a workspace called that too (see `Workspace::key`).
pub fn resolve(name: &str) -> Result<String> {
    resolve_in(&workspace_keys()?, name)
}

/// The key of the workspace `name` names, of those with keys `workspaces`.
fn resolve_in(workspaces: &[String], name: &str) -> Result<String> {
    if workspaces.iter().any(|key| key == name) {
        return Ok(name.to_string());
    }
    let called: Vec<&str> =
        workspaces.iter().filter(|key| Workspace::short(key) == name).map(|key| key.as_str()).collect();
    match called.as_slice() {
        [only] => Ok(only.to_string()),
        [] => Ok(name.to_string()),
        several => bail!("{name} is in several profiles; say which: {}", several.join(", ")),
    }
}

#[cfg(test)]
mod tests {
    use insulr_core::api::WorkspaceStatus;

    use super::*;

    #[test]
    fn what_isnt_given_of_a_connection_stays() {
        let saved = connections::Connection {
            name: "prod".into(),
            color: "teal".into(),
            file_links: Some(connections::FileLinks::Fetch),
            ..Default::default()
        };
        let nothing = || Changes { detail: None, keep: None, color: None, file_links: None };
        assert_eq!(nothing().apply(saved.clone()), saved);
        let changed =
            Changes { file_links: Some(Some(connections::FileLinks::Copy)), ..nothing() }.apply(saved.clone());
        assert_eq!(changed.file_links, Some(connections::FileLinks::Copy));
        let cleared = Changes { file_links: Some(None), ..nothing() }.apply(saved);
        assert_eq!((cleared.file_links, cleared.color.as_str()), (None, "teal"));
    }

    #[test]
    fn workspaces_this_insulr_cant_read_are_named_too() {
        let readable = |name: &str, profile: &str| WorkspaceStatus {
            name: name.into(),
            profile: profile.into(),
            directory: None,
            environment: Vec::new(),
            connection: None,
        };
        let status = Status {
            workspaces: vec![readable("home/app2", "home"), readable("app1", "default")],
            profiles: Vec::new(),
            unreadable: vec!["work/app2".into(), "app3".into()],
            ..Default::default()
        };
        let keys = keys_in(status.clone());
        let said = resolve_in(&keys, "app2").unwrap_err().to_string();
        assert_eq!(said, "app2 is in several profiles; say which: home/app2, work/app2");
        assert_eq!(resolve_in(&keys, "app3").unwrap(), "app3");
        assert_eq!(resolve_in(&keys, "work/app2").unwrap(), "work/app2");
        assert_eq!(resolve_in(&keys, "app1").unwrap(), "app1");
        let said = found(&status, &resolve_in(&keys, "app3").unwrap()).unwrap_err().to_string();
        assert!(said.contains("which can't read workspace app3;"), "{said}");
    }
}
