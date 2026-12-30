# Builds a release of Insulr on Fedora and openSUSE, from the tarballs that
# scripts/source-package.sh makes. That writes the version and the changelog
# here, too.

# lld, which Rust links with, can't read what GCC writes for its LTO. The
# onig crate builds Oniguruma from C.
%global _lto_cflags %{nil}
# The debug symbols go in packages of their own, but the programs keep their
# symbol table, by which the reports Insulr writes when it crashes name its
# functions. Fedora's find-debuginfo keeps it with -g, and openSUSE's with
# STRIP_KEEP_SYMTAB.
%global _find_debuginfo_opts -g

%global insulr_make CARGO_TARGET_DIR=target CARGOFLAGS=--frozen INSULR_RELEASE=1
# Fedora sets CFLAGS and RUSTFLAGS, and openSUSE neither. Lines are enough
# for a backtrace, and with types and variables as well the app's crate takes
# rustc more than 6 GB.
%global insulr_env %{expand:
export CARGO_HOME="$PWD/.cargo" CARGO_BUILD_JOBS=%{_smp_build_ncpus}
export CFLAGS="${CFLAGS:-%{optflags}}"
export RUSTFLAGS="$RUSTFLAGS -Cstrip=none -Cdebuginfo=line-tables-only"
}

Name:           insulr
Version:        0.1.0
Release:        1%{?dist}
Summary:        Terminals, browsers, and apps, side by side
# Insulr's own, then those of the crates and files built in, which
# THIRD-PARTY-NOTICES lists.
License:        (MIT OR Apache-2.0) AND Apache-2.0 AND Apache-2.0 WITH LLVM-exception AND BSD-2-Clause AND BSD-3-Clause AND ISC AND MIT AND MPL-2.0 AND Unicode-3.0 AND Unicode-DFS-2016
URL:            https://github.com/insulr/insulr
Source0:        insulr_%{version}.orig.tar.xz
Source1:        insulr_%{version}.orig-vendor.tar.xz
ExclusiveArch:  x86_64 aarch64

BuildRequires:  cargo >= 1.95
BuildRequires:  gcc
# Makes the translations.
%if 0%{?suse_version}
BuildRequires:  gettext-tools
%else
BuildRequires:  gettext
%endif
BuildRequires:  make
BuildRequires:  systemd-rpm-macros
BuildRequires:  pkgconfig(gtk4) >= 4.18
BuildRequires:  pkgconfig(libadwaita-1) >= 1.7
BuildRequires:  pkgconfig(vte-2.91-gtk4) >= 0.80
BuildRequires:  pkgconfig(webkitgtk-6.0)

Requires:       hicolor-icon-theme
Requires:       systemd >= 254
# WebKitGTK plays video and audio with these.
%if 0%{?suse_version}
Recommends:     gstreamer-plugins-base
Recommends:     gstreamer-plugins-good
Recommends:     gstreamer-plugins-libav
%if 0%{?suse_version} < 1699
# Draws the tray's icon. Tumbleweed's gdk-pixbuf can without it.
Recommends:     gdk-pixbuf-loader-rsvg
%endif
Suggests:       MozillaFirefox
%else
Recommends:     gstreamer1-plugins-base
Recommends:     gstreamer1-plugins-good
Recommends:     gstreamer1-plugin-libav
Suggests:       firefox
%endif
Recommends:     openssh-clients
Suggests:       alacritty
Suggests:       chromium
Suggests:       ghostty
Suggests:       gnome-keyring
Suggests:       kitty
Suggests:       neovim
Suggests:       waypipe

%description
Insulr shows terminals, browsers, editors, and other apps as panes in one
window, arranged as you like. Workspaces keep each project's tabs, directory,
and secrets together.

Terminals keep running when Insulr closes or crashes, and come back in the
tabs and splits they were in. The insulr command opens panes, reads and types
into terminals, and prints events as JSON.

%prep
%autosetup -a 1
install -Dm644 vendor/config.toml .cargo/config.toml

%build
%{insulr_env}
make %{insulr_make}

%install
export STRIP_KEEP_SYMTAB=%{_bindir}/
make install %{insulr_make} DESTDIR=%{buildroot} PREFIX=%{_prefix} \
  LICENSEDIR=%{_defaultlicensedir}/%{name}
# Lists the translations for %%files, each with its language. There may be
# none, and as rpm takes no empty list, the AppStream file is in it too.
%find_lang %{name} || true
echo '%{_datadir}/metainfo/dev.insulr.Insulr.metainfo.xml' >> %{name}.lang

%check
%{insulr_env}
make check %{insulr_make}

%if 0%{?suse_version}
%pre
%systemd_user_pre insulrd.service insulrd.socket
%endif

%post
%systemd_user_post insulrd.service insulrd.socket

%preun
%systemd_user_preun insulrd.service insulrd.socket

%postun
%systemd_user_postun insulrd.service insulrd.socket

%files -f %{name}.lang
%license %{_defaultlicensedir}/%{name}
%{_bindir}/insulr
%{_bindir}/insulr-app
%{_bindir}/insulr-keeper
%{_bindir}/insulrd
%{_userunitdir}/insulrd.service
%{_userunitdir}/insulrd.socket
%{_datadir}/applications/dev.insulr.Insulr.desktop
%{_datadir}/icons/hicolor/scalable/apps/dev.insulr.Insulr.svg
%{_datadir}/icons/hicolor/symbolic/apps/dev.insulr.Insulr-symbolic.svg
%dir %{_datadir}/gnome-shell
%dir %{_datadir}/gnome-shell/search-providers
%{_datadir}/gnome-shell/search-providers/dev.insulr.Insulr.search-provider.ini
%{_mandir}/man1/insulr*.1*
%{_datadir}/bash-completion/completions/insulr
%dir %{_datadir}/zsh
%dir %{_datadir}/zsh/site-functions
%{_datadir}/zsh/site-functions/_insulr
%dir %{_datadir}/fish
%dir %{_datadir}/fish/vendor_completions.d
%{_datadir}/fish/vendor_completions.d/insulr.fish

%changelog
