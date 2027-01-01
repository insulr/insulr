# Changing a file format or the protocol

These are the rules for changing what Insulr's programs write to files and send to each other. The program that reads something can be older or newer than the one that wrote it: machines that share a home directory can have different versions, an app can go on running while insulrd is upgraded, and `insulr host connect` links to another machine's insulrd.

## Files with a version

| File | Its `Format` | Read with | Unknown keys |
|---|---|---|---|
| `config.toml` | `CONFIG` | `formats::read` | a mistake |
| `profiles/<id>/profile.toml` | `PROFILE` | `formats::read` | a mistake |
| `workspaces/<key>.toml` | `WORKSPACE` | `formats::read` | a mistake |
| `profiles/<id>/connections.toml` | `CONNECTIONS` | `formats::read` | a mistake |
| `layouts/<name>.toml`, `layouts/workspaces/<key>.toml` | `LAYOUT` | `formats::read` | a mistake |
| `gui.toml` | `GUI` | `formats::lenient` | passed over, and kept |
| `profiles/<id>/gui.toml` | `PROFILE_GUI` | `formats::lenient` | passed over, and kept |

Each starts with `version`, the format it's in. A file without one, such as one written by hand, is in format 1, the first released. `version` belongs to `formats.rs`, which takes it out of the table before the file's type sees it, so no kind of file can have a key of its own called `version` at the top.

`crates/insulr-core/src/formats.rs` has a `Format` for each kind of file, with the steps from each of its formats to the next, and everything that reads or writes these files goes through it: `formats::read` or `formats::lenient` to read one, `formats::text` or `formats::text_keeping` to write a value with `version` first, and `formats::write` to put it on disk.

The strict kinds, those whose unknown keys are mistakes, have `deny_unknown_fields` on each of their structs, and so on each type they share. A misspelt key fails where it's read, naming the file, its line, and the key, rather than being lost.

The two `gui.toml`s are lenient. `formats::lenient` passes over a key the app doesn't know, and a key whose value it can't read, such as a choice it doesn't have, which leaves that key's default. It names each of the second kind in `skipped`, with its line, and the app says them once. What it passed over is in `kept`, and `formats::text_keeping` writes it back as it was, unless the app has set that key since. An older app saving a newer one's `gui.toml` keeps what it didn't know. Only a `gui.toml` that isn't TOML, or that a step refuses, is copied to `gui.toml.bad` and read as the defaults.

### An older file

Both readers upgrade an older file each time they read it, with the format's steps from the file's version on, and write nothing. The file reaches the disk in the current format only when whatever owns it next saves it: insulrd for `config.toml`, `profile.toml`, and the workspaces, the app for the rest, and `insulr connection` for `connections.toml` too. Nothing writes a file because it read one, since the reader may not be its owner, and another machine sharing the home directory may run an older Insulr.

Each time `formats::write` writes over a file in an older format, it copies it beside itself as `<name>.v<N>`, such as `config.toml.v1`, in place of any copy there, so the copy is what the older Insulr wrote last. That's the file to put back to go back to an older Insulr. Deleting a workspace deletes its copies too, and renaming it moves them.

A mistake in a file in the current format is told with its line and key. A mistake in an upgraded file is told with its key alone, as the steps work on a table without lines, and its message ends with `(read as format N)`.

### A newer file

`formats::read` refuses a file in a newer format than this Insulr's with `formats::Newer`, whose message names the file and both formats and says to upgrade Insulr on that machine. insulrd reads all of its configuration or none, so a newer `config.toml`, `profile.toml`, or workspace file leaves it keeping its terminals running and refusing everything else with that message, as a mistake does.

`formats::lenient` reads what it knows of a newer `gui.toml` and says it's newer in `newer`. `formats::write` refuses to write over a file in a newer format, as another machine or a newer Insulr may have written it since it was read. The app says so once, and `insulr preferences set`, and changing Preferences, fail with that reason each time rather than seeming to work.

### Every save writes the current format

A file is always saved with the current `version`, even when nothing in it needs the current format. Once a newer Insulr saves a file, an older one on a machine that shares the home directory refuses it, if it's strict, or reads it without saving it, if it's a `gui.toml`, until it's upgraded too. To go back to an older Insulr, put back the `.v<N>` copies of the files the newer one saved.

## Changing a format

### When to bump

In a strict file, every new key is a new format, and so is every new variant of an enum the file has, even with a default. An older Insulr would refuse a file that has it as a mistake, and with the version it says why instead.

In a `gui.toml`, a new key or variant needs no new format: an older app passes over what it doesn't know, keeps it, and says which values it couldn't read. A key renamed, moved, or taken away does need one, with a step, because without one the old key's value is passed over and the new key has its default.

In either, never give a key a new meaning, or change what one of its values means. An older Insulr would read the new meaning as the old one. Rename it instead: the new meaning gets a new key, and a step turns the old key into it.

Bump at most once per release. A format changed again before it's released stays the same version: change its step and its fixture rather than adding another.

### What each change needs

| Change | Strict kinds | `gui.toml`s |
|---|---|---|
| A new key | A new format, a step that changes nothing, and its `v<N>.toml` | No new format: a new `v<N>-<what>.toml` that sets it to something other than its default |
| A new variant | A new format, a step that changes nothing, and its `v<N>.toml` | No new format: a new `v<N>-<what>.toml` that has it |
| A key renamed | A new format, and a step that renames it | The same |
| A key taken away | A new format, and a step that takes it out | A new format and a step, or else list it as retired in `every_released_version_loads` |
| A variant taken away | A new format, and a step that turns it into one there is, or refuses the file | The same, or else nothing: the key has its default where the file has it |
| A key moved to another file | A new key in the file it moves to, and the old one read but no longer written, until its value has moved (see Steps) | The same |

Any of these changes what the older fixtures are read as, so each also needs their `.loaded` files written again (see below).

### Steps

A step is a `fn(&mut toml::Table) -> Result<()>` that turns a file in format N into format N + 1. Add it to the end of the format's `steps`, which makes `current()` one more. Say format 2 of `config.toml` renamed `secret_store` to `secrets`:

```rust
/// Format 1 called `secrets` `secret_store`.
fn secrets_renamed(table: &mut toml::Table) -> Result<()> {
    if let Some(store) = table.remove("secret_store")
        && !table.contains_key("secrets")
    {
        table.insert("secrets".into(), store);
    }
    Ok(())
}

pub const CONFIG: Format = Format { name: "config", steps: &[secrets_renamed] };
```

A step changes only what it recognizes, and leaves alone what's already in a later form. A file written by hand without `version` is read as format 1, but it may use keys from a later format, and the step above leaves a file that has `secrets` as it is.

A step that can't carry a file's meaning into the next format returns an error naming the key, such as `bail!("secret_store: \"vault\" isn't a store; choose another")`. The reader puts the file and both formats in front of it. The strict kinds fail with it as they do for any mistake, and the app copies such a `gui.toml` to `gui.toml.bad` and reads the defaults.

A step that changes nothing is fine, for a new key or variant that older files can't have.

A step sees one file, so it can't move a key to another. Add the key to the file it moves to, as a new key. In the file it leaves, keep reading the key but stop writing it (`skip_serializing`), and have whatever owns both copy its value across when the file it moves to doesn't have one, saving that file first. A release or more later, the old key can be taken away as any key is.

### Fixtures and the guard

Each kind's fixtures are in `crates/insulr-core/formats/<name>/` for the kinds in `insulr-core`, and in `crates/insulr-gtk/formats/<name>/` for layouts and the two `gui.toml`s, which the app's types read:

- `v<N>.toml` for each format released, with every key and variant it had
- `v<N>-<what>.toml`, written by hand, for the other ways to write that format: keys left out for their defaults, a value's shorter form, a file without `version`
- beside each, `<file>.loaded`: what this Insulr reads it as, as Rust's `{:#?}` prints it

A released `.toml` fixture never changes. `scripts/check-fixtures.sh`, which `make check` runs, fails when one that the last release tag (`v*`) has is changed or deleted. It passes outside a git checkout and before the first release.

`every_released_version_loads` reads each fixture through `formats::read`, or for the `gui.toml`s through `formats::lenient`, which may pass over nothing in them but what's listed as retired, and compares what it read with its `.loaded`. A step that breaks older files, a default that changes, or a key that's read differently fails it. When the change is meant, as for a key added since, run the test with `INSULR_FIXTURES=write` to write the `.loaded` files again, and check what changed in them.

For each strict kind, `every_key_and_variant_is_in_the_current_version` builds a sample of the format:

- every struct as a literal without `..`, so a new field doesn't compile until the sample sets it, and set to a value that's written, so `skip_serializing_if` doesn't leave it out
- every variant of each enum, from a `match` over them all (`fixtures::every`), so a new variant doesn't compile until it has a place

The sample, written with `formats::text`, must be the current format's `v<N>.toml` byte for byte. A new key or variant fails it until there's a new format: a step, and a `v<N+1>.toml` that is the sample as written, which the failure prints. Don't edit a released fixture to make the test pass.

Types are shared between kinds, and with the protocol: `Launch` is in workspaces, the recent connections, and requests, `EnvVar` in workspaces and requests, `Keep` in workspaces and `connections.toml`, and `Arrangement` and `MainSide` in layouts and `gui.toml`. A kind's sample reaches every type in it, so a change to a shared type fails the guard of each kind that has it, and each of those formats changes. The types a strict kind shares are strict wherever they're read, in a request or a reply too.

Where a file has an enum only once, as `config.toml` has `secret_store`, the sample is several files, one for each variant, and the fixture has them all, each after a `# ---` line.

The `gui.toml`s have no sample, as a new key there needs no new format. Their `v1.toml` sets every key to a value other than its default, and their `v1-empty.toml`, with no keys, pins the defaults.

## The windows document

`windows.<app id>.json`, the windows insulrd keeps for each app, is JSON and has its own scheme, in `crates/insulr-core/src/windows.rs`. Its `version` is `windows::VERSION`, and a document without one is version 0. An Insulr writes back what it read and doesn't know as it was: fields beside those it knows in a window, a view, a tab, or a peek go in their `rest` maps, and a pane of a kind it doesn't know is a `Shape::Other`. Raise `VERSION` only for a change that an older Insulr would misread or lose windows over; it leaves a newer document alone rather than putting its own in its place.

## State files and runtime records

State files, such as `recent-connections.json`, `recent-programs.json`, `notifications.jsonl`, the hosts' state, and `secrets/*.json`, and runtime records, such as `terminals/<id>.json` and `apps/<id>.json`, have no version. Their fields are only ever added, each with a default, so every version of Insulr reads every one of them. A field isn't renamed or given a new meaning: a new field takes its place.

`recent-connections.json` holds `Launch`es, which are strict, as a workspace's connection is. An entry an Insulr can't read is kept as it was, after the rest, and written back with them.

## The protocol

insulrd's requests and replies are in `crates/insulr-core/src/api.rs`. What talks to insulrd can be older or newer than it, so:

- Requests only grow. A new op goes in `REQUESTS` and in the `RELEASED` test, which pins a line for each op as a released `insulr` sends it, with every field, and checks that it's read as it was. A newer client checks `Hello`, which has insulrd's version and the requests it knows, before it sends an op that an older insulrd doesn't have.
- An older insulrd ignores a field it doesn't know on a request's own fields, so add one only where ignoring it is harmless, and make a new request otherwise. Within the types a request shares with the strict files, as `Launch` and `EnvVar`, an unknown field or variant is refused with `bad_request`, as it would be in the file. A client that gets `bad_request` from an insulrd older than itself, by `Hello`, says insulrd is too old for what it asked, with `unknown_request`, rather than that the request is wrong.
- `token`, beside the fields of a connection's first request, is the token of the terminal it comes from (`token_beside`), so no request has a field of that name. An older insulrd ignores it.
- Reply types can be added. On a stream, an older reader skips a type it doesn't know (`Reply::Unknown`), and a single call that gets one fails, saying insulrd is newer. A request never changes which type of reply it gets.
- A field, variant, or reply type that an older reader needs is never taken away or renamed, and a field's JSON type never changes. A new field is optional for older readers, and `#[serde(default)]` for newer ones. `RELEASED_REPLIES` pins a line for each reply type, with every field, as `RELEASED` does for requests: a field added to either fails the test until a line has it.
- An enum that an older app reads in a reply doesn't gain variants: use a string, as `kind`, `state`, and the error codes are, or a new field. A workspace in `Status` is the exception. A workspace an app can't read, as one whose `EnvVar` or `Launch` has a field or a variant it doesn't know, is left out of the status it reads and named in `Status::unreadable`, with why, so the app and `insulr` leave that workspace alone and say so. Those types are what an app sends back whole, and because they're strict, an older app never sends one back without what it couldn't read.
- Error codes only grow, and a reader takes a code it doesn't know as `failed`.
- Event kinds can be added. insulrd passes over a kind it doesn't know in `follow_events`, so a newer client asking for one gets the others, and none when it asked for that kind alone.
- Frame kinds can be added, and those there keep their meaning. The files in `crates/insulr-core/formats/frames/` pin each kind's bytes as released, and `released_frames_are_still_read_and_written` checks that each is still read as what it said and written byte for byte. A new kind goes in that test's list of kinds, which then fails until a file there has a frame of it. Put it in a new file, as `scripts/check-fixtures.sh` guards the released ones.
- A field added to `Status` goes in `SentStatus` too, which the compiler checks.

Where the app finds insulrd newer than itself, its banner says to restart Insulr. Where insulrd is older, it says to restart insulrd, or for another machine's insulrd, to run `insulr host install`.

The messages between a keeper, the process that keeps an application pane's program running, and the app that shows its windows are in `crates/insulr-keeper/src/wire.rs` and `proto.rs`, and have no such rules: their `PROTOCOL` must match exactly between the two, and changes with any change to them.

### Between machines

`insulr host connect` links to another machine's insulrd, which may be older or newer than this Insulr, and can't be restarted to match. Besides the protocol, three things cross between the two machines, and each keeps to the same rule: what an older one sent is still read, and what a newer one adds is passed over.

- `insulr script link`, which `hosts::FAR_LINK` runs there, keeps its name, and prints `hosts::Ready` as one line of JSON. `version` and `socket` are always in it, a field added later has a default, and a field it doesn't know is passed over.
- A window here answers what's asked on the other machine of the terminals it shows there, so what it says back, `Said`, goes through that machine's insulrd, which hands on the fields it doesn't know (`Said::rest`) as they came.
- A shell in a workspace of the other machine runs `insulr workspace shell` there, with `--directory`, `--login`, `--integration`, `--env`, and `--no-env` (`far_words` in `crates/insulr-gtk/src/terminal.rs`). These keep their names and meanings. An option added later is given only to an insulr whose version, from `Hello`, has it, as an older one refuses an option it doesn't know.
