//! Port of the `resolveExecutable` cases of `process/process.test.ts`.

#![allow(
    clippy::assert_is_empty,
    reason = "plain emptiness assertions read best in tests (as in gitaverse-testing)"
)]

use std::collections::BTreeMap;
use std::sync::Mutex;

use gitaverse_ports::Platform;

use super::resolve::{ExecutableProbe, LiveProbe, env_lookup, resolve_executable};
use crate::internal::lock;

/// Knows a fixed set of executable files and records every probe.
struct ProbeOf {
    files: Vec<String>,
    probed: Mutex<Vec<String>>,
}

impl ProbeOf {
    fn new(files: &[&str]) -> Self {
        Self {
            files: files.iter().map(|f| (*f).to_owned()).collect(),
            probed: Mutex::new(Vec::new()),
        }
    }

    fn probed(&self) -> Vec<String> {
        lock(&self.probed).clone()
    }
}

impl ExecutableProbe for ProbeOf {
    fn is_executable_file(&self, path: &str, _platform: Platform) -> bool {
        lock(&self.probed).push(path.to_owned());
        self.files.iter().any(|f| f == path)
    }
}

fn env(pairs: &[(&str, &str)]) -> BTreeMap<String, String> {
    pairs
        .iter()
        .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
        .collect()
}

fn resolve(
    exe: &str,
    e: &[(&str, &str)],
    cwd: &str,
    p: Platform,
    probe: &ProbeOf,
) -> Option<String> {
    resolve_executable(exe, &env(e), cwd, p, probe)
}

#[test]
fn posix_searches_the_path_of_the_child_env_in_order() {
    let probe = ProbeOf::new(&["/usr/bin/git", "/opt/git/bin/git"]);
    assert_eq!(
        resolve(
            "git",
            &[("PATH", "/opt/git/bin:/usr/bin")],
            "/work",
            Platform::Linux,
            &probe
        )
        .as_deref(),
        Some("/opt/git/bin/git")
    );
    assert_eq!(
        resolve(
            "git",
            &[("PATH", "/usr/bin")],
            "/w",
            Platform::Linux,
            &probe
        )
        .as_deref(),
        Some("/usr/bin/git")
    );
}

#[test]
fn posix_never_searches_empty_or_relative_path_entries() {
    let probe = ProbeOf::new(&["/work/git", "/work/bin/git"]);
    assert_eq!(
        resolve(
            "git",
            &[("PATH", ":bin:.")],
            "/work",
            Platform::Linux,
            &probe
        ),
        None
    );
    assert!(probe.probed().is_empty());
}

#[test]
fn posix_missing_path_means_not_found_path_lookup_is_case_sensitive() {
    let probe = ProbeOf::new(&["/usr/bin/git"]);
    assert_eq!(resolve("git", &[], "/w", Platform::Linux, &probe), None);
    assert_eq!(
        resolve(
            "git",
            &[("Path", "/usr/bin")],
            "/w",
            Platform::Linux,
            &probe
        ),
        None
    );
    assert_eq!(
        resolve("", &[("PATH", "/usr/bin")], "/w", Platform::Linux, &probe),
        None
    );
}

#[test]
fn posix_names_with_a_slash_resolve_against_cwd() {
    let probe = ProbeOf::new(&["/work/tools/run", "/abs/x"]);
    assert_eq!(
        resolve("./tools/run", &[], "/work", Platform::Linux, &probe).as_deref(),
        Some("/work/tools/run")
    );
    assert_eq!(
        resolve("/abs/x", &[], "/work", Platform::Linux, &probe).as_deref(),
        Some("/abs/x")
    );
    assert_eq!(
        resolve("/abs/missing", &[], "/work", Platform::Linux, &probe),
        None
    );
}

#[test]
fn windows_case_insensitive_path_quoted_entries_and_exe_com_from_pathext() {
    let probe = ProbeOf::new(&[r"C:\Program Files\Git\cmd\git.exe"]);
    let e = [
        ("Path", r#"C:\Windows;"C:\Program Files\Git\cmd""#),
        ("PATHEXT", ".COM;.EXE;.BAT;.CMD"),
    ];
    assert_eq!(
        resolve("git", &e, r"C:\w", Platform::Win32, &probe).as_deref(),
        Some(r"C:\Program Files\Git\cmd\git.exe")
    );
    assert!(!probe.probed().iter().any(|p| {
        std::path::Path::new(p)
            .extension()
            .is_some_and(|e| e.eq_ignore_ascii_case("bat") || e.eq_ignore_ascii_case("cmd"))
    }));
}

#[test]
fn windows_an_explicit_extension_is_used_as_is_default_extensions_without_pathext() {
    let probe = ProbeOf::new(&[r"C:\bin\tool.exe", r"C:\bin\other.com"]);
    assert_eq!(
        resolve(
            "tool.exe",
            &[("PATH", r"C:\bin")],
            r"C:\",
            Platform::Win32,
            &probe
        )
        .as_deref(),
        Some(r"C:\bin\tool.exe")
    );
    assert_eq!(
        resolve(
            "other",
            &[("PATH", r"C:\bin")],
            r"C:\",
            Platform::Win32,
            &probe
        )
        .as_deref(),
        Some(r"C:\bin\other.com")
    );
    assert_eq!(
        resolve(
            "other",
            &[("PATH", r"C:\bin"), ("PATHEXT", ".BAT")],
            r"C:\",
            Platform::Win32,
            &probe
        )
        .as_deref(),
        Some(r"C:\bin\other.com")
    );
}

#[test]
fn windows_drive_letter_and_backslash_paths_resolve_against_cwd() {
    let probe = ProbeOf::new(&[r"D:\repo\tools\x.exe", r"C:\Git\bin\git.exe"]);
    assert_eq!(
        resolve(r"tools\x", &[], r"D:\repo", Platform::Win32, &probe).as_deref(),
        Some(r"D:\repo\tools\x.exe")
    );
    assert_eq!(
        resolve(
            "C:/Git/bin/git.exe",
            &[],
            r"D:\repo",
            Platform::Win32,
            &probe
        )
        .as_deref(),
        Some(r"C:\Git\bin\git.exe")
    );
}

#[test]
fn env_lookup_honours_the_platform_rules() {
    let e = env(&[("Path", "x")]);
    assert_eq!(env_lookup(&e, "PATH", Platform::Win32), Some("x"));
    assert_eq!(env_lookup(&e, "PATH", Platform::Linux), None);
    assert_eq!(env_lookup(&env(&[]), "constructor", Platform::Linux), None);
    assert_eq!(env_lookup(&env(&[]), "PATH", Platform::Win32), None);
}

#[test]
fn uses_the_real_file_system_by_default() {
    let dir = tempfile::tempdir().unwrap();
    let base = dir.path().to_string_lossy().into_owned();
    let exe = dir.path().join("tool");
    std::fs::write(&exe, "#!/bin/sh\n").unwrap();
    std::fs::write(dir.path().join("plain"), "").unwrap();
    std::fs::create_dir(dir.path().join("dir")).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        std::fs::set_permissions(&exe, std::fs::Permissions::from_mode(0o755)).unwrap();
        std::fs::set_permissions(
            dir.path().join("plain"),
            std::fs::Permissions::from_mode(0o644),
        )
        .unwrap();
    }
    let path = env(&[("PATH", base.as_str())]);
    if cfg!(unix) {
        assert_eq!(
            resolve_executable("tool", &path, "/", Platform::Linux, &LiveProbe).as_deref(),
            Some(exe.to_string_lossy().as_ref())
        );
        assert_eq!(
            resolve_executable("plain", &path, "/", Platform::Linux, &LiveProbe),
            None
        );
    }
    assert_eq!(
        resolve_executable("dir", &path, "/", Platform::Linux, &LiveProbe),
        None
    );
}
