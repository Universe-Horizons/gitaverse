//! The environment of a `git credential` child: the ADR-0002 (amendment 2026-10-21,
//! architecture.md §11) allowlist of inherited variables, then the caller's explicit extras,
//! then the pinned variables. Port of `git-env.ts`.
//!
//! This mirrors `gitaverse-git-exec`'s `INHERITED_ENV_ALLOWLIST`, which this crate may not
//! depend on (rust-port-plan.md §3). Keeping the same allowlist means a helper sees the same
//! environment here as it does when `git fetch` or `git push` run it through the executor.
//! Change both together; any change is a security review.

use std::collections::BTreeMap;

use gitaverse_ports::Platform;

/// Inherited variables that reach git (exact names; `*_proxy` is handled separately).
pub(crate) const ALLOWLIST: [&str; 28] = [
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
    "GNUPGHOME",
    "SSH_AUTH_SOCK",
    "GIT_SSH",
    "GIT_SSH_COMMAND",
    "GIT_SSH_VARIANT",
    "SSH_ASKPASS",
    "SSH_ASKPASS_REQUIRE",
    "GIT_ASKPASS",
    "DISPLAY",
    "WAYLAND_DISPLAY",
    "XAUTHORITY",
    "DBUS_SESSION_BUS_ADDRESS",
    "GIT_SSL_CAINFO",
    "GIT_SSL_CAPATH",
    "SSL_CERT_FILE",
    "SSL_CERT_DIR",
];

/// Variables pinned for every `git credential` call; they win over extras and inherited ones.
pub(crate) const PINNED_GIT_ENV: [(&str, &str); 2] =
    [("GIT_TERMINAL_PROMPT", "0"), ("LC_ALL", "C")];

fn is_proxy(name: &str) -> bool {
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

/// Builds the child environment. Inherited: allowlisted names only, never a value containing
/// NUL (so `GIT_DIR`, `GIT_CONFIG*`, `GIT_TRACE*`, `GIT_EXEC_PATH`, ... never redirect git).
/// Extras replace an inherited variable of the same name; pinned variables replace both. On
/// Windows names compare case-insensitively and a replaced variable is not duplicated under
/// another casing (the last spelling wins).
pub(crate) fn git_child_env(
    inherited: &BTreeMap<String, String>,
    extras: &BTreeMap<String, String>,
    platform: Platform,
) -> BTreeMap<String, String> {
    let fold = platform == Platform::Win32;
    let canon = |n: &str| -> String { if fold { n.to_uppercase() } else { n.to_owned() } };
    let allowed: Vec<String> = ALLOWLIST.iter().map(|n| canon(n)).collect();
    let mut out: BTreeMap<String, (String, String)> = BTreeMap::new();
    let mut put = |k: &str, v: &str| {
        out.insert(canon(k), (k.to_owned(), v.to_owned()));
    };
    for (k, v) in inherited {
        if v.contains('\0') {
            continue;
        }
        if allowed.contains(&canon(k)) || is_proxy(k) {
            put(k, v);
        }
    }
    for (k, v) in extras {
        put(k, v);
    }
    for (k, v) in PINNED_GIT_ENV {
        put(k, v);
    }
    out.into_values().collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn map(pairs: &[(&str, &str)]) -> BTreeMap<String, String> {
        pairs
            .iter()
            .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
            .collect()
    }

    #[test]
    fn proxies_of_any_casing_are_inherited_and_other_names_are_not() {
        let env = git_child_env(
            &map(&[
                ("https_proxy", "a"),
                ("NO_PROXY", "b"),
                ("socks_proxy", "c"),
                ("Path", "d"),
            ]),
            &BTreeMap::new(),
            Platform::Linux,
        );
        assert_eq!(
            env.keys().map(String::as_str).collect::<Vec<_>>(),
            ["GIT_TERMINAL_PROMPT", "LC_ALL", "NO_PROXY", "https_proxy"]
        );
    }
}
