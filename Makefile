# Build and install Gitaverse on Linux and macOS.
#
#   make            build the release binaries (target/release/gitaverse, gitaverse-core) and,
#                   on macOS, the app bundle (target/release/Gitaverse.app)
#   make install    install for the current user (no sudo needed), building first if needed
#   make update     pull the latest changes, then rebuild and reinstall where `make install` put it
#   make uninstall  remove what `make install` put in place
#   make app        macOS only: build target/release/Gitaverse.app
#   make run        build and start the desktop app
#   make clean      remove target/release
#
# Linux installs the binaries into $(PREFIX)/bin (default ~/.local/bin) plus a launcher entry,
# icons and the licence files under $(PREFIX)/share. macOS installs Gitaverse.app into
# $(APP_DIR) (default ~/Applications) and links both commands into $(PREFIX)/bin so
# `gitaverse .` works in a shell. Override either, for example:
# `make install PREFIX=/usr/local APP_DIR=/Applications`. `make install` remembers the
# locations in .install.mk, so later `make update`, `make install` and `make uninstall` runs
# use them without repeating the overrides.
#
# `make install` runs cargo only when a binary is missing or older than the sources, so
# `make && sudo make install` installs what you built without running cargo as root.
#
# This file works with GNU Make 3.81, the version macOS ships.

# Locations recorded by the last `make install`. A value given on the command line wins.
INSTALL_RECORD := .install.mk
-include $(INSTALL_RECORD)

CARGO   ?= cargo
PREFIX  ?= $(HOME)/.local
APP_DIR ?= $(HOME)/Applications
# BINDIR and DATADIR follow PREFIX: a PREFIX given on the command line also replaces the
# remembered BINDIR and DATADIR, unless they are given on the command line too.
ifeq ($(origin PREFIX),command line)
  ifneq ($(origin BINDIR),command line)
    BINDIR = $(PREFIX)/bin
  endif
  ifneq ($(origin DATADIR),command line)
    DATADIR = $(PREFIX)/share
  endif
endif
BINDIR  ?= $(PREFIX)/bin
DATADIR ?= $(PREFIX)/share
# Linux: where the licence files go.
DOCDIR   = $(DATADIR)/doc/gitaverse

UNAME_S   := $(shell uname -s)
RELEASE   := target/release
BINS      := gitaverse gitaverse-core
BIN_PATHS := $(addprefix $(RELEASE)/,$(BINS))
PKG       := crates/gitaverse-desktop/packaging
LICENCES  := $(wildcard $(PKG)/licences/*)
APP       := $(RELEASE)/Gitaverse.app
# codesign writes this file last, so the bundle is complete when it exists.
APP_STAMP := $(APP)/Contents/_CodeSignature/CodeResources
VERSION   := $(shell sed -n 's/^version *= *"\(.*\)"/\1/p' Cargo.toml | head -1)
# Every file the release build reads (a name with a space, colon or dollar sign would break
# make, and there is none). When none is newer than the binaries, they are up to date.
BUILD_INPUTS := Cargo.toml Cargo.lock rust-toolchain.toml $(wildcard .cargo/config.toml) \
	$(shell find crates -type f ! -name '.*' ! -name '*[ :$$]*' 2>/dev/null)

ifeq ($(UNAME_S),Darwin)
  PLATFORM := mac
else ifeq ($(UNAME_S),Linux)
  PLATFORM := linux
else
  $(error Unsupported system $(UNAME_S): this Makefile covers Linux and macOS)
endif

# Building under sudo would run cargo as root, which usually has no Rust toolchain, and leave
# root-owned files in target/. A recipe that would build stops there instead.
not_under_sudo = if [ -n "$(SUDO_USER)" ]; then \
	echo "$(1) is missing or older than the sources, and sudo would build it as root." >&2; \
	echo "Run \`make\` as yourself first, then run the sudo command again." >&2; \
	exit 1; fi

.PHONY: all build install uninstall update app run clean syslibs not-mac record-install \
        install-linux install-mac uninstall-linux uninstall-mac

# On macOS `make` also builds the app bundle, so `sudo make install` finds it ready.
all: build $(if $(filter mac,$(PLATFORM)),app)

# ---------------------------------------------------------------------------------------------
# Build

# Always runs cargo, which rebuilds what changed. cargo leaves a binary alone when nothing it is
# built from changed, so both are touched: they are then newer than every source file.
build: $(if $(filter linux,$(PLATFORM)),syslibs)
	$(CARGO) build --release -p gitaverse-desktop --bin gitaverse -p gitaverse-cli --bin gitaverse-core
	@touch $(BIN_PATHS)
	@echo "Built $(BIN_PATHS)"

# What `make install` and `make app` use: built only when one is missing or a source file is
# newer.
$(BIN_PATHS): $(BUILD_INPUTS)
	@$(call not_under_sudo,$@)
	@$(MAKE) --no-print-directory build

# GPUI needs the xkbcommon/xcb development files. When the -dev packages are not installed,
# create the repository-local shim under target/syslibs (see README, Prerequisites).
syslibs:
	@if ! pkg-config --exists xkbcommon xkbcommon-x11 2>/dev/null && [ ! -d target/syslibs/lib ]; then \
		echo "System -dev packages not found; creating target/syslibs"; \
		$(CARGO) xtask syslibs --quiet; \
	fi

run: build
	$(RELEASE)/gitaverse

clean:
	rm -rf $(RELEASE)

# ---------------------------------------------------------------------------------------------
# Install

install: install-$(PLATFORM) record-install
uninstall: uninstall-$(PLATFORM)
	rm -f $(INSTALL_RECORD)

# The record is replaced rather than rewritten, and given back to the user under sudo, so a
# later `make install` without sudo can write it again. An earlier install in other folders is
# not removed; the note says where it is.
RECORD_CHECK := BINDIR=$(BINDIR) $(if $(filter mac,$(PLATFORM)),APP_DIR=$(APP_DIR))
record-install: install-$(PLATFORM)
	@for pair in $(RECORD_CHECK); do \
		key=$${pair%%=*}; now=$${pair#*=}; \
		old=$$(sed -n "s/^$$key *:= *//p" $(INSTALL_RECORD) 2>/dev/null); \
		if [ -n "$$old" ] && [ "$$old" != "$$now" ]; then \
			echo "Note: Gitaverse installed earlier in $$old is still there. Delete it if you no longer need it."; \
		fi; \
	done
	@rm -f $(INSTALL_RECORD)
	@printf '%s\n' '# Written by `make install`; read by `make update`. Delete to go back to the defaults.' \
		'PREFIX  := $(PREFIX)' 'BINDIR  := $(BINDIR)' 'DATADIR := $(DATADIR)' 'APP_DIR := $(APP_DIR)' \
		> $(INSTALL_RECORD)
	@if [ -n "$(SUDO_UID)" ]; then chown $(SUDO_UID):$(SUDO_GID) $(INSTALL_RECORD); fi

# ---------------------------------------------------------------------------------------------
# Update an existing install: fast-forward the checkout, then reinstall with the new Makefile
# (it may have changed in the pull). Run it again after a manual `git pull` to just reinstall.
# Under sudo (system-wide install), git runs as the invoking user so .git stays theirs, and the
# build stops with a hint when the pull changed the sources: build with `make` first.

INSTALLED := $(if $(filter mac,$(PLATFORM)),$(APP_DIR)/Gitaverse.app,$(BINDIR)/gitaverse)
GIT_AS_USER := $(if $(SUDO_USER),sudo -u $(SUDO_USER) )git

update:
	@if [ ! -e "$(INSTALLED)" ]; then \
		echo "No Gitaverse install found at $(INSTALLED)."; \
		echo "Run \`make install\` first, or pass the PREFIX/APP_DIR you installed with."; \
		exit 1; \
	fi
	@if ! $(GIT_AS_USER) rev-parse --abbrev-ref --symbolic-full-name '@{u}' >/dev/null 2>&1; then \
		echo "The current branch has no upstream to pull from; skipping the pull."; \
	else \
		old=$$($(GIT_AS_USER) rev-parse HEAD); \
		$(GIT_AS_USER) pull --ff-only || { \
			echo "Could not fast-forward. Commit, stash or rebase your local changes, then run \`make update\` again."; \
			exit 1; }; \
		new=$$($(GIT_AS_USER) rev-parse HEAD); \
		if [ "$$old" = "$$new" ]; then echo "Already up to date; reinstalling the current checkout."; \
		else echo "Updated $$(git rev-parse --short $$old)..$$(git rev-parse --short $$new):"; \
			$(GIT_AS_USER) --no-pager log --oneline --no-decorate $$old..$$new; fi; \
	fi
	@$(MAKE) --no-print-directory install

# Each binary is copied next to its destination and then renamed over it, so a running
# Gitaverse keeps working and picks up the new version on its next start.
install-linux: $(BIN_PATHS)
	@mkdir -p $(BINDIR) $(DATADIR)/applications $(DOCDIR)
	@for b in $(BINS); do \
		install -m755 $(RELEASE)/$$b $(BINDIR)/$$b.new && mv -f $(BINDIR)/$$b.new $(BINDIR)/$$b; \
	done
	@sed 's|^Exec=gitaverse|Exec=$(BINDIR)/gitaverse|' $(PKG)/gitaverse.desktop \
		> $(DATADIR)/applications/gitaverse.desktop
	@for f in $(PKG)/icons/*.png; do \
		size=$$(basename $$f .png); \
		mkdir -p $(DATADIR)/icons/hicolor/$$size/apps; \
		install -m644 $$f $(DATADIR)/icons/hicolor/$$size/apps/gitaverse.png; \
	done
	@install -m644 $(LICENCES) $(DOCDIR)/
	@-update-desktop-database $(DATADIR)/applications >/dev/null 2>&1
	@-gtk-update-icon-cache -q -t $(DATADIR)/icons/hicolor >/dev/null 2>&1
	@echo "Installed $(BINDIR)/gitaverse and $(BINDIR)/gitaverse-core, the app launcher entry, and the licences in $(DOCDIR)."
	@case ":$$PATH:" in *":$(BINDIR):"*) ;; *) echo "Note: $(BINDIR) is not on your PATH.";; esac

uninstall-linux:
	rm -f $(addprefix $(BINDIR)/,$(BINS)) $(DATADIR)/applications/gitaverse.desktop
	rm -f $(DATADIR)/icons/hicolor/*/apps/gitaverse.png
	rm -f $(addprefix $(DOCDIR)/,$(notdir $(LICENCES)))
	@rmdir $(DOCDIR) 2>/dev/null || true

# macOS app bundle, made with tools that ship with macOS (sips, iconutil, codesign), with the
# licence files in Contents/Resources/licences. The bundle is signed ad hoc so it runs on the
# machine that built it; it is not notarised. It is rebuilt only when it is older than the
# binaries, the icon, the licence files, this Makefile or Cargo.toml (the version).
app: $(if $(filter mac,$(PLATFORM)),$(APP_STAMP),not-mac)

$(APP_STAMP): $(BIN_PATHS) $(PKG)/brand/gitaverse-icon-macos-1024.png $(LICENCES) Makefile Cargo.toml
	@$(call not_under_sudo,$(APP))
	rm -rf $(APP)
	mkdir -p $(APP)/Contents/MacOS $(APP)/Contents/Resources
	cp $(BIN_PATHS) $(APP)/Contents/MacOS/
	cp -R $(PKG)/licences $(APP)/Contents/Resources/licences
	@set -e; iconset=$(RELEASE)/Gitaverse.iconset; rm -rf $$iconset; mkdir -p $$iconset; \
	src=$(PKG)/brand/gitaverse-icon-macos-1024.png; \
	for s in 16 32 128 256 512; do \
		sips -z $$s $$s $$src --out $$iconset/icon_$${s}x$${s}.png >/dev/null; \
		d=$$((s * 2)); sips -z $$d $$d $$src --out $$iconset/icon_$${s}x$${s}@2x.png >/dev/null; \
	done; \
	iconutil -c icns $$iconset -o $(APP)/Contents/Resources/Gitaverse.icns; rm -rf $$iconset
	@printf '%s\n' \
		'<?xml version="1.0" encoding="UTF-8"?>' \
		'<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">' \
		'<plist version="1.0"><dict>' \
		'  <key>CFBundleName</key><string>Gitaverse</string>' \
		'  <key>CFBundleDisplayName</key><string>Gitaverse</string>' \
		'  <key>CFBundleIdentifier</key><string>io.github.Universe_Horizons.Gitaverse</string>' \
		'  <key>CFBundleExecutable</key><string>gitaverse</string>' \
		'  <key>CFBundleIconFile</key><string>Gitaverse</string>' \
		'  <key>CFBundlePackageType</key><string>APPL</string>' \
		'  <key>CFBundleVersion</key><string>$(VERSION)</string>' \
		'  <key>CFBundleShortVersionString</key><string>$(VERSION)</string>' \
		'  <key>NSHumanReadableCopyright</key><string>Copyright (c) 2026 Jose Garcia and the Gitaverse contributors</string>' \
		'  <key>LSMinimumSystemVersion</key><string>11.0</string>' \
		'  <key>LSApplicationCategoryType</key><string>public.app-category.developer-tools</string>' \
		'  <key>NSHighResolutionCapable</key><true/>' \
		'</dict></plist>' > $(APP)/Contents/Info.plist
	codesign --force --deep --sign - $(APP)
	@echo "Built $(APP)"

install-mac: app
	@mkdir -p $(APP_DIR) $(BINDIR)
	rm -rf $(APP_DIR)/Gitaverse.app.new
	cp -R $(APP) $(APP_DIR)/Gitaverse.app.new
	rm -rf $(APP_DIR)/Gitaverse.app
	mv $(APP_DIR)/Gitaverse.app.new $(APP_DIR)/Gitaverse.app
	@for b in $(BINS); do ln -sf $(APP_DIR)/Gitaverse.app/Contents/MacOS/$$b $(BINDIR)/$$b; done
	@echo "Installed $(APP_DIR)/Gitaverse.app; linked gitaverse and gitaverse-core into $(BINDIR)."
	@case ":$$PATH:" in *":$(BINDIR):"*) ;; *) echo "Note: $(BINDIR) is not on your PATH.";; esac

not-mac:
	$(error `make app` builds a macOS bundle and must run on a Mac)

uninstall-mac:
	rm -rf $(APP_DIR)/Gitaverse.app
	rm -f $(addprefix $(BINDIR)/,$(BINS))
