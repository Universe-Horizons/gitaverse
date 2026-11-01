//! Environment of a pty shell: an allowlist of the inherited variables plus explicit extras
//! (port of `pty-env.ts`).

use std::collections::BTreeMap;

use gitaverse_kernel::{AppError, ErrorCode, Message, Result};
use gitaverse_ports::{EnvPort, Platform};

/// Inherited variables passed to the shell (besides the `LC_*` family).
const EXACT: [&str; 38] = [
    "PATH",
    "HOME",
    "USER",
    "LOGNAME",
    "SHELL",
    "LANG",
    "LANGUAGE",
    "TZ",
    "TMPDIR",
    "DISPLAY",
    "WAYLAND_DISPLAY",
    "XDG_RUNTIME_DIR",
    "XDG_DATA_DIRS",
    "XDG_CONFIG_HOME",
    "COLORTERM",
    "COMSPEC",
    "PATHEXT",
    "SYSTEMROOT",
    "SYSTEMDRIVE",
    "WINDIR",
    "USERPROFILE",
    "USERNAME",
    "USERDOMAIN",
    "APPDATA",
    "LOCALAPPDATA",
    "PROGRAMDATA",
    "PROGRAMFILES",
    "PROGRAMFILES(X86)",
    "PROGRAMW6432",
    "COMMONPROGRAMFILES",
    "ALLUSERSPROFILE",
    "TEMP",
    "TMP",
    "HOMEDRIVE",
    "HOMEPATH",
    "NUMBER_OF_PROCESSORS",
    "PROCESSOR_ARCHITECTURE",
    "OS",
];

/// The terminal type every shell gets unless an extra variable overrides it.
pub const PTY_TERM: &str = "xterm-256color";

/// True for variable names that are passed from the host environment to the shell: the fixed
/// allowlist and the `LC_*` family. `case_insensitive` (Windows) compares in upper case; POSIX
/// names are case-sensitive, so `path` is not `PATH`.
pub fn is_allowed_inherited(name: &str, case_insensitive: bool) -> bool {
    let upper;
    let n = if case_insensitive {
        upper = name.to_uppercase();
        upper.as_str()
    } else {
        name
    };
    EXACT.contains(&n) || n.starts_with("LC_")
}

fn invalid(what: &str) -> AppError {
    AppError::new(
        ErrorCode::InvalidArgument,
        Message::new("pty.env.invalid", "Invalid terminal environment: {what}.")
            .with_param("what", what),
    )
}

/// Builds the complete shell environment from the allowlisted inherited variables of `env`,
/// `TERM=xterm-256color`, and `extra` on top (extras win; on Windows an extra replaces every
/// inherited spelling of its name). The Anthropic credentials
/// ([`SCRUBBED_VARS`](gitaverse_kernel::env::SCRUBBED_VARS)) are removed last, so not even an
/// extra brings them back.
///
/// # Errors
///
/// `InvalidArgument` when an extra name is empty or contains `=` or NUL, or a value contains
/// NUL. The message names only the offending variable, never a value.
pub fn build_pty_env(
    env: &dyn EnvPort,
    extra: &BTreeMap<String, String>,
) -> Result<BTreeMap<String, String>> {
    let win = env.platform() == Platform::Win32;
    let mut out: BTreeMap<String, String> = env
        .inherited()
        .iter()
        .filter(|(name, value)| is_allowed_inherited(name, win) && !value.contains('\0'))
        .map(|(name, value)| (name.clone(), value.clone()))
        .collect();
    out.insert("TERM".to_owned(), PTY_TERM.to_owned());
    for (name, value) in extra {
        if name.is_empty() || name.contains('=') || name.contains('\0') {
            return Err(invalid(
                "variable names must be non-empty and contain no \"=\" or NUL",
            ));
        }
        if value.contains('\0') {
            return Err(invalid(&format!(
                "the value of {name} must be a string without NUL"
            )));
        }
        if win {
            let upper = name.to_uppercase();
            out.retain(|k, _| k.to_uppercase() != upper);
        }
        out.insert(name.clone(), value.clone());
    }
    gitaverse_kernel::env::scrub_env(&mut out);
    Ok(out)
}

#[cfg(test)]
mod tests;
