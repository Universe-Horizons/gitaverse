//! Port of `shell.test.ts`.

use std::path::{Path, PathBuf};

use gitaverse_ports::{Platform, ShellSpec};
use gitaverse_testing::{FakeEnv, FakeEnvOptions};

use super::*;

fn env_of(platform: Platform, vars: &[(&str, &str)]) -> FakeEnv {
    FakeEnv::with_options(FakeEnvOptions {
        platform: Some(platform),
        vars: vars
            .iter()
            .map(|(k, v)| ((*k).to_owned(), Some((*v).to_owned())))
            .collect(),
        ..FakeEnvOptions::default()
    })
}

#[test]
fn linux_shell_when_absolute_else_bin_bash() {
    assert_eq!(
        select_shell(&env_of(Platform::Linux, &[("SHELL", "/usr/bin/fish")])),
        ShellSpec {
            executable: PathBuf::from("/usr/bin/fish"),
            args: Vec::new(),
        }
    );
    assert_eq!(
        select_shell(&env_of(Platform::Linux, &[])).executable,
        Path::new("/bin/bash")
    );
}

#[test]
fn darwin_shell_or_bin_zsh() {
    assert_eq!(
        select_shell(&env_of(Platform::Darwin, &[])).executable,
        Path::new("/bin/zsh")
    );
    assert_eq!(
        select_shell(&env_of(Platform::Darwin, &[("SHELL", "/bin/bash")])).executable,
        Path::new("/bin/bash")
    );
}

#[test]
fn win32_comspec_any_case_when_absolute_else_powershell_exe() {
    let e = env_of(
        Platform::Win32,
        &[("ComSpec", "C:\\Windows\\System32\\cmd.exe")],
    );
    assert_eq!(
        select_shell(&e).executable,
        Path::new("C:\\Windows\\System32\\cmd.exe")
    );
    assert_eq!(
        select_shell(&env_of(Platform::Win32, &[])).executable,
        Path::new("powershell.exe")
    );
}

/// `it.each` with 5 rows.
#[test]
fn ignores_an_unusable_shell_j() {
    for v in ["", "bash", "./sh", "relative/zsh", "/bin/sh\0evil"] {
        assert_eq!(
            select_shell(&env_of(Platform::Linux, &[("SHELL", v)])).executable,
            Path::new("/bin/bash"),
            "{v:?}"
        );
    }
}

#[test]
fn does_not_accept_a_posix_path_as_comspec_on_win32() {
    assert_eq!(
        select_shell(&env_of(Platform::Win32, &[("COMSPEC", "/bin/sh")])).executable,
        Path::new("powershell.exe")
    );
}

#[test]
fn accepts_drive_paths_with_either_separator_and_unc_paths_as_comspec() {
    for v in ["C:/w/cmd.exe", "d:\\cmd.exe", "\\\\server\\share\\cmd.exe"] {
        assert_eq!(
            select_shell(&env_of(Platform::Win32, &[("COMSPEC", v)])).executable,
            Path::new(v)
        );
    }
    for v in ["C:cmd.exe", "1:\\cmd.exe", "\\cmd.exe"] {
        assert_eq!(
            select_shell(&env_of(Platform::Win32, &[("COMSPEC", v)])).executable,
            Path::new("powershell.exe"),
            "{v}"
        );
    }
}
