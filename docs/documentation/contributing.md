# Contributing

The developer guide for anyone who wants to change Gitaverse: how to set up the workspace, how it is laid out, and the commands you run while you work on a crate. Read [CONTRIBUTING.md](../../CONTRIBUTING.md) at the root of the repository first. It covers how to propose a change, the commit rules, the sign-off, AI-assisted work and the licence of contributions. To build and install the app itself, see [installing.md](installing.md).

The rules for the code are in [rust-coding-standards.md](rust-coding-standards.md), the test how-tos in [testing.md](testing.md), and the layers and crates in [architecture.md](architecture.md#4-crate-map-and-dependency-rules). [How Gitaverse is built](how-gitaverse-is-built.md) says how the project works and how much of it AI agents wrote.

Gitaverse is Rust only. The TypeScript implementation (npm workspaces under `packages/` and the Electron prototype in `apps/desktop`) was retired on 2026-10-27; it is in the git history up to that date. There is no Node.js tooling in the repository.

## 1. Setup

| Requirement | Version |
|---|---|
| Rust | 1.99.1 through [rustup](https://rustup.rs/); `rust-toolchain.toml` pins it with `clippy` and `rustfmt`, and rustup installs it on the first `cargo` command |
| git | ≥ 2.39 on `PATH` (the tests run real git; the golden corpora were recorded with 2.43) |
| C compiler | `cc` (gcc or clang; MSVC on Windows, Xcode command-line tools on macOS), for crates such as `ring` |
| Linux system packages | `libxkbcommon-dev libxkbcommon-x11-dev libwayland-dev libfontconfig-dev libfreetype-dev libxcb1-dev` (GPUI); to run the app, a Vulkan or GL driver (`mesa-vulkan-drivers` for a software fallback) and, headless, `xvfb` |
| Optional | `gpg`, `ssh-keygen`/`ssh-agent` (signing and SSH key tests; those cases print `skipped:` without them), `cargo-llvm-cov` (coverage), `cargo-mutants` (mutation testing) |

On Debian or Ubuntu:

```sh
sudo apt install build-essential pkg-config git \
  libxkbcommon-dev libxkbcommon-x11-dev libwayland-dev libfontconfig-dev libfreetype-dev libxcb1-dev \
  xvfb mesa-vulkan-drivers gnupg openssh-client
```

Without root, `cargo xtask syslibs` creates a repository-local shim for the missing `-dev` link names under `target/syslibs`, which `.cargo/config.toml` already points the linker and pkg-config at ([rust-coding-standards.md §15.8](rust-coding-standards.md#158-build-environment)). Windows and macOS need no extra packages.

```sh
cargo build --workspace      # every crate
cargo xtask check            # the whole gate: fmt, clippy, crate graph, traceability, docs, test egress, every test
cargo desktop                # run the desktop app (alias of cargo run -p gitaverse-desktop --bin gitaverse --)
cargo core open . graph --json --limit 5   # the gitaverse-core command line on this checkout
```

## 2. Workspace layout

```
Cargo.toml             the workspace: members crates/*, [workspace.package], [workspace.dependencies], [workspace.lints]
Cargo.lock             committed; every dependency is pinned
rust-toolchain.toml    the pinned toolchain (1.99.1, clippy, rustfmt)
rustfmt.toml           formatting (edition 2024, max width 100)
clippy.toml            lint configuration; pure crates carry their own copy with the I/O bans
.cargo/config.toml     cargo aliases (xtask, lint, fmt-check, test-all, desktop, core, ...) and the syslibs paths
crates/
  gitaverse-<name>/    one crate per directory: Cargo.toml, src/lib.rs (or main.rs), tests/, benches/,
                       tests/golden/ (golden corpora), tests/fixtures/ (recorded inputs), PARITY.md
docs/                  Markdown only: documentation, management (vision, ADRs, plans), infrastructure,
                       versions, research, archive
.github/               CODEOWNERS, the issue forms and the pull request template (no workflows: there is
                       no hosted CI, docs/infrastructure/ci-cd.md)
```

Every crate's `Cargo.toml` inherits `version`, `edition`, `rust-version`, `license` and `publish` from the workspace and sets `[lints] workspace = true`. Dependencies are declared as `name.workspace = true`; the allowed workspace edges and third-party dependencies of each crate are the table in [rust-port-plan.md §3](../management/rust-port-plan.md#3-crate-dependency-graph), checked by `cargo xtask check-crate-graph --strict`.

Each crate keeps a `PARITY.md`: the TypeScript test files it ported, with the Rust tests that replace them and the deviations. It is the crate's provenance record and stays after the TypeScript retirement.

## 3. Commands for one crate

Everything runs from the repository root. Replace `gitaverse-graph` with the crate you work on.

| Goal | Command |
|---|---|
| Build my crate | `cargo build -p gitaverse-graph` |
| Format my crate | `cargo fmt -p gitaverse-graph` |
| Lint my crate (warnings are errors) | `cargo clippy -p gitaverse-graph --all-targets --all-features -- -D warnings` |
| Every test of my crate (unit, property, golden, contract, integration, end-to-end) | `cargo test -p gitaverse-graph --all-features` |
| One integration test file | `cargo test -p gitaverse-graph --test <file>` |
| Tests whose name contains a word | `cargo test -p gitaverse-graph lane` |
| Coverage of my crate | `cargo llvm-cov -p gitaverse-graph --summary-only` |
| Mutation testing of my crate (crates in the mutation scope) | `cargo xtask mutants -p gitaverse-graph` |
| Benchmarks of my crate | `cargo xtask bench -p gitaverse-graph` |
| Re-record golden corpora | `cargo xtask golden-record [--git <binary>]` |
| Documentation of my crate | `cargo doc -p gitaverse-graph --no-deps --open` |

Before you open a pull request, run the whole gate: `cargo xtask check` (or its steps one by one: `cargo fmt-check`, `cargo lint`, `cargo crate-graph`, `cargo traceability`, `cargo check-docs`, `cargo xtask check-test-egress`, `cargo test-all`). The full list of commands and aliases is in [rust-coding-standards.md §11](rust-coding-standards.md#11-commands). There is no hosted CI: the whole local Linux gate, with coverage, mutation testing and the git matrix, is in [ci-cd.md](../infrastructure/ci-cd.md#the-local-linux-gate).

| Retired npm script | Replacement |
|---|---|
| `npm run build`, `npm run typecheck` | `cargo build --workspace` (the compiler type-checks) |
| `npm run lint` | `cargo lint` (clippy with `-D warnings`) |
| `npm run format`, `npm run format:check` | `cargo fmt --all`, `cargo fmt-check` (Markdown was never formatted by Prettier; `cargo check-docs` checks its links and anchors) |
| `npm run depcruise`, `npm run check:boundaries` | `cargo crate-graph` (`cargo xtask check-crate-graph --strict`) |
| `npm run check:traceability` | `cargo traceability` (`cargo xtask check-traceability --strict`) |
| `npm run check`, `npm run rust:check` | `cargo xtask check` |
| `npm test`, `npm run test:int`, `npm run test:all`, `npm run rust:test:int` | `cargo test-all` (integration tests always run) |
| `npm run coverage` | `cargo xtask coverage` (`cargo llvm-cov` with the per-crate minimums) |
| `npm run bench` | `cargo xtask bench` |
| `npm run mutation` (Stryker) | `cargo xtask mutants` (`cargo mutants` per crate of the scope, with the minimum scores) |
| `npm run golden:record` | `cargo golden-record` |
| `npm run desktop:dev`, `npm run desktop:start`, `npm run desktop:build` | `cargo desktop`, `cargo build --release -p gitaverse-desktop --bin gitaverse` |

## 4. What the compiler, clippy and the checks enforce

- **Dependencies** only along the allowed edges, no cycles (Cargo), no test crate outside `[dev-dependencies]`, banned crates (`git2`, `gix`, `tokio`, `async-std`, `async-trait`) and undeclared third-party dependencies rejected: `cargo xtask check-crate-graph --strict`.
- **No I/O in pure crates** (`kernel`, `domain`, `patch`, `graph`, `ports`, `git-parsers`, the application and API crates, `ui-model`): their `clippy.toml` bans `std::fs`, `std::process`, `std::net`, the process-state `std::env` functions, `Instant`/`SystemTime` and thread spawning.
- **No unsafe code** (`unsafe_code = "forbid"`), no `unwrap`, `expect`, `panic!`, `todo!`, `dbg!` or console output in library code, documented public items (`missing_docs`, `missing_errors_doc`), `clippy::pedantic` with a short allow-list: `[workspace.lints]` in `Cargo.toml` and [rust-coding-standards.md §2](rust-coding-standards.md#2-lints).
- **One public surface per crate** (`src/lib.rs` re-exports), `pub(crate)` for internals, `unreachable_pub`.
- **Traceability**: every feature of [features.md](features.md) up to the current target version has an owner row in the traceability table of the [implementation plan](../management/implementation-plan.md#7-traceability-feature--owner) (`cargo xtask check-traceability --strict`).
- **Markdown**: every relative link resolves, every `#anchor` into a Markdown file names one of its headings, and `docs/` holds only Markdown (`cargo xtask check-docs`).

## 5. Branches, commits and changelog

- Branches: `main` (stable) plus `feat/<module-id>-<topic>`, `fix/<topic>`, `test/<topic>`, `docs/<topic>`, `chore/<topic>`.
- Commits: [Conventional Commits](https://www.conventionalcommits.org/) with the crate short name as scope ([rust-coding-standards.md §16](rust-coding-standards.md#16-commits-branches-and-pull-requests)), each signed off with `git commit -s` ([CONTRIBUTING.md](../../CONTRIBUTING.md#sign-off-dco)).
- Every user-facing change adds an entry under `[Unreleased]` in `CHANGELOG.md`.
- A change that people using the app can see or feel also adds a plain-words entry to [`crates/gitaverse-desktop/whats-new.md`](../../crates/gitaverse-desktop/whats-new.md), which the "What's new" dialog shows (rules at its top; the workspace tests lint it).
- The `docs/` folder contains Markdown only.
