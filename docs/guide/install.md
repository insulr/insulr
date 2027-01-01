# Install

Insulr has packages for Debian, Ubuntu, Fedora, openSUSE, Arch Linux, and systems built on them, and a flake for [NixOS](#nixos-and-home-manager). This installs the packages:

```sh
curl -fsSL https://insulr.dev/install.sh | sh
```

Debian's and Ubuntu's desktops come without curl, and with wget:

```sh
wget -qO- https://insulr.dev/install.sh | sh
```

[The script](https://insulr.dev/install.sh) shows the commands for your system, and asks before it runs them. They add Insulr's repository to your package manager, so Insulr is updated with the rest of your system.

To see the commands and run none:

```sh
curl -fsSL https://insulr.dev/install.sh | sh -s -- --dry-run
```

To run them yourself, pick your system:

<Platforms>
<Platform name="Debian">

On Debian 13 and systems built on it, such as LMDE 7:

<<< @/install/debian.sh

</Platform>
<Platform name="Ubuntu">

On Ubuntu 26.04 and systems built on it, such as Linux Mint 27 and Pop!_OS 26.04:

<<< @/install/ubuntu.sh

</Platform>
<Platform name="Fedora">

On Fedora 44 and 45, and systems built on them, such as Nobara 44:

<<< @/install/fedora.sh

</Platform>
<Platform name="Fedora Atomic">

On Silverblue, Kinoite, Bazzite, and the others that rpm-ostree updates. Restart the computer afterwards:

<<< @/install/fedora-atomic.sh

</Platform>
<Platform name="Tumbleweed">

On openSUSE Tumbleweed:

<<< @/install/tumbleweed.sh

</Platform>
<Platform name="Leap">

On openSUSE Leap 16.1. In its immutable mode these don't work, so run the script above there:

<<< @/install/leap.sh

</Platform>
<Platform name="Arch Linux">

On Arch Linux and systems built on it, `paru -S insulr` or `yay -S insulr` installs [the AUR's package](https://aur.archlinux.org/packages/insulr). Without either:

<<< @/install/arch.sh

</Platform>
<Platform name="NixOS">

On NixOS, add Insulr's flake to your system's, and import its module:

```nix
{
  inputs.insulr.url = "github:insulr/insulr";

  outputs = { nixpkgs, insulr, ... }: {
    nixosConfigurations.my-computer = nixpkgs.lib.nixosSystem {
      modules = [
        ./configuration.nix
        insulr.nixosModules.default
        { programs.insulr.enable = true; }
      ];
    };
  };
}
```

</Platform>
<Platform name="Another">

There are no packages for other systems yet. [Build Insulr from its source](#building-from-source).

</Platform>
</Platforms>

Then start Insulr from your applications, or run `insulr`.
[First steps](/guide/first-steps) goes on from there.

## Updating

Your package manager updates Insulr with the rest of your system. If you installed it one of these ways, run the command in the same directory, or where your flake is:

| Installed with | Update with |
|---|---|
| `makepkg` | `git pull && makepkg -si` |
| the flake | `nix flake update insulr`, then rebuild your system |
| `scripts/install.sh` | `git pull && scripts/install.sh` |

Then quit Insulr with <kbd>Ctrl+Shift+Q</kbd> and start it again. Your terminals keep running meanwhile, under Insulr's background service, insulrd. That stays the old version until you pick Restart insulrd in the main menu, which leaves the terminals running too, and asks first where it can't. When the new Insulr needs the new insulrd, a banner says so and has a Restart button.

## Removing

1. Delete the workspaces that have secrets, so that none stay in your keyring. This closes what's open in them, and leaves your files alone. `insulr workspace` lists them:

   ```sh
   insulr workspace delete --everything --yes app1
   ```

2. Quit Insulr, then stop its service and what still runs in its terminals:

   ```sh
   systemctl --user stop app-dev.insulr.Insulr.slice
   systemctl --user disable --now insulrd.socket
   ```

3. Remove the package, and the repository it came from:

   | System | Commands |
   |---|---|
   | Debian, Ubuntu | `sudo apt remove insulr`<br>`sudo rm /etc/apt/sources.list.d/insulr.sources /etc/apt/keyrings/insulr.asc` |
   | Fedora | `sudo dnf remove insulr`<br>`sudo rm /etc/yum.repos.d/insulr.repo` |
   | Fedora Atomic | `sudo rpm-ostree uninstall insulr`<br>`sudo rm /etc/yum.repos.d/insulr.repo /etc/pki/rpm-gpg/RPM-GPG-KEY-insulr` |
   | openSUSE | `sudo zypper remove insulr`<br>`sudo rm /etc/zypp/repos.d/insulr.repo` |
   | Arch Linux | `sudo pacman -R insulr` |
   | Built with `scripts/install.sh` | `make uninstall PREFIX="$HOME/.local"`, in the checkout<br>`rm ~/.local/share/systemd/user/insulrd.service ~/.local/share/systemd/user/insulrd.socket` |
   | Built with `sudo make install` | `sudo make uninstall`, in the checkout, with the variables you installed with |

4. Delete Insulr's settings and data:

   ```sh
   rm -rf ~/.config/insulr ~/.local/share/insulr ~/.local/state/insulr ~/.cache/insulr
   ```

[Files and directories](/reference/files) lists everything Insulr writes.

## Optional software

Insulr uses these when they're installed:

| Software | What for |
|---|---|
| GNOME Keyring, KWallet, or another Secret Service | keeping [secrets](/guide/environment) in the desktop keyring rather than in files |
| Firefox, Chromium | [application panes](/panes/applications), or as the browser of [browser panes](/panes/browsers) |
| Ghostty, Kitty, Alacritty | the terminal of [terminal panes](/panes/terminals), in place of the built-in one |
| Neovim, Vim, Helix, Emacs, Micro, Nano, VS Code, VSCodium, Zed, GNOME Text Editor | [editor panes](/panes/editors), which need one of them |
| ssh | [connections](/panes/connections) to other machines |
| waypipe | showing the windows of another machine's programs in [application panes](/panes/applications) |
| xwayland-satellite | X11 programs in application panes |

## NixOS and home-manager

The flake is for x86_64 and aarch64, and needs Nix's `nix-command` and `flakes` features. To try Insulr without installing it:

```sh
nix run github:insulr/insulr
```

With home-manager, import `insulr.homeModules.default` in place of the NixOS module, and set the same option, `programs.insulr.enable`. Use one of the two. Nix compiles Insulr with your system's own nixpkgs, which has to have [the versions Insulr needs](#dependencies).

With Nix on another distribution, Insulr doesn't find the graphics drivers and draws without the graphics card, which is slower. home-manager's `targets.genericLinux.enable` sets the drivers up.

[`insulr host install`](/reference/insulr) from this build works only for a machine whose Nix store has the libraries it uses.

## Building from source

Build Insulr yourself on a system that has no package, or to run the main branch.

### Dependencies

Insulr needs GTK 4.18, libadwaita 1.7, VTE 0.80, and WebKitGTK 6.0, or later versions, and the stable Rust toolchain. Ubuntu 24.04's are too old.

On Arch Linux, install the packages, then choose the stable Rust toolchain:

```sh
sudo pacman -S --needed base-devel pkgconf rustup git gtk4 libadwaita vte4 \
  webkitgtk-6.0 gst-plugins-base gst-plugins-good gst-libav
rustup default stable
```

On Fedora, whose `cargo` package follows Rust's stable releases:

```sh
sudo dnf install gcc make pkgconf-pkg-config cargo git gettext gtk4-devel \
  libadwaita-devel vte291-gtk4-devel webkitgtk6.0-devel gstreamer1-plugins-base \
  gstreamer1-plugins-good gstreamer1-plugin-libav
```

On Debian and Ubuntu:

```sh
sudo apt install build-essential pkgconf rustup git gettext libgtk-4-dev \
  libadwaita-1-dev libvte-2.91-gtk4-dev libwebkitgtk-6.0-dev gstreamer1.0-plugins-base \
  gstreamer1.0-plugins-good gstreamer1.0-libav
rustup default stable
```

On openSUSE Tumbleweed, and on Leap 16 with `webkit2gtk4-devel` in place of `webkitgtk4-devel`:

```sh
sudo zypper install gcc make pkgconf rustup git gettext-tools gtk4-devel \
  libadwaita-devel vte-devel webkitgtk4-devel gstreamer-plugins-base gstreamer-plugins-good \
  gstreamer-plugins-libav
rustup default stable
```

On another distribution, install a C compiler, make, git, gettext, pkg-config, GStreamer's base, good, and libav plugins, the development packages that give pkg-config `gtk4`, `libadwaita-1`, `vte-2.91-gtk4`, and `webkitgtk-6.0`, and Rust from [rustup](https://rustup.rs).

### Installing for yourself

```sh
git clone https://github.com/insulr/insulr
cd insulr
scripts/install.sh
```

The script needs no root and changes nothing outside your home directory. It builds Insulr, puts the programs in `~/.local/bin` and the rest in `~/.local/share`, and starts insulrd's service. It prints each command as it runs it, and says what to do when `~/.local/bin` isn't on your `PATH`.

| To | Run |
|---|---|
| see the commands and run none | `scripts/install.sh --dry-run` |
| put the programs in another directory | `BINDIR=~/bin scripts/install.sh` |
| leave the service out | `scripts/install.sh --no-service` |

GNOME Shell's search finds Insulr's panes and workspaces once this file is in place, which takes root. Run this in the checkout:

```sh
sudo install -Dm644 data/dev.insulr.Insulr.search-provider.ini \
  /usr/local/share/gnome-shell/search-providers/dev.insulr.Insulr.search-provider.ini
```

### Without the service

The service needs systemd 254 or later, and the session bus, which a server may need a package for, such as `dbus-user-session` on Debian. Where it can't run, or with `--no-service`, Insulr starts insulrd itself. Terminals still keep running when you close Insulr, but they end when insulrd restarts. `insulr daemon install` adds the service later.

### For other machines

[Keeping a shell running on another machine](/panes/connections) takes `insulr` and `insulrd` there, which [`insulr host install`](/reference/insulr) copies. The ones you built run on a machine with the same processor and a C library as new as yours. For others, such as a Raspberry Pi or an older server, add their Rust targets before you run `scripts/install.sh`, which then builds programs for them too:

```sh
rustup target add x86_64-unknown-linux-musl aarch64-unknown-linux-musl
```

### Installing for everyone

`make` builds Insulr, and `make install` installs it, in `/usr/local` unless you say otherwise:

```sh
make
sudo make install
```

Insulr starts its service as it opens. To have it ready from login, each user runs `insulr daemon install` once. With a `PREFIX` other than `/usr` or `/usr/local`, set `USERUNITDIR` to a directory that systemd reads, such as `/etc/systemd/user`.

| Variable | What it sets | Default |
|---|---|---|
| `PREFIX` | where everything goes | `/usr/local` |
| `DESTDIR` | a directory to install into as if it were `/`, for a package | none |
| `BINDIR` | the programs | `$(PREFIX)/bin` |
| `DATADIR` | the desktop entry, icons, search provider, and completions | `$(PREFIX)/share` |
| `MANDIR` | the manual pages | `$(DATADIR)/man` |
| `LOCALEDIR` | the translations | `$(DATADIR)/locale` |
| `LICENSEDIR` | the licenses | `$(DATADIR)/licenses/insulr` |
| `USERUNITDIR` | insulrd's systemd units | `$(PREFIX)/lib/systemd/user` |
| `HOSTSDIR` | the programs for other machines, which `make hosts` builds | `$(PREFIX)/lib/insulr/hosts` |
| `HOST_MACHINES` | the processors `make hosts` builds for | `x86_64 aarch64` |
| `CARGOFLAGS` | options for `cargo build`, such as `--frozen` to build without the network after `cargo fetch` | `--locked` |
| `INSULR_RELEASE` | `1` in a package of a release, whose version then doesn't say it's a development build | none |

### The main branch as an Arch package

`packaging/arch/insulr-git` builds the `insulr-git` package, which takes the place of `insulr`:

```sh
cd packaging/arch/insulr-git
makepkg -si
```
