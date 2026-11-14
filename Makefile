# Build and install Gitaverse on Linux and macOS.
#
#   make            build the release binaries (target/release/gitaverse, gitaverse-core)
#   make install    build, then install for the current user (no sudo needed)
#   make uninstall  remove what `make install` put in place
#   make app        macOS only: build target/release/Gitaverse.app
#   make run        build and start the desktop app
#   make clean      remove target/release
#
# Linux installs the binaries into $(PREFIX)/bin (default ~/.local/bin) plus a launcher entry
# and icons under $(PREFIX)/share. macOS installs Gitaverse.app into $(APP_DIR) (default
# ~/Applications) and links both commands into $(PREFIX)/bin so `gitaverse .` works in a shell.
# Override either, for example: `make install PREFIX=/usr/local APP_DIR=/Applications`
# (those need sudo).

CARGO   ?= cargo
PREFIX  ?= $(HOME)/.local
BINDIR  ?= $(PREFIX)/bin
DATADIR ?= $(PREFIX)/share
APP_DIR ?= $(HOME)/Applications

UNAME_S := $(shell uname -s)
RELEASE := target/release
BINS    := gitaverse gitaverse-core
PKG     := crates/gitaverse-desktop/packaging
APP     := $(RELEASE)/Gitaverse.app
VERSION := $(shell sed -n 's/^version *= *"\(.*\)"/\1/p' Cargo.toml | head -1)

ifeq ($(UNAME_S),Darwin)
  PLATFORM := mac
else ifeq ($(UNAME_S),Linux)
  PLATFORM := linux
else
  $(error Unsupported system $(UNAME_S): this Makefile covers Linux and macOS)
endif

.PHONY: all build install uninstall app run clean syslibs not-mac \
        install-linux install-mac uninstall-linux uninstall-mac

all: build

# ---------------------------------------------------------------------------------------------
# Build

build: $(if $(filter linux,$(PLATFORM)),syslibs)
	$(CARGO) build --release -p gitaverse-desktop --bin gitaverse -p gitaverse-cli --bin gitaverse-core
	@echo "Built $(addprefix $(RELEASE)/,$(BINS))"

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

install: install-$(PLATFORM)
uninstall: uninstall-$(PLATFORM)

# Each binary is copied next to its destination and then renamed over it, so a running
# Gitaverse keeps working and picks up the new version on its next start.
install-linux: build
	@mkdir -p $(BINDIR) $(DATADIR)/applications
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
	@-update-desktop-database $(DATADIR)/applications >/dev/null 2>&1
	@-gtk-update-icon-cache -q -t $(DATADIR)/icons/hicolor >/dev/null 2>&1
	@echo "Installed $(BINDIR)/gitaverse and $(BINDIR)/gitaverse-core, plus the app launcher entry."
	@case ":$$PATH:" in *":$(BINDIR):"*) ;; *) echo "Note: $(BINDIR) is not on your PATH.";; esac

uninstall-linux:
	rm -f $(addprefix $(BINDIR)/,$(BINS)) $(DATADIR)/applications/gitaverse.desktop
	rm -f $(DATADIR)/icons/hicolor/*/apps/gitaverse.png

# macOS app bundle, made with tools that ship with macOS (sips, iconutil, codesign). The
# bundle is signed ad hoc so it runs on the machine that built it; it is not notarised.
app: $(if $(filter mac,$(PLATFORM)),build,not-mac)
	rm -rf $(APP)
	mkdir -p $(APP)/Contents/MacOS $(APP)/Contents/Resources
	cp $(addprefix $(RELEASE)/,$(BINS)) $(APP)/Contents/MacOS/
	@set -e; iconset=$(RELEASE)/Gitaverse.iconset; rm -rf $$iconset; mkdir -p $$iconset; \
	src=$(PKG)/brand/gitaverse-icon-1024.png; \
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
		'  <key>CFBundleIdentifier</key><string>org.gitaverse.Gitaverse</string>' \
		'  <key>CFBundleExecutable</key><string>gitaverse</string>' \
		'  <key>CFBundleIconFile</key><string>Gitaverse</string>' \
		'  <key>CFBundlePackageType</key><string>APPL</string>' \
		'  <key>CFBundleVersion</key><string>$(VERSION)</string>' \
		'  <key>CFBundleShortVersionString</key><string>$(VERSION)</string>' \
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
