//! A one-shot `SSH_ASKPASS` helper, so that a passphrase reaches `ssh-keygen` without ever
//! being part of argv. The script prints the value of an environment variable of the child and
//! is deleted right after the call. Port of `askpass.ts`.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use gitaverse_kernel::{AppError, BoxFuture, ErrorCode, Message, Result};
use gitaverse_ports::Platform;

use crate::js::random_hex;

/// Name of the child environment variable the script prints.
pub const PASSPHRASE_VARIABLE: &str = "GITAVERSE_SSH_PASSPHRASE";

type Dispose = Box<dyn FnOnce() + Send>;

/// A created helper. [`dispose`](Self::dispose) removes it (never fails, idempotent); dropping
/// an undisposed script disposes it.
pub struct AskpassScript {
    path: PathBuf,
    dispose: Option<Dispose>,
}

impl std::fmt::Debug for AskpassScript {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AskpassScript")
            .field("path", &self.path)
            .field("disposed", &self.dispose.is_none())
            .finish()
    }
}

impl AskpassScript {
    /// A script at `path` whose clean-up is `dispose` (run once).
    pub fn new(path: PathBuf, dispose: impl FnOnce() + Send + 'static) -> Self {
        Self {
            path,
            dispose: Some(Box::new(dispose)),
        }
    }

    /// Absolute path of the executable script.
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Removes the script; later calls do nothing.
    pub fn dispose(&mut self) {
        if let Some(dispose) = self.dispose.take() {
            dispose();
        }
    }
}

impl Drop for AskpassScript {
    fn drop(&mut self) {
        self.dispose();
    }
}

/// Creates the helper under a temporary directory for a platform. Replaceable for tests (TS
/// `AskpassFactory`).
pub type AskpassFactory =
    Arc<dyn Fn(PathBuf, Platform) -> BoxFuture<'static, Result<AskpassScript>> + Send + Sync>;

/// The factory [`create_temp_askpass`] backs.
pub fn default_askpass_factory() -> AskpassFactory {
    Arc::new(|tmp_dir, platform| Box::pin(async move { create_temp_askpass(&tmp_dir, platform) }))
}

/// The script text: POSIX `sh`, or a Windows batch file using delayed expansion. It names the
/// variable, never the value.
pub fn askpass_script_text(platform: Platform) -> String {
    if platform == Platform::Win32 {
        format!("@echo off\r\nsetlocal enabledelayedexpansion\r\necho(!{PASSPHRASE_VARIABLE}!\r\n")
    } else {
        format!("#!/bin/sh\nprintf '%s\\n' \"${PASSPHRASE_VARIABLE}\"\n")
    }
}

fn askpass_error(cause: &std::io::Error) -> AppError {
    AppError::new(
        ErrorCode::Io,
        Message::new(
            "error.ssh.askpass",
            "Could not prepare the passphrase helper for ssh-keygen.",
        ),
    )
    .with_cause(cause)
}

#[cfg(unix)]
fn create_private_dir(path: &Path) -> std::io::Result<()> {
    use std::os::unix::fs::DirBuilderExt as _;
    fs::DirBuilder::new().mode(0o700).create(path)
}

#[cfg(not(unix))]
fn create_private_dir(path: &Path) -> std::io::Result<()> {
    fs::DirBuilder::new().create(path)
}

#[cfg(unix)]
fn write_executable(path: &Path, text: &str) -> std::io::Result<()> {
    use std::io::Write as _;
    use std::os::unix::fs::OpenOptionsExt as _;
    let mut file = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o700)
        .open(path)?;
    file.write_all(text.as_bytes())?;
    file.sync_all()
}

#[cfg(not(unix))]
fn write_executable(path: &Path, text: &str) -> std::io::Result<()> {
    use std::io::Write as _;
    let mut file = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(path)?;
    file.write_all(text.as_bytes())?;
    file.sync_all()
}

/// Creates a private directory (`0700` on POSIX, like `mkdtemp`) under `tmp_dir` holding one
/// executable script for `platform`.
///
/// The file operations are synchronous: a directory, about 60 bytes and their removal (TS used
/// `node:fs/promises`; this crate has no blocking pool).
///
/// # Errors
///
/// `Io` when the directory or the script cannot be created (nothing is left behind).
pub fn create_temp_askpass(tmp_dir: &Path, platform: Platform) -> Result<AskpassScript> {
    let prefix = format!("gitaverse-askpass-{}-", random_hex(4));
    let mut created = None;
    let mut last_error = None;
    for _ in 0..16 {
        let dir = tmp_dir.join(format!("{prefix}{}", random_hex(3)));
        match create_private_dir(&dir) {
            Ok(()) => {
                created = Some(dir);
                break;
            }
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => last_error = Some(e),
            Err(e) => return Err(askpass_error(&e)),
        }
    }
    let Some(dir) = created else {
        let e = last_error.unwrap_or_else(|| std::io::Error::other("no temporary name"));
        return Err(askpass_error(&e));
    };
    let name = if platform == Platform::Win32 {
        "askpass.cmd"
    } else {
        "askpass.sh"
    };
    let path = dir.join(name);
    if let Err(e) = write_executable(&path, &askpass_script_text(platform)) {
        let _ = fs::remove_dir_all(&dir);
        return Err(askpass_error(&e));
    }
    Ok(AskpassScript::new(path, move || {
        // Best effort: the directory is private and holds no secret.
        let _ = fs::remove_dir_all(&dir);
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn posix_a_sh_script_printing_the_variable_never_the_value() {
        let t = askpass_script_text(Platform::Linux);
        assert!(t.starts_with("#!/bin/sh\n"));
        assert!(t.contains(&format!("\"${PASSPHRASE_VARIABLE}\"")));
        assert_eq!(
            t,
            "#!/bin/sh\nprintf '%s\\n' \"$GITAVERSE_SSH_PASSPHRASE\"\n"
        );
    }

    #[test]
    fn windows_a_batch_file_with_delayed_expansion_and_crlf() {
        let t = askpass_script_text(Platform::Win32);
        assert!(t.contains("enabledelayedexpansion"));
        assert!(t.contains(&format!("!{PASSPHRASE_VARIABLE}!")));
        assert!(t.contains("\r\n"));
    }

    #[cfg(unix)]
    #[test]
    fn keeps_the_directory_private_0700() {
        use std::os::unix::fs::PermissionsExt as _;
        let tmp = tempfile::tempdir().unwrap();
        let mut script = create_temp_askpass(tmp.path(), Platform::Linux).unwrap();
        let dir = script.path().parent().unwrap().to_path_buf();
        assert_eq!(
            fs::metadata(&dir).unwrap().permissions().mode() & 0o777,
            0o700
        );
        assert!(
            dir.file_name()
                .unwrap()
                .to_string_lossy()
                .starts_with("gitaverse-askpass-")
        );
        script.dispose();
        assert!(!dir.exists());
    }

    #[test]
    fn fails_with_io_when_the_temp_directory_is_unusable() {
        let tmp = tempfile::tempdir().unwrap();
        let missing = tmp
            .path()
            .join("definitely")
            .join("not")
            .join("a")
            .join("dir");
        let e = create_temp_askpass(&missing, Platform::Linux).unwrap_err();
        assert_eq!(e.code(), ErrorCode::Io);
    }

    #[test]
    fn dropping_an_undisposed_script_disposes_it_once() {
        let count = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let seen = Arc::clone(&count);
        let mut script = AskpassScript::new(PathBuf::from("/a"), move || {
            seen.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        });
        script.dispose();
        script.dispose();
        drop(script);
        assert_eq!(count.load(std::sync::atomic::Ordering::SeqCst), 1);
    }
}
