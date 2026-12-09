# CI/CD

There is no hosted CI. The GitHub Actions workflows (`.github/workflows/check.yml` and `mutation.yml`) were removed on 2026-10-28, when the project chose to concentrate on Linux; every check they ran is kept as a local command on a Linux machine. Since 2026-11-05 the gate (`cargo xtask check`) also passes on macOS on Apple silicon; the steps below that need `xvfb` run on Linux only. The Windows code (`cfg(windows)`) stays in the tree but is not built or tested anywhere until CI comes back. Last updated: 2026-12-09.

## The local Linux gate

Run from the repository root before every commit that changes code. The machine needs the GPUI system packages ([rust-coding-standards.md §15.8](../documentation/rust-coding-standards.md#158-build-environment); `cargo xtask syslibs` creates a shim when the `-dev` packages are missing), `xvfb` and a Vulkan or GL driver (`mesa-vulkan-drivers` gives a software one).

| Step | Command | Replaces |
|---|---|---|
| Formatting | `cargo fmt --all --check` | `check.yml` / `rust` |
| Lints, warnings as errors | `cargo clippy --workspace --all-targets --all-features -- -D warnings` | `check.yml` / `rust` |
| Crate graph (rust-port-plan.md §3) | `cargo xtask check-crate-graph --strict` | `check.yml` / `rust` |
| Feature owners | `cargo xtask check-traceability --strict` | `check.yml` / `rust` |
| Markdown links; `docs/` holds only Markdown | `cargo xtask check-docs` | `check.yml` / `rust` |
| Every test: unit, property, golden, real-git, process, socket, pty, integration and end to end | `cargo test --workspace --all-features --no-fail-fast` | `check.yml` / `rust` |
| The CLI reads this checkout's graph | `cargo run -q -p gitaverse-cli --bin gitaverse-core -- open . graph --json --limit 5` | `check.yml` / `rust` |
| The desktop window opens and draws its first frame | `xvfb-run -a cargo run -q -p gitaverse-desktop -- --smoke-test` | `check.yml` / `rust` |
| Line coverage per crate (ADR-0003 minimums) | `cargo xtask coverage` | `check.yml` / `rust-coverage` |
| Mutation scores | `cargo xtask mutants` | `mutation.yml` |
| Oldest and newest supported git | `GITAVERSE_TEST_GIT=<built git> cargo test --workspace --no-fail-fast`, see [The git matrix by hand](#the-git-matrix-by-hand) | `check.yml` / `rust-git-matrix` |

`cargo xtask check -- --no-fail-fast` runs the first six steps in one command. The coverage, mutation and git-matrix runs take much longer (an hour or more each on a laptop) and are run before a release, after changes to the crates they gate, and at least weekly while the code changes, in place of the old weekly schedule.

### Coverage

`cargo xtask coverage` runs `cargo llvm-cov --workspace --all-features --no-report --no-fail-fast` (every test, instrumented), then reads `cargo llvm-cov report --json --summary-only` and checks each gated crate's line coverage against its minimum: 95% for the kernel, domain, patch, graph, ports and git-parsers; 85% for git-exec, the engine crates and the adapters; 90% for the application module crates, the API crates and the host; 85% for the CLI; 90% for `ui-model` and `ui-repo`; 70% for the GPUI crates. It fails when a crate is below its minimum, has no measured lines, or the test run failed. Test-only modules are left out by name ([rust-coding-standards.md §10](../documentation/rust-coding-standards.md#10-testing)); the exact pattern is `IGNORE` in `crates/gitaverse-xtask/src/coverage.rs`.

- `--list` prints the crates and their minimums without running anything.
- `--report-only` skips the test run and checks the profiles of the last one.
- It needs `cargo install --locked cargo-llvm-cov` and `rustup component add llvm-tools`. cargo-llvm-cov builds into its own `target/llvm-cov-target`, about as large as `target/debug`.

### Mutation testing

`cargo xtask mutants` runs, for each crate of the scope, `cargo mutants --package <crate> --test-workspace=false --no-shuffle --jobs 2 --output target/mutants/<crate>`, so each crate's mutants are tested with that crate's own tests. It then reads `target/mutants/<crate>/mutants.out/outcomes.json` and computes the score as `(caught + timeout) * 100 / (caught + timeout + missed)`, rounded down: timeouts count as caught (as Stryker counted them for the retired TypeScript tree) and unviable mutants are left out.

| Crate | Minimum score |
|---|---|
| `gitaverse-git-parsers` | 80% |
| `gitaverse-patch` | 80% |
| `gitaverse-graph` | 75% |
| `gitaverse-kernel` | 80% |
| `gitaverse-app-commands` | 75% |

- `-p <crate>` (repeatable) runs only those crates of the scope; `--jobs <n>` changes the parallel jobs (each job builds its own copy of the tree, so more jobs need more disk and memory); `--list` prints the selection.
- Each crate runs in a transient systemd scope capped at 12 GiB without swap (`systemd-run --user --scope -p MemoryMax=12G -p MemorySwapMax=0 -p OOMPolicy=continue`). Some mutants make a test allocate without limit: in `gitaverse-graph`, `SlotTable::needs_growth` returning `true` doubles the table on every insert. Inside the scope the kernel stops only that test, which counts as caught, and the run goes on; without it the machine runs out of memory and the kernel's out-of-memory killer may stop an unrelated application such as the editor. `--memory-max <GiB>` changes the cap and `--memory-max 0` removes it. Where `systemd-run --user` is not available the task warns and runs without a cap.
- Each mutant's build runs with `CARGO_BUILD_JOBS=2`, so with `--jobs 2` at most four `rustc` processes run at once and the builds stay well under the cap. If the cap still stops a `rustc`, cargo-mutants records that mutant as unviable, which the score leaves out, so the score would rise unseen. The task therefore reads the log of every unviable mutant and fails the crate when a build was killed (`SIGKILL`), asking for fewer `--jobs` or a higher `--memory-max`.
- Exit codes 2 (missed mutants) and 3 (timeouts) of `cargo mutants` are left to the score; any other failure, such as the unmutated tests failing, fails the crate.
- It needs `cargo install --locked cargo-mutants`. The missed mutants are listed in `target/mutants/<crate>/mutants.out/missed.txt`.

### The git matrix by hand

The supported range is git 2.39 to the latest release. The whole suite runs on the oldest supported version and on the newest, each built from source outside the checkout (recent git sources have a `Cargo.toml` that cargo would take for a member of this workspace). Building git needs the `libcurl4-openssl-dev`, `libexpat1-dev`, `zlib1g-dev` and `gettext` packages.

```sh
for v in 2.39.5 2.56.0; do
  curl -sSfL "https://mirrors.edge.kernel.org/pub/software/scm/git/git-$v.tar.xz" | tar xJ -C /tmp
  make -C "/tmp/git-$v" -j"$(nproc)" prefix="$HOME/git-$v" NO_TCLTK=1 install > /dev/null
  "$HOME/git-$v/bin/git" --version
  GITAVERSE_TEST_GIT="$HOME/git-$v/bin/git" cargo test --workspace --no-fail-fast
done
```

`GITAVERSE_TEST_GIT` selects the git of the fixtures and of the engine under test, and goes first on the isolated environment's `PATH` ([testing.md](../documentation/testing.md#1-running)). Raise the newest version as git releases.

## Planned

| Pipeline | Trigger | Steps |
|---|---|---|
| Release | Tag `v*` | Build installers with cargo-packager ([build-and-packaging.md](build-and-packaging.md)), sign, publish the release |
| Nightly | Schedule | `PROPTEST_CASES` raised, the `GITAVERSE_TEST_LARGE` repositories, `cargo xtask bench` against a baseline, the AT-SPI accessibility job (ADR-0006) |

Until CI comes back, both are run by hand on Linux.

## When CI comes back

This section records what the removed workflows did, so they can be rebuilt. The fixes their six real runs found are in the git history: commits `b06211f`, `f5644f3`, `fd7c517`, `f5595fb` and `1125a84`. All nine jobs (`rust`, the two `rust-git-matrix` jobs, the two `rust-os-matrix` jobs, the two `rust-cross` jobs, `rust-wine` and `rust-coverage`) went green on `1125a84` (run 40712527963) before the workflows were removed. The files themselves can be restored with `git show 1125a84:.github/workflows/check.yml` and `git show 1125a84:.github/workflows/mutation.yml`.

### `check.yml`: on every push and pull request

| Job | Runner | What it ran |
|---|---|---|
| `rust` (named after the runner's git) | ubuntu-24.04 | The GPUI `-dev` packages, `xvfb` and `mesa-vulkan-drivers`; `rustup toolchain install` (the toolchain of `rust-toolchain.toml`); fmt, clippy, `cargo test --workspace --all-features --no-fail-fast`, `gitaverse-core open . graph --json --limit 5`, the desktop smoke run under `xvfb-run`, `check-crate-graph --strict`, `check-traceability --strict`, `check-docs` |
| `rust-git-matrix` | ubuntu-24.04, git 2.39.5 and 2.56.0 | Built git from source into `$HOME/git-<version>` (sources unpacked in `$RUNNER_TEMP`, outside the checkout), then `GITAVERSE_TEST_GIT=... cargo test --workspace --no-fail-fast` |
| `rust-os-matrix` | `windows-latest`, `macos-latest` | The tests of `adapter-os`, `adapter-pty` and `adapter-git-bundled`; `gitaverse-core open . graph`; clippy of the GPUI crates; `cargo build -p gitaverse-desktop --bin gitaverse`; the tests of the eight wave-6 crates (`ui-model`, `ui-repo`, `ui-theme`, the four view crates, `desktop`) with `--all-features` |
| `rust-cross` | ubuntu-24.04, `x86_64-pc-windows-gnu` and `aarch64-apple-darwin` | `cargo clippy --workspace --all-targets --target <target> -- -D warnings`, GPUI's platform crates included |
| `rust-wine` | ubuntu-24.04 | The `rust-os-matrix` tests cross-built for `x86_64-pc-windows-gnu` and run under Wine, with a skip list; then `gitaverse-core open . graph` under Wine |
| `rust-coverage` | ubuntu-24.04 | `cargo llvm-cov` once over the workspace, then `cargo llvm-cov report -p <crate> --fail-under-lines <n>` per crate; now `cargo xtask coverage`, which also passes `--all-features` |

Every matrix used `fail-fast: false`, and every job cached with `Swatinem/rust-cache@v2`.

### Runner disk and debug info

The workspace's test binaries need more disk than a GitHub runner leaves free. The Linux jobs that build the whole workspace (`rust`, `rust-git-matrix`, `rust-wine`, `rust-coverage`) first deleted preinstalled SDKs they never use:

```sh
sudo rm -rf /usr/share/dotnet /usr/local/lib/android /opt/ghc /usr/local/.ghcup /opt/hostedtoolcache/CodeQL && df -h /
```

and built without debug info, with `CARGO_PROFILE_DEV_DEBUG=0` and `CARGO_PROFILE_TEST_DEBUG=0` in the job environment (line tables are not needed in CI).

### The cross check

- `ring` (rustls, under `gitaverse-adapter-os`) compiles C, so the cross check needs a C cross compiler. The job installed zig 0.17.0 from PyPI (`ziglang==0.17.0`) into a virtual environment and wrote two wrappers: `ar` (`zig ar`) and `cc` (`zig cc -target x86_64-windows-gnu` or `-target aarch64-macos`), which drops the cc-rs flags zig does not accept (`--target=*`, `-arch`, `arm64`, `-mmacosx-version-min=*`). They were passed as `CC_<target>` and `AR_<target>` (the target triple with `_` for `-`).
- For `x86_64-pc-windows-gnu`, GPUI's build embeds its manifest with `windres` (`embed-resource`), which preprocesses the `.rc` file with the MinGW gcc: the job installed `gcc-mingw-w64-x86-64`.
- For `aarch64-apple-darwin`, `gpui-pre-apple`'s build script is gated on the host OS, so from Linux it writes nothing and the `include_str!` of the stitched Metal source fails. The job ran clippy once (ignoring the result) to create the build script's `OUT_DIR`, wrote an empty `stitched_shaders.metal` into each `target/aarch64-apple-darwin/debug/build/gpui-pre-apple-*/out`, then ran clippy again. Fixing the build script upstream (testing `CARGO_CFG_TARGET_OS`) would remove the step.

### The Wine job

The image recipe, on ubuntu-24.04:

- `rustup target add x86_64-pc-windows-gnu`; `apt-get install --no-install-recommends wine wine64 gcc-mingw-w64-x86-64 unzip`.
- A fresh prefix (`WINEPREFIX` in the runner's temporary directory, `wineboot -i`).
- MinGit 2.56.0.4 (`https://github.com/git-for-windows/git/releases/download/v2.56.0.windows.4/MinGit-2.56.0.4-64-bit.zip`), pinned by sha256 `e3bf78351fe777fba47ddee5950082f8a98bb0f02604fdc7ba3ee2cb68ffa877`, unzipped and put on Wine's path with `WINEPATH` set to `winepath -w <mingit>/cmd`. `WINEPATH` had to be exported from the setup step to later steps.
- An `icuuc.dll` stub: Wine has no `icuuc.dll` (Windows 10 1903 and later ship one) and GPUI imports only `u_strlen` from it, so the job compiled `int u_strlen(const unsigned short *s) { int n = 0; while (s[n]) n++; return n; }` with `x86_64-w64-mingw32-gcc -shared -O1` into `$WINEPREFIX/drive_c/windows/system32/icuuc.dll`.
- The environment: `CARGO_TARGET_X86_64_PC_WINDOWS_GNU_RUNNER=wine`, `WINEDEBUG=-all`, `WINEDLLOVERRIDES=mscoree,mshtml=` (no Mono or Gecko prompts), and `LANG=C.UTF-8` with `LC_ALL=C.UTF-8`, without which Wine cannot map non-ASCII file names.

It ran the `rust-os-matrix` scope only, because whole-workspace runs meet Wine limitations rather than Gitaverse bugs: MSYS2 `sh` hangs on `fork` (any `$(...)`), so every git path through `sh` hangs (the rebase editor bridge, hooks, askpass, `git submodule`, aliases), and `std::fs::remove_dir_all` cannot delete read-only files (git objects) under Wine. Within that scope it skipped seven tests:

| Test | Why |
|---|---|
| `locates_the_bundle_and_runs_git_through_the_core_command_path` | Wine's `cmd` cannot create `mklink /J` junctions |
| `a_file_write_produces_a_batch_containing_the_path` | `ReadDirectoryChangesW` with `bWatchSubtree` reports nothing below the top directory |
| `echo_round_trip_including_unicode`, `runs_in_the_requested_cwd_and_gets_only_allowlisted_environment_plus_extras`, `reports_the_exit_code_then_rejects_writes` | Wine's ConPTY: the child writes to the parent's console, not the pseudo console |
| `branches_create_checkout_stash_and_pop` (`ui-repo`) | A held index lock under Wine only |
| `concurrent_atomic_writes_never_interleave_content` | 20 concurrent replace-renames of one file failed in one Wine run in four |

The real Windows runner covered all of them. The details and the probes are in [rust-port-plan.md, "Windows and macOS from Linux"](../management/rust-port-plan.md#windows-and-macos-from-linux).

### `mutation.yml`: weekly and on demand

Monday 03:00 UTC (`cron: '0 3 * * 1'`) and `workflow_dispatch`, one job per crate of the mutation scope with a 360-minute timeout, `cargo mutants --package <crate> --test-workspace=false --no-shuffle --jobs 2`, the score computed as above, and `mutants.out/` uploaded as an artifact. `cargo xtask mutants` reproduces it.

### Lessons

- **macOS runners are not always available.** A `macos-latest` job can wait for a runner and fail without one being acquired; rerun it rather than read the failure as a test result, and keep the macOS job from blocking the Linux ones.
- **Runner git is not Ubuntu's git.** The ubuntu-24.04 image installs a recent git from the git-core PPA (2.55 at the time), not Ubuntu's 2.43, so the main job was named after the runner's git, and the matrix pins the oldest and newest versions explicitly.
- **Runners set up git-lfs** in the system gitconfig; tests that read git configuration must count it.
- **Debug info and preinstalled SDKs** decide whether the workspace fits on the runner's disk.
