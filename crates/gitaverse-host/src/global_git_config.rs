//! [`HostGlobalGitConfig`]: the profile service's access to the user's global git config
//! (F-141), `git config --global` through the core's git runner. It is what makes the profile
//! identity sync work and what seeds the first profile from the identity commits already use.
//!
//! Only the identity keys (`user.name`, `user.email`, `user.signingkey`, `gpg.format`) can be
//! written; `gpg.format` names a signing format, it does not run a program. Reads do not
//! follow `include`/`includeIf`, so what is read (and saved for a rollback) is exactly
//! the file that is written. The commands go through the same decorated executor as every other
//! git call, with the same environment allowlist; values are never logged.

use std::sync::Arc;
use std::time::Duration;

use gitaverse_application::{GlobalGitConfig, IDENTITY_CONFIG_KEYS};
use gitaverse_git_exec::{GitCommandBuilder, GitInstallation, GitOutput, GitRunner, RunOptions};
use gitaverse_kernel::{AppError, BoxFuture, CallOptions, ErrorCode, Message, Result};

/// How long one `git config --global` may take. Reading or writing a small file is instant; the
/// first profile load waits for the read while the core starts, so a stuck git (a hung
/// credential or file-system layer) must not hold the start for git's default deadline.
const GLOBAL_CONFIG_TIMEOUT: Duration = Duration::from_secs(10);

/// [`GlobalGitConfig`] over `git config --global` run by the core's runner.
pub struct HostGlobalGitConfig {
    installation: GitInstallation,
    runner: Arc<dyn GitRunner>,
}

impl std::fmt::Debug for HostGlobalGitConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("HostGlobalGitConfig")
            .finish_non_exhaustive()
    }
}

impl HostGlobalGitConfig {
    /// The global config of the user running `installation`'s git through `runner`.
    pub fn new(installation: GitInstallation, runner: Arc<dyn GitRunner>) -> Self {
        Self {
            installation,
            runner,
        }
    }

    fn command(&self) -> GitCommandBuilder {
        GitCommandBuilder::new(None, &self.installation)
            .sub("config")
            .flag("--global")
            .timeout(GLOBAL_CONFIG_TIMEOUT)
    }

    async fn run(&self, b: &GitCommandBuilder, opts: &CallOptions) -> Result<GitOutput> {
        opts.cancel.check()?;
        let cmd = b.try_build()?;
        self.runner
            .run(&cmd, RunOptions::default(), opts)
            .await
            .map_err(locked_as_io)
    }

    async fn get_impl(&self, key: &str, opts: &CallOptions) -> Result<Option<String>> {
        check_key(key, false)?;
        let b = self
            .command()
            .read_only()
            .flag("-z")
            .flag("--get")
            .arg(key)
            // 1: the key is not set.
            .expect_exit(&[0, 1]);
        let out = self.run(&b, opts).await?;
        if out.exit_code == 1 {
            return Ok(None);
        }
        let text = String::from_utf8_lossy(&out.stdout);
        Ok(Some(text.strip_suffix('\0').unwrap_or(&text).to_owned()))
    }

    async fn set_impl(&self, key: &str, value: &str, opts: &CallOptions) -> Result<()> {
        check_key(key, true)?;
        if value.contains('\0') {
            return Err(invalid(Message::new(
                "error.host.globalGitConfig.value",
                "A git config value must not contain NUL.",
            )));
        }
        // `--replace-all`: a key set more than once (two `[user]` sections, say) would otherwise
        // make git refuse ("cannot overwrite multiple values", exit 5). Reads take the last
        // value and unsets remove them all, so a write replaces them all.
        let b = self.command().flag("--replace-all").arg(key).arg(value);
        self.run(&b, opts).await.map(|_| ())
    }

    async fn unset_impl(&self, key: &str, opts: &CallOptions) -> Result<()> {
        check_key(key, true)?;
        let b = self
            .command()
            .flag("--unset-all")
            .arg(key)
            // 5: the key was not set, which is what the caller wants.
            .expect_exit(&[0, 5]);
        self.run(&b, opts).await.map(|_| ())
    }
}

fn invalid(message: Message) -> AppError {
    AppError::new(ErrorCode::InvalidArgument, message)
}

/// Writes are limited to the identity keys; reads to plain `section.name` keys.
fn check_key(key: &str, write: bool) -> Result<()> {
    let identity = IDENTITY_CONFIG_KEYS.iter().any(|k| k.as_str() == key);
    let plain = !key.is_empty()
        && !key.starts_with('-')
        && key.contains('.')
        && key
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-'));
    if identity || (!write && plain) {
        return Ok(());
    }
    Err(invalid(
        Message::new(
            "error.host.globalGitConfig.key",
            "Gitaverse does not change the git setting \"{key}\".",
        )
        .with_param("key", key.chars().take(100).collect::<String>()),
    ))
}

/// A locked config file is an I/O condition here, not a locked index (as the read engine's
/// config port reports it).
fn locked_as_io(e: AppError) -> AppError {
    if e.code() != ErrorCode::IndexLocked {
        return e;
    }
    AppError::new(
        ErrorCode::Io,
        Message::new(
            "error.readEngine.config.locked",
            "The configuration file is locked by another process.",
        ),
    )
    .retryable(true)
    .with_cause(&e)
}

impl GlobalGitConfig for HostGlobalGitConfig {
    fn get<'a>(
        &'a self,
        key: &'a str,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Option<String>>> {
        Box::pin(self.get_impl(key, opts))
    }

    fn set<'a>(
        &'a self,
        key: &'a str,
        value: &'a str,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<()>> {
        Box::pin(self.set_impl(key, value, opts))
    }

    fn unset<'a>(&'a self, key: &'a str, opts: &'a CallOptions) -> BoxFuture<'a, Result<()>> {
        Box::pin(self.unset_impl(key, opts))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_identity_keys_are_written() {
        for key in ["user.name", "user.email", "user.signingkey", "gpg.format"] {
            assert!(check_key(key, true).is_ok(), "{key}");
        }
        for key in ["core.editor", "credential.helper", "", "-x", "user"] {
            assert_eq!(
                check_key(key, true).unwrap_err().code(),
                ErrorCode::InvalidArgument,
                "{key}"
            );
        }
        assert!(check_key("core.editor", false).is_ok());
        assert!(check_key("--get-all", false).is_err());
    }
}
