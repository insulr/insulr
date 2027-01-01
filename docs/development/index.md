# Building and debugging

Insulr is a Cargo workspace of six crates that build four programs: `insulr`, `insulr-app`, `insulrd`, and `insulr-keeper`. A debug build opens its own window, even while an installed Insulr is open.

## Building

Install [the dependencies](/guide/install#dependencies) first. Then, from the repository:

| Command | What it does |
|---|---|
| `cargo build` | builds every binary into `target/debug` |
| `cargo run --bin insulr-app` | builds and runs the app |
| `cargo run -p insulr-compositor --example host -- firefox --new-instance --profile /tmp/ff` | runs an application pane's widget on its own, for trying programs in it |
| `make hosts` | builds static programs [for other machines](/guide/install#for-other-machines) |
| `scripts/install.sh` | builds release binaries and installs them [for your user](/guide/install) |

With Nix, `nix develop` opens a shell that has the dependencies, Rust, and the tools [the checks](#checks) use. `nix build` builds the package. `nix flake check` builds it with the tests, and tries it in a NixOS virtual machine, which needs KVM. `flake.lock` pins the nixpkgs they come from, and `nix flake update` moves it to the newest.

The app runs the `insulr` beside its own binary in its terminals, or the one on `PATH` when there's none there, and `insulr` finds `insulr-app` the same way. So `target/debug/insulr` opens the debug build of the app, which uses the debug build of `insulr`.

The `host` example is a window with the widget in it. Its header has a text entry and a file to drag, for trying the clipboard and drag and drop, and buttons for the program's windows. `HOST_SIZE=WxH` sets its size, which is 1280 by 860 without it.

`Cargo.toml` turns on the `v4_18` feature of the `gtk4` bindings and `v1_7` of `libadwaita`, so code that uses an API newer than GTK 4.18 or libadwaita 1.7 doesn't build. It sets none for `vte4`.

## Debug builds

A debug build has the application id `dev.insulr.Insulr.Devel`, and a release build `dev.insulr.Insulr`. GTK runs one instance of an application for each id, so a debug build opens beside an installed Insulr.

It talks to whichever insulrd is running, and reads the same configuration and data as the installed app. To try a changed insulrd, use [the sandbox](#the-sandbox), or install it and run:

```sh
systemctl --user restart insulrd
```

insulrd keeps the two apps' terminals apart, and each brings back only its own. These are also a debug build's own:

| A release build's | A debug build's |
|---|---|
| `windows.dev.insulr.Insulr.json` in `~/.local/state/insulr/machines/<host name>`, the windows and tabs | `windows.dev.insulr.Insulr.Devel.json` |
| `notifications.jsonl` and `notifications-cursor.json` there, the notification history and the place in it | `notifications.devel.jsonl` and `notifications-cursor.devel.json` |
| `crashes/told` in `~/.local/state/insulr`, the crash reports the app has put in its history | `crashes/told.devel` |
| the socket `$XDG_RUNTIME_DIR/insulr-apps-dev-insulr-Insulr`, where programs started from terminals find Insulr | `insulr-apps-dev-insulr-Insulr-Devel` |
| `$XDG_RUNTIME_DIR/insulr/bin/dev.insulr.Insulr/`, the scripts workspace terminals get on their `PATH` | `bin/dev.insulr.Insulr.Devel/` |
| the icon `dev.insulr.Insulr` | `dev.insulr.Insulr.Devel`, a copy the install script puts beside it |

A pane's programs have the application id in `INSULR_APP_ID`, so `insulr` in a debug build's terminal reaches the debug build. GNOME Shell's search lists only an installed Insulr's panes.

## The sandbox

`scripts/sandbox` runs a debug build with its own insulrd, configuration, data, and state, in a scratch directory.

```sh
scripts/sandbox [--keep] [--copy-config] [--root DIR] [-- insulr args...]
scripts/sandbox --prune
```

| Option | What it does |
|---|---|
| `--keep` | keeps the scratch directory afterwards, and its insulrd for as long as that keeps terminals running, so that `--root` with that directory shows them again |
| `--copy-config` | starts with a copy of `~/.config/insulr` |
| `--root DIR` | uses `DIR` instead of a new scratch directory, and keeps it as `--keep` does |
| `--prune` | ends what this checkout's kept sandboxes left running, except in one Insulr is open on, and deletes the scratch directories the script made. A directory you gave with `--root` stays. It also ends what's left in any checkout's sandbox that has none of Insulr's programs in it |

The script runs `cargo build --workspace`, makes `run`, `config`, `data`, and `state` in the scratch directory, and points `XDG_RUNTIME_DIR`, `XDG_CONFIG_HOME`, `XDG_DATA_HOME`, and `XDG_STATE_HOME` at them. There it starts `target/debug/insulrd --sidecar`, unless one from an earlier run is still up, and then `target/debug/insulr` with the arguments after `--`. When the app exits, it ends every process whose `XDG_RUNTIME_DIR` is the sandbox's and deletes the directory, unless you gave `--keep` or `--root`.

It prints `sandbox: DIR` once it has made the directory, and `ready` once the app answers commands. `DIR/insulr` runs the checkout's `insulr` in the sandbox, with the sandbox's XDG directories and without the `INSULR_*` variables of the terminal it's run in, so a script or an agent outside the sandbox can drive it:

```sh
/tmp/tmp.XXXXXXXXXX/insulr window list
```

Every debug build has the same application id on the session bus, where a second one would only pass its command line to the first. So the script doesn't start while another debug `insulr-app` runs, and says which directory that one is in.

Run in an Insulr terminal, the sandbox opens on the desktop and not in a pane.

## The storybook

`insulr-app --storybook` opens Insulr's widgets one at a time, outside its windows, as [Storybook](https://storybook.js.org) does for a web app's components. It never starts insulrd, and its state is its own: `~/.local/state/insulr/storybook.json` keeps what it showed last.

The list on the left has the components by section. A component, such as a tab's row or a pane's header, opens on a page with all its stories, and its stories are listed under it. A story is one state worth seeing again: a few of the component's args set, such as an agent's state, a title, or how many panes wait. The panel on the right has the story's controls, which change its args, the Actions it took, such as a click on its close button, and the Log of what GTK said while it showed. The toolbar sets what every story is shown with: light or dark, animations, the backdrop, the width and zoom, outlines round each widget, measuring the widget under the pointer, and the preferences that change how panes and agents' marks look. A change to `crates/insulr-gtk/src/style.css` shows at once.

| Command | What it does |
|---|---|
| `insulr-app --storybook ID` | opens a component's page, as `tab-row`, or one of its stories, as `tab-row/needs-you` |
| `insulr-app --storybook --list` | prints every component's and story's id |
| `--dark`, `--set KEY=VALUE` | shows it dark, and sets an arg or a toolbar setting; give `--set` again for more |
| `--shot FILE` | saves the story as a PNG once it's drawn, then quits; `--whole` saves the whole window |
| `--check` | builds each story in turn and fails one that panics or makes GTK warn, that has a control with no name for a screen reader to say, or that looks otherwise than built once another story is changed to it in place; an `ID` checks only the stories whose ids start with it |
| `--shots DIR` | with `--check`, saves each story as `DIR/<id>.png`, its `/` written `--`, and a story changed to that looks otherwise than built as `<id>.changed.png` and `<id>.changed.diff.png` |
| `--compare DIR` | with `--check`, fails each story that no longer looks like its PNG in `DIR`, and saves where they differ as `<id>.diff.png` |
| `--translated` | with `--check`, names the translations that are cut off, and in the made-up language of `scripts/check-translated.sh` fails each story that shows a text that can't be translated (see [Translations](./translations#the-made-up-language)) |

`--check` exits with 1 when a story failed. The button at the foot of the list checks every story in the open window and marks the rows of those that failed. The copy button in the header bar, or Ctrl+Shift+C, copies the command that opens what's shown, with the args changed from the story's.

The stories are in `crates/insulr-gtk/src/window/storybook/`, a file for each section. A component is a function from its args to the widget, built with the code Insulr's windows use, so it can't drift from what they show:

```rust
Component::new("Sidebar", "Tab row", tab_row)
    .about("A tab in the tab sidebar, or in the tab bar.")
    .args(vec![
        text("title", "Name", "review").under("Tab"),
        switch("selected", "Selected", false),
        choice("shown_in", "Shown in", &["The tab sidebar", "The tab bar"]),
    ])
    .story("Selected", &[("selected", "true")])
    .story_by("A list of every kind", tabs)
```

`.when(key, values)` shows a control only while another arg has one of those values. `story_by` names a story that builds itself, to show several widgets together. `act("Closed the tab")` lists what the widget did under Actions. A story can set a toolbar setting too, as `("gaps", "0")` does: its panel lists what it sets, which the toolbar then doesn't change. Add the component to the file's `components()`.

A change to an arg builds the widget again, unless the component shows its args with `updating`, as it should when Insulr changes the widget where it is. Then a change to one of the args it names calls the function again on the same widget, as the windows call theirs, so a mark animates from one state to the next and a tally reuses its slots:

```rust
fn mark(args: &Args) -> gtk::Widget {
    let mark = if args.on("small") { StateMark::small() } else { StateMark::new() };
    updating(&mark, args, &["state", "kind", "percent", "tone"], |mark, args| {
        mark.set_cue(cue_of(args.get("state"), args))
    });
    mark.upcast()
}
```

The function shows the args when the widget is built too, so building and changing take the same path. It's given the widget, as holding it would keep it. For each such story, `--check` also builds the nearest story before it that differs only in args the function names, changes that to it, and fails the story when it then looks otherwise than built, as when a change leaves behind a class or a chip of the state before.

A story must not reach the windows' shared state, which starts insulrd. Code a story calls that would reach it returns early while `window::storybook::running()` is true, and GTK logs a critical if one reaches it anyway, which fails `--check`.

What a story makes up for what isn't Insulr's own to say, such as a pane's title or what an agent said, goes through `data(…)`, unless it's a text arg's value. `--translated` then knows that it's not a text to translate.

## Checks

CI runs these on every push (`.github/workflows/ci.yml`), and each runs from the repository too:

| Command | What it checks |
|---|---|
| `cargo fmt --all --check` | the formatting |
| `cargo clippy --workspace --all-targets -- -D warnings` | clippy's lints, failing on any warning |
| `cargo test --workspace` | the tests. Those that start bash, zsh, or fish skip a shell that isn't installed, and those that open windows are skipped unless `INSULR_TEST_DISPLAY` is set, as it is in CI. `INSULR_TEST_DISPLAY=1 GDK_BACKEND=x11 xvfb-run -a cargo test --workspace` runs them too, away from your desktop |
| `scripts/check-generated.sh` | that groff reads each manual page `insulr generate` writes without a warning, and that bash, zsh, and fish parse its completions |
| `scripts/translations.sh --check` | that `po/insulr.pot` has the texts the source has now, and that no translation has a mistake (see [Translations](./translations)) |
| `scripts/check-marked.py` | that the texts the windows show are marked for translation, and in `po/insulr.pot` (see [Translations](./translations#marking-a-text)) |
| `scripts/check-translated.sh` | that every story of the storybook shows in a made-up language, but for its data. It needs a display |
| `scripts/check-translated.sh --commands` | that what `insulr` prints is in English while the app shows the made-up language. It needs a display |
| `scripts/check-static.sh` | that `make hosts` builds a static `insulr` and `insulrd` for each processor, and that this machine's start. It needs the Rust targets [for other machines](/guide/install#for-other-machines) and `readelf` |
| `scripts/check-fixtures.sh` | that no fixture of a released file format has changed (see [Changing a file format](./formats)) |
| `scripts/check-install.sh` | that [the install script](#the-deb-and-rpm-packages) shows the right commands on each system, that cut off it runs nothing, and that the docs show the same commands. It installs nothing, and needs shellcheck |
| `scripts/check-vte-sh.sh` | [the shell integration with each distribution's `vte.sh`](#shell-integration-on-other-distributions) |
| `cargo deny check` | the licenses, security advisories, and sources of the dependencies, against `deny.toml` |
| `scripts/notices.sh --check` | that `THIRD-PARTY-NOTICES` has the licenses of the dependencies and vendored files as they are now, and that Rust's standard library has no crate that the script doesn't name. It needs cargo-about |
| `pnpm build` in `docs` | that the docs build. An error in a page or component fails it |

CI runs clippy, the tests, and `check-generated.sh` in a container of Arch Linux, which has the newest GTK, libadwaita, and VTE, and in one of Debian 13, which has the oldest Insulr supports. `notices.sh` and the checks of the translations run in the first alone: their answers don't depend on the distribution, and `translations.sh` needs a newer gettext than Debian 13 has. Ubuntu's runners have too old a GTK to build Insulr.

Insulr takes no dependency under the GPL or another copyleft license. The one exception is MPL-2.0, whose terms bind only its own files, for a crate used unmodified. `deny.toml` lists the licenses it allows, and names each MPL-2.0 crate, so check a crate's license, and those of the crates it brings in, before adding it. `scripts/vendor.sh` updates the files in `crates/insulr-gtk/vendor` to the versions its README names, and with `--check` lists newer versions and known advisories. After a change to the dependencies or to `crates/insulr-gtk/vendor`, `scripts/notices.sh` writes `THIRD-PARTY-NOTICES` again, with the license of everything Insulr's programs are built from. It needs cargo-about at the version CI has, which `cargo install cargo-about@0.9.3 --locked --features cli` installs.

## Shell integration on other distributions

[Shell integration](/panes/terminals) loads each distribution's own `vte.sh` and changes a little of what it does, so a new VTE can change what it fits. `scripts/check-vte-sh.sh` tries it with the `vte.sh` and shells of every distribution Insulr targets and of their development branches (Debian sid, Ubuntu's next release, and Fedora rawhide), in containers, with podman or docker:

```sh
scripts/check-vte-sh.sh
scripts/check-vte-sh.sh docker.io/library/fedora:rawhide
```

In each container, bash and zsh, as login shells and not, and fish start with the distribution's own startup files and a fresh home, once as Insulr's built-in terminal starts them and once as a terminal without Insulr would. Each runs `true`, `false`, and `cd /tmp`, and the script checks what it said: that a command started, `false`'s exit status, and the new directory. Each case is ok, WARN when it works but something changed, such as a `vte.sh` whose `__vte_precmd` Insulr's tweak no longer fits, or FAIL. The script exits with 1 when any case isn't ok, and keeps the logs in the directory it prints. Run it before a release, and when a distribution moves to a new VTE.

## Trying it on other distributions

`scripts/vms.py` tests Insulr in throwaway virtual machines of the distributions it supports. It needs QEMU with KVM, `genisoimage`, and the network, and no root:

```sh
scripts/vms.py list
scripts/vms.py prepare fedora45
scripts/vms.py smoke fedora45
```

`prepare` starts from the distribution's cloud image. It installs GNOME, then the dependencies with the commands [Install](/guide/install) gives, then the checkout, uncommitted changes and all, with `scripts/install.sh`. With `--package FILE` it installs that deb or rpm in place of the last two. `smoke` starts a machine on a new layer over that disk, logs in to the desktop, and tries the first start, a terminal, a viewer, a browser pane, Firefox in an application pane, a connection, a notification, and a restart that keeps a terminal. It exits with 1 when any of them fails, and leaves pictures and the log in the directory it prints.

To try something by hand, `up` starts such a machine and leaves it running. `ssh` runs a command in its session, `key`, `type`, and `click` send input as a keyboard and a mouse would, `shot` takes a picture of its screen, and `down` stops it and throws its layer away. `up --session NAME` logs in to another session that's installed there. One machine runs at a time.

The images and disks are in `~/.cache/insulr-vms`, or `$INSULR_VMS`. A prepared disk takes several gigabytes, and `prepare` refuses to start once there are more than 40 in all. `clean` deletes a distribution's.

## Making a release

1. Set the version in `Cargo.toml`, for the workspace and for the crates it names, and run `cargo build`, which writes it in `Cargo.lock`.
2. Say what changed under `## VERSION` in `CHANGELOG.md`, for people who use Insulr. That's the release's notes.
3. Add a `<release>` with the date to `data/dev.insulr.Insulr.metainfo.xml`, unless it's a pre-release.
4. Commit and push, wait for CI to pass, then tag the commit and push the tag:

```sh
git tag v0.1.0
git push origin v0.1.0
```

`.github/workflows/release.yml` then publishes the release, with these files:

| File | What it is |
|---|---|
| `insulr-linux-MACHINE`, `insulrd-linux-MACHINE` | the static programs `insulr host install` sends to other machines |
| `insulr-VERSION-linux-MACHINE.tar.xz` | all of Insulr as it goes in `/usr`, which [Arch's `insulr-bin`](#the-arch-packages) installs. `scripts/app-tarball.sh DIR` makes it. The workflow runs that on Debian 13, as a build needs libraries as new as those it was made with |
| `insulr-VERSION-vendored.tar.xz` | the source with its crates, for building without the network. `scripts/source-package.sh --tarball DIR` makes it |
| `SHA256SUMS`, `SHA256SUMS.minisig` | the checksums of the rest, and their signature |

A version with a dash, such as `0.2.0-rc.1`, is a pre-release. Try the workflow with one after changing it.

The packages and the crates come after the release: [Arch](#the-arch-packages), [Debian, Ubuntu, Fedora, and openSUSE](#the-deb-and-rpm-packages), and crates.io, which takes all six crates in the order they need each other. `cargo publish --workspace --dry-run` builds them as it would and uploads nothing:

```sh
cargo publish --workspace
```

### The signing key

`insulr host install` runs only programs whose checksums are signed with Insulr's key, for the version it asked for. The public half is `crates/insulr-cli/release.pub`. The workflow reads the secret half from the secrets `MINISIGN_KEY`, the whole key file, and `MINISIGN_PASSWORD`, in the repository's `release` environment.

[minisign](https://jedisct1.github.io/minisign/) makes the key. `-E` is for the kind that the minisign on GitHub's runners can sign with:

```sh
minisign -G -E -p crates/insulr-cli/release.pub -s ~/insulr-release.key
```

Keep the secret half and its password somewhere safe outside GitHub too. Each release has the public half of its day built in, so a new key is for the releases after it, and the old ones keep their signatures.

## The Arch packages

| Directory | What its package installs |
|---|---|
| `packaging/arch/insulr` | a release, built from its source |
| `packaging/arch/insulr-bin` | a release, as [its workflow](#making-a-release) built it |
| `packaging/arch/insulr-git` | the main branch, built from its source |

Only one of them can be installed at a time. Each directory holds what its AUR repository does, except `.SRCINFO`, which makepkg writes. They share `insulr.install` and `LICENSE`, through links that `cp -L` copies as files. `LICENSE` is 0BSD, as Arch asks of a package's own files, and isn't Insulr's license. None runs the tests, which would take everyone who builds one as long again as the build, so run `make check` in the release's checkout before publishing.

A release can't hold its own checksums, so `insulr/PKGBUILD` and `insulr-bin/PKGBUILD` have words in their place, and makepkg refuses to build until they're replaced. Once the workflow has published the release, copy the directory into a clone of the AUR repository, set `pkgver` to the release's version there if it isn't, and have `updpkgsums`, which is in `pacman-contrib`, fetch the tarballs and write their checksums:

```sh
cp -L packaging/arch/insulr/* ~/aur/insulr/
cd ~/aur/insulr
updpkgsums
makepkg --syncdeps --cleanbuild
namcap PKGBUILD insulr-*.pkg.tar.zst
makepkg --printsrcinfo > .SRCINFO
```

Then commit `PKGBUILD`, `insulr.install`, `LICENSE`, and `.SRCINFO` there and push, and do the same for `insulr-bin`. `insulr-git` works its version out as it's built and has no checksum to fill in, so it only needs publishing again when its PKGBUILD changes.

To try a package without a release, use a directory of its own. makepkg takes a tarball beside the PKGBUILD in place of the one it would download. So does `updpkgsums`, which in the clone you publish from would write your tarball's checksum as the release's. This tries `insulr`, from the checkout's last commit:

```sh
mkdir -p ~/aur/try/insulr
cp -L packaging/arch/insulr/* ~/aur/try/insulr/
git archive --prefix=insulr-0.1.0/ -o ~/aur/try/insulr/insulr-0.1.0.tar.gz HEAD
cd ~/aur/try/insulr
makepkg --syncdeps --skipchecksums
```

And this `insulr-bin`, from the checkout as it is:

```sh
mkdir -p ~/aur/try/insulr-bin
cp -L packaging/arch/insulr-bin/* ~/aur/try/insulr-bin/
scripts/app-tarball.sh ~/aur/try/insulr-bin
cd ~/aur/try/insulr-bin
makepkg --syncdeps --skipchecksums
```

## The deb and rpm packages

The [openSUSE Build Service](https://build.opensuse.org) (OBS) builds and hosts the debs for Debian and Ubuntu, from `packaging/debian`, and the rpms for Fedora and openSUSE, from `packaging/rpm/insulr.spec`, in the project [`home:ScriptSmith:insulr`](https://build.opensuse.org/project/show/home:ScriptSmith:insulr). This makes a release's source package in `DIR`, with the crates in it, since OBS builds without the network:

```sh
scripts/source-package.sh DIR v0.1.0
```

It takes the version from `Cargo.toml` and writes it in the spec, the `.dsc`, and the changelogs. Put all of `DIR` in the OBS package, in place of the last release's files:

```sh
rm -f ~/obs/home:ScriptSmith:insulr/insulr/*
cp DIR/* ~/obs/home:ScriptSmith:insulr/insulr/
cd ~/obs/home:ScriptSmith:insulr/insulr
osc addremove
osc commit
```

The project (`osc meta prj -e home:ScriptSmith:insulr`) has `<debuginfo><enable/></debuginfo>`, for the rpms' debug packages, and a repository for each distribution, with x86_64 and aarch64:

| Distribution | Repository | Path |
|---|---|---|
| Debian 13 | `Debian_13` | `Debian:13/update` |
| Ubuntu 26.04 | `Ubuntu_26.04` | `Ubuntu:26.04/universe-update` |
| Fedora 44 and 45 | `Fedora_44` and `Fedora_45` | `Fedora:44/update` and `Fedora:45/update` |
| openSUSE Tumbleweed | `openSUSE_Tumbleweed` | `openSUSE:Tumbleweed/standard` |
| openSUSE Leap 16.1 | `openSUSE_Leap_16.1` | `openSUSE:Leap:16.1/standard` |

They're published under `https://download.opensuse.org/repositories/home:/ScriptSmith:/insulr/`. The install script, `docs/public/install.sh`, has that address and the repositories' names, so change them there too, and add a new distribution to the script and to `scripts/check-install.sh`. `scripts/check-install.sh --write` then writes the commands the docs show, in `docs/install`.

rpm-ostree ignores `skip_if_unavailable`, and Fedora's atomic desktops can't upgrade while a repository they have is missing. Publish the repository for a new Fedora before that Fedora is out.

The project has a signing key of its own, `09183C3BBC11593C12BE99C4251E1AC04016EBEB`, which expires on 2036-12-25. Never delete it or create it again: every computer that has the package would stop getting updates. This extends it, to ten years from the day it's run:

```sh
osc api -X POST '/source/home:ScriptSmith:insulr?cmd=extendkey&days=3650'
```

`osc signkey --extend` adds only 800 days. apt keeps the copy of the key it was given, so extend it well before it expires: a computer with Debian or Ubuntu has the new date once the install script is run there again.

The crates need Rust 1.95. Debian 13 has a new enough one as `cargo-web`, which provides `cargo`, and Ubuntu 26.04 as `cargo-1.97`, in `universe-update`. When a crate needs a later one, change `packaging/debian/control` and the spec.

To build without OBS, install the build dependencies in a container of the distribution, then build in `DIR` as a user other than root:

```sh
# Debian and Ubuntu, after apt-get build-dep ./insulr_0.1.0-1.dsc
dpkg-source -x insulr_0.1.0-1.dsc insulr
cd insulr && dpkg-buildpackage -us -uc

# Fedora, after dnf builddep insulr.spec, and openSUSE, after installing its BuildRequires
rpmbuild -ba --define "_sourcedir $PWD" insulr.spec
```

## Logging

`INSULR_LOG` sets the log filter of the app, insulr-keeper, and insulrd, in the syntax of `tracing-subscriber`'s `EnvFilter`.

| Program | Filter without `INSULR_LOG` | Where the log goes |
|---|---|---|
| `insulr-app` | `warn,smithay::backend::drm::device::fd=error` | stderr |
| `insulr-keeper` | the app's | the app's stderr, even once the app has closed |
| `insulrd` | `info` | the journal under the service, which `journalctl --user -u insulrd -f` follows |

The app's filter leaves out one warning, which smithay gives for each compositor that opens the GPU: that it can't drive a screen with it, which Insulr never does.

`insulr_keeper=debug` logs what application panes' compositor does, in the app or in a keeper: programs, windows, focus, clipboard, and drags. `insulr_compositor=debug` logs what the widget that shows it does: popups, input methods, and what passes between its programs and the desktop.

```sh
INSULR_LOG=insulr_keeper=debug,insulr_compositor=debug cargo run --bin insulr-app
```

The `host` example reads its filter from `RUST_LOG` instead, and uses `insulr_keeper=info,insulr_compositor=info,smithay=warn` without it.

## Crash reports

Each program's panic hook writes a report to `~/.local/state/insulr/crashes/<program>-<time>-<pid>-<n>.txt` with the message, the thread, where it happened, and a backtrace, and keeps the newest 20. A release build's backtrace names the functions and leaves out their files and lines. The message still goes to stderr, followed by where the report is.

The app puts each report of its own build, debug or release, in the notification history once (see [Notifications](/guide/notifications)).

## The crates

| Crate | Builds | What's in it |
|---|---|---|
| `insulr-core` | a library | what the others share: configuration (`Config`, `Profile`, `Workspace`), connections, paths, the events' format, the panic hook, and the daemon's control API |
| `insulrd` | `insulrd` | the daemon: workspaces and their variables, profiles, stored secrets, the terminals it keeps running, the events, and the API socket |
| `insulr`, in `crates/insulr-cli` | `insulr` | the command line, `terminal attach` and `workspace shell` included, which terminal panes run. It doesn't need GTK, and talks only to insulrd, which hands the window's commands to the app |
| `insulr-keeper` | `insulr-keeper` | the Wayland compositor of application panes, built on smithay, without GTK. The app runs it as a library too |
| `insulr-compositor` | a library | the GTK 4 widget that shows the windows of an `insulr-keeper` compositor. Application panes use it |
| `insulr-gtk` | `insulr-app` | the app |

The crates share a version, and are published to crates.io [together](#making-a-release).

The Rust code binds GTK, libadwaita, VTE, and WebKitGTK with gtk4-rs (the `gtk4`, `libadwaita`, `vte4`, and `webkit6` crates). Everything asynchronous runs on tokio, `clap` parses the command line, and `serde`, `serde_json`, and `toml` carry the protocols and configuration files. insulrd follows what its terminals show with `vt100`, and talks to the service manager with `sd-notify`. `Cargo.lock` has the full list.

The app and `insulr` talk to insulrd over a unix socket, whose requests and replies are in `crates/insulr-core/src/api.rs`. The socket takes connections only from processes of insulrd's own user, which it checks with `SO_PEERCRED`.

A request insulrd refuses gets an `error` reply with a `message` for a person and a `code` for a program, which `insulr` goes by to choose its exit status. The list of codes only grows, and a code a program doesn't know means `failed`:

| Code | Why the request was refused |
|---|---|
| `bad_request` | it can't be read, or a value in it can't be: a name with a character names can't have, a path that isn't a full one |
| `unknown_request` | insulrd is older than what asked, and doesn't know the request |
| `not_found` | there's no workspace, profile, terminal, or variable of that name |
| `ended` | the terminal has ended |
| `exists` | a workspace or profile of that name is there already |
| `conflict` | it can't be done as things are, as deleting the default profile or a profile that has workspaces can't |
| `other_workspace` | the terminal, or the variable whose value is asked for, is in another workspace than the program asking, which is held to its own |
| `too_large` | what was sent is more than insulrd takes at once |
| `timeout` | it waited as long as it was told to, and the agent was still working or someone was typing |
| `blocked` | it waited, and the agent waits on a person |
| `failed` | something else went wrong, such as a file that couldn't be written or the keyring |
| `unread_config` | insulrd couldn't read its configuration as it started, so it keeps its terminals running and does nothing else until it's restarted |

An application pane's compositor listens on a socket of its own in `$XDG_RUNTIME_DIR` and starts the pane's program with a connection to it. The widget draws the program's buffers as GTK textures and passes input, focus, the clipboard, drags, input methods, and popups between the program and GTK. Several widgets can show one compositor, each showing some of its windows, which is how one browser's windows spread over panes.

## How the programs fit together

Nearly every module starts with a comment that says how it works. These are the ones to begin with:

- A terminal pane's VTE runs `insulr terminal attach` (`crates/insulr-cli/src/attach.rs`), which asks insulrd for the terminal and copies bytes both ways. insulrd (`terminals.rs`) opens the pseudoterminal and starts the program on it, in a systemd scope of its own (`scopes.rs`). It follows what the program writes in a model of the screen (`screen.rs`), from which it redraws the terminal for whatever attaches next. A profile that doesn't keep its panes has VTE start the program itself.
- A command for the window, such as `insulr open viewer`, goes to insulrd, which hands it to the open app. `crates/insulr-core/src/asked.rs` lists these commands, and the app answers them from `answers.rs`.
- insulrd keeps each Insulr's windows, tabs, and splits as a document (`crates/insulr-core/src/windows.rs`). The app changes its widgets first, puts what they then show in the document, and takes in what another Insulr changed (`window/follow.rs`). An app that starts builds its windows from the document.
- The compositor of a kept application pane runs in an `insulr-keeper` process, one for each program, which the app attaches to over a socket. In a profile that doesn't keep its panes, the same code runs inside the app.
- A link to another machine is one ssh connection that forwards that machine's insulrd socket to a socket here (`crates/insulr-core/src/hosts.rs`). Its terminals then take the same path as this computer's.

[Files and directories](/reference/files) lists the sockets and files that each of them makes, and the [threat model](./threat-model) says what each trusts.

### The processes

| Unit or process | When it runs | What it runs |
|---|---|---|
| `insulrd.socket` | from login, once enabled | the socket for insulrd. systemd starts `insulrd.service` when something first connects |
| `insulrd.service` | from the first connection | insulrd, in `app-dev.insulr.Insulr.slice` |
| `insulrd --sidecar` | without the service, from when the app opens until it has closed and the last kept terminal has ended | insulrd, as the app's child |
| `app-dev.insulr.Insulr-<id>.scope` | while terminal `<id>` runs | what runs in a kept terminal, in a session of its own, in the same slice as insulrd. When the name is taken, `_<pid>` follows the id |
| `insulr-app` | while the app is open | the app, WebKit's processes, and `insulr terminal attach` for each kept terminal it shows. From the first video or audio in a viewer, also a web server for those, on a random port of 127.0.0.1 |
| `app-insulr-<program>-<pid>.scope`, in `app.slice` | while its pane is open | an application pane's program. In a workspace it starts through `insulr workspace shell` |
| a command of Other hosts in Preferences | while a profile lists it, once however many do | `sh -c` with the command, which gets the reporting script on its input |
| a connection's `tunnel`, such as `ssh -N -D 127.0.0.1:<port> <host>` | from the first browser pane of a workspace that uses it, until the app closes | `sh -c` with the tunnel, a SOCKS proxy for the workspace's browser |

A program started in a terminal, with `WAYLAND_DISPLAY` naming Insulr's socket, stays the terminal's own process. The app only shows its windows.

### insulrd's service

The units are `data/insulrd.socket` and `data/insulrd.service.in`. `insulr daemon install` writes them to name the `insulrd` beside that `insulr`, then enables and starts the socket. When a package or `make install` has already installed units that name the same `insulrd`, it only enables the socket. These settings are there for a reason:

| Setting | What it's for |
|---|---|
| `ListenStream=%t/insulr/daemon.sock` | systemd listens on the socket, so what connects while insulrd starts or restarts waits for it |
| `SocketMode=0600`, `DirectoryMode=0700` | only you can reach the socket |
| `FileDescriptorName=daemon.sock` | insulrd tells the socket by this name from the terminals' descriptors, which come back the same way |
| `Type=notify` | insulrd says it's ready once it has taken its terminals over, so `systemctl --user restart insulrd` returns when they answer |
| `Restart=on-failure` | after a panic, the next insulrd takes the terminals over |
| `Slice=app-dev.insulr.Insulr.slice` | insulrd shares the slice with the terminals' scopes, so stopping the slice ends all of them |
| `FileDescriptorStoreMax=16000`, `FileDescriptorStorePreserve=yes` | systemd holds the terminals' descriptors for the next insulrd, through a stop too |
| `LimitNOFILE=16384:524288` | systemd fails to start insulrd (status 202/FDS) when it holds more descriptors than the limit, which is 1024 by default |

Each terminal's programs are in a scope of their own, so stopping the service ends insulrd alone.

### How shell integration starts

The built-in terminal starts bash, zsh, and fish through `$XDG_RUNTIME_DIR/insulr/shell/<hash>/start`. That script sets one variable, which has the shell read a script of Insulr's before your startup files. Insulr's script puts the variable back first, so your files and your shell see the environment they would have without Insulr. bash and zsh then read your startup files, and load the distribution's `vte.sh` after them unless your files did. fish gets a script of Insulr's in its place.

| Shell | Variable | What it holds as the shell starts | Your value meanwhile |
|---|---|---|---|
| bash | `ENV` | the script, which bash started with `--posix` reads first | `INSULR_SAVED_ENV` |
| zsh | `ZDOTDIR` | the directory whose `.zshenv` zsh reads first | `INSULR_SAVED_ZDOTDIR` |
| fish | `XDG_DATA_DIRS` | a directory before the rest, whose `fish/vendor_conf.d` fish reads before your config | `INSULR_SAVED_XDG_DATA_DIRS` |

bash leaves POSIX mode at once, puts `HISTFILE` and `MAILCHECK` back to its own defaults unless your environment set them, and reads its usual startup files. With `POSIXLY_CORRECT` set, it starts without the integration.

`vte.sh` changes `PROMPT_COMMAND`, `PS1`, and `PS0` in bash, and the hook arrays and `PS1` in zsh. Insulr adds `__insulr_status` to the start of `PROMPT_COMMAND` or `precmd_functions`, which keeps the last command's exit status in `__insulr_last`. `crates/insulr-core/src/integration.rs` has all of it.

### The Wayland protocols of application panes

These are the globals that a pane's compositor has, which `wayland-info` lists when it's run in a pane:

| Global | Version | Notes |
|---|---|---|
| `wl_compositor`, `wl_subcompositor` | 6, 1 | |
| `xdg_wm_base` | 6 | |
| `wl_shm` | 2 | ARGB, XRGB, ABGR, and XBGR 8888 |
| `zwp_linux_dmabuf_v1` | 5 | the formats GTK can import, on the GPU that GTK draws with |
| `wp_linux_drm_syncobj_manager_v1` | 1 | explicit sync, when that GPU has timeline syncobjs |
| `wl_seat` | 9 | pointer, touch, and keyboard with the desktop's keymap |
| `wl_output`, `zxdg_output_manager_v1` | 4, 3 | the monitor the window is on |
| `wp_presentation` | 2 | when each frame was shown, from GTK's frame clock |
| `wl_data_device_manager` | 3 | copy and paste, drag and drop |
| `zwp_primary_selection_device_manager_v1` | 1 | the middle-click selection |
| `ext_data_control_manager_v1`, `zwlr_data_control_manager_v1` | 1, 2 | for programs a terminal starts, such as `wl-copy` |
| `zwp_text_input_manager_v3` | 1 | input methods |
| `zxdg_exporter_v1`, `zxdg_exporter_v2`, `zxdg_importer_v1`, `zxdg_importer_v2` | 1 | portal dialogs open over Insulr's window |
| `zxdg_decoration_manager_v1`, `org_kde_kwin_server_decoration_manager` | 1, 1 | |
| `wp_viewporter`, `wp_fractional_scale_manager_v1` | 1, 1 | |
| `wp_cursor_shape_manager_v1` | 2 | |
| `wp_single_pixel_buffer_manager_v1` | 1 | |
| `xdg_activation_v1`, `xdg_wm_dialog_v1` | 1, 1 | |
| `zwp_idle_inhibit_manager_v1` | 1 | keeps the screen on |
| `zwp_pointer_gestures_v1` | 3 | touchpad swipe, pinch, and hold |
| `zwp_keyboard_shortcuts_inhibit_manager_v1` | 1 | |
| `zwp_pointer_constraints_v1`, `zwp_relative_pointer_manager_v1` | 1, 1 | on a Wayland desktop that has them |
| `wp_security_context_manager_v1` | 1 | for Flatpak |

A program in a sandbox doesn't see the data control, keyboard shortcuts, and security context globals. The [threat model](./threat-model#wayland-clients) has the limits on what a program can ask for.

### Stored secrets

insulrd talks to the keyring over D-Bus. A value is an item in the default collection, labeled `insulr: <workspace> <name>`, with the attributes `app` (`insulr`), `workspace`, and `name`. `secret-tool search app insulr` lists them. A prompt from the keyring times out after two minutes, and insulrd answers other requests meanwhile.

With `secret_store = "auto"`, values in files move to the keyring as insulrd starts or when a terminal first needs one. A value leaves its file only once the keyring has it. When the keyring's item is newer than the file, the item stays.

As a terminal starts, insulrd writes the variables chosen for it to `$XDG_RUNTIME_DIR/insulr/sessions/<id>.env`, with mode 0600, and the shell reads and deletes that file.

### Usage from other machines

The figures for another machine come from an sh and awk script that reads its `/proc` and `df` every 2 seconds. `insulr script usage-reporter` prints it. In a terminal, it reports as the terminal property `vte.ext.insulr.usage`, through `OSC 666`, which VTE passes to the app and doesn't show. Under Other hosts, the app reads what it prints. A command that ends runs again after 15 seconds, and up to 4 minutes when it keeps ending without a report.
