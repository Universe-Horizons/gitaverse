# Installing

How to build and install Gitaverse from source on macOS and Linux, in more detail than the README: what `make install` puts where, the locations it remembers, installs for every user, building without root, what the app needs to run, and what to do when something fails. The steps themselves are in the README: [Install on macOS](../../README.md#install-on-macos) and [Install on Linux](../../README.md#install-on-linux).

There are no prebuilt binaries or published packages yet. Windows is not built or tested at the moment.

## What you need

On macOS:

- macOS 11 or later, the minimum the app bundle declares. Gitaverse is built and used on Apple silicon.
- Apple's command-line tools (`xcode-select --install`), which bring git, make and clang. The full Xcode app is not needed: GPUI compiles its Metal shaders at run time.
- Rust through [rustup](https://rustup.rs/). `rust-toolchain.toml` pins 1.99.1 with clippy and rustfmt, and rustup installs it on the first build.
- At run time, git 2.39 or newer. Graphics go through Metal, which is part of macOS.

On Linux:

- An X11 or Wayland desktop.
- A C compiler (gcc or clang), make, pkg-config and git.
- The development files of libxkbcommon, libxkbcommon-x11, libwayland, fontconfig, freetype and libxcb, or the [shim for building without root](#building-without-root).
- Rust through [rustup](https://rustup.rs/), as on macOS.
- At run time, git 2.39 or newer (Debian 12 and Ubuntu 24.04 have it, Ubuntu 22.04's git is too old) and a Vulkan driver (`mesa-vulkan-drivers` gives a software fallback).

The package names for Debian, Ubuntu, Fedora and Arch are in the README's [Linux prerequisites](../../README.md#prerequisites-1). A clean release build peaked at about 1.4 GB of memory and took about 12 minutes on an 8-core Linux machine.

## The make targets

Run them from the root of your clone.

| Command | What it does |
|---|---|
| `make` | Builds `target/release/gitaverse` (the desktop app) and `target/release/gitaverse-core` (the command line), and on macOS the app bundle `target/release/Gitaverse.app` |
| `make install` | Installs for the current user, without sudo. It builds first only when a binary is missing or older than the sources |
| `make update` | Pulls the latest changes (fast-forward only), then rebuilds and reinstalls where `make install` put it |
| `make uninstall` | Removes what `make install` put in place |
| `make run` | Builds and starts the desktop app from the checkout |
| `make app` | macOS only: builds `target/release/Gitaverse.app` without installing it |
| `make clean` | Removes `target/release` |

`make` always runs cargo, which rebuilds only what changed. `make install` and `make app` run it only when a binary is missing or a file under `crates/` (or `Cargo.toml`, `Cargo.lock`, `rust-toolchain.toml`, `.cargo/config.toml`) is newer than the binaries. So after `make`, an install does not build again, and `sudo make install` never runs cargo as root.

## Where `make install` puts things

### macOS

| What | Where |
|---|---|
| The app | `~/Applications/Gitaverse.app` (`APP_DIR`) |
| `gitaverse` and `gitaverse-core` | Links in `~/.local/bin` (`BINDIR`) to the binaries inside the app |
| The licence files | Inside the app, in `Gitaverse.app/Contents/Resources/licences` ([third-party-licences.md](third-party-licences.md)) |

The bundle is made with tools that come with macOS (`sips`, `iconutil`, `codesign`). Its identifier is `io.github.Universe_Horizons.Gitaverse`. It is signed ad hoc, so it runs on the Mac that built it, and it is not notarised. A new install replaces the whole bundle; quit and reopen Gitaverse to start the new version.

### Linux

| What | Where |
|---|---|
| `gitaverse` and `gitaverse-core` | `~/.local/bin` (`BINDIR`) |
| The launcher entry | `~/.local/share/applications/gitaverse.desktop` (`DATADIR`), with `Exec=` set to the installed binary's full path |
| The icons, 16 to 512 px | `~/.local/share/icons/hicolor/<size>/apps/gitaverse.png` |
| The licence files | `~/.local/share/doc/gitaverse` (`DATADIR/doc/gitaverse`; [third-party-licences.md](third-party-licences.md)) |

`update-desktop-database` and `gtk-update-icon-cache` run afterwards when they are installed. Each binary is copied next to its destination and then renamed over it, so a running Gitaverse keeps working and uses the new version from its next start.

### The locations it remembers

| Variable | Default | What it sets |
|---|---|---|
| `PREFIX` | `~/.local` | The base of `BINDIR` and `DATADIR` |
| `BINDIR` | `$(PREFIX)/bin` | Where the two commands go |
| `DATADIR` | `$(PREFIX)/share` | Linux: where the launcher entry, the icons and the licence files go |
| `APP_DIR` | `~/Applications` | macOS: where `Gitaverse.app` goes |
| `CARGO` | `cargo` | The cargo command the build runs (not remembered) |

`make install` writes the locations it used to `.install.mk` in the clone (git ignores it), and `make update`, `make install` and `make uninstall` read it, so later runs need no options. `make uninstall` deletes it again. Under sudo the file is given back to you, so a later `make install` without sudo can rewrite it.

A value on the command line wins over the remembered one. `BINDIR` and `DATADIR` follow `PREFIX`: `make install PREFIX=/usr/local` puts the commands in `/usr/local/bin` and the rest under `/usr/local/share`, whatever was remembered, unless you also name `BINDIR` or `DATADIR`.

Installing somewhere else does not remove the earlier install; `make install` ends with a note naming the earlier install's folder. To move an install, run `make uninstall` first, then `make install` with the new locations. Otherwise the old commands may come first on your PATH (`~/.local/bin` usually comes before `/usr/local/bin`).

## Installing for every user

### macOS

Install the app into `/Applications`, which an administrator account can write without sudo:

```sh
make install APP_DIR=/Applications
```

The commands are still linked into `~/.local/bin`, so no step needs sudo. If you do install with sudo (to link the commands into `/usr/local/bin`, for example), run `make` as yourself first: `make` builds the app bundle too, and `sudo make install` only copies it. The installed app then belongs to root, so later updates need `sudo make install` as well.

### Linux

Installing into `/usr/local` needs root. Build as yourself, then install as root:

```sh
make
sudo make install PREFIX=/usr/local
```

`sudo make install` does not run cargo: it installs the binaries `make` built. That matters because root usually has no Rust toolchain (sudo resets `PATH` or `HOME` on most distributions), and a build as root would leave files in `target/` that you cannot change. If the binaries are missing or older than the sources, it stops and asks you to run `make` first.

That puts the commands in `/usr/local/bin`, and the launcher entry, the icons and the licence files under `/usr/local/share`. To update:

```sh
git pull --ff-only
make
sudo make install
```

`sudo make update` pulls as you, but when the pull changed the sources it stops before building, with the same hint: run `make`, then `sudo make install`. `sudo make uninstall` removes the install.

## Building without root

GPUI links `libxkbcommon` and `libxkbcommon-x11` by name, and some builds also ask pkg-config for the Wayland libraries. The runtime libraries come with every Linux desktop, but the unversioned link names and the pkg-config files come only with the `-dev` packages.

When pkg-config cannot find `xkbcommon` or `xkbcommon-x11`, `make` runs `cargo xtask syslibs`, which creates a shim under `target/syslibs`: links to the installed runtime libraries and small pkg-config files. `.cargo/config.toml` points the linker and pkg-config at it for every cargo command, and it does nothing where the `-dev` packages are installed. `make` creates it again after `cargo clean`. You can also run it yourself:

```sh
cargo xtask syslibs
```

You still need a C compiler, git, the runtime libraries themselves and a Vulkan driver. The details are in [rust-coding-standards.md §15.8](rust-coding-standards.md#158-build-environment).

## What the app needs to run

- **git 2.39 or newer.** Every git operation runs through it. `gitaverse-core doctor` prints the git it found and what that git supports.
- **On Linux,** the libraries the binary links (libxcb, libxkbcommon, libxkbcommon-x11, libgcc_s and glibc) and the ones it loads at run time (Vulkan, Wayland, fontconfig and freetype). On Debian and Ubuntu those are `libxcb1`, `libxkbcommon0`, `libxkbcommon-x11-0`, `libvulkan1`, `libwayland-client0`, `libfontconfig1` and `libfreetype6`, plus a Vulkan driver.
- **Pen pressure (optional).** On macOS it comes from the tablet's driver. On Linux it needs an X11 session, where the app reads the tablet through XInput2. On Wayland it is simulated from the pointer's speed. See [imagination.md](imagination.md#pen-pressure).
- **Analyse with Claude (optional).** The Claude Code CLI on this computer, logged in, or an Anthropic API key. See [desktop-ui.md](desktop-ui.md#analyse-with-claude).

## Settings and data

| What | Where |
|---|---|
| Settings, recent repositories, the open tabs and the window | `~/Library/Application Support/gitaverse` on macOS, `$XDG_CONFIG_HOME/gitaverse` or `~/.config/gitaverse` on Linux |
| Drawings | In each repository or folder, under `.imagination/` |

`make uninstall` leaves both alone. Delete the settings folder to start over. Start the app with `GITAVERSE_NO_RESTORE=1` to open a new tab instead of the last session, without saving anything.

## Running from the checkout

You can run Gitaverse without installing it:

```sh
make run                                                       # release build, then the app
cargo run --release -p gitaverse-desktop --bin gitaverse -- .   # the same, opening the current folder
cargo desktop ~/code/my-project                                # debug build: quicker to build, much slower graph and diffs
```

## Packages

None are published yet. The repository can build Linux packages (deb, AppImage, pacman, rpm and a Flatpak manifest), described in [packaging.md](packaging.md). They are not signed, and a binary needs at least the glibc of the machine that built it, so building from source is the reliable way for now. On macOS there is only the app bundle `make install` builds.

## Troubleshooting

- **`Note: ... is not on your PATH.`** at the end of `make install`. Add the folder to your PATH, for example `echo 'export PATH="$HOME/.local/bin:$PATH"' >> ~/.zshrc` (macOS) or `>> ~/.bashrc` (bash), then open a new terminal.
- **`No Gitaverse install found at ...`** from `make update`. It updates an existing install only. Run `make install` first, or pass the `PREFIX` or `APP_DIR` you installed with.
- **`Could not fast-forward.`** from `make update`. Your clone has local changes or commits. Commit, stash or rebase them, then run `make update` again.
- **`The current branch has no upstream to pull from; skipping the pull.`** `make update` reinstalls the current checkout without pulling. Switch to `main` (`git switch main`) to follow the project.
- **The first `make` says that toolchain 1.99.1 is not installed.** Your rustup does not install toolchains by itself. Run `rustup toolchain install 1.99.1` in the clone, then build again.
- **The build cannot find `xkbcommon`, `xkbcommon-x11` or `wayland-client`** (Linux). Install the `-dev` packages from the README, or run `cargo xtask syslibs` ([Building without root](#building-without-root)).
- **rustc crashes with a stack overflow** while building the release binary. Rust 1.99.1 needs a larger compiler stack for this build, and `.cargo/config.toml` sets `RUST_MIN_STACK` to 32 MiB. A `RUST_MIN_STACK` in your environment wins over it, so unset it.
- **The build runs out of memory.** Build with fewer parallel jobs: `CARGO_BUILD_JOBS=2 make install`.
- **`... is missing or older than the sources, and sudo would build it as root.`** from a sudo command. Run `make` as yourself, then the sudo command again ([Installing for every user](#installing-for-every-user)).
- **`Note: Gitaverse installed earlier in ... is still there.`** at the end of `make install`. You installed into another folder before. Delete the old copy there if you no longer need it, or run `make uninstall` before you change locations next time ([The locations it remembers](#the-locations-it-remembers)).
- **macOS asks again for access to a folder, or the Dock shows a second Gitaverse icon, after an update.** Builds since December 2026 have the identifier `io.github.Universe_Horizons.Gitaverse` instead of `org.gitaverse.Gitaverse`, and macOS keeps permissions and Dock items per identifier. Allow the access again, and keep the new icon in the Dock instead of the old one. Your settings, tabs and the API key in the keychain do not depend on the identifier.
- **The app does not start on Linux.** Check that a Vulkan driver is installed: `vulkaninfo --summary` (in the `vulkan-tools` package) lists them. `mesa-vulkan-drivers` gives a software fallback.
- **Repositories do not open, or git is reported missing.** Gitaverse does not use a git older than 2.39. `gitaverse-core doctor` shows the git it found.
- **macOS blocks the app after you copy it to another Mac.** It is signed ad hoc for the Mac that built it and is not notarised. Build it on each Mac.
- **The build stalls on macOS.** Builds in a folder that iCloud Drive syncs (Desktop or Documents, when iCloud syncs them) can stall. Clone into another folder, such as `~/code`.
- **Pen pressure does nothing.** On Linux, log in to an X11 session. Then follow [Check your Wacom](imagination.md#check-your-wacom).
- **You do not want the last session's tabs.** Start with `GITAVERSE_NO_RESTORE=1 gitaverse`.
