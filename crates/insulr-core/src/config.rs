use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};

use crate::connections::Launch;
use crate::{formats, paths};

/// `~/.config/insulr/config.toml`: what every profile shares.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Config {
    /// Where secret values are kept.
    pub secret_store: SecretStore,
}

/// The profile workspaces belong to unless they say otherwise. It always
/// exists.
pub const DEFAULT_PROFILE: &str = "default";

/// `~/.config/insulr/profiles/<id>/profile.toml`: a context you work in,
/// such as a workplace or your own projects, with its own workspaces. The
/// app keeps its own settings for the profile beside this file, in gui.toml.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Profile {
    /// Its directory's name, made from the name it was created with.
    #[serde(skip)]
    pub id: String,
    pub name: String,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SecretStore {
    /// The keyring while a Secret Service is on the session bus, running or
    /// one the bus starts when asked, and files otherwise. Values in files
    /// move into the keyring once it's used.
    #[default]
    Auto,
    /// `~/.local/share/insulr/secrets/<workspace>.json`, readable only by you.
    File,
    /// The desktop keyring over the Secret Service API, and never files. The
    /// keyring may ask to be unlocked, or created, on first use.
    Keyring,
}

/// An environment variable a workspace can set in its terminals. A
/// secret's value never lands on disk unless written to a `.env` file.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct EnvVar {
    pub name: String,
    pub source: EnvSource,
    /// Set in new terminals unless deselected.
    pub default: bool,
}

/// Where a variable's value comes from.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", from = "ReadSource")]
pub enum EnvSource {
    /// Plain text, kept with the workspace's settings.
    Value { value: String },
    /// A secret Insulr stores, in the desktop keyring or a file (see
    /// `SecretStore`), and never shows.
    #[default]
    Secret,
    /// The output of a command run on the host, e.g. `gh auth token`.
    Command { command: String },
}

/// What an `EnvSource` is read as. Its `secret` is written with braces, so
/// that a field it doesn't have is refused: serde passes over the fields
/// given to a variant without them.
#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
enum ReadSource {
    Value { value: String },
    Secret {},
    Command { command: String },
}

impl From<ReadSource> for EnvSource {
    fn from(read: ReadSource) -> Self {
        match read {
            ReadSource::Value { value } => EnvSource::Value { value },
            ReadSource::Secret {} => EnvSource::Secret,
            ReadSource::Command { command } => EnvSource::Command { command },
        }
    }
}

impl Default for Profile {
    fn default() -> Self {
        Self { id: DEFAULT_PROFILE.into(), name: "Default".into() }
    }
}

fn workspace_file_name(path: &Path) -> Option<&str> {
    if path.extension().is_none_or(|e| e != "toml") {
        return None;
    }
    path.file_stem()?.to_str()
}

impl Config {
    pub fn path() -> PathBuf {
        paths::config_dir().join("config.toml")
    }

    pub fn save(&self) -> Result<()> {
        formats::write(&formats::CONFIG, &Self::path(), &formats::text(&formats::CONFIG, self)?)
    }

    /// Loads the config, writing out the defaults on first run so they're
    /// discoverable.
    pub fn load() -> Result<Self> {
        let path = Self::path();
        match fs::read_to_string(&path) {
            Ok(text) => formats::read(&formats::CONFIG, &path, &text),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                let config = Self::default();
                config.save()?;
                Ok(config)
            }
            Err(e) => Err(e).with_context(|| format!("reading {}", path.display())),
        }
    }
}

impl Profile {
    /// A profile called `name` with the built-in defaults, and an id that
    /// none of `taken` has.
    pub fn new(name: &str, taken: &[&str]) -> Result<Profile> {
        let name = name.trim();
        Self::validate_name(name)?;
        // "Acme Corp." -> "acme-corp"
        let mut base = String::new();
        for c in name.to_lowercase().chars() {
            if c.is_ascii_alphanumeric() {
                base.push(c);
            } else if !base.is_empty() && !base.ends_with('-') {
                base.push('-');
            }
        }
        let base: String = base.chars().take(32).collect();
        let base = match base.trim_end_matches('-') {
            "" => "profile",
            base => base,
        };
        let id = (1..)
            .map(|n| if n == 1 { base.to_string() } else { format!("{base}-{n}") })
            .find(|id| !taken.contains(&id.as_str()))
            .unwrap();
        Ok(Profile { id, name: name.to_string() })
    }

    pub fn validate_name(name: &str) -> Result<()> {
        if name.trim().is_empty() {
            bail!("a profile needs a name");
        }
        if name.chars().count() > 40 || name.chars().any(char::is_control) {
            bail!("profile names are up to 40 characters on one line");
        }
        Ok(())
    }

    /// Ids name directories, so only what `new` makes is accepted.
    pub fn validate_id(id: &str) -> Result<()> {
        let ok = !id.is_empty()
            && id.len() <= 40
            && id.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
            && !id.starts_with('-');
        if !ok {
            bail!("{id:?} isn't a profile id");
        }
        Ok(())
    }

    fn path(id: &str) -> PathBuf {
        paths::profile_dir(id).join("profile.toml")
    }

    /// Every profile, the default one first and the rest by name.
    pub fn load_all() -> Result<Vec<Profile>> {
        Self::load_in(&paths::config_dir().join("profiles"))
    }

    fn load_in(dir: &Path) -> Result<Vec<Profile>> {
        let entries = match fs::read_dir(dir) {
            Ok(entries) => entries,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(e) => return Err(e).with_context(|| format!("reading {}", dir.display())),
        };
        let mut profiles = Vec::new();
        for entry in entries {
            let Some(id) = entry?.file_name().to_str().map(String::from) else { continue };
            if Self::validate_id(&id).is_err() {
                continue;
            }
            let path = dir.join(&id).join("profile.toml");
            let text = match fs::read_to_string(&path) {
                Ok(text) => text,
                // No profile's directory, or a file.
                Err(e) if matches!(e.kind(), std::io::ErrorKind::NotFound | std::io::ErrorKind::NotADirectory) => {
                    continue;
                }
                Err(e) => return Err(e).with_context(|| format!("reading {}", path.display())),
            };
            let mut profile: Profile = formats::read(&formats::PROFILE, &path, &text)?;
            profile.id = id;
            profiles.push(profile);
        }
        profiles.sort_by_key(|p| (p.id != DEFAULT_PROFILE, p.name.to_lowercase()));
        Ok(profiles)
    }

    pub fn save(&self) -> Result<()> {
        Self::validate_id(&self.id)?;
        self.write(&Self::path(&self.id))
    }

    fn write(&self, path: &Path) -> Result<()> {
        formats::write(&formats::PROFILE, path, &formats::text(&formats::PROFILE, self)?)
    }

    /// Removes the profile's settings, the app's included.
    pub fn delete(id: &str) -> Result<()> {
        Self::validate_id(id)?;
        if id == DEFAULT_PROFILE {
            bail!("the default profile can't be deleted");
        }
        let dir = paths::profile_dir(id);
        fs::remove_dir_all(&dir).with_context(|| format!("removing {}", dir.display()))
    }

    /// Writes the default profile when it's missing. For insulrd, at
    /// startup.
    pub fn ensure_default() -> Result<()> {
        let path = Self::path(DEFAULT_PROFILE);
        if path.exists() { Ok(()) } else { Profile::default().write(&path) }
    }
}

/// `~/.config/insulr/workspaces/<name>.toml`
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Workspace {
    /// Its key (see `Workspace::key`): its name in the default profile,
    /// `<profile>/<name>` in another.
    #[serde(skip)]
    pub name: String,
    /// The profile it belongs to, the one whose directory its file is in.
    pub profile: String,
    /// The directory its terminals start in.
    pub directory: Option<PathBuf>,
    /// The variables its terminals can have.
    pub environment: Vec<EnvVar>,
    /// What its terminal panes run in place of a shell on this computer,
    /// such as `ssh devbox`, as a connection pane would.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub connection: Option<Launch>,
}

impl Default for Workspace {
    fn default() -> Self {
        Self {
            name: String::new(),
            profile: DEFAULT_PROFILE.into(),
            directory: None,
            environment: Vec::new(),
            connection: None,
        }
    }
}

impl Workspace {
    /// A name is a file's name, here and in insulrd's data, and an
    /// argument to insulr: up to 64 characters on one line, with no '/'
    /// and no space at either end, and not starting with '-' (an option),
    /// '@' (the app's Host views) or '.' (a hidden file).
    /// What a workspace called `name` in `profile` goes by: in its file's
    /// path, `INSULR_WORKSPACE`, insulr and its data directories. In the
    /// default profile that's its name, and in another it's
    /// `<profile>/<name>`, so two profiles can each have an `app1`.
    pub fn key(profile: &str, name: &str) -> String {
        if profile == DEFAULT_PROFILE { name.to_string() } else { format!("{profile}/{name}") }
    }

    /// A key's profile and name.
    pub fn parse_key(key: &str) -> (&str, &str) {
        match key.split_once('/') {
            Some((profile, name)) => (profile, name),
            None => (DEFAULT_PROFILE, key),
        }
    }

    /// A key's name, for people.
    pub fn short(key: &str) -> &str {
        Workspace::parse_key(key).1
    }

    /// A key as `key` makes them.
    pub fn validate_key(key: &str) -> Result<()> {
        let (profile, name) = Workspace::parse_key(key);
        if key.contains('/') {
            Profile::validate_id(profile)?;
            if profile == DEFAULT_PROFILE {
                bail!("a workspace of the default profile goes by its name alone, {name}");
            }
        }
        Workspace::validate_name(name)
    }

    pub fn validate_name(name: &str) -> Result<()> {
        let ok = !name.is_empty()
            && name.chars().count() <= 64
            && name.trim() == name
            && !name.starts_with(['-', '@', '.'])
            && !name.chars().any(|c| c == '/' || c.is_control());
        if !ok {
            bail!(
                "workspace names are up to 64 characters on one line, without '/', and don't start with '-', '@', \
                 or '.'"
            );
        }
        Ok(())
    }

    /// A directory as a workspace keeps it: absolute, with no links, and
    /// one that's there.
    pub fn tidy_directory(directory: Option<PathBuf>) -> Result<Option<PathBuf>> {
        let Some(dir) = directory else { return Ok(None) };
        let dir = dir.canonicalize().with_context(|| format!("directory {}", dir.display()))?;
        if !dir.is_dir() {
            bail!("{} is not a directory", dir.display());
        }
        Ok(Some(dir))
    }

    /// A connection as a workspace keeps it: its command on one line, and
    /// named after its command when it has no name. `None` when there's no
    /// command to run.
    pub fn tidy_connection(connection: Option<Launch>) -> Result<Option<Launch>> {
        let Some(mut launch) = connection else { return Ok(None) };
        launch.command = launch.command.trim().to_string();
        launch.name = launch.name.trim().to_string();
        if launch.command.is_empty() {
            return Ok(None);
        }
        if launch.command.chars().any(char::is_control) || launch.name.chars().any(char::is_control) {
            bail!("a connection's name and command are each one line");
        }
        if launch.name.is_empty() {
            launch.name.clone_from(&launch.command);
        }
        Ok(Some(launch))
    }

    fn path(name: &str) -> PathBuf {
        paths::workspaces_dir().join(format!("{name}.toml"))
    }

    /// Every workspace: the default profile's files, and in a directory
    /// for each other profile, its own.
    pub fn load_all() -> Result<Vec<Workspace>> {
        Self::load_in(&paths::workspaces_dir())
    }

    fn load_in(dir: &Path) -> Result<Vec<Workspace>> {
        let entries = match fs::read_dir(dir) {
            Ok(entries) => entries,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(e) => return Err(e).with_context(|| format!("reading {}", dir.display())),
        };
        let mut workspaces = Vec::new();
        for entry in entries {
            let path = entry?.path();
            if path.is_dir() {
                let Some(profile) = path.file_name().and_then(|n| n.to_str()) else { continue };
                if profile == DEFAULT_PROFILE {
                    bail!("{}: the default profile's workspaces are in {} itself", path.display(), dir.display());
                }
                if Profile::validate_id(profile).is_err() {
                    continue;
                }
                for inner in fs::read_dir(&path).with_context(|| format!("reading {}", path.display()))? {
                    let inner = inner?.path();
                    let Some(name) = workspace_file_name(&inner).filter(|_| !inner.is_dir()) else { continue };
                    workspaces.push(Self::read(&inner, profile, name)?);
                }
                continue;
            }
            let Some(name) = workspace_file_name(&path) else { continue };
            workspaces.push(Self::read(&path, DEFAULT_PROFILE, name)?);
        }
        workspaces.sort_by(|a, b| a.name.cmp(&b.name));
        Ok(workspaces)
    }

    /// The workspace called `name` from its file at `path`, in the
    /// directory of `profile`. A file without a `profile` belongs to that
    /// one, and one that names another is a mistake.
    fn read(path: &Path, profile: &str, name: &str) -> Result<Workspace> {
        let text = fs::read_to_string(path).with_context(|| format!("reading {}", path.display()))?;
        let mut workspace: Workspace = formats::read(&formats::WORKSPACE, path, &text)?;
        if !text.parse::<toml::Table>().is_ok_and(|t| t.contains_key("profile")) {
            workspace.profile = profile.to_string();
        }
        if workspace.profile != profile {
            bail!(
                "{}: the profile is {}, but the file is in the {profile} profile's directory",
                path.display(),
                workspace.profile
            );
        }
        workspace.name = Workspace::key(profile, name);
        Ok(workspace)
    }

    pub fn save(&self) -> Result<()> {
        Self::validate_key(&self.name)?;
        formats::write(&formats::WORKSPACE, &Self::path(&self.name), &formats::text(&formats::WORKSPACE, self)?)
    }

    /// Refuses, with `formats::Newer`, to replace workspace `key`'s file
    /// when a newer Insulr wrote it.
    pub fn not_newer(key: &str) -> Result<()> {
        formats::not_newer(&formats::WORKSPACE, &Self::path(key))
    }

    /// Moves the copies of workspace `from`'s file in older formats, which
    /// `formats::write` kept beside it, to go with workspace `to`'s.
    pub fn move_kept_copies(from: &str, to: &str) {
        let to_path = Self::path(to);
        let Some(to_name) = to_path.file_name().and_then(|name| name.to_str()) else { return };
        for copy in formats::kept_copies(&Self::path(from)) {
            if let Some(format) = copy.extension().and_then(|format| format.to_str()) {
                let _ = fs::rename(&copy, to_path.with_file_name(format!("{to_name}.{format}")));
            }
        }
    }

    /// Removes the workspace's file, and the copies of it in older formats
    /// that `formats::write` kept beside it.
    pub fn delete(key: &str) -> Result<()> {
        let path = Self::path(key);
        fs::remove_file(&path).with_context(|| format!("removing workspace {key}"))?;
        for kept in formats::kept_copies(&path) {
            let _ = fs::remove_file(kept);
        }
        // A profile's directory goes with its last workspace.
        if key.contains('/')
            && let Some(dir) = path.parent()
        {
            let _ = fs::remove_dir(dir);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::formats::fixtures::{self, every};

    #[test]
    fn workspace_keys() {
        assert_eq!(Workspace::key(DEFAULT_PROFILE, "app1"), "app1");
        assert_eq!(Workspace::key("work", "app1"), "work/app1");
        assert_eq!(Workspace::parse_key("work/app1"), ("work", "app1"));
        assert_eq!(Workspace::parse_key("app1"), (DEFAULT_PROFILE, "app1"));
        assert_eq!(Workspace::short("work/My Project"), "My Project");
        for good in ["app1", "work/app1", "my-work/My Project"] {
            assert!(Workspace::validate_key(good).is_ok(), "{good:?}");
        }
        for bad in ["default/app1", "Work/app1", "work/", "/app1", "work/-x", "a/b/c"] {
            assert!(Workspace::validate_key(bad).is_err(), "{bad:?}");
        }
        assert_eq!(paths::browser_dir("work/app1"), paths::data_dir().join("profiles/work/browser/app1"));
        assert_eq!(paths::browser_dir("app1"), paths::data_dir().join("browser/app1"));
    }

    #[test]
    fn workspace_names() {
        for good in ["app1", "My Project", "R&D (old)", "café", "a.b", "x", &"n".repeat(64)] {
            assert!(Workspace::validate_name(good).is_ok(), "{good:?}");
        }
        for bad in ["", " app", "app ", "a/b", "-app", "@host", ".hidden", "two\nlines", &"n".repeat(65)] {
            assert!(Workspace::validate_name(bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn profile_ids() {
        let id = |name: &str, taken: &[&str]| Profile::new(name, taken).unwrap().id;
        assert_eq!(id("Acme Corp.", &[]), "acme-corp");
        assert_eq!(id("  Side projects  ", &[]), "side-projects");
        assert_eq!(id("Default", &[DEFAULT_PROFILE]), "default-2");
        assert_eq!(id("Work", &["work", "work-2"]), "work-3");
        assert_eq!(id("日本", &[]), "profile");
        assert!(Profile::new("  ", &[]).is_err());
        let made = Profile::new("Acme Corp.", &[]).unwrap();
        assert_eq!(made.name, "Acme Corp.");
        for ok in ["default", "acme-corp", "work-2"] {
            assert!(Profile::validate_id(ok).is_ok());
        }
        for bad in ["", "../x", "Work", "-x", "a/b"] {
            assert!(Profile::validate_id(bad).is_err());
        }
    }

    #[test]
    fn a_file_among_the_profiles_is_passed_over() {
        let dir = std::env::temp_dir().join(format!("insulr-profiles-test-{}", std::process::id()));
        fs::create_dir_all(dir.join("work")).unwrap();
        fs::create_dir_all(dir.join("empty")).unwrap();
        fs::write(dir.join("work/profile.toml"), "name = \"Work\"\n").unwrap();
        fs::write(dir.join("notes"), "").unwrap();
        let ids: Vec<String> = Profile::load_in(&dir).unwrap().into_iter().map(|p| p.id).collect();
        assert_eq!(ids, ["work"]);
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn workspaces_are_in_their_profiles_directories() {
        let dir = std::env::temp_dir().join(format!("insulr-workspaces-test-{}", std::process::id()));
        let file = |path: &str, text: &str| {
            let path = dir.join(path);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(&path, text).unwrap();
            path
        };
        let files = [
            file("app1.toml", "directory = \"/src/app1\"\n"),
            file("app2.toml", "profile = \"default\"\n"),
            file("work/app1.toml", "profile = \"work\"\n"),
            file("work/app3.toml", "directory = \"/src/app3\"\n"),
        ];
        // Not a workspace's.
        fs::create_dir(dir.join("work/old.toml")).unwrap();
        let read: Vec<(String, String)> =
            Workspace::load_in(&dir).unwrap().into_iter().map(|w| (w.name, w.profile)).collect();
        let said = |key: &str, profile: &str| (key.to_string(), profile.to_string());
        assert_eq!(
            read,
            [said("app1", "default"), said("app2", "default"), said("work/app1", "work"), said("work/app3", "work")]
        );

        let wrong = file("work/app4.toml", "profile = \"home\"\n");
        let said = Workspace::load_in(&dir).unwrap_err().to_string();
        assert_eq!(
            said,
            format!("{}: the profile is home, but the file is in the work profile's directory", wrong.display())
        );
        fs::remove_file(&wrong).unwrap();
        let wrong = file("app4.toml", "profile = \"work\"\n");
        let said = Workspace::load_in(&dir).unwrap_err().to_string();
        assert_eq!(
            said,
            format!("{}: the profile is work, but the file is in the default profile's directory", wrong.display())
        );
        fs::remove_file(&wrong).unwrap();
        let wrong = file("default/app5.toml", "profile = \"default\"\n");
        let said = Workspace::load_in(&dir).unwrap_err().to_string();
        let default = wrong.parent().unwrap().display();
        assert_eq!(said, format!("{default}: the default profile's workspaces are in {} itself", dir.display()));
        fs::remove_file(&wrong).unwrap();

        for path in &files {
            fs::remove_file(path).unwrap();
        }
        fs::remove_dir(dir.join("work/old.toml")).unwrap();
        fs::remove_dir(dir.join("work")).unwrap();
        fs::remove_dir(dir.join("default")).unwrap();
        fs::remove_dir(&dir).unwrap();
    }

    #[test]
    fn variables_can_be_plain_text() {
        let plain =
            EnvVar { name: "RUST_LOG".into(), source: EnvSource::Value { value: "debug".into() }, default: true };
        let workspace = Workspace { environment: vec![plain], ..Workspace::default() };
        let text = toml::to_string_pretty(&workspace).unwrap();
        assert!(text.contains("[[environment]]\nname = \"RUST_LOG\""), "{text}");
        assert!(text.contains("kind = \"value\"\nvalue = \"debug\""), "{text}");
        assert_eq!(toml::from_str::<Workspace>(&text).unwrap(), workspace);
    }

    #[test]
    fn workspaces_keep_a_connection() {
        let launch =
            |name: &str, command: &str| Launch { name: name.into(), command: command.into(), ..Launch::default() };
        let workspace = Workspace {
            environment: vec![EnvVar { name: "TOKEN".into(), ..EnvVar::default() }],
            connection: Some(launch("devbox", "ssh devbox")),
            ..Workspace::default()
        };
        let text = toml::to_string_pretty(&workspace).unwrap();
        assert!(text.contains("[connection]\nname = \"devbox\"\ncommand = \"ssh devbox\"\n"), "{text}");
        assert_eq!(toml::from_str::<Workspace>(&text).unwrap(), workspace);
        // without one, nothing is written, and a file without one loads
        assert!(!toml::to_string_pretty(&Workspace::default()).unwrap().contains("connection"));
        assert_eq!(toml::from_str::<Workspace>("directory = \"/work\"").unwrap().connection, None);

        let tidy = |name: &str, command: &str| Workspace::tidy_connection(Some(launch(name, command))).unwrap();
        assert_eq!(tidy(" devbox ", " ssh devbox "), Some(launch("devbox", "ssh devbox")));
        assert_eq!(tidy("", "ssh devbox"), Some(launch("ssh devbox", "ssh devbox")));
        assert_eq!(tidy("devbox", "  "), None);
        assert_eq!(Workspace::tidy_connection(None).unwrap(), None);
        assert!(Workspace::tidy_connection(Some(launch("x", "a\nb"))).is_err());
    }

    #[test]
    fn unknown_settings_are_errors() {
        assert!(toml::from_str::<Config>("unknown = 1\n").is_err());
        assert!(toml::from_str::<Profile>("name = \"Work\"\nunknown = 1\n").is_err());
        assert!(toml::from_str::<Workspace>("unknown = 1\n").is_err());
        let variable = |source: &str| toml::from_str::<Workspace>(&format!("[[environment]]\nname = \"A\"\n{source}"));
        assert!(variable("source = { kind = \"secret\" }\n").is_ok());
        assert!(variable("source = { kind = \"secret\", from = \"vault\" }\n").is_err());
        assert!(variable("source = { kind = \"value\", value = \"x\", trim = true }\n").is_err());
        assert!(variable("source = { kind = \"vault\" }\n").is_err());
        assert!(toml::from_str::<Workspace>("[connection]\nname = \"a\"\ncommand = \"b\"\nrelay = \"c\"\n").is_err());
    }

    #[test]
    fn mistakes_say_the_file_and_the_line() {
        let path = Path::new("/home/me/.config/insulr/workspaces/app1.toml");
        let read = |text: &str| formats::read::<Workspace>(&formats::WORKSPACE, path, text).unwrap_err().to_string();
        let said = read("directory = \"/src\"\n\ndirectry = \"/src\"\n");
        assert!(
            said.starts_with("/home/me/.config/insulr/workspaces/app1.toml, line 3: unknown field `directry`"),
            "{said}"
        );
        assert!(!said.contains('\n'), "{said}");
        assert!(read("version = 1\ndirectry = \"/src\"\n").contains(", line 2: unknown field `directry`"));
        let said = formats::read::<Config>(&formats::CONFIG, path, "secret_store = \n").unwrap_err().to_string();
        assert!(said.contains(", line 1: "), "{said}");
    }

    #[test]
    fn secret_stores() {
        let store = |text: &str| toml::from_str::<Config>(text).unwrap().secret_store;
        assert_eq!(store(""), SecretStore::Auto);
        assert_eq!(store("secret_store = \"auto\"\n"), SecretStore::Auto);
        assert_eq!(store("secret_store = \"file\"\n"), SecretStore::File);
        assert_eq!(store("secret_store = \"keyring\"\n"), SecretStore::Keyring);
        assert!(toml::from_str::<Config>("secret_store = \"libsecret\"\n").is_err());
        // what the first run writes
        assert_eq!(
            formats::text(&formats::CONFIG, &Config::default()).unwrap(),
            "version = 1\nsecret_store = \"auto\"\n"
        );
    }

    /// Where this crate's fixtures are.
    const HERE: &str = env!("CARGO_MANIFEST_DIR");

    #[test]
    fn every_released_version_loads() {
        fixtures::released::<Config>(HERE, &formats::CONFIG);
        fixtures::released::<Profile>(HERE, &formats::PROFILE);
        fixtures::released::<Workspace>(HERE, &formats::WORKSPACE);
    }

    /// Every key and variant, each with a value that's written. A file has
    /// one `secret_store`, so the fixture has a file for each.
    #[test]
    fn every_key_and_variant_is_in_the_current_version() {
        let stores = every(|store| match store {
            None => Some(SecretStore::Auto),
            Some(SecretStore::Auto) => Some(SecretStore::File),
            Some(SecretStore::File) => Some(SecretStore::Keyring),
            Some(SecretStore::Keyring) => None,
        });
        let configs: Vec<Config> = stores.into_iter().map(|secret_store| Config { secret_store }).collect();
        fixtures::current(HERE, &formats::CONFIG, &configs);

        let profile = Profile { id: String::new(), name: "Work".into() };
        fixtures::current(HERE, &formats::PROFILE, &[profile]);

        // A workspace has one connection, so the fixture has a file for
        // each place its shell can be kept.
        let sources = every(|source| match source {
            None => Some(EnvSource::Value { value: "debug".into() }),
            Some(EnvSource::Value { .. }) => Some(EnvSource::Secret),
            Some(EnvSource::Secret) => Some(EnvSource::Command { command: "gh auth token".into() }),
            Some(EnvSource::Command { .. }) => None,
        });
        let environment: Vec<EnvVar> = sources
            .into_iter()
            .enumerate()
            .map(|(i, source)| EnvVar { name: format!("VARIABLE_{}", i + 1), source, default: i % 2 == 0 })
            .collect();
        let workspaces: Vec<Workspace> = crate::connections::tests::every_keep()
            .into_iter()
            .map(|keep| Workspace {
                name: String::new(),
                profile: "work".into(),
                directory: Some("/src/app1".into()),
                environment: environment.clone(),
                connection: Some(crate::connections::tests::launch(keep)),
            })
            .collect();
        fixtures::current(HERE, &formats::WORKSPACE, &workspaces);
    }
}
