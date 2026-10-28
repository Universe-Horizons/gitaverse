# CI/CD

Continuous integration runs on GitHub Actions; the workflows are in `.github/workflows/`. Everything is cargo: there is no Node.js job since the TypeScript implementation was retired (2026-10-27). Last updated: 2026-10-28.

| Workflow / job | Trigger | Steps |
|---|---|---|
| `check.yml` / `rust` | Push / PR | ubuntu-24.04 (git 2.43): GPUI system packages, `cargo fmt --all --check`, `cargo clippy --workspace --all-targets --all-features -- -D warnings`, `cargo test --workspace --all-features` (every test, integration and end-to-end included), `gitaverse-core open . graph`, the desktop smoke run under `xvfb-run`, `cargo xtask check-crate-graph --strict`, `cargo xtask check-traceability --strict`, `cargo xtask check-docs` |
| `check.yml` / `rust-git-matrix` | Push / PR | The whole test suite on git 2.39.5 (oldest supported) and 2.56.0, built from source (`GITAVERSE_TEST_GIT`) |
| `check.yml` / `rust-os-matrix` | Push / PR | Windows and macOS: the OS adapter, pty and bundled-git tests, `gitaverse-core`, clippy and tests of the GPUI crates, the `gitaverse` build |
| `check.yml` / `rust-cross` | Push / PR | clippy of the whole workspace, GPUI's platform crates included, for `x86_64-pc-windows-gnu` and `aarch64-apple-darwin` from Linux (zig as the C compiler, MinGW `windres` for GPUI's Windows manifest, an empty placeholder for the Metal source `gpui-pre-apple` cannot stitch off macOS) |
| `check.yml` / `rust-wine` | Push / PR | The `rust-os-matrix` Windows tests cross-built for `x86_64-pc-windows-gnu` and run under Wine with MinGit (checksum-pinned), plus `gitaverse-core open . graph`; six tests that hit Wine gaps are skipped ([rust-port-plan.md](../management/rust-port-plan.md#windows-and-macos-from-linux)) |
| `check.yml` / `rust-coverage` | Push / PR | `cargo llvm-cov` once over the workspace, line thresholds per crate group (ADR-0003) |
| `mutation.yml` | Weekly (Monday 03:00 UTC) / manual | `cargo mutants` per crate of the mutation scope with its minimum score; reports uploaded as artifacts |
| Release | Tag `v*` | Planned: build installers with cargo-packager ([build-and-packaging.md](build-and-packaging.md)) → sign → publish release |
| Nightly | Schedule | Planned: `PROPTEST_CASES` raised, the `GITAVERSE_TEST_LARGE` repositories, `cargo xtask bench` against a baseline, the AT-SPI accessibility job (ADR-0006) |

Locally, `cargo xtask check` runs the same gate as the `rust` job (without the smoke run and the binary checks).
