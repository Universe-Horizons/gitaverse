//! Gitaverse credentials adapter (layer L4): `CredentialStorePort` over git credential helpers,
//! an in-memory session store, the remembered-hosts list and the SSH key service.
//!
//! Port of the TypeScript package `packages/adapter-credentials` (`@gitaverse/adapter-credentials`,
//! module M-26), see `docs/management/rust-port-plan.md` (wave 3). Deviations from TypeScript
//! are listed in this crate's `PARITY.md`.
//!
//! | TypeScript | Rust |
//! |---|---|
//! | `git-credential-store.ts` | [`GitCredentialStore`]: `git credential fill`, `approve` and `reject` through [`ProcessSpawnerPort`](gitaverse_ports::ProcessSpawnerPort), secrets on stdin only |
//! | `in-memory-session-store.ts` | [`InMemorySessionStore`] |
//! | `remembered-hosts.ts` | [`RememberedHosts`] (a [`DocumentStorePort`](gitaverse_ports::DocumentStorePort) document without secrets) |
//! | `protocol.ts` | [`credential_from_url`], [`encode_credential`], [`parse_credential_output`] (validation and framing helpers stay private, as in TS) |
//! | `git-env.ts` | the child environment of `git credential` (the ADR-0002 allowlist, mirrored from `gitaverse-git-exec`; private) |
//! | `ssh-key-service.ts`, `ssh-keys.ts`, `askpass.ts` | [`SshKeyService`], [`parse_pub_file`], [`fingerprint_of`], [`is_private_key_encrypted`], [`create_temp_askpass`] |
//! | `types.ts` | `CredentialStorePort` and `GitCredential` are in `gitaverse-ports`; the SSH records ([`SshKeyInfo`], [`SshKeySpec`], [`SshAgentStatus`], ...) are here |
//!
//! The shared contract suite is `gitaverse_testing::contracts::credential_store`, bound here to
//! [`InMemorySessionStore`] and (real git, fake helper) to [`GitCredentialStore`]. Tests use an
//! isolated `HOME` and fake helpers, never a real credential store, keychain or SSH
//! configuration. An OS-keychain store (`keyring`) is new scope, not parity.

mod askpass;
mod git_credential_store;
mod git_env;
mod in_memory_session_store;
mod js;
mod protocol;
mod remembered_hosts;
mod run;
mod ssh_key_service;
mod ssh_keys;
mod types;

#[cfg(test)]
mod props;

pub use askpass::{
    AskpassFactory, AskpassScript, PASSPHRASE_VARIABLE, askpass_script_text, create_temp_askpass,
    default_askpass_factory,
};
pub use git_credential_store::{
    GitCredentialStore, GitCredentialStoreDeps, GitCredentialStoreOptions,
};
pub use in_memory_session_store::InMemorySessionStore;
pub use protocol::{credential_from_url, encode_credential, parse_credential_output};
pub use remembered_hosts::{REMEMBERED_HOSTS_DOCUMENT, RememberedHost, RememberedHosts};
pub use ssh_key_service::{
    ResolvedKeySpec, SshKeyService, SshKeyServiceDeps, SshKeyServiceOptions, parse_agent_list,
    resolve_key_spec,
};
pub use ssh_keys::{ParsedPublicKey, fingerprint_of, is_private_key_encrypted, parse_pub_file};
pub use types::{
    AgentKey, ServiceState, SshAgentInfo, SshAgentKind, SshAgentStatus, SshKeyInfo, SshKeySpec,
    SshKeyType,
};
