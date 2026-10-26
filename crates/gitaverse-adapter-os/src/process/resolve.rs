//! Resolution of a `ProcessSpec::executable` to an absolute file, using the child's own `PATH`
//! (port of `process/resolve-executable.ts`). Nothing is inherited implicitly, so the parent's
//! `PATH` is never consulted. Paths are strings with the rules of the given platform, so the
//! Windows rules are tested on every host.

use std::collections::BTreeMap;
use std::path::Path;

use gitaverse_ports::Platform;

use crate::fs::long_path::{win32_is_absolute, win32_normalize};

/// Synchronous probes, replaceable in tests.
pub(crate) trait ExecutableProbe: Send + Sync {
    /// True when `path` is a regular file the current user may execute.
    fn is_executable_file(&self, path: &str, platform: Platform) -> bool;
}

/// Probes the real file system. On POSIX "executable" means any execute bit is set (Node's
/// `access(X_OK)` also checked the owner; reading the bits needs no `unsafe`).
pub(crate) struct LiveProbe;

impl ExecutableProbe for LiveProbe {
    fn is_executable_file(&self, path: &str, platform: Platform) -> bool {
        let Ok(meta) = std::fs::metadata(Path::new(path)) else {
            return false;
        };
        if !meta.is_file() {
            return false;
        }
        if platform == Platform::Win32 {
            return true;
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            meta.permissions().mode() & 0o111 != 0
        }
        #[cfg(not(unix))]
        {
            true
        }
    }
}

/// Case-insensitive on Windows, exact elsewhere.
pub(crate) fn env_lookup<'a>(
    env: &'a BTreeMap<String, String>,
    name: &str,
    platform: Platform,
) -> Option<&'a str> {
    if platform != Platform::Win32 {
        return env.get(name).map(String::as_str);
    }
    env.iter()
        .find(|(k, _)| k.to_uppercase() == name.to_uppercase())
        .map(|(_, v)| v.as_str())
}

/// Executable extensions tried on Windows for a bare name. Only `.exe` and `.com` are kept from
/// `PATHEXT`: batch files cannot be started without a shell.
fn windows_extensions(env: &BTreeMap<String, String>) -> Vec<String> {
    let raw = env_lookup(env, "PATHEXT", Platform::Win32).unwrap_or(".COM;.EXE");
    let exts: Vec<String> = raw
        .split(';')
        .map(|e| e.trim().to_lowercase())
        .filter(|e| e == ".exe" || e == ".com")
        .collect();
    if exts.is_empty() {
        vec![".com".to_owned(), ".exe".to_owned()]
    } else {
        exts
    }
}

/// `path.posix.normalize` of an absolute path.
fn posix_normalize(p: &str) -> String {
    let mut parts: Vec<&str> = Vec::new();
    for segment in p.split('/') {
        match segment {
            "" | "." => {}
            ".." => {
                parts.pop();
            }
            other => parts.push(other),
        }
    }
    format!("/{}", parts.join("/"))
}

fn posix_resolve(cwd: &str, p: &str) -> String {
    if p.starts_with('/') {
        posix_normalize(p)
    } else {
        posix_normalize(&format!("{cwd}/{p}"))
    }
}

fn win32_resolve(cwd: &str, p: &str) -> String {
    let has_drive = p.len() >= 2 && p.as_bytes().get(1) == Some(&b':');
    if win32_is_absolute(p) && (has_drive || p.starts_with("\\\\") || p.starts_with("//")) {
        return win32_normalize(p);
    }
    if win32_is_absolute(p) {
        // Rooted without a drive: on the drive of `cwd`.
        let drive: String = cwd.chars().take(2).collect();
        return win32_normalize(&format!("{drive}{p}"));
    }
    win32_normalize(&format!("{cwd}\\{p}"))
}

/// `path.extname` of the last segment (`""` without an extension; a leading dot does not
/// count).
fn extname(p: &str, platform: Platform) -> &str {
    let base = if platform == Platform::Win32 {
        p.rsplit(['\\', '/']).next().unwrap_or(p)
    } else {
        p.rsplit('/').next().unwrap_or(p)
    };
    match base.rfind('.') {
        Some(0) | None => "",
        Some(i) => base.get(i..).unwrap_or(""),
    }
}

/// The absolute path of `executable`, or `None` when it cannot be found.
///
/// A name containing a path separator is resolved against `cwd`; a bare name is searched on the
/// `PATH` of `env` (on Windows also with `.exe`/`.com` appended when it has no extension).
/// Empty and relative `PATH` entries are skipped: searching the current directory would let a
/// repository plant a `git` binary.
pub(crate) fn resolve_executable(
    executable: &str,
    env: &BTreeMap<String, String>,
    cwd: &str,
    platform: Platform,
    probe: &dyn ExecutableProbe,
) -> Option<String> {
    if executable.is_empty() {
        return None;
    }
    let win = platform == Platform::Win32;
    let candidates_for = |base: String| -> Vec<String> {
        if !win || !extname(&base, platform).is_empty() {
            return vec![base];
        }
        windows_extensions(env)
            .into_iter()
            .map(|ext| format!("{base}{ext}"))
            .collect()
    };
    let has_separator = if win {
        executable.contains(['\\', '/'])
    } else {
        executable.contains('/')
    };
    let is_absolute = if win {
        win32_is_absolute(executable)
    } else {
        executable.starts_with('/')
    };
    if has_separator || is_absolute {
        let absolute = if win {
            win32_resolve(cwd, executable)
        } else {
            posix_resolve(cwd, executable)
        };
        return candidates_for(absolute)
            .into_iter()
            .find(|c| probe.is_executable_file(c, platform));
    }
    let search_path = env_lookup(env, "PATH", platform).unwrap_or("");
    let separator = if win { ';' } else { ':' };
    for raw_dir in search_path.split(separator) {
        // Windows PATH entries may be quoted.
        let dir = if win {
            raw_dir
                .strip_prefix('"')
                .and_then(|d| d.strip_suffix('"'))
                .unwrap_or(raw_dir)
        } else {
            raw_dir
        };
        let absolute = if win {
            win32_is_absolute(dir)
        } else {
            dir.starts_with('/')
        };
        if dir.is_empty() || !absolute {
            continue;
        }
        let joined = if win {
            win32_normalize(&format!("{dir}\\{executable}"))
        } else {
            posix_normalize(&format!("{dir}/{executable}"))
        };
        if let Some(found) = candidates_for(joined)
            .into_iter()
            .find(|c| probe.is_executable_file(c, platform))
        {
            return Some(found);
        }
    }
    None
}
