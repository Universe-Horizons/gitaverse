# Gitaverse

> A free and open-source Git GUI client — an alternative to GitKraken, with no paywalls.

**Status:** 🚧 Pre-alpha. The Rust core and desktop app build and open real repositories; there are no releases or installers yet.

## Why

GitKraken is a great Git client, but many of its features (private and enterprise repositories, multiple profiles, integrations, advanced tooling) are behind a subscription. Gitaverse aims to deliver the same visual Git workflow, **free for everyone**, on Linux, Windows and macOS.

## Planned features

- Interactive commit graph that stays fast with large repositories
- Stage / unstage files, hunks and lines; commit and amend
- Branches, tags, stashes, worktrees and submodules
- Merge, rebase, interactive rebase, cherry-pick, revert, reset
- Built-in merge conflict editor
- Fetch / pull / push, clone, SSH and HTTPS credential management
- Pull requests and issues for GitHub, GitLab, Bitbucket, Azure DevOps and Gitea/Forgejo
- Command palette, fuzzy search, blame and file history
- Profiles, themes and customisable keyboard shortcuts

See the full [feature catalogue](docs/documentation/features.md) and the [roadmap](docs/management/roadmap.md).

## Project documentation

All project management lives in [`docs/`](docs/README.md) (Markdown only):

| Area | Link |
|---|---|
| Vision & roadmap | [docs/management](docs/management/) |
| Sprints | [docs/management/sprints](docs/management/sprints/README.md) |
| Versions & releases | [docs/versions](docs/versions/README.md) |
| Documentation | [docs/documentation](docs/documentation/README.md) |
| Infrastructure | [docs/infrastructure](docs/infrastructure/README.md) |
| GitKraken research | [docs/research/gitkraken](docs/research/gitkraken/README.md) |

## Development

Gitaverse is written in Rust: a headless core (git CLI engine, application services, typed API) in a Cargo workspace under [`crates/`](crates/), and a desktop app on [GPUI](https://github.com/zed-industries/zed/tree/main/crates/gpui) that runs the core in process ([ADR-0004](docs/management/decisions/0004-rust-and-gpui.md)). There is no Node.js tooling; the TypeScript implementation and its Electron prototype were retired on 2026-10-27 after the Rust port reached parity.

### Prerequisites

- **Rust** through [rustup](https://rustup.rs/). `rust-toolchain.toml` pins the toolchain (1.99.1 with clippy and rustfmt), and rustup installs it on the first `cargo` command.
- **git ≥ 2.39** on `PATH` (the tests run real git).
- **A C compiler** (`cc`; MSVC on Windows, the Xcode command-line tools on macOS).
- **Linux system packages** for GPUI. On Debian or Ubuntu:

  ```sh
  sudo apt install build-essential pkg-config git \
    libxkbcommon-dev libxkbcommon-x11-dev libwayland-dev libfontconfig-dev libfreetype-dev libxcb1-dev
  # optional: xvfb and mesa-vulkan-drivers (headless smoke test, software Vulkan),
  #           gnupg and openssh-client (signing and SSH key tests)
  ```

  Without root, `cargo xtask syslibs` creates a local shim for the missing development files under `target/syslibs`. Windows and macOS need no extra packages.

### Build and run

```sh
cargo run --release -p gitaverse-desktop --bin gitaverse          # the desktop app (start screen, demo repository one click away)
cargo run --release -p gitaverse-desktop --bin gitaverse -- ~/code/my-repo   # open repositories straight away
cargo run -q -p gitaverse-cli --bin gitaverse-core -- open . graph --json --limit 5   # the headless core's command line
cargo build --release -p gitaverse-desktop -p gitaverse-cli       # → target/release/gitaverse, target/release/gitaverse-core
```

To build and install for your user on Linux or macOS (no sudo):

```sh
make            # build target/release/gitaverse and gitaverse-core
make install    # Linux: ~/.local/bin plus a launcher entry and icons
                # macOS: ~/Applications/Gitaverse.app, with both commands linked into ~/.local/bin
make update     # git pull, then rebuild and reinstall to the same place
make uninstall  # remove them again
make app        # macOS: only build target/release/Gitaverse.app
```

`PREFIX=/usr/local` or `APP_DIR=/Applications` installs system-wide (with sudo).

The short forms `cargo desktop [<path>...]` and `cargo core <command>` are cargo aliases (`.cargo/config.toml`); `cargo core --help` lists the commands of `gitaverse-core`. See [desktop-ui.md](docs/documentation/desktop-ui.md) for the app.

### Check and test

```sh
cargo xtask check        # the whole gate: fmt, clippy, crate graph, traceability, Markdown links, every test
cargo test-all           # every test, including the real-git, process, socket and pty integration tests
cargo test -p gitaverse-git-parsers   # one crate
cargo xtask --help       # every developer task (golden recording, benchmarks, ...)
```

Per-crate commands, the replacements of the old npm scripts and the workspace conventions are in [contributing.md](docs/documentation/contributing.md); the code rules are in [rust-coding-standards.md](docs/documentation/rust-coding-standards.md) and the test how-to in [testing.md](docs/documentation/testing.md).

## Contributing

Contributions are welcome. See [contributing.md](docs/documentation/contributing.md).

## Changelog

See [CHANGELOG.md](CHANGELOG.md).

## Licence

_To be decided (e.g. MIT, Apache-2.0 or GPL-3.0)._

---

_Gitaverse is not affiliated with, endorsed by, or connected to GitKraken or Axosoft._
