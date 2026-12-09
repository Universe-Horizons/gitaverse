# Environments

Where Gitaverse is developed and tested, and the release channels planned for later.

## Development
Rust through rustup (the toolchain is pinned in `rust-toolchain.toml`), git ≥ 2.39, a C compiler and, on Linux, the GPUI system packages. Gitaverse is developed on Linux and macOS. The full list and the commands are in [contributing.md](../documentation/contributing.md#1-setup).

## Test repositories
- Small repo (fixtures, generated).
- Large repo for performance (e.g. a Linux kernel or Chromium mirror).
- Repos with edge cases: submodules, LFS, worktrees, conflicts, detached HEAD.

## Release channels (planned)

There are no releases yet ([versions/README.md](../versions/README.md)), so none of these channels exists. This is the plan:

| Channel | Audience |
|---|---|
| Nightly | Contributors |
| Beta | Early adopters |
| Stable | Everyone |
