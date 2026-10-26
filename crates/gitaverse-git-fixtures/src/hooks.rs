//! Portable git hook files (port of `hooks.ts`).

use std::fmt::Write as _;

use gitaverse_kernel::Result;
use gitaverse_ports::Platform;

use crate::error::invalid;

/// Builds a portable hook file: an `sh` script with LF line endings (git for Windows runs hooks
/// with its bundled `sh`, which rejects CRLF), a shebang when missing, and a final `exit <exit>`.
///
/// # Errors
///
/// [`ErrorCode::InvalidArgument`](gitaverse_kernel::ErrorCode::InvalidArgument) when `exit` is
/// outside `0..=255`.
pub fn build_hook_script(script: &str, exit: i32) -> Result<String> {
    if !(0..=255).contains(&exit) {
        return Err(invalid(format!(
            "hook exit status must be an integer in 0..255, got {exit}"
        )));
    }
    let mut body = script.replace("\r\n", "\n").replace('\r', "\n");
    if !body.starts_with("#!") {
        body.insert_str(0, "#!/bin/sh\n");
    }
    if !body.ends_with('\n') {
        body.push('\n');
    }
    let _ = writeln!(body, "exit {exit}");
    Ok(body)
}

/// Hook file mode: executable on POSIX; Windows has no exec bit and git runs hooks regardless.
pub fn hook_file_mode(platform: Platform) -> u32 {
    match platform {
        Platform::Win32 => 0o644,
        Platform::Linux | Platform::Darwin => 0o755,
    }
}

/// The platform this process runs on (macOS is `Darwin`, every other Unix `Linux`).
pub fn host_platform() -> Platform {
    if cfg!(windows) {
        Platform::Win32
    } else if cfg!(target_os = "macos") {
        Platform::Darwin
    } else {
        Platform::Linux
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gitaverse_kernel::ErrorCode;
    use proptest::prelude::*;

    #[test]
    fn adds_a_shebang_and_the_exit_status() {
        assert_eq!(
            build_hook_script("echo hi", 0).unwrap(),
            "#!/bin/sh\necho hi\nexit 0\n"
        );
    }

    #[test]
    fn keeps_an_existing_shebang() {
        assert_eq!(
            build_hook_script("#!/usr/bin/env bash\ntrue\n", 3).unwrap(),
            "#!/usr/bin/env bash\ntrue\nexit 3\n"
        );
    }

    #[test]
    fn is_the_windows_shim_lf_only_line_endings_even_for_crlf_input() {
        let out = build_hook_script("echo a\r\necho b\r\n", 0).unwrap();
        assert!(!out.contains('\r'));
        assert_eq!(out, "#!/bin/sh\necho a\necho b\nexit 0\n");
    }

    #[test]
    fn turns_lone_cr_into_lf() {
        assert_eq!(
            build_hook_script("a\rb", 0).unwrap(),
            "#!/bin/sh\na\nb\nexit 0\n"
        );
    }

    #[test]
    fn handles_an_empty_script() {
        assert_eq!(build_hook_script("", 1).unwrap(), "#!/bin/sh\nexit 1\n");
    }

    #[test]
    fn rejects_the_exit_status_minus_1() {
        let e = build_hook_script("true", -1).unwrap_err();
        assert_eq!(e.code(), ErrorCode::InvalidArgument);
    }

    #[test]
    fn rejects_the_exit_status_256() {
        let e = build_hook_script("true", 256).unwrap_err();
        assert_eq!(e.code(), ErrorCode::InvalidArgument);
    }

    proptest! {
        #[test]
        fn property_always_lf_only_starts_with_a_shebang_and_ends_with_the_exit_line(
            script in any::<String>(),
            exit in 0i32..=255,
        ) {
            let out = build_hook_script(&script, exit).unwrap();
            prop_assert!(!out.contains('\r'));
            prop_assert!(out.starts_with("#!"));
            let exit_line = format!("\nexit {exit}\n");
            prop_assert!(out.ends_with(&exit_line));
        }
    }

    #[test]
    fn is_executable_on_posix_and_plain_on_windows() {
        assert_eq!(hook_file_mode(Platform::Linux), 0o755);
        assert_eq!(hook_file_mode(Platform::Darwin), 0o755);
        assert_eq!(hook_file_mode(Platform::Win32), 0o644);
        assert_eq!(
            hook_file_mode(host_platform()),
            if cfg!(windows) { 0o644 } else { 0o755 }
        );
    }
}
