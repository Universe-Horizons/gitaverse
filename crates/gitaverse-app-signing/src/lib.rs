//! Gitaverse application layer (L3), signing service: signing status, GPG/SSH keys, signing presets
//! and allowed signers (features F-049 signing setup, F-050 SSH signing, F-054 verification
//! badges).
//!
//! Port of `packages/application/src/signing` (TS module M-21). The TypeScript package
//! `packages/application` is split into one crate per module directory so that the modules can be
//! ported in parallel (rust-port-plan.md §5, wave 4); `gitaverse-application` re-exports them all.
//! The rules every module follows are in rust-coding-standards.md §13.
//!
//! Depends on the module crates `gitaverse-app-commands`, `gitaverse-app-session` (the TS imports
//! of `../<module>/index.js`), and only on their public items.
//!
//! This crate does no I/O: files, processes, time and the environment come from the ports
//! (`clippy.toml` bans the `std` I/O APIs).
//!
//! # Shape
//!
//! | TypeScript | Rust |
//! |---|---|
//! | `SigningService` (class, `allowedSigners` property) | [`SigningService`], [`SigningService::allowed_signers`] returning [`AllowedSignersApi`] |
//! | `SigningSession = Pick<RepositorySession, 'info' \| 'engine'>` | the [`SigningSession`] trait, implemented by `Arc<RepositorySession>` |
//! | `SigningServiceDeps.executor?: Pick<CommandExecutor, 'run'>` | [`SigningServiceDeps::executor`]: `Option<Arc<CommandExecutor>>` |
//! | `signingHandlers` | [`signing_handlers`] |
//! | `SigningStatus.format: SigningFormat \| 'x509' \| 'unknown'` | [`SigningStatusFormat`] |
//! | `SigningProblem.code` (string union) | [`SigningProblemCode`] |
//! | `SigningStatus.gpg` | [`GpgAvailability`] |
//! | `SigningConfigureOutcome.previous/written` (`Record`) | `BTreeMap` (JSON objects sorted by key, the order the journal's `serde_json::Value` keeps) |
//!
//! Deviations from TypeScript are listed in this crate's `PARITY.md`.
//!
//! # Items other crates need beyond the TS barrel
//!
//! None of the dependants imports more than the TS barrel (`index.ts`). The following items
//! of `configure.ts` are public as well, because this crate's integration tests (`tests/`, which
//! cannot see private items) exercise the handler directly, as the TS `configure.test.ts` does:
//! [`SigningConfigureHandler`], [`signing_keys`], [`preset_entries`],
//! [`validate_signing_config`] and [`parse_signing_config`]. No other crate imports them.

mod allowed_signers;
mod configure;
mod errors;
mod paths;
mod service;
mod ssh_key_files;
mod ssh_keys;
mod text;
mod types;

pub use configure::{
    SigningConfigureHandler, parse_signing_config, preset_entries, signing_handlers, signing_keys,
    validate_signing_config,
};
pub use service::{AllowedSignersApi, SigningService, SigningServiceDeps, SigningSession};
pub use types::{
    AllowedSigner, GpgAvailability, SigningConfig, SigningConfigureOutcome, SigningFormat,
    SigningProblem, SigningProblemCode, SigningScope, SigningStatus, SigningStatusFormat,
    SshKeyFileCheck, SshKeyFileKind, SshKeyFiles, SshPublicKey,
};
