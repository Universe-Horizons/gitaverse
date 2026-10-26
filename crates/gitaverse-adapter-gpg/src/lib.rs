//! Gitaverse GPG adapter (layer L4): `GpgPort` over the `gpg` command line.
//!
//! Port of the TypeScript package `packages/adapter-gpg` (`@gitaverse/adapter-gpg`, module
//! M-22), see `docs/management/rust-port-plan.md` (wave 3):
//!
//! - [`parse_colons`] (TS `colons.ts`): the `gpg --with-colons` secret-key listing parser.
//! - [`GpgCli`] with [`GpgCliOptions`] (TS `gpg-cli.ts`): key listing, key generation and the
//!   version through a `ProcessSpawnerPort`.
//!
//! Notes carried over from TypeScript:
//!
//! 1. [`GpgCliOptions::clock`] is optional. With it `CallOptions::timeout` is enforced here and
//!    fails with `Timeout`; without it the spawner enforces the deadline and the killed gpg
//!    surfaces as `Io`. Hosts should pass their `ClockPort`.
//! 2. `GpgKey::user_ids` keeps gpg's own order: the colon listing does not mark the primary
//!    user id.
//! 3. The child environment is `EnvPort::inherited` + `LC_ALL=C` (+ `GNUPGHOME` only when
//!    `home_dir` is set); `generate_key` reads the new fingerprint from `--status-fd 1`
//!    (`KEY_CREATED`) and then lists that key.
//!
//! Tests use an isolated `GNUPGHOME` in a temporary directory, never the developer's keyring.

mod cli;
mod colons;
mod js;
mod params;

pub use cli::{GpgCli, GpgCliOptions, MAX_STDERR_BYTES, MAX_STDOUT_BYTES};
pub use colons::parse_colons;
