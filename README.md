<div align="center">

<img src=".github/assets/gitaverse-icon-288.png" width="144" height="144" alt="The Gitaverse logo">

# Gitaverse

**A desktop Git client that shows your repository's history as a universe.**

[![Platforms: macOS and Linux](https://img.shields.io/badge/platforms-macOS%20%7C%20Linux-7c5cff)](#install-on-macos) [![Rust 1.99.1](https://img.shields.io/badge/rust-1.99.1-b7410e?logo=rust&logoColor=white)](rust-toolchain.toml) [![Status: pre-alpha](https://img.shields.io/badge/status-pre--alpha-e5534b)](#what-works-today) [![License: MIT OR Apache-2.0](https://img.shields.io/badge/license-MIT%20OR%20Apache--2.0-2ea44f)](#licence)

[Install on macOS](#install-on-macos) · [Install on Linux](#install-on-linux) · [Usage](#usage) · [Documentation](#documentation) · [Contributing](#contributing)

</div>

<br>

![Gitaverse with its own repository open: worktrees and branches on the left, one row per commit with its summary and the lines of the branches beside it, the picked commit's diff below, and its changed files grouped by crate on the right](.github/assets/screenshot-universe.png)

Gitaverse draws your history as a universe: time runs from top to bottom, every commit has a row with its summary, and beside it the branches are lines on which each commit is a star sized by how much it changed. Around the graph you stage, commit, branch, merge, rebase, stash, pull and push. Every git operation runs through the git you already have installed.

It is written in Rust: a headless core that drives the git command line, and a desktop app built on [GPUI](https://github.com/zed-industries/zed/tree/main/crates/gpui), the UI framework of the Zed editor. It also has Imagination, a sketchbook that keeps your drawings next to your code.

> [!NOTE]
> Gitaverse is **pre-alpha**. It opens real repositories and handles everyday work, but there are no releases or prebuilt binaries yet. You build it from source with one command once the build tools and Rust are installed. Expect rough edges.

## Why

Gitaverse aims to offer a complete visual Git workflow, free for everyone, with nothing behind a subscription: private and enterprise repositories, multiple profiles, integrations and advanced tooling included. It runs on macOS and Linux today. Windows is not built or tested at the moment.

## What works today

Keys are written as on Linux. On a Mac, use ⌘ where this page says Ctrl.

- **The Universe graph.** Every commit has a row, the newest on top, with its time, author, summary and changes. Beside the rows, branches are coloured lines and commits are stars sized by the lines or files they changed. Merged branches fold into their merge commit, and long histories load in seconds. Search, zoom, Focus HEAD, **Ctrl+G** to jump to any branch, and **J**, **K**, **H**, **L** to move around.
- **Everyday git on real repositories.** Stage and unstage files, hunks or single lines. Commit, amend, and commit and push. Check out, create and delete branches. Merge, rebase, cherry-pick, revert and reset. Stash, pop and drop. Fetch, pull and push, including force push with lease.
- **Worktrees.** Work on two branches at once, each in a folder of its own. The left panel lists them with the number of changed files in each; create, open, lock and remove them there. Before a folder is removed, the question names everything that would be lost.
- **Undo.** **Ctrl+Z** undoes most operations, including fetch, pull, merge, rebase and cherry-pick, and keeps your uncommitted work as it was. Pushes cannot be undone.
- **Changed files as a tree.** A commit's files, and your own changes, grouped by crate or package and folder, with line counts, a filter and a bar that shows where the lines changed: by layer, code and tests, or crate.
- **Diffs.** Unified or split, with word-level highlights. Stage, unstage or discard a hunk, or stage single lines.
- **Live updates.** Edits, commits and branch changes made outside Gitaverse show up on their own.
- **Folders without git.** Any folder opens in a tab, and **Initialize git** turns it into a repository, with a `.gitignore`, a README, a licence and a first commit if you want them. When the folder holds git repositories, its home lists them with their branch, changes and last commit, and opens one or several at once.
- **Your identity.** A profile editor for the name, email, SSH key and signing key your commits use.
- **Room for what you need.** Hide the left panel, the right panel or the bottom pane with a button or a key (**Ctrl+J**, **Ctrl+K**, **Ctrl+L**), and drag their edges to resize them. A double-click on an edge brings back the automatic size.
- **Back where you left off.** Your tabs, selected commits, unsent commit messages, window and panel sizes come back after a restart or an update.
- **Analyse with Claude (optional).** Explains a commit or your changes: what they affect, what they add and remove, and a guided review tour. It uses your Claude Code login or an Anthropic API key. Nothing leaves your machine until you press **Analyse**, and the first time it shows exactly what will be sent.
- **Architecture.** A second view of a repository or folder, from **Architecture** in the toolbar or **Ctrl+Shift+A**. It reads your manifests, Dockerfiles, compose files, workflows and schemas and draws what they prove: an overview of the services, diagrams of the system, containers, components, data and CI/CD, and for every part the file and lines that show it. Parts are coloured by kind, light up their neighbours under the pointer and have dots running along their links (off with a switch, and off when your system asks for reduced motion). Reading it sends nothing anywhere (only **Find flows with Claude**, after you confirm, does: see Privacy) and nothing is written until you press **Save**, which writes `.gitaverse/architecture.json`, or **Export**, which writes six Mermaid diagrams in colour into your README or `docs/architecture.md`. Values of environment variables are never read ([desktop-ui.md](docs/documentation/desktop-ui.md#architecture)).
- **Keyboard and accessibility.** A command palette (**Ctrl+P**), a sheet of every shortcut (**Ctrl+/**), dark, light and high-contrast themes, and support for screen readers ([accessibility.md](docs/documentation/accessibility.md)).

A few features work only in the built-in demo repository so far: clone, interactive rebase, rewording or dropping a commit, creating tags, pull requests and hosting accounts, restoring a file from a commit, file history, the submodule panel, and the three-pane merge tool (resolve conflicts in your editor, then stage them). The headless core already has them all; the app tells you when one is not connected yet. The full list is in [desktop-ui.md](docs/documentation/desktop-ui.md#not-connected-yet).

### Imagination

Every repository, and any folder, gets a sketchbook. Draw with a pen or a mouse: pencil, ink pen, marker, airbrush, eraser and paint bucket, with layers, pages, a symmetry ruler, pan, zoom and rotation, and **Export PNG**. Drawings are saved in a `.imagination/` folder at the root of the repository and committed with your code, in a format that reads well in a diff. Git keeps their history: press **H** to compare two versions of a drawing or bring an older one back. The architecture view keeps what you save in a `.gitaverse/` folder at the root in the same way, written only when you press **Save**, so a team can review it in a pull request.

Pen pressure and tilt come from your tablet on macOS, and on Linux in an X11 session. On Wayland, pressure is simulated from the pointer's speed. **Fit to my hand**, in the **Pen** popover, sets the pressure curve from the way you press.

AI agents can draw too: [`gitaverse-imagination-mcp`](crates/gitaverse-imagination-mcp/README.md) is an MCP server that lets Claude Code, or another MCP client, draw with Imagination's brushes. The sketch below was drawn through it.

![Imagination's editor with a sketch of a ringed planet and a small branch graph, the tool rail on the left and the brush settings on the right](.github/assets/screenshot-imagination.png)

Open it with **Imagination** in the toolbar or **Ctrl+Shift+D**. The guide is [imagination.md](docs/documentation/imagination.md).

## Install on macOS

There are no prebuilt binaries yet. These steps build Gitaverse from source and install it for your user, without sudo. The app declares macOS 11 as its minimum, and it is built and used on Apple silicon Macs.

### Prerequisites

1. **Install Apple's command-line tools** (git, make and a C compiler). Skip this step if they are already installed.

   ```sh
   xcode-select --install
   ```

   The full Xcode app is not needed.

2. **Install Rust** with [rustup](https://rustup.rs/), then open a new terminal so that `cargo` is on your PATH.

   ```sh
   curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh
   ```

   You do not need to choose a Rust version: [`rust-toolchain.toml`](rust-toolchain.toml) pins 1.99.1, and rustup installs it on the first build.

### Build and install

3. **Get the code.** Clone it into a folder that iCloud Drive does not sync, such as `~/code`, because builds in synced folders can stall.

   ```sh
   mkdir -p ~/code && cd ~/code
   git clone https://github.com/Universe-Horizons/gitaverse.git
   cd gitaverse
   ```

4. **Build and install.**

   ```sh
   make install
   ```

   The first build downloads the toolchain and the crates and takes a while; a clean build took about 12 minutes on an 8-core Linux machine. Later builds are faster. When it is done you have:

   - the app, in `~/Applications/Gitaverse.app`;
   - the `gitaverse` and `gitaverse-core` commands, linked into `~/.local/bin`.

5. **Put `~/.local/bin` on your PATH** if `make install` ended with a note that it is not. zsh is the default shell on macOS:

   ```sh
   echo 'export PATH="$HOME/.local/bin:$PATH"' >> ~/.zshrc
   ```

   Then open a new terminal.

6. **Open Gitaverse** from the Applications folder in your home folder, with Spotlight, or from a terminal:

   ```sh
   gitaverse                    # the start screen
   gitaverse ~/code/my-project  # open a repository straight away
   ```

The app is signed ad hoc for the Mac that built it and is not notarised. Build it on each Mac where you use it rather than copying it to another one.

### Update and uninstall

From the folder you cloned into, `make update` pulls the latest changes, rebuilds, and reinstalls to the same place. Quit and reopen Gitaverse to start the new version.

```sh
cd ~/code/gitaverse
make update
```

`make uninstall` removes the app and the two commands. Your settings stay in `~/Library/Application Support/gitaverse`; delete that folder to remove them too. Drawings stay in your repositories.

### For every user

Install the app into `/Applications` instead. An administrator account can write there without sudo, and the commands are still linked into `~/.local/bin`.

```sh
make install APP_DIR=/Applications
```

`make install` remembers where it installed, so `make update` and `make uninstall` need no options later. To move an install you already have, run `make uninstall` first, so that the old copy goes. The details are in [installing.md](docs/documentation/installing.md).

## Install on Linux

There are no prebuilt packages yet. These steps build Gitaverse from source and install it for your user, without sudo. It runs on X11 and Wayland desktops, and needs git 2.39 or newer at run time: Debian 12 and Ubuntu 24.04 have it, Ubuntu 22.04's git is too old.

### Prerequisites

1. **Install the build tools and libraries.** On Debian or Ubuntu:

   ```sh
   sudo apt install build-essential pkg-config git curl \
     libxkbcommon-dev libxkbcommon-x11-dev libwayland-dev libfontconfig-dev libfreetype-dev libxcb1-dev
   ```

   The app draws with Vulkan. Your graphics driver usually provides it; `mesa-vulkan-drivers` adds a software fallback:

   ```sh
   sudo apt install libvulkan1 mesa-vulkan-drivers
   ```

   <details>
   <summary><b>Fedora and Arch Linux</b> (not tested yet)</summary>

   These are the same libraries under each distribution's own package names. They have not been tested yet; please open an issue if one is wrong.

   Fedora:

   ```sh
   sudo dnf install gcc make pkgconf-pkg-config git curl \
     libxkbcommon-devel libxkbcommon-x11-devel wayland-devel fontconfig-devel freetype-devel libxcb-devel \
     vulkan-loader mesa-vulkan-drivers
   ```

   Arch Linux, plus the Vulkan driver for your GPU (`vulkan-intel`, `vulkan-radeon` or `nvidia-utils`, or `vulkan-swrast` as a software fallback):

   ```sh
   sudo pacman -S --needed base-devel git curl \
     libxkbcommon libxkbcommon-x11 wayland fontconfig freetype2 libxcb vulkan-icd-loader
   ```

   </details>

   **No root?** You can leave out the `-dev` packages. When they are missing, `make` runs `cargo xtask syslibs`, which links the libraries your desktop already has into `target/syslibs` for the build. You still need a C compiler, git and a Vulkan driver.

2. **Install Rust** with [rustup](https://rustup.rs/), then open a new terminal so that `cargo` is on your PATH.

   ```sh
   curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh
   ```

   [`rust-toolchain.toml`](rust-toolchain.toml) pins Rust 1.99.1, and rustup installs it on the first build.

### Build and install

3. **Get the code.**

   ```sh
   mkdir -p ~/code && cd ~/code
   git clone https://github.com/Universe-Horizons/gitaverse.git
   cd gitaverse
   ```

4. **Build and install.**

   ```sh
   make install
   ```

   The first build downloads the toolchain and the crates and takes a while; a clean build took about 12 minutes on an 8-core machine and used about 1.4 GB of memory. When it is done you have:

   - the `gitaverse` and `gitaverse-core` commands, in `~/.local/bin`;
   - the app launcher entry, `~/.local/share/applications/gitaverse.desktop`;
   - the icons, in `~/.local/share/icons/hicolor/<size>/apps/gitaverse.png`;
   - the licence files, in `~/.local/share/doc/gitaverse`.

5. **Put `~/.local/bin` on your PATH** if `make install` ended with a note that it is not. Many distributions add it by themselves once the folder exists, after you log in again. Otherwise, for bash:

   ```sh
   echo 'export PATH="$HOME/.local/bin:$PATH"' >> ~/.bashrc
   ```

6. **Open Gitaverse** from your desktop's app menu, or from a terminal:

   ```sh
   gitaverse                    # the start screen
   gitaverse ~/code/my-project  # open a repository straight away
   ```

### Update and uninstall

From the folder you cloned into, `make update` pulls the latest changes, rebuilds, and reinstalls to the same place. A running Gitaverse keeps working and uses the new version from its next start.

```sh
cd ~/code/gitaverse
make update
```

`make uninstall` removes the commands, the launcher entry, the icons and the licence files. Your settings stay in `~/.config/gitaverse` (or `$XDG_CONFIG_HOME/gitaverse`); delete that folder to remove them too. Drawings stay in your repositories.

### For every user

To install into `/usr/local`, build as yourself first, then install as root. `sudo make install` does not run cargo, which root usually cannot find: it installs what `make` built. If you installed for your user before, run `make uninstall` first.

```sh
make
sudo make install PREFIX=/usr/local
```

That puts the commands in `/usr/local/bin`, and the launcher entry, the icons and the licence files under `/usr/local/share`. To update, run `git pull --ff-only` and `make` as yourself, then `sudo make install` again. More in [installing.md](docs/documentation/installing.md#installing-for-every-user).

## Troubleshooting

- **`... is not on your PATH`** at the end of `make install`: add `~/.local/bin` to your PATH (step 5 above).
- **`No Gitaverse install found at ...`** from `make update`: run `make install` first, or pass the `PREFIX` or `APP_DIR` you installed with.
- **`Could not fast-forward`** from `make update`: commit, stash or rebase your local changes in the clone, then run it again.
- **The build cannot find `xkbcommon` or `wayland-client`** (Linux): install the `-dev` packages above, or run `cargo xtask syslibs`.
- **The app does not start on Linux**: check that a Vulkan driver is installed; `mesa-vulkan-drivers` gives a software fallback.
- **Pen pressure does nothing**: on Linux, log in to an X11 session, since Wayland gets simulated pressure. Then follow [Check your Wacom](docs/documentation/imagination.md#check-your-wacom).

More cases, such as rustup, sudo and memory problems, are in [installing.md](docs/documentation/installing.md#troubleshooting).

## Usage

- **Open a repository** with **Open folder** on the start screen (**Ctrl+O**), from the recent list, by dropping a folder onto the window, or from a terminal: `gitaverse ~/code/app ~/code/lib` opens one tab each. A folder without git opens too.
- **Try the demo.** The start screen also offers a demo repository that shows every part of the window, including the features not connected to real repositories yet.
- **Find anything** with the command palette (**Ctrl+P**): commands, branches and files. **Ctrl+/** lists every shortcut.
- **Start fresh.** Gitaverse reopens your last tabs; `GITAVERSE_NO_RESTORE=1 gitaverse` starts with a new tab instead and saves nothing.

### The command line

`gitaverse-core` gives you the headless core in a terminal. It prints a repository's graph, refs, status, diffs, file history or commit details, as text or JSON.

```sh
gitaverse-core open . graph --limit 10     # the newest commits of the repository you are in
gitaverse-core open . status --json        # the working copy's status, as JSON
gitaverse-core doctor                      # the git it found and what that git supports
gitaverse-core --help                      # every command and option
```

## Privacy

Gitaverse has no telemetry: it collects no usage data and sends nothing about you or your repositories on its own. It goes online only when you ask it to, for git operations such as fetch, pull and push, for Analyse with Claude and for Find flows with Claude.

Analyse with Claude sends something only when you press **Analyse**. The first time in each repository, and again when the change grows a lot, costs more than your limit, or the model or backend changes, it shows the files that will go and asks first. It sends the change you picked to Anthropic, through your Claude Code login or your API key: the diff, the commit message and file paths, the signatures of the changed code, and short lines from other files that use it. Binary, ignored, secret-looking and submodule files are never sent, and **Preview exact prompt** shows the text before it goes. You can turn the feature off in its settings, for one repository or for all of them.

Find flows with Claude, on the Flows tab of Architecture, has its own question, and it asks every time: it sends something only when you press **Send**, and before every request that sends it shows the files, the lines that will go and the exact prompt, every character of it, and you can leave files out. Only an answer kept from an earlier run comes back without the question, because it sends nothing. What it sends is the list of your parts and links and short numbered stretches of the code around the places that show them (a route, a call to a service, a queue, a webhook), to Anthropic, through your Claude Code login or your API key. A short file can fit in one stretch and go whole; the question marks it "the whole file". Binary, ignored, secret-looking and submodule files are never sent, nor the values of your environment variables. It is offered only for git repositories, it is turned off by the same two switches, and a result you paid for is kept, so the same question is never paid twice.

## Documentation

| Read | For |
|---|---|
| [Installing](docs/documentation/installing.md) | Everything `make install` does, installs for every user, building without root, troubleshooting |
| [The desktop app](docs/documentation/desktop-ui.md) | Each part of the window, what works on real repositories, the keyboard |
| [Imagination](docs/documentation/imagination.md) | The sketchbook: keys, pages, layers, history, pen pressure, the `.imagination/` format |
| [Imagination MCP server](crates/gitaverse-imagination-mcp/README.md) | Drawing with Claude Code or another MCP client |
| [Accessibility](docs/documentation/accessibility.md) | What screen readers get, and the known gaps |
| [Feature catalogue](docs/documentation/features.md) | Every planned feature, with its target version and status |
| [Architecture](docs/documentation/architecture.md) | The headless core: layers, crates, data flows |
| [Packaging](docs/documentation/packaging.md) | Building deb, AppImage, pacman, rpm and Flatpak packages |
| [Decisions (ADRs)](docs/management/decisions/README.md) | Why Gitaverse is built the way it is: the stack, the core, testing, GPUI, Claude analysis |

## Development

Gitaverse is a Cargo workspace: a headless core (git CLI engine, application services, typed API) under [`crates/`](crates/), and the desktop app, which runs the core in the same process ([ADR-0004](docs/management/decisions/0004-rust-and-gpui.md)). It is Rust only, with no Node.js tooling.

```sh
make run                               # build the release binaries and start the app
cargo desktop ~/code/my-project        # run the app from the checkout (debug build)
cargo core open . graph --limit 5      # run gitaverse-core from the checkout
cargo xtask check                      # the whole gate: fmt, clippy, crate graph, traceability, docs, tests
cargo test-all                         # every test, including the real-git integration tests
cargo test -p gitaverse-git-parsers    # one crate
cargo xtask --help                     # every developer task
```

There is no hosted CI: the gate runs locally ([ci-cd.md](docs/infrastructure/ci-cd.md)). Setup, the workspace layout and the commands for each crate are in [contributing.md](docs/documentation/contributing.md); the code rules are in [rust-coding-standards.md](docs/documentation/rust-coding-standards.md) and the test how-to in [testing.md](docs/documentation/testing.md).

Gitaverse is directed by one person and written largely with AI coding agents in Claude Code; every change passes the same gate and an independent review. [How Gitaverse is built](docs/documentation/how-gitaverse-is-built.md) has the details.

## Contributing

Contributions are welcome. Read [CONTRIBUTING.md](CONTRIBUTING.md) first: how to propose a change, the gate, the commit rules, the sign-off (`git commit -s`) and the policy for AI-assisted pull requests. Everyone who takes part follows the [Code of Conduct](CODE_OF_CONDUCT.md). Report security problems privately, as [SECURITY.md](SECURITY.md) explains, never in a public issue.

## Changelog

[CHANGELOG.md](CHANGELOG.md) lists every change, for developers. [whats-new.md](crates/gitaverse-desktop/whats-new.md) has the changes people can see, in plain words: the app shows them in its "What's new" dialog after an update.

## Licence

Licensed under either of

- Apache License, Version 2.0 ([LICENSE-APACHE](LICENSE-APACHE) or <https://www.apache.org/licenses/LICENSE-2.0>)
- MIT license ([LICENSE-MIT](LICENSE-MIT) or <https://opensource.org/licenses/MIT>)

at your option.

Unless you explicitly state otherwise, any contribution intentionally submitted for inclusion in the work by you, as defined in the Apache-2.0 license, shall be dual licensed as above, without any additional terms or conditions.

The Gitaverse logo and the app icons made from it are © Jose Garcia, licensed under [CC BY-ND 4.0](https://creativecommons.org/licenses/by-nd/4.0/): they may be redistributed unmodified with the software. How the name and the logo may be used is in [TRADEMARKS.md](TRADEMARKS.md). The licences of the libraries, fonts and icons the app includes are listed in [third-party-licences.md](docs/documentation/third-party-licences.md).

---

_Claude is a trademark of Anthropic, PBC._
