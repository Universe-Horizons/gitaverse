//! Child environment hardening (architecture.md §11, ADR-0002 amendment 2026-10-21): the
//! environment of a git child is an allowlist of inherited variables, the explicit extras of the
//! command, and pinned variables. Port of `command/env.ts`.

use std::collections::BTreeMap;

use gitaverse_ports::Platform;
use serde::{Deserialize, Serialize};

/// Inherited variables that are passed to git (exact names; `*_proxy` handled separately).
/// Grouped as in the ADR-0002 amendment of 2026-10-21; any change here is a security review.
pub const INHERITED_ENV_ALLOWLIST: [&str; 28] = [
    // Process basics: locate programs, home and temporary directories, base locale.
    "PATH",
    "HOME",
    "USERPROFILE",
    "APPDATA",
    "LOCALAPPDATA",
    "SystemRoot",
    "TEMP",
    "TMP",
    "TMPDIR",
    "LANG",
    "XDG_CONFIG_HOME",
    "XDG_RUNTIME_DIR",
    // Signing: a non-default GnuPG home (gpg.program reads it).
    "GNUPGHOME",
    // SSH transport and agents.
    "SSH_AUTH_SOCK",
    "GIT_SSH",
    "GIT_SSH_COMMAND",
    "GIT_SSH_VARIANT",
    "SSH_ASKPASS",
    "SSH_ASKPASS_REQUIRE",
    // Credential prompts (a command's own askpass extra replaces the inherited one).
    "GIT_ASKPASS",
    // Graphical askpass / pinentry and desktop keyrings used by credential helpers.
    "DISPLAY",
    "WAYLAND_DISPLAY",
    "XAUTHORITY",
    "DBUS_SESSION_BUS_ADDRESS",
    // TLS trust stores (corporate CAs).
    "GIT_SSL_CAINFO",
    "GIT_SSL_CAPATH",
    "SSL_CERT_FILE",
    "SSL_CERT_DIR",
];

/// Variables that are never inherited, whatever the allowlist says (prefix match for `*`).
pub(crate) const NEVER_INHERITED: [&str; 11] = [
    "GIT_DIR",
    "GIT_WORK_TREE",
    "GIT_INDEX_FILE",
    "GIT_CONFIG*",
    "GIT_EXEC_PATH",
    "GIT_TRACE*",
    "GIT_ALTERNATE_OBJECT_DIRECTORIES",
    "GIT_OBJECT_DIRECTORY",
    "GIT_NAMESPACE",
    "GIT_COMMON_DIR",
    "GIT_CEILING_DIRECTORIES",
];

/// Variables the builder always sets (they win over extras).
pub(crate) const PINNED_ENV: [(&str, &str); 3] = [
    ("GIT_TERMINAL_PROMPT", "0"),
    ("LC_ALL", "C"),
    ("GIT_FLUSH", "1"),
];

/// Added for `read_only()` commands: git skips optional lock files (e.g. the status index
/// refresh).
pub(crate) const READ_ONLY_ENV: [(&str, &str); 1] = [("GIT_OPTIONAL_LOCKS", "0")];

/// Pinned when the trace opt-in is on: git redacts `Authorization` headers, cookies and
/// credential-bearing packet lines from every trace it writes. Cannot be inherited or overridden.
pub const TRACE_ENV: [(&str, &str); 1] = [("GIT_TRACE_REDACT", "1")];

/// How the inherited environment is filtered.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EnvPolicy {
    /// Opt-in for diagnostics: inherited `GIT_TRACE*` variables (`GIT_TRACE`, `GIT_TRACE2_EVENT`,
    /// `GIT_TRACE_CURL`, ...) reach git, and [`TRACE_ENV`] is pinned. Default false.
    pub inherit_trace: bool,
}

fn canonical(name: &str, platform: Platform) -> String {
    if platform == Platform::Win32 {
        name.to_uppercase()
    } else {
        name.to_owned()
    }
}

fn contains_key(list: &[(&str, &str)], name: &str) -> bool {
    list.iter().any(|(k, _)| *k == name)
}

fn is_proxy_name(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    [
        "http_proxy",
        "https_proxy",
        "ftp_proxy",
        "all_proxy",
        "no_proxy",
    ]
    .contains(&lower.as_str())
}

/// True for a git trace variable (`GIT_TRACE` and every `GIT_TRACE*` name).
pub(crate) fn is_trace_env_key(name: &str, platform: Platform) -> bool {
    canonical(name, platform).starts_with("GIT_TRACE")
}

/// True when an inherited variable named `name` may be passed to git on `platform`.
pub(crate) fn is_allowlisted_env_key(name: &str, platform: Platform, policy: EnvPolicy) -> bool {
    if is_trace_env_key(name, platform) {
        // Opt-in only, and never the redaction switch itself (it is pinned to on).
        return policy.inherit_trace && !contains_key(&TRACE_ENV, &canonical(name, platform));
    }
    if is_never_inherited(name, platform) {
        return false;
    }
    if is_proxy_name(name) {
        return true;
    }
    let c = canonical(name, platform);
    INHERITED_ENV_ALLOWLIST
        .iter()
        .any(|k| canonical(k, platform) == c)
}

/// True for variables that redirect git (repository, index, config, tracing, exec path).
pub(crate) fn is_never_inherited(name: &str, platform: Platform) -> bool {
    let c = canonical(name, platform);
    NEVER_INHERITED.iter().any(|pattern| {
        let p = canonical(pattern, platform);
        match p.strip_suffix('*') {
            Some(prefix) => c.starts_with(prefix),
            None => c == p,
        }
    })
}

/// The part of `inherited` that may reach a git child: allowlisted names only, never a
/// repository-redirecting `GIT_*` variable, `GIT_TRACE*` only with the opt-in, never a value
/// containing NUL. On Windows names are matched case-insensitively and keep their spelling.
pub fn filter_inherited_env(
    inherited: &BTreeMap<String, String>,
    platform: Platform,
    policy: EnvPolicy,
) -> BTreeMap<String, String> {
    inherited
        .iter()
        .filter(|(k, v)| !v.contains('\0') && is_allowlisted_env_key(k, platform, policy))
        .map(|(k, v)| (k.clone(), v.clone()))
        .collect()
}

/// The variables pinned for a command: hardening, read-only and (with the opt-in) trace.
pub(crate) fn pinned_env_for(read_only: bool, policy: EnvPolicy) -> BTreeMap<String, String> {
    let mut out: BTreeMap<String, String> = PINNED_ENV
        .iter()
        .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
        .collect();
    if read_only {
        out.extend(
            READ_ONLY_ENV
                .iter()
                .map(|(k, v)| ((*k).to_owned(), (*v).to_owned())),
        );
    }
    if policy.inherit_trace {
        out.extend(
            TRACE_ENV
                .iter()
                .map(|(k, v)| ((*k).to_owned(), (*v).to_owned())),
        );
    }
    out
}

/// True when `name` is a syntactically valid environment variable name for a child process.
pub(crate) fn is_valid_env_name(name: &str) -> bool {
    !name.is_empty() && !name.contains('=') && !name.contains('\0')
}

/// Every pinned, read-only and trace variable name.
pub(crate) fn pinned_names() -> impl Iterator<Item = &'static str> {
    PINNED_ENV
        .iter()
        .chain(READ_ONLY_ENV.iter())
        .chain(TRACE_ENV.iter())
        .map(|(k, _)| *k)
}
