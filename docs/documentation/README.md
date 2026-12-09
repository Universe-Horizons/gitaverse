# Documentation

| Doc | Purpose |
|---|---|
| [`installing.md`](installing.md) | Building and installing from source on macOS and Linux: what `make install` puts where, installs for every user, building without root, what the app needs to run, troubleshooting |
| [`ui-prototype-brief.md`](ui-prototype-brief.md) | Feature list and brief for the UI prototype (Claude Design) |
| [`brand-brief.md`](brand-brief.md) | Product description and brief for the logo, app icon and brand |
| [`desktop-ui.md`](desktop-ui.md) | The desktop app (`gitaverse`, GPUI): the "Gitaverse v2" design in Rust, how to run and package it, what works on real repositories, tests, next steps, and the history of the Electron prototype |
| [`imagination.md`](imagination.md) | Imagination, the sketchbook tab of a repository: how to open it, its keys, the committed `.imagination/` folder format, saving, file access, pen pressure, and drawing with an AI agent through the [`gitaverse-imagination-mcp`](../../crates/gitaverse-imagination-mcp/README.md) MCP server |
| [`accessibility.md`](accessibility.md) | What the desktop app exposes to screen readers, `cargo xtask check-a11y`, `--dump-a11y`, known gaps and the screen-reader checklist run before a release |
| [`packaging.md`](packaging.md) | The Linux packages (deb, AppImage, pacman, rpm, Flatpak): how to build them, what they contain, the app icon pipeline, sandbox permissions and signing |
| [`third-party-licences.md`](third-party-licences.md) | Third-party licences in the packages: the Rust crates, GPUI and GPUI Kit, Lucide icons, fonts, git in the Flatpak, and the logo's rights |
| [`features.md`](features.md) | Feature catalogue for Gitaverse: every planned feature with its priority, target version and status |
| [`architecture.md`](architecture.md) | Headless-core architecture: stack, layering, crate map, patterns, data flows, concurrency, errors, extension points |
| [`rust-coding-standards.md`](rust-coding-standards.md) | Rust coding standards: toolchain, lints, crate boundaries, naming, errors, async, testing rules, commands, application, API and UI layers, commits, definition of done |
| [`testing.md`](testing.md) | How to write and run tests: layers, fixture DSL, contract tests, golden files, property tests, benchmarks, coverage, mutation |
| [`contributing.md`](contributing.md) | Setup (prerequisites), workspace layout, commands per crate, the replacements of the retired npm scripts, branches and commits |
| [`how-gitaverse-is-built.md`](how-gitaverse-is-built.md) | Who directs the work, how much of it AI agents did, and the gate and reviews every change goes through |

Related: [ADR-0002 core architecture](../management/decisions/0002-core-architecture.md), [ADR-0003 testing strategy](../management/decisions/0003-testing-strategy.md), [ADR-0004 Rust and GPUI](../management/decisions/0004-rust-and-gpui.md), [Rust port plan](../management/rust-port-plan.md), [implementation plan](../management/implementation-plan.md).
