# Builds Insulr with cargo and installs it. `make` builds the binaries and
# generates insulr's manual pages, its completions and the translations.
# `make install` installs into $(DESTDIR)$(PREFIX), and needs neither cargo
# nor the network once `make` has run. scripts/install.sh installs for your
# user on top of this, with PREFIX=~/.local.

PREFIX ?= /usr/local
BINDIR ?= $(PREFIX)/bin
DATADIR ?= $(PREFIX)/share
MANDIR ?= $(DATADIR)/man
# insulr-app looks in ../share/locale from where it is, then in locale in
# the data directories (see crates/insulr-gtk/src/i18n.rs).
LOCALEDIR ?= $(DATADIR)/locale
# Where the service manager looks for user units: pkg-config's
# `systemd --variable=systemduserunitdir`, which is /usr/lib/systemd/user
# for PREFIX=/usr.
USERUNITDIR ?= $(PREFIX)/lib/systemd/user
BASHCOMPDIR ?= $(DATADIR)/bash-completion/completions
ZSHCOMPDIR ?= $(DATADIR)/zsh/site-functions
FISHCOMPDIR ?= $(DATADIR)/fish/vendor_completions.d
# Insulr's licenses, and THIRD-PARTY-NOTICES, which the about window links
# to when it's in one of the directories crates/insulr-gtk/src/notices.rs
# lists.
LICENSEDIR ?= $(DATADIR)/licenses/insulr
# Static insulr and insulrd for other machines, which insulr host install
# finds in ../lib/insulr/hosts beside the insulr it runs as.
HOSTSDIR ?= $(PREFIX)/lib/insulr/hosts
# The processors `make hosts` builds for, as uname -m names them.
HOST_MACHINES ?= x86_64 aarch64

CARGO ?= cargo
# --frozen as well builds from what `cargo fetch` fetched, with no network.
CARGOFLAGS ?= --locked
PROFILE ?= release
# INSULR_RELEASE=1 is for a package of a release: `insulr --version` leaves
# out "(development build)", and `insulr host install` fetches that
# release's programs for other machines.
CARGO_TARGET_DIR ?= target
BUILT := $(CARGO_TARGET_DIR)/$(PROFILE)
GENERATED := $(CARGO_TARGET_DIR)/generated

# A translation is a file here named after its language, as de.po is.
# English has one too, made of the texts themselves: gettext takes the first
# of a person's languages that has a file, so without it someone with English
# and then German would get German.
PODIR ?= po
LANGUAGES := $(patsubst $(PODIR)/%.po,%,$(wildcard $(PODIR)/*.po))
CATALOGS := $(LANGUAGES) $(if $(LANGUAGES),en)

INSTALL ?= install
APP_ID := dev.insulr.Insulr
BINS := $(BUILT)/insulr $(BUILT)/insulr-app $(BUILT)/insulrd $(BUILT)/insulr-keeper
LICENSES := LICENSE-MIT LICENSE-APACHE THIRD-PARTY-NOTICES

.PHONY: all build translations hosts check install uninstall \
	install-bin install-desktop install-translations install-search-provider install-units install-man install-completions install-licenses install-hosts

all: build translations
	$(BUILT)/insulr generate $(GENERATED)

build:
	$(CARGO) build $(CARGOFLAGS) --profile $(PROFILE) --workspace

$(BINS):
	$(CARGO) build $(CARGOFLAGS) --profile $(PROFILE) --workspace

# insulr and insulrd for each of HOST_MACHINES whose Rust target is
# installed, against musl, so that they run whatever a machine's C library.
# Neither has C code, so the rust-lld that comes with Rust links them.
hosts:
	@sysroot=$$(rustc --print sysroot); \
	for machine in $(HOST_MACHINES); do \
		target=$$machine-unknown-linux-musl; \
		if [ ! -d "$$sysroot/lib/rustlib/$$target" ]; then \
			echo "Not building for $$machine: its Rust target isn't installed. rustup target add $$target adds it"; \
			continue; \
		fi; \
		echo "Building insulr and insulrd for $$machine"; \
		env CARGO_TARGET_$$(echo $$target | tr a-z- A-Z_)_LINKER=rust-lld \
			$(CARGO) build $(CARGOFLAGS) --profile $(PROFILE) --target $$target -p insulr -p insulrd || exit 1; \
	done

$(GENERATED)/man/insulr.1: $(BUILT)/insulr
	$(BUILT)/insulr generate $(GENERATED)

# What gettext reads as Insulr runs, and the desktop entry and the AppStream
# file with their translations in them. msgfmt and msginit, which gettext has
# too, make them, and aren't needed while there's no translation.
translations $(GENERATED)/data/$(APP_ID).desktop:
	mkdir -p $(GENERATED)/data $(GENERATED)/po
	cp data/$(APP_ID).desktop data/$(APP_ID).metainfo.xml $(GENERATED)/data
	echo $(LANGUAGES) > $(GENERATED)/po/LINGUAS
	for language in $(LANGUAGES); do \
		mkdir -p $(GENERATED)/locale/$$language/LC_MESSAGES && \
		cp $(PODIR)/$$language.po $(GENERATED)/po && \
		msgfmt -o $(GENERATED)/locale/$$language/LC_MESSAGES/insulr.mo $(PODIR)/$$language.po || exit 1; \
	done
	if [ -n "$(LANGUAGES)" ]; then \
		mkdir -p $(GENERATED)/locale/en/LC_MESSAGES && \
		msginit --no-translator --locale=en --input=po/insulr.pot --output-file=$(GENERATED)/po/en.po && \
		msgfmt -o $(GENERATED)/locale/en/LC_MESSAGES/insulr.mo $(GENERATED)/po/en.po && \
		msgfmt --desktop --template=data/$(APP_ID).desktop -d $(GENERATED)/po -o $(GENERATED)/data/$(APP_ID).desktop && \
		msgfmt --xml --template=data/$(APP_ID).metainfo.xml -d $(GENERATED)/po -o $(GENERATED)/data/$(APP_ID).metainfo.xml; \
	fi

check:
	scripts/check-fixtures.sh
	$(CARGO) test $(CARGOFLAGS) --profile $(PROFILE) --workspace

install: install-bin install-desktop install-translations install-search-provider install-units install-man install-completions install-licenses install-hosts

install-bin: $(BINS)
	$(INSTALL) -Dm755 -t $(DESTDIR)$(BINDIR) $(BINS)

# What `make hosts` built, for each processor it built for.
install-hosts:
	for machine in $(HOST_MACHINES); do \
		built=$(CARGO_TARGET_DIR)/$$machine-unknown-linux-musl/$(PROFILE); \
		if [ -f $$built/insulr ] && [ -f $$built/insulrd ]; then \
			$(INSTALL) -Dm755 -t $(DESTDIR)$(HOSTSDIR)/$$machine $$built/insulr $$built/insulrd || exit 1; \
		fi; \
	done

install-desktop: $(GENERATED)/data/$(APP_ID).desktop
	sed 's|@BINDIR@|$(BINDIR)|g' $(GENERATED)/data/$(APP_ID).desktop \
		| $(INSTALL) -Dm644 /dev/stdin $(DESTDIR)$(DATADIR)/applications/$(APP_ID).desktop
	$(INSTALL) -Dm644 $(GENERATED)/data/$(APP_ID).metainfo.xml $(DESTDIR)$(DATADIR)/metainfo/$(APP_ID).metainfo.xml
	$(INSTALL) -Dm644 data/icons/hicolor/scalable/apps/$(APP_ID).svg \
		$(DESTDIR)$(DATADIR)/icons/hicolor/scalable/apps/$(APP_ID).svg
	$(INSTALL) -Dm644 data/icons/hicolor/symbolic/apps/$(APP_ID)-symbolic.svg \
		$(DESTDIR)$(DATADIR)/icons/hicolor/symbolic/apps/$(APP_ID)-symbolic.svg
	if [ -z "$(DESTDIR)" ]; then gtk-update-icon-cache -q -t $(DATADIR)/icons/hicolor || true; fi

install-translations: $(GENERATED)/data/$(APP_ID).desktop
	for language in $(CATALOGS); do \
		$(INSTALL) -Dm644 $(GENERATED)/locale/$$language/LC_MESSAGES/insulr.mo \
			$(DESTDIR)$(LOCALEDIR)/$$language/LC_MESSAGES/insulr.mo || exit 1; \
	done

install-search-provider:
	$(INSTALL) -Dm644 data/$(APP_ID).search-provider.ini \
		$(DESTDIR)$(DATADIR)/gnome-shell/search-providers/$(APP_ID).search-provider.ini

install-units:
	sed 's|@BINDIR@|$(BINDIR)|g' data/insulrd.service.in \
		| $(INSTALL) -Dm644 /dev/stdin $(DESTDIR)$(USERUNITDIR)/insulrd.service
	$(INSTALL) -Dm644 data/insulrd.socket $(DESTDIR)$(USERUNITDIR)/insulrd.socket

install-man: $(GENERATED)/man/insulr.1
	$(INSTALL) -Dm644 -t $(DESTDIR)$(MANDIR)/man1 $(GENERATED)/man/*.1 data/man/insulrd.1

install-completions: $(GENERATED)/man/insulr.1
	$(INSTALL) -Dm644 $(GENERATED)/completions/insulr.bash $(DESTDIR)$(BASHCOMPDIR)/insulr
	$(INSTALL) -Dm644 -t $(DESTDIR)$(ZSHCOMPDIR) $(GENERATED)/completions/_insulr
	$(INSTALL) -Dm644 -t $(DESTDIR)$(FISHCOMPDIR) $(GENERATED)/completions/insulr.fish

install-licenses:
	$(INSTALL) -Dm644 -t $(DESTDIR)$(LICENSEDIR) $(LICENSES)

uninstall:
	rm -f $(addprefix $(DESTDIR)$(BINDIR)/,insulr insulr-app insulrd insulr-keeper)
	rm -f $(DESTDIR)$(DATADIR)/applications/$(APP_ID).desktop $(DESTDIR)$(DATADIR)/metainfo/$(APP_ID).metainfo.xml
	rm -f $(DESTDIR)$(LOCALEDIR)/*/LC_MESSAGES/insulr.mo
	rm -f $(DESTDIR)$(DATADIR)/icons/hicolor/scalable/apps/$(APP_ID).svg
	rm -f $(DESTDIR)$(DATADIR)/icons/hicolor/symbolic/apps/$(APP_ID)-symbolic.svg
	rm -f $(DESTDIR)$(DATADIR)/gnome-shell/search-providers/$(APP_ID).search-provider.ini
	rm -f $(DESTDIR)$(USERUNITDIR)/insulrd.service $(DESTDIR)$(USERUNITDIR)/insulrd.socket
	rm -f $(DESTDIR)$(MANDIR)/man1/insulr.1 $(DESTDIR)$(MANDIR)/man1/insulrd.1
	rm -f $(DESTDIR)$(MANDIR)/man1/insulr-*.1
	rm -f $(DESTDIR)$(BASHCOMPDIR)/insulr
	rm -f $(DESTDIR)$(ZSHCOMPDIR)/_insulr
	rm -f $(DESTDIR)$(FISHCOMPDIR)/insulr.fish
	rm -f $(addprefix $(DESTDIR)$(LICENSEDIR)/,$(LICENSES))
	rmdir $(DESTDIR)$(LICENSEDIR) 2>/dev/null || true
	for machine in $(HOST_MACHINES); do \
		rm -f $(DESTDIR)$(HOSTSDIR)/$$machine/insulr $(DESTDIR)$(HOSTSDIR)/$$machine/insulrd; \
		rmdir $(DESTDIR)$(HOSTSDIR)/$$machine 2>/dev/null || true; \
	done
	rmdir $(DESTDIR)$(HOSTSDIR) $(DESTDIR)$(PREFIX)/lib/insulr 2>/dev/null || true
