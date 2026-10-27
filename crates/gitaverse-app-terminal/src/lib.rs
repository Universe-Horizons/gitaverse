//! Gitaverse application layer (L3), terminal service: pseudo-terminal sessions per worktree over
//! the pty port.
//!
//! Port of `packages/application/src/terminal` (TS module M-47, feature F-145). The TypeScript
//! package `packages/application` is split into one crate per module directory so that the
//! modules can be ported in parallel (rust-port-plan.md §5, wave 4); `gitaverse-application`
//! re-exports them all. The rules every module follows are in rust-coding-standards.md §13.
//!
//! Depends on the module crate `gitaverse-app-session` (the TS imports of `../session/index.js`),
//! and only on its public items.
//!
//! This crate does no I/O: the shell runs through `gitaverse_ports::PtyPort` and the close
//! grace period uses the injected `TimerSource` (`clippy.toml` bans the `std` I/O APIs).
//!
//! # Shape
//!
//! | TypeScript | Rust |
//! |---|---|
//! | `TerminalService`, `TerminalServiceDeps`, `terminalDefaults` | [`TerminalService`], [`TerminalServiceDeps`] (+ [`ListWorktrees`], [`NewTerminalId`]), [`TERMINAL_DEFAULTS`] ([`TerminalDefaults`]) |
//! | `OutputBuffer` | [`OutputBuffer`] |
//! | `CwdTracker`, `parseCwdPayload`, `maxCwdLength` | [`CwdTracker`], [`parse_cwd_payload`] (+ [`CwdReportKind`] for `'7' \| '9;9'`), [`MAX_CWD_LENGTH`] |
//! | `TerminalId`, `TerminalInfo`, `TerminalState`, `TerminalCloseReason`, `TerminalFilter`, `OpenTerminalOptions`, `TerminalAttachment` | same names |
//! | `TerminalEventMap` | [`TerminalEvent`] (variants named after the TS events, `name()`) |
//! | `TerminalPtyPort`, `TerminalPty`, `TerminalShellSpec`, `TerminalExit` | `gitaverse_ports::{PtyPort, PtyHandle, ShellSpec, PtyExit}` (the port consolidation moved the structural copy into the ports) |
//!
//! Lengths, caps and offsets are UTF-16 code units, the unit of TS `string.length`, so they have
//! the same values in both builds.
//!
//! # Items other crates need beyond the TS barrel
//!
//! None: dependants import only the items of the TS barrel (`index.ts`), which this crate
//! re-exports at its root under their Rust names (rust-coding-standards.md §4).
//!
//! Deviations from TypeScript are listed in this crate's `PARITY.md`.

mod buffer;
mod cwd;
mod service;
mod support;
mod types;

#[cfg(test)]
mod buffer_tests;
#[cfg(test)]
mod cwd_tests;
#[cfg(test)]
mod props;

pub use buffer::OutputBuffer;
pub use cwd::{CwdReportKind, CwdTracker, MAX_CWD_LENGTH, parse_cwd_payload};
pub use service::{
    ListWorktrees, NewTerminalId, TERMINAL_DEFAULTS, TerminalDefaults, TerminalService,
    TerminalServiceDeps,
};
pub use types::{
    OpenTerminalOptions, TerminalAttachment, TerminalCloseReason, TerminalEvent, TerminalFilter,
    TerminalId, TerminalInfo, TerminalState,
};
