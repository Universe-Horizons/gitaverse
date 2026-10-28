# Environments

## Development
Rust through rustup (the toolchain is pinned in `rust-toolchain.toml`), git ≥ 2.39, a C compiler and, on Linux, the GPUI system packages. The full list and the commands are in [contributing.md](../documentation/contributing.md#1-setup).

## Test repositories
- Small repo (fixtures, generated).
- Large repo for performance (e.g. a Linux kernel or Chromium mirror).
- Repos with edge cases: submodules, LFS, worktrees, conflicts, detached HEAD.

## Release channels
| Channel | Audience |
|---|---|
| Nightly | Contributors |
| Beta | Early adopters |
| Stable | Everyone |
