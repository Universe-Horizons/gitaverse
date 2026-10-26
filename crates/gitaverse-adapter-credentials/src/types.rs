//! SSH key and agent records of this crate (TS `types.ts`). `CredentialStorePort` and
//! `GitCredential` live in `gitaverse-ports`.

use std::path::PathBuf;

use gitaverse_kernel::Secret;
use gitaverse_ports::Platform;
use serde::Serialize;

/// A key pair (or lone public key) found in `~/.ssh`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SshKeyInfo {
    /// File name without `.pub`.
    pub name: String,
    /// Absolute path of the private key file (whether or not it exists).
    pub path: PathBuf,
    /// Absolute path of the `.pub` file.
    pub public_path: PathBuf,
    /// `ssh-ed25519`, `ssh-rsa`, `ecdsa-sha2-nistp256`, `sk-ssh-ed25519@openssh.com`, ...
    #[serde(rename = "type")]
    pub key_type: String,
    /// Base64 key blob.
    pub key: String,
    /// The comment (may be empty).
    pub comment: String,
    /// `type key [comment]`.
    pub public_key: String,
    /// `SHA256:<base64 without padding>`, as printed by `ssh-keygen -l`.
    pub fingerprint: String,
    /// The private key file exists next to the `.pub` file.
    pub has_private_key: bool,
    /// The private key is passphrase protected; `None` when unknown (no file, unreadable,
    /// unknown format).
    pub encrypted: Option<bool>,
}

/// Key algorithms [`SshKeyService::generate`](crate::SshKeyService::generate) creates.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum SshKeyType {
    /// `ed25519` (the default).
    #[default]
    Ed25519,
    /// `rsa`.
    Rsa,
    /// `ecdsa`.
    Ecdsa,
}

impl SshKeyType {
    /// The `ssh-keygen -t` name.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Ed25519 => "ed25519",
            Self::Rsa => "rsa",
            Self::Ecdsa => "ecdsa",
        }
    }
}

/// Parameters of a new SSH key pair. Not serialisable: it may carry a [`Secret`].
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SshKeySpec {
    /// File name in `~/.ssh` (no directory part); default `id_<type>`.
    pub name: Option<String>,
    /// Default `ed25519`.
    pub key_type: Option<SshKeyType>,
    /// rsa: 2048..=16384 (default 3072); ecdsa: 256, 384 or 521 (default 256); ignored for
    /// ed25519.
    pub bits: Option<u32>,
    /// Key comment.
    pub comment: Option<String>,
    /// Absent (or empty): an unprotected key. At least 5 characters (ssh-keygen's rule).
    pub passphrase: Option<Secret>,
    /// Replace an existing key pair of that name (default: fail with `WouldOverwrite`).
    pub overwrite: bool,
}

/// One agent identity as listed by `ssh-add -l`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentKey {
    /// Key size in bits.
    pub bits: u64,
    /// `SHA256:...`.
    pub fingerprint: String,
    /// The comment (may be empty).
    pub comment: String,
    /// `ED25519`, `RSA`, ...
    #[serde(rename = "type")]
    pub key_type: String,
}

/// Kind of an SSH agent.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum SshAgentKind {
    /// An OpenSSH `ssh-agent` reached through `SSH_AUTH_SOCK`.
    SshAgent,
    /// The Windows OpenSSH agent (service or named pipe), or an `SSH_AUTH_SOCK` on Windows.
    WindowsOpenssh,
    /// `PuTTY`'s Pageant.
    Pageant,
}

/// State of the Windows `ssh-agent` service.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum ServiceState {
    /// Running.
    Running,
    /// Stopped, stopping or paused.
    Stopped,
    /// The service does not exist.
    NotInstalled,
    /// `sc.exe` could not tell.
    Unknown,
}

/// An SSH agent found on this machine.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SshAgentInfo {
    /// Which agent.
    pub kind: SshAgentKind,
    /// Reachable right now.
    pub running: bool,
    /// Socket path (`SSH_AUTH_SOCK`), when one is used.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub socket: Option<String>,
    /// Loaded identities; `None` when they could not be listed (Pageant, no `ssh-add`).
    pub keys: Option<Vec<AgentKey>>,
    /// Windows `ssh-agent` service state, when it was queried.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub service: Option<ServiceState>,
}

/// What [`SshKeyService::agent_status`](crate::SshKeyService::agent_status) found. Purely
/// informational: nothing is ever configured.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SshAgentStatus {
    /// The platform.
    pub platform: Platform,
    /// Agents found.
    pub agents: Vec<SshAgentInfo>,
    /// At least one agent is running.
    pub available: bool,
    /// `GIT_SSH_COMMAND` as the user set it; it always wins over anything detected here.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub git_ssh_command: Option<String>,
    /// `GIT_SSH` is a `PuTTY` `plink`, which authenticates through Pageant.
    pub uses_plink: bool,
}
