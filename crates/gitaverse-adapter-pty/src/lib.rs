//! Gitaverse PTY adapter (layer L4): `PtyPort` over `portable-pty`.
//!
//! Port of the TypeScript package `packages/adapter-pty` (`@gitaverse/adapter-pty`, node-pty),
//! see `docs/management/rust-port-plan.md` (wave 3):
//!
//! - [`PortablePty`], the pty port implementation (TS `node-pty.ts`, `NodePty`): openpty on
//!   Unix, `ConPTY` on Windows. The blocking reader, writer and exit wait of `portable-pty` run
//!   on the `blocking` pool. [`PtyBackend`] is the seam unit tests replace.
//! - [`select_shell`], the default shell per platform (TS `shell.ts`).
//! - [`build_pty_env`] and [`is_allowed_inherited`], the shell's environment: an allowlist of
//!   the inherited variables plus explicit extras, so tokens and credentials of the host never
//!   reach the shell (TS `pty-env.ts`).
//!
//! The port traits and records (`PtyPort`, `PtyHandle`, `ShellSpec`, `PtySpawnOptions`,
//! `PtyExit`, `PtySignal`) live in `gitaverse-ports`. `PARITY.md` maps the TypeScript tests.

mod native;
mod pty;
mod pty_env;
mod shell;
mod utf8;

pub use pty::{
    DEFAULT_COLS, DEFAULT_ROWS, Defer, MAX_PTY_SIZE, PortablePty, PtyBackend, PtyBackendProcess,
    PtyBackendSpawn, PtyEvents,
};
pub use pty_env::{PTY_TERM, build_pty_env, is_allowed_inherited};
pub use shell::select_shell;
