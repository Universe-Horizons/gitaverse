//! Default shell per platform (port of `shell.ts`).

use std::path::PathBuf;

use gitaverse_ports::{EnvPort, Platform, ShellSpec};

/// `C:\` or `C:/` drive paths and `\\` UNC paths.
fn win_absolute(p: &str) -> bool {
    let b = p.as_bytes();
    let drive = matches!(b, [letter, b':', sep, ..] if letter.is_ascii_alphabetic() && (*sep == b'\\' || *sep == b'/'));
    drive || p.starts_with("\\\\")
}

fn posix_absolute(p: &str) -> bool {
    p.starts_with('/')
}

fn usable(v: Option<String>, is_absolute: fn(&str) -> bool) -> Option<String> {
    v.filter(|v| !v.is_empty() && !v.contains('\0') && is_absolute(v))
}

/// The user's shell: `$SHELL` when it is an absolute path (POSIX), `%COMSPEC%` when it is an
/// absolute Windows path (Windows), else `/bin/zsh` (macOS), `/bin/bash` (Linux) or
/// `powershell.exe` (Windows). Interactive and login behaviour is left to the shell's own
/// defaults, so no arguments are passed.
pub fn select_shell(env: &dyn EnvPort) -> ShellSpec {
    let executable = match env.platform() {
        Platform::Win32 => {
            usable(env.get("COMSPEC"), win_absolute).unwrap_or_else(|| "powershell.exe".into())
        }
        Platform::Darwin => {
            usable(env.get("SHELL"), posix_absolute).unwrap_or_else(|| "/bin/zsh".into())
        }
        Platform::Linux => {
            usable(env.get("SHELL"), posix_absolute).unwrap_or_else(|| "/bin/bash".into())
        }
    };
    ShellSpec {
        executable: PathBuf::from(executable),
        args: Vec::new(),
    }
}

#[cfg(test)]
mod tests;
