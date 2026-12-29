//! The formats Insulr's TOML files have had, and how a file in an older
//! one is read. A file says its format in `version`, a key at the top;
//! without one it's in format 1, the first released. Each kind of file has
//! a `Format` here, with the steps from each of its formats to the next.
//!
//! An older file is upgraded each time it's read, and reaches the disk in
//! the current format only when its owner next saves it: insulrd owns
//! files that the app and `insulr` read too, and machines running different
//! Insulrs can share one home directory. A file in a format newer than
//! this Insulr's is refused, to read and to write over, with `Newer`.
//!
//! docs/development/formats.md has the rules for changing a format.

use std::fmt;
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, anyhow, bail};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use toml::de::{DeTable, DeValue};

use crate::whole;

/// What turns a file in one format into the next, in place, or says why
/// it can't: a file whose meaning a later format can't hold.
pub type Step = fn(&mut toml::Table) -> Result<()>;

/// A kind of file, and the steps from each of its formats to the next.
pub struct Format {
    /// The kind's name, as its fixtures' directory has it.
    pub name: &'static str,
    /// `steps[n - 1]` turns format n into format n + 1.
    pub steps: &'static [Step],
}

impl Format {
    /// The format this Insulr writes.
    pub const fn current(&self) -> u32 {
        self.steps.len() as u32 + 1
    }

    /// `body`, a file of this kind as toml writes it, with `version` first,
    /// set to the current format.
    pub fn versioned(&self, body: &str) -> String {
        // A blank line before a table, as toml leaves one after keys.
        let gap = if body.starts_with('[') { "\n" } else { "" };
        format!("version = {}\n{gap}{body}", self.current())
    }
}

/// `~/.config/insulr/config.toml` (`Config`).
pub const CONFIG: Format = Format { name: "config", steps: &[] };
/// A profile's `profile.toml` (`Profile`).
pub const PROFILE: Format = Format { name: "profile", steps: &[] };
/// A workspace's file, `workspaces/<key>.toml` (`Workspace`).
pub const WORKSPACE: Format = Format { name: "workspace", steps: &[] };
/// A profile's `connections.toml` (`connections::File`).
pub const CONNECTIONS: Format = Format { name: "connections", steps: &[] };
/// `~/.config/insulr/gui.toml`, the app's settings that every profile
/// shares. Keys the app doesn't know in it are passed over.
pub const GUI: Format = Format { name: "gui", steps: &[] };
/// A profile's `gui.toml`, the app's settings for the profile. Keys the app
/// doesn't know in it are passed over.
pub const PROFILE_GUI: Format = Format { name: "profile-gui", steps: &[] };
/// A layout file, in `~/.config/insulr/layouts`.
pub const LAYOUT: Format = Format { name: "layout", steps: &[] };

/// A file in a newer format than this Insulr's, which it neither reads as
/// its own nor writes over.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Newer {
    pub path: PathBuf,
    /// The file's format.
    pub version: u32,
    /// This Insulr's.
    pub current: u32,
}

impl fmt::Display for Newer {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{}: it's in format {}, from a newer Insulr; this one reads up to format {}. Upgrade Insulr on this machine",
            self.path.display(),
            self.version,
            self.current
        )
    }
}

impl std::error::Error for Newer {}

/// `text`, the file at `path`, read as a `T` in the current format of
/// `format`, and upgraded to it first when it's in an older one. What's
/// wrong with it is said on one line: the file, the line when there's one,
/// the key, and the mistake.
pub fn read<T: DeserializeOwned>(format: &Format, path: &Path, text: &str) -> Result<T> {
    let (table, version) = parse(format, path, text)?;
    let current = format.current();
    if version == current {
        return deserialize(toml::de::Deserializer::from(table))
            .map_err(|(e, key)| mistake(path, text, e.span(), &key, e.message()));
    }
    let upgraded = upgrade(format, path, text, version, table)?;
    // The upgraded table has no lines to point at.
    deserialize(upgraded).map_err(|(e, key)| {
        let e = mistake(path, text, None, &key, e.message());
        anyhow!("{e} (read as format {current})")
    })
}

/// A file read as `formats::lenient` reads it.
#[derive(Debug)]
pub struct Lenient<T> {
    pub value: T,
    /// The keys whose values this Insulr couldn't read, each with why,
    /// which were passed over as unknown keys are.
    pub skipped: Vec<String>,
    /// That the file is in a newer format than this Insulr's, which it
    /// read only what it knows of, and mustn't write over (see `Newer`).
    pub newer: Option<Newer>,
    /// What `text_keeping` writes back of the file.
    pub kept: Kept,
}

/// What an Insulr passed over in a file it read with `lenient`: the keys
/// it doesn't know and the values it couldn't read, which `text_keeping`
/// writes back as they were.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Kept {
    /// The file's keys but `version`, upgraded to the current format.
    read: toml::Table,
    /// Where those passed over are in `read`.
    passed: Vec<Vec<Key>>,
    /// The value that was read, as it's written: what tells whether a key
    /// passed over has been set since.
    was: toml::Table,
}

/// One step on the way to a key: a table's key, or an array's item.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Key {
    Name(String),
    Item(usize),
}

/// `text`, the file at `path`, read as `read` does, for a kind of file
/// whose keys this Insulr can't read are passed over, as `gui.toml`'s
/// are: those it doesn't know, and those whose values it can't read, such
/// as a choice it doesn't have, which leave their defaults. A file in a
/// newer format is read for what this Insulr knows of it too, and says so
/// in `newer`. It fails only for a file that isn't TOML, or that a step
/// can't upgrade.
pub fn lenient<T: DeserializeOwned + Serialize>(format: &Format, path: &Path, text: &str) -> Result<Lenient<T>> {
    let mut newer = None;
    let (table, version) = match parse(format, path, text) {
        Ok(parsed) => parsed,
        Err(e) => {
            let found = e.downcast::<Newer>()?;
            let mut table = DeTable::parse(text).map_err(|e| mistake(path, text, e.span(), &[], e.message()))?;
            table.get_mut().remove("version");
            let version = found.version;
            newer = Some(found);
            (table, version)
        }
    };
    let lines = (version == format.current()).then(|| table.clone());
    let mut read = match version < format.current() {
        true => upgrade(format, path, text, version, table)?,
        false => toml::Table::deserialize(toml::de::Deserializer::from(table))
            .map_err(|e| mistake(path, text, e.span(), &[], e.message()))?,
    };
    let mut skipped = Vec::new();
    let mut passed = Vec::new();
    let original = read.clone();
    let (value, unknown) = loop {
        let mut unknown = Vec::new();
        let mut passing = |key: serde_ignored::Path<'_>| unknown.push(keys_of(&key));
        let tracked = serde_ignored::Deserializer::new(read.clone(), &mut passing);
        let (e, key) = match deserialize::<T, _>(tracked) {
            Ok(value) => break (value, unknown),
            Err(failed) => failed,
        };
        let Some(key) = take(&mut read, key) else {
            return Err(mistake(path, text, None, &[], e.message()));
        };
        let line = lines.as_ref().and_then(|lines| line_at(lines, &key, text));
        let at = match line {
            Some(line) => format!("{}, line {line}", path.display()),
            None => path.display().to_string(),
        };
        skipped.push(format!("{at}: {}: {}", shown_key(&key), one_line(e.message())));
        passed.push(key);
    };
    passed.extend(unknown);
    let was = toml::Table::try_from(&value).unwrap_or_default();
    Ok(Lenient { value, skipped, newer, kept: Kept { read: original, passed, was } })
}

/// `text`, the file at `path`, as a table without its `version`, which is
/// that table's format.
fn parse<'a>(format: &Format, path: &Path, text: &'a str) -> Result<(toml::Spanned<DeTable<'a>>, u32)> {
    let mut table = DeTable::parse(text).map_err(|e| mistake(path, text, e.span(), &[], e.message()))?;
    let version = match table.get_mut().remove("version") {
        None => 1,
        Some(given) => match version_in(given.get_ref()) {
            Some(version) => version,
            None => bail!(
                "{}, line {}: version is a whole number, 1 or more",
                path.display(),
                line(text, given.span().start)
            ),
        },
    };
    let current = format.current();
    if version > current {
        return Err(Newer { path: path.to_path_buf(), version, current }.into());
    }
    Ok((table, version))
}

/// `table`, the file at `path` in format `version`, as a table in the
/// current format of `format`.
fn upgrade(
    format: &Format,
    path: &Path,
    text: &str,
    version: u32,
    table: toml::Spanned<DeTable<'_>>,
) -> Result<toml::Table> {
    let mut upgraded = toml::Table::deserialize(toml::de::Deserializer::from(table))
        .map_err(|e| mistake(path, text, e.span(), &[], e.message()))?;
    for (from, step) in (version..).zip(&format.steps[version as usize - 1..]) {
        step(&mut upgraded).map_err(|e| {
            anyhow!(
                "{}: it can't be read as format {}, from format {from}: {}",
                path.display(),
                from + 1,
                one_line(&format!("{e:#}"))
            )
        })?;
    }
    Ok(upgraded)
}

/// A `T` from `from`, or what failed and the key it failed at.
fn deserialize<'de, T: Deserialize<'de>, D: serde::Deserializer<'de>>(from: D) -> Result<T, (D::Error, Vec<Key>)> {
    serde_path_to_error::deserialize(from).map_err(|e| {
        let key = keys_at(e.path());
        (e.into_inner(), key)
    })
}

/// The key a `serde_path_to_error::Path` leads to, as far as it's one in a
/// table: an enum's content is its value's.
fn keys_at(path: &serde_path_to_error::Path) -> Vec<Key> {
    use serde_path_to_error::Segment;
    path.iter()
        .map_while(|segment| match segment {
            Segment::Map { key } => Some(Key::Name(key.clone())),
            Segment::Seq { index } => Some(Key::Item(*index)),
            Segment::Enum { .. } | Segment::Unknown => None,
        })
        .collect()
}

/// The key a `serde_ignored::Path` leads to.
fn keys_of(path: &serde_ignored::Path<'_>) -> Vec<Key> {
    use serde_ignored::Path;
    let mut keys = match path {
        Path::Root => return Vec::new(),
        Path::Seq { parent, .. }
        | Path::Map { parent, .. }
        | Path::Some { parent }
        | Path::NewtypeStruct { parent }
        | Path::NewtypeVariant { parent } => keys_of(parent),
    };
    match path {
        Path::Seq { index, .. } => keys.push(Key::Item(*index)),
        Path::Map { key, .. } => keys.push(Key::Name(key.clone())),
        _ => {}
    }
    keys
}

/// `key` as a person reads it: `layout.sidebar`, `custom_links[2].name`.
fn shown_key(key: &[Key]) -> String {
    let mut shown = String::new();
    for step in key {
        match step {
            Key::Name(name) if shown.is_empty() => shown.push_str(name),
            Key::Name(name) => shown.push_str(&format!(".{name}")),
            Key::Item(index) => shown.push_str(&format!("[{index}]")),
        }
    }
    shown
}

/// Takes the value at `key` out of `table`, or the nearest that holds it
/// when that one isn't there: which key it took, or `None` when there's
/// nothing to take but the whole file.
fn take(table: &mut toml::Table, mut key: Vec<Key>) -> Option<Vec<Key>> {
    while !key.is_empty() {
        let (last, holder) = key.split_last()?;
        let taken = match (at_mut(table, holder), last) {
            (Some(Holder::Table(holder)), Key::Name(name)) => holder.remove(name).is_some(),
            (Some(Holder::Array(holder)), Key::Item(index)) if *index < holder.len() => {
                holder.remove(*index);
                true
            }
            _ => false,
        };
        if taken {
            return Some(key);
        }
        key.pop();
    }
    None
}

/// What holds values in a file: a table, or an array.
enum Holder<'a> {
    Table(&'a mut toml::Table),
    Array(&'a mut Vec<toml::Value>),
}

/// The table or array at `key` in `table`.
fn at_mut<'a>(table: &'a mut toml::Table, key: &[Key]) -> Option<Holder<'a>> {
    let mut holder = Holder::Table(table);
    for step in key {
        let value = match (holder, step) {
            (Holder::Table(table), Key::Name(name)) => table.get_mut(name)?,
            (Holder::Array(array), Key::Item(index)) => array.get_mut(*index)?,
            _ => return None,
        };
        holder = match value {
            toml::Value::Table(table) => Holder::Table(table),
            toml::Value::Array(array) => Holder::Array(array),
            _ => return None,
        };
    }
    Some(holder)
}

/// The value at `key` in `table`, if there's one.
fn value_at<'a>(table: &'a toml::Table, key: &[Key]) -> Option<&'a toml::Value> {
    let (first, rest) = key.split_first()?;
    let Key::Name(name) = first else { return None };
    let mut value = table.get(name)?;
    for step in rest {
        value = match (value, step) {
            (toml::Value::Table(table), Key::Name(name)) => table.get(name)?,
            (toml::Value::Array(array), Key::Item(index)) => array.get(*index)?,
            _ => return None,
        };
    }
    Some(value)
}

/// The line of `text` the value at `key` in `table`, read from it, is on.
fn line_at(table: &toml::Spanned<DeTable<'_>>, key: &[Key], text: &str) -> Option<usize> {
    let (first, rest) = key.split_first()?;
    let Key::Name(name) = first else { return None };
    let mut value = table.get_ref().get(name.as_str())?;
    for step in rest {
        value = match (value.get_ref(), step) {
            (DeValue::Table(table), Key::Name(name)) => table.get(name.as_str())?,
            (DeValue::Array(array), Key::Item(index)) => array.get(*index)?,
            _ => return None,
        };
    }
    Some(line(text, value.span().start))
}

/// `value` as a file in the current format of `format`: `version` first,
/// then the rest as toml writes it, a list's items on lines of their own.
pub fn text<T: Serialize>(format: &Format, value: &T) -> Result<String> {
    Ok(format.versioned(&toml::to_string_pretty(value)?))
}

/// `value` as `text` writes it, with what `kept` passed over put back as
/// it was read, where `value` hasn't set it since: so that an older Insulr
/// saving a file a newer one wrote keeps what it didn't know. What to keep
/// for the next time it's written, once this is.
pub fn text_keeping<T: Serialize>(format: &Format, value: &T, kept: &Kept) -> Result<(String, Kept)> {
    let mut out = toml::Table::try_from(value)?;
    let was = out.clone();
    let mut passed = Vec::new();
    for key in &kept.passed {
        // What's in an array goes back with the whole of it: without an item
        // that couldn't be read, the others have moved. One that has changed
        // since is left as it is.
        let whole = key.iter().position(|step| matches!(step, Key::Item(_))).unwrap_or(key.len());
        let at = &key[..whole];
        if value_at(&was, at) != value_at(&kept.was, at) {
            continue;
        }
        let Some(read) = value_at(&kept.read, at) else { continue };
        if put(&mut out, at, read.clone()) {
            passed.push(key.clone());
        }
    }
    let text = match passed.is_empty() {
        true => text(format, value)?,
        false => format.versioned(&toml::to_string_pretty(&out)?),
    };
    let read = match passed.is_empty() {
        true => was.clone(),
        false => out,
    };
    Ok((text, Kept { read, passed, was }))
}

/// Puts `value` at `key` in `table`, making the tables on the way: whether
/// it could, as it can't into an array.
fn put(table: &mut toml::Table, key: &[Key], value: toml::Value) -> bool {
    let Some((Key::Name(last), path)) = key.split_last() else { return false };
    let mut holder = table;
    for step in path {
        let Key::Name(name) = step else { return false };
        let next = holder.entry(name.clone()).or_insert_with(|| toml::Value::Table(toml::Table::new()));
        let toml::Value::Table(next) = next else { return false };
        holder = next;
    }
    holder.insert(last.clone(), value);
    true
}

/// Writes `text` to `path`, a file of `format`'s kind, beside it first so
/// that a crash leaves the old one whole, and under a name of its own so
/// that two writers at once each leave a whole file. A link there is kept,
/// and the file it points at written, and a file there keeps its mode. A
/// file there in a newer format isn't written over (see `not_newer`). One
/// in an older format is copied to `<name>.v<N>` first, in place of any
/// copy there, to go back to with an older Insulr: the copy is what that
/// Insulr wrote last.
pub fn write(format: &Format, path: &Path, text: &str) -> Result<()> {
    let file = followed(path);
    let name = file.file_name().and_then(|n| n.to_str()).with_context(|| format!("writing {}", path.display()))?;
    let current = format.current();
    if let Some(version) = version_at(&file) {
        if version > current {
            return Err(Newer { path: path.to_path_buf(), version, current }.into());
        }
        let kept = file.with_file_name(format!("{name}.v{version}"));
        if version < current {
            fs::copy(&file, &kept).with_context(|| format!("copying {} to {}", file.display(), kept.display()))?;
        }
    }
    let dir = file.parent().filter(|dir| !dir.as_os_str().is_empty()).unwrap_or(Path::new("."));
    fs::create_dir_all(dir).with_context(|| format!("making {}", dir.display()))?;
    let mode = fs::metadata(&file).ok().map(|meta| meta.permissions().mode() & 0o777);
    whole::replace(&file, mode, text.as_bytes()).with_context(|| format!("writing {}", path.display()))
}

/// Refuses, with `Newer`, to change or remove `path`, a file of
/// `format`'s kind, when it's in a newer format than this Insulr's:
/// another machine, or a newer Insulr, may have written it since it was
/// read.
pub fn not_newer(format: &Format, path: &Path) -> Result<()> {
    let current = format.current();
    match version_at(path) {
        Some(version) if version > current => Err(Newer { path: path.to_path_buf(), version, current }.into()),
        _ => Ok(()),
    }
}

/// The file writing `path` writes: the one a link there points at, through
/// each link on the way, else `path`.
fn followed(path: &Path) -> PathBuf {
    let mut file = path.to_path_buf();
    // As many links as the kernel follows.
    for _ in 0..40 {
        let Ok(to) = fs::read_link(&file) else { break };
        file = match file.parent() {
            Some(dir) => dir.join(to),
            None => to,
        };
    }
    file
}

/// The format of the file at `path`, or `None` when it can't be read.
fn version_at(path: &Path) -> Option<u32> {
    fs::read_to_string(path).ok().as_deref().and_then(version_of)
}

/// The format of a file's `text`, or `None` when it can't be read.
fn version_of(text: &str) -> Option<u32> {
    let table = DeTable::parse(text).ok()?;
    match table.get_ref().get("version") {
        None => Some(1),
        Some(given) => version_in(given.get_ref()),
    }
}

/// A `version` as a file gives it, when it's one.
fn version_in(given: &DeValue<'_>) -> Option<u32> {
    let number = given.as_integer()?;
    u32::from_str_radix(number.as_str(), number.radix()).ok().filter(|version| *version >= 1)
}

/// What's wrong with `text`, the file at `path`, on one line: the line
/// at `span` when there's one, and `key` when it's not the whole file.
fn mistake(path: &Path, text: &str, span: Option<std::ops::Range<usize>>, key: &[Key], message: &str) -> anyhow::Error {
    let message = one_line(message);
    // which names the key itself
    let key = match message.starts_with("unknown field `") {
        true => &key[..key.len().saturating_sub(1)],
        false => key,
    };
    let at = match span {
        Some(span) => format!("{}, line {}", path.display(), line(text, span.start)),
        None => path.display().to_string(),
    };
    match key.is_empty() {
        true => anyhow!("{at}: {message}"),
        false => anyhow!("{at}: {}: {message}", shown_key(key)),
    }
}

/// The line, counting from 1, that byte `at` of `text` is on.
fn line(text: &str, at: usize) -> usize {
    text.as_bytes()[..at.min(text.len())].iter().filter(|b| **b == b'\n').count() + 1
}

fn one_line(message: &str) -> String {
    message.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// The copies `write` kept of the file at `path` in older formats,
/// `<name>.v<N>`, that are there.
pub fn kept_copies(path: &Path) -> Vec<PathBuf> {
    let (Some(dir), Some(name)) = (path.parent(), path.file_name().and_then(|name| name.to_str())) else {
        return Vec::new();
    };
    let Ok(entries) = fs::read_dir(dir) else { return Vec::new() };
    let mut copies: Vec<PathBuf> = entries
        .flatten()
        .filter(|entry| {
            entry
                .file_name()
                .to_str()
                .and_then(|file| file.strip_prefix(name))
                .and_then(|rest| rest.strip_prefix(".v"))
                .is_some_and(|n| n.parse::<u32>().is_ok())
        })
        .map(|entry| entry.path())
        .collect();
    copies.sort();
    copies
}

/// What each kind's tests check its fixtures with, in `formats/<name>/`
/// beside its crate's `src`: `v<N>.toml` for each format released, with
/// every key and variant as that format wrote them, and `v<N>-<what>.toml`,
/// written by hand, with other ways to write the same format, such as keys
/// left out for their defaults or a value's shorter form. None of them
/// changes once its format is released, which `scripts/check-fixtures.sh`
/// checks. Beside each is `<file>.loaded`, what this Insulr reads it as,
/// which changes only on purpose: with `INSULR_FIXTURES=write` the tests
/// write it rather than check it.
#[cfg(any(test, feature = "fixtures"))]
pub mod fixtures {
    use std::fmt::Debug;

    use super::*;

    /// What comes between the files of a fixture that has more than one:
    /// one for each variant of an enum that a file has only once of.
    pub const NEXT: &str = "# ---\n";

    /// Every variant of an enum, from `next`, which gives the first after
    /// `None` and the one after each: a `match` over them all, so that a
    /// new variant doesn't compile until it has its place.
    pub fn every<T>(next: impl Fn(Option<&T>) -> Option<T>) -> Vec<T> {
        std::iter::successors(next(None), |variant| next(Some(variant))).collect()
    }

    /// A fixture of a kind of file: where it is, as its crate has it and in
    /// full, and its text.
    struct Fixture {
        shown: PathBuf,
        path: PathBuf,
        text: String,
    }

    /// The fixtures of `format` in the crate at `dir`
    /// (`env!("CARGO_MANIFEST_DIR")`), by format, having checked that
    /// there's a `v<N>.toml` for each.
    fn of(dir: &str, format: &Format) -> Vec<(u32, Fixture)> {
        let kind = Path::new("formats").join(format.name);
        let mut found = Vec::new();
        let entries = fs::read_dir(Path::new(dir).join(&kind)).unwrap_or_else(|e| panic!("{}: {e}", kind.display()));
        for entry in entries {
            let name = entry.unwrap().file_name().to_string_lossy().into_owned();
            let Some(stem) = name.strip_suffix(".toml") else { continue };
            let version =
                stem.strip_prefix('v').map(|n| n.split('-').next().unwrap_or_default()).and_then(|n| n.parse().ok());
            let Some(version) = version.filter(|version| (1..=format.current()).contains(version)) else {
                panic!(
                    "{}: a fixture is v<N>.toml or v<N>-<what>.toml, of a format there is",
                    kind.join(&name).display()
                );
            };
            let path = Path::new(dir).join(&kind).join(&name);
            let text = fs::read_to_string(&path).unwrap();
            found.push((version, Fixture { shown: kind.join(&name), path, text }));
        }
        found.sort_by(|a, b| (a.0, &a.1.shown).cmp(&(b.0, &b.1.shown)));
        for version in 1..=format.current() {
            let file = kind.join(format!("v{version}.toml"));
            assert!(found.iter().any(|(_, fixture)| fixture.shown == file), "{} is missing", file.display());
        }
        found
    }

    /// Checks what `fixture` was read as, `loaded`, against what's beside it.
    fn loaded(fixture: &Fixture, loaded: &str) {
        let path = fixture.path.with_extension("loaded");
        if std::env::var_os("INSULR_FIXTURES").is_some_and(|asked| asked == "write") {
            fs::write(&path, loaded).unwrap();
            return;
        }
        let was = fs::read_to_string(&path).unwrap_or_default();
        assert!(
            was == loaded,
            "{} is read differently from what {} says: a default, or what a key or a value means, has changed, \
             which would change what older files mean. If it's meant, as for a key added since, write it again \
             with INSULR_FIXTURES=write and look at what changed. Read as:\n{loaded}",
            fixture.shown.display(),
            fixture.shown.with_extension("loaded").display(),
        );
    }

    /// Checks that each fixture of `format` in the crate at `dir` reads as
    /// a `T`, and as it did when it was written down.
    pub fn released<T: DeserializeOwned + Debug>(dir: &str, format: &Format) {
        for (_, fixture) in of(dir, format) {
            let read: Vec<String> = fixture
                .text
                .split(NEXT)
                .map(|text| match read::<T>(format, &fixture.shown, text) {
                    Ok(value) => format!("{value:#?}\n"),
                    Err(e) => panic!("{e:#}"),
                })
                .collect();
            loaded(&fixture, &read.join(NEXT));
        }
    }

    /// Checks the fixtures of a kind of file whose keys it can't read are
    /// passed over, as `released` does, and that each key in them is still
    /// read: none is passed over, but those in `retired`, which this
    /// Insulr no longer has.
    pub fn released_lenient<T: DeserializeOwned + Serialize + Debug>(dir: &str, format: &Format, retired: &[&str]) {
        for (_, fixture) in of(dir, format) {
            let read = match lenient::<T>(format, &fixture.shown, &fixture.text) {
                Ok(read) => read,
                Err(e) => panic!("{e:#}"),
            };
            assert!(read.skipped.is_empty(), "{}", read.skipped.join("\n"));
            let passed: Vec<String> = read
                .kept
                .passed
                .iter()
                .map(|key| shown_key(key))
                .filter(|key| !retired.contains(&key.as_str()))
                .collect();
            assert!(
                passed.is_empty(),
                "{}: {} isn't read any more. Give it a step to its new name, or list it as retired",
                fixture.shown.display(),
                passed.join(", ")
            );
            loaded(&fixture, &format!("{:#?}\n", read.value));
        }
    }

    /// Checks that `sample`, every key of `format` and every variant of
    /// each enum in it, is written as the current format's fixture is,
    /// byte for byte. A key or a variant added since isn't, until it's in
    /// a new format with a fixture of its own.
    pub fn current<T: Serialize>(dir: &str, format: &Format, sample: &[T]) {
        let written: Vec<String> = sample.iter().map(|value| text(format, value).unwrap()).collect();
        let written = written.join(NEXT);
        let file = Path::new("formats").join(format.name).join(format!("v{}.toml", format.current()));
        let fixture = fs::read_to_string(Path::new(dir).join(&file)).unwrap_or_default();
        assert!(
            written == fixture,
            "{} is written differently from {}. A new key or variant needs a new format (see \
             docs/development/formats.md). Written:\n{written}",
            format.name,
            file.display(),
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Debug, Default, PartialEq, Serialize, Deserialize)]
    #[serde(default, deny_unknown_fields)]
    struct Pet {
        name: String,
        legs: u32,
    }

    /// Format 1 called a pet's name `called`.
    fn renamed(table: &mut toml::Table) -> Result<()> {
        if let Some(called) = table.remove("called")
            && !table.contains_key("name")
        {
            table.insert("name".into(), called);
        }
        Ok(())
    }

    const PETS: Format = Format { name: "pets", steps: &[renamed] };

    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("insulr-formats-test-{}-{name}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn remove(dir: &Path, files: &[&str]) {
        for file in files {
            let _ = fs::remove_file(dir.join(file));
        }
        let _ = fs::remove_dir(dir);
    }

    #[test]
    fn older_files_are_upgraded_as_they_are_read() {
        let dir = scratch("older");
        let path = dir.join("pet.toml");
        let old = "called = \"Biscuit\"\nlegs = 4\n";
        fs::write(&path, old).unwrap();
        let biscuit = Pet { name: "Biscuit".into(), legs: 4 };
        assert_eq!(read::<Pet>(&PETS, &path, old).unwrap(), biscuit);
        assert_eq!(read::<Pet>(&PETS, &path, "version = 1\ncalled = \"Biscuit\"\nlegs = 4\n").unwrap(), biscuit);
        // without version, a file already in the later form is left as it is
        assert_eq!(read::<Pet>(&PETS, &path, "name = \"Biscuit\"\nlegs = 4\n").unwrap(), biscuit);
        assert_eq!(read::<Pet>(&PETS, &path, "version = 2\nname = \"Biscuit\"\nlegs = 4\n").unwrap(), biscuit);
        // reading writes nothing
        assert_eq!(fs::read_to_string(&path).unwrap(), old);
        assert!(!dir.join("pet.toml.v1").exists());
        // a mistake in an upgraded file has no line, but says its key, and
        // that it was upgraded
        let said = read::<Pet>(&PETS, &path, "called = \"Biscuit\"\nlegs = \"four\"\n").unwrap_err().to_string();
        assert!(said.starts_with(&format!("{}: legs: invalid type: string \"four\"", path.display())), "{said}");
        assert!(said.ends_with(" (read as format 2)"), "{said}");
        remove(&dir, &["pet.toml"]);
    }

    /// Format 1 had a pet's legs as words, which format 2 can't hold but for
    /// those it knows.
    fn counted(table: &mut toml::Table) -> Result<()> {
        if let Some(toml::Value::String(legs)) = table.get("legs") {
            let legs = match legs.as_str() {
                "two" => 2,
                "four" => 4,
                other => bail!("legs = {other:?} isn't a number of legs"),
            };
            table.insert("legs".into(), toml::Value::Integer(legs));
        }
        Ok(())
    }

    #[test]
    fn a_step_can_refuse_a_file() {
        const COUNTED: Format = Format { name: "pets", steps: &[counted] };
        let path = Path::new("/home/me/pet.toml");
        assert_eq!(read::<Pet>(&COUNTED, path, "legs = \"four\"\n").unwrap().legs, 4);
        let said = read::<Pet>(&COUNTED, path, "legs = \"many\"\n").unwrap_err().to_string();
        assert_eq!(
            said,
            "/home/me/pet.toml: it can't be read as format 2, from format 1: legs = \"many\" isn't a number of legs"
        );
    }

    #[test]
    fn version_comes_first() {
        let biscuit = Pet { name: "Biscuit".into(), legs: 4 };
        assert_eq!(text(&PETS, &biscuit).unwrap(), "version = 2\nname = \"Biscuit\"\nlegs = 4\n");
        assert_eq!(PETS.versioned("[[tab]]\n"), "version = 2\n\n[[tab]]\n");
        assert_eq!(CONFIG.versioned(""), "version = 1\n");
    }

    #[test]
    fn newer_files_are_neither_read_nor_written_over() {
        let dir = scratch("newer");
        let path = dir.join("pet.toml");
        let newer = "version = 3\nname = \"Biscuit\"\nlegs = 4\ntail = true\n";
        fs::write(&path, newer).unwrap();
        let e = read::<Pet>(&PETS, &path, newer).unwrap_err();
        assert_eq!(e.downcast_ref::<Newer>(), Some(&Newer { path: path.clone(), version: 3, current: 2 }));
        assert_eq!(
            e.to_string(),
            format!(
                "{}: it's in format 3, from a newer Insulr; this one reads up to format 2. Upgrade Insulr on this machine",
                path.display()
            )
        );
        // what's known of it, for a file whose unknown keys are passed over
        let read = lenient::<Loose>(&PETS, &path, newer).unwrap();
        assert_eq!(read.value, Loose { name: "Biscuit".into(), legs: 4, ..Loose::default() });
        assert_eq!(read.newer, Some(Newer { path: path.clone(), version: 3, current: 2 }));

        let e = write(&PETS, &path, &text(&PETS, &Pet::default()).unwrap()).unwrap_err();
        assert!(e.is::<Newer>(), "{e:#}");
        assert_eq!(fs::read_to_string(&path).unwrap(), newer);
        // nor replaced another way
        assert!(not_newer(&PETS, &path).unwrap_err().is::<Newer>());
        fs::write(&path, "version = 2\n").unwrap();
        not_newer(&PETS, &path).unwrap();
        not_newer(&PETS, &dir.join("missing.toml")).unwrap();
        remove(&dir, &["pet.toml"]);
    }

    #[test]
    fn older_files_are_kept_as_they_are_written_over() {
        let dir = scratch("kept");
        let path = dir.join("pet.toml");
        let old = "called = \"Biscuit\"\nlegs = 4\n";
        fs::write(&path, old).unwrap();
        let biscuit = Pet { name: "Biscuit".into(), legs: 4 };
        write(&PETS, &path, &text(&PETS, &biscuit).unwrap()).unwrap();
        assert_eq!(fs::read_to_string(dir.join("pet.toml.v1")).unwrap(), old);
        assert_eq!(fs::read_to_string(&path).unwrap(), "version = 2\nname = \"Biscuit\"\nlegs = 4\n");
        // an older file written again later, as after going back to an
        // older Insulr, replaces the copy
        let max = "version = 1\ncalled = \"Max\"\n";
        fs::write(&path, max).unwrap();
        write(&PETS, &path, &text(&PETS, &biscuit).unwrap()).unwrap();
        assert_eq!(fs::read_to_string(dir.join("pet.toml.v1")).unwrap(), max);
        // nor does a current one make one, or a missing one, which is made
        write(&PETS, &path, &text(&PETS, &biscuit).unwrap()).unwrap();
        let made = dir.join("new").join("pet.toml");
        write(&PETS, &made, &text(&PETS, &biscuit).unwrap()).unwrap();
        assert_eq!(fs::read_to_string(&made).unwrap(), "version = 2\nname = \"Biscuit\"\nlegs = 4\n");
        let mut left: Vec<String> =
            fs::read_dir(&dir).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).collect();
        left.sort();
        assert_eq!(left, ["new", "pet.toml", "pet.toml.v1"]);
        remove(&dir.join("new"), &["pet.toml"]);
        remove(&dir, &["pet.toml", "pet.toml.v1"]);
    }

    /// A kind of file whose keys that can't be read are passed over.
    #[derive(Debug, Default, PartialEq, Serialize, Deserialize)]
    #[serde(default)]
    struct Loose {
        name: String,
        legs: u32,
        coat: Coat,
        toys: Vec<Toy>,
        vet: Vet,
    }

    #[derive(Debug, Default, Clone, Copy, PartialEq, Serialize, Deserialize)]
    #[serde(rename_all = "snake_case")]
    enum Coat {
        #[default]
        Short,
        Long,
    }

    #[derive(Debug, Default, PartialEq, Serialize, Deserialize)]
    #[serde(default)]
    struct Toy {
        name: String,
        squeaks: bool,
    }

    #[derive(Debug, Default, PartialEq, Serialize, Deserialize)]
    #[serde(default)]
    struct Vet {
        name: String,
        visits: u32,
    }

    const LOOSE: Format = Format { name: "loose", steps: &[] };

    #[test]
    fn a_value_that_cant_be_read_passes_over_its_key_alone() {
        let path = Path::new("/home/me/pet.toml");
        let text = "name = \"Biscuit\"\nlegs = \"four\"\ncoat = \"curly\"\n\n[[toys]]\nname = \"ball\"\nsqueaks = \"loud\"\n\n\
                    [[toys]]\nname = \"bone\"\n\n[vet]\nname = \"Ann\"\nvisits = -1\nwhen = \"monday\"\n";
        let read = lenient::<Loose>(&LOOSE, path, text).unwrap();
        let toys = vec![Toy { name: "ball".into(), squeaks: false }, Toy { name: "bone".into(), squeaks: false }];
        let vet = Vet { name: "Ann".into(), visits: 0 };
        assert_eq!(read.value, Loose { name: "Biscuit".into(), toys, vet, ..Loose::default() });
        assert_eq!(read.newer, None);
        let skipped: Vec<String> =
            read.skipped.iter().map(|said| said.splitn(3, ": ").take(2).collect::<Vec<_>>().join(": ")).collect();
        assert_eq!(
            skipped,
            [
                "/home/me/pet.toml, line 2: legs",
                "/home/me/pet.toml, line 3: coat",
                "/home/me/pet.toml, line 7: toys[0].squeaks",
                "/home/me/pet.toml, line 14: vet.visits"
            ]
        );
        assert!(read.skipped[1].contains("unknown variant `curly`"), "{}", read.skipped[1]);
        // a file that isn't TOML isn't read at all
        assert!(lenient::<Loose>(&LOOSE, path, "name = \n").is_err());
    }

    #[test]
    fn what_was_passed_over_is_written_back() {
        let path = Path::new("/home/me/pet.toml");
        let file = "version = 1\nname = \"Biscuit\"\ncoat = \"curly\"\ncolor = \"brown\"\n\n[[toys]]\nname = \"ball\"\n\
                    size = 3\n\n[vet]\nname = \"Ann\"\nwhen = \"monday\"\n";
        let read = lenient::<Loose>(&LOOSE, path, file).unwrap();
        // written as it was read: what it didn't know or couldn't read is
        // there as it was
        let (written, kept) = text_keeping(&LOOSE, &read.value, &read.kept).unwrap();
        let again: toml::Table = toml::from_str(&written).unwrap();
        let had: toml::Table = toml::from_str(file).unwrap();
        for key in ["coat", "color"] {
            assert_eq!(again[key], had[key], "{written}");
        }
        assert_eq!(again["toys"][0]["size"].as_integer(), Some(3), "{written}");
        assert_eq!(again["vet"]["when"].as_str(), Some("monday"), "{written}");
        assert!(written.starts_with("version = 1\n"), "{written}");
        // set since, a key takes what it was set to; and an array that
        // changed loses what was passed over in it, which may have moved
        let mut value = read.value;
        value.coat = Coat::Long;
        value.toys.insert(0, Toy { name: "rope".into(), squeaks: false });
        let (written, kept) = text_keeping(&LOOSE, &value, &kept).unwrap();
        let again: toml::Table = toml::from_str(&written).unwrap();
        assert_eq!(again["coat"].as_str(), Some("long"));
        assert_eq!(again["color"].as_str(), Some("brown"));
        assert!(again["toys"].as_array().unwrap().iter().all(|toy| toy.get("size").is_none()), "{written}");
        // and set back, it's what it's set to now
        value.coat = Coat::Short;
        let (written, _) = text_keeping(&LOOSE, &value, &kept).unwrap();
        let again: toml::Table = toml::from_str(&written).unwrap();
        assert_eq!(again["coat"].as_str(), Some("short"));
        assert_eq!(again["color"].as_str(), Some("brown"));
        // with nothing passed over, it's as `text` writes it
        let plain = Loose { name: "Max".into(), ..Loose::default() };
        let read = lenient::<Loose>(&LOOSE, path, &text(&LOOSE, &plain).unwrap()).unwrap();
        assert_eq!(read.kept.passed, Vec::<Vec<Key>>::new());
        assert_eq!(text_keeping(&LOOSE, &plain, &read.kept).unwrap().0, text(&LOOSE, &plain).unwrap());
    }

    #[test]
    fn an_item_that_cant_be_read_is_written_back_in_its_place() {
        #[derive(Debug, Default, PartialEq, Serialize, Deserialize)]
        #[serde(default)]
        struct Bowls {
            sizes: Vec<u32>,
            #[serde(skip_serializing_if = "Vec::is_empty")]
            coats: Vec<Coat>,
        }
        let path = Path::new("/home/me/bowls.toml");
        let file = "version = 1\nsizes = [\"big\", 80, \"small\", 40]\ncoats = [\"curly\"]\n";
        let read = lenient::<Bowls>(&LOOSE, path, file).unwrap();
        assert_eq!(read.value, Bowls { sizes: vec![80, 40], coats: Vec::new() });
        // However often it's written.
        let (written, kept) = text_keeping(&LOOSE, &read.value, &read.kept).unwrap();
        let (again, kept) = text_keeping(&LOOSE, &read.value, &kept).unwrap();
        for written in [&written, &again] {
            assert_eq!(toml::from_str::<toml::Table>(written).unwrap(), toml::from_str(file).unwrap(), "{written}");
        }
        // Set since, it's what it was set to, and the other list as it was.
        let (written, _) = text_keeping(&LOOSE, &Bowls { sizes: vec![80], coats: Vec::new() }, &kept).unwrap();
        let now = "version = 1\nsizes = [80]\ncoats = [\"curly\"]\n";
        assert_eq!(toml::from_str::<toml::Table>(&written).unwrap(), toml::from_str(now).unwrap(), "{written}");
    }

    #[test]
    fn a_link_and_a_mode_are_kept() {
        let dir = scratch("link");
        let real = dir.join("real");
        fs::create_dir_all(&real).unwrap();
        let (target, link) = (real.join("pet.toml"), dir.join("pet.toml"));
        fs::write(&target, "name = \"Biscuit\"\n").unwrap();
        fs::set_permissions(&target, fs::Permissions::from_mode(0o600)).unwrap();
        std::os::unix::fs::symlink("real/pet.toml", &link).unwrap();
        let max = Pet { name: "Max".into(), legs: 3 };
        write(&PETS, &link, &text(&PETS, &max).unwrap()).unwrap();
        assert!(fs::symlink_metadata(&link).unwrap().file_type().is_symlink());
        assert_eq!(fs::read_to_string(&target).unwrap(), "version = 2\nname = \"Max\"\nlegs = 3\n");
        assert_eq!(fs::metadata(&target).unwrap().permissions().mode() & 0o777, 0o600);
        // the older file's copy is beside it too
        assert_eq!(fs::read_to_string(real.join("pet.toml.v1")).unwrap(), "name = \"Biscuit\"\n");
        // a new file has the mode any other does
        let (made, other) = (dir.join("made.toml"), dir.join("other"));
        write(&PETS, &made, &text(&PETS, &max).unwrap()).unwrap();
        fs::write(&other, "").unwrap();
        let mode = |path: &Path| fs::metadata(path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode(&made), mode(&other));
        remove(&real, &["pet.toml", "pet.toml.v1"]);
        remove(&dir, &["pet.toml", "made.toml", "other"]);
    }

    #[test]
    fn writers_at_once_each_leave_a_whole_file() {
        let dir = scratch("together");
        let path = dir.join("pet.toml");
        let texts: Vec<String> = ["Biscuit", "Max"]
            .iter()
            .map(|name| text(&PETS, &Pet { name: name.repeat(10_000), legs: 4 }).unwrap())
            .collect();
        std::thread::scope(|scope| {
            for text in &texts {
                let path = &path;
                let texts = &texts;
                scope.spawn(move || {
                    for _ in 0..100 {
                        write(&PETS, path, text).unwrap();
                        let read = fs::read_to_string(path).unwrap();
                        assert!(texts.contains(&read), "{} bytes", read.len());
                    }
                });
            }
        });
        let left: Vec<_> = fs::read_dir(&dir).unwrap().map(|e| e.unwrap().file_name()).collect();
        assert_eq!(left, ["pet.toml"]);
        remove(&dir, &["pet.toml"]);
    }

    #[test]
    fn mistakes_say_the_file_and_the_line() {
        let path = Path::new("/home/me/.config/insulr/pet.toml");
        let said =
            read::<Pet>(&PETS, path, "version = 2\nname = \"Biscuit\"\n\nnmae = \"Max\"\n").unwrap_err().to_string();
        assert!(said.starts_with("/home/me/.config/insulr/pet.toml, line 4: unknown field `nmae`"), "{said}");
        assert!(!said.contains('\n'), "{said}");
        let said = read::<Pet>(&PETS, path, "name = \n").unwrap_err().to_string();
        assert!(said.starts_with("/home/me/.config/insulr/pet.toml, line 1: "), "{said}");
        // and the key, when it's not the whole file
        let said =
            read::<Pet>(&PETS, path, "version = 2\nname = \"Biscuit\"\nlegs = \"four\"\n").unwrap_err().to_string();
        assert!(said.starts_with("/home/me/.config/insulr/pet.toml, line 3: legs: invalid type: string"), "{said}");
        for bad in ["\"2\"", "0", "-1", "1.5", "99999999999"] {
            let said =
                read::<Pet>(&PETS, path, &format!("name = \"Biscuit\"\nversion = {bad}\n")).unwrap_err().to_string();
            assert_eq!(said, "/home/me/.config/insulr/pet.toml, line 2: version is a whole number, 1 or more");
        }
    }

    #[test]
    fn the_copies_kept_of_a_file_are_found() {
        let dir = scratch("copies");
        let files = ["app1.toml", "app1.toml.v1", "app1.toml.v2", "app1.toml.vx", "app10.toml.v1", "app1.toml.v1.old"];
        for file in files {
            fs::write(dir.join(file), "").unwrap();
        }
        assert_eq!(kept_copies(&dir.join("app1.toml")), [dir.join("app1.toml.v1"), dir.join("app1.toml.v2")]);
        assert!(kept_copies(&dir.join("app2.toml")).is_empty());
        remove(&dir, &files);
    }
}
