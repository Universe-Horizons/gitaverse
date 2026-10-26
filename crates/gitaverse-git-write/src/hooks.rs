//! `HooksCli`: client hooks in `core.hooksPath` (default `<common git dir>/hooks`), enabled and
//! disabled by renaming to and from `<name>.sample` (F-065, F-047). Port of `write/hooks.ts`.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use gitaverse_domain::RepositoryInfo;
use gitaverse_kernel::{BoxFuture, CallOptions, ErrorCode, MessageParam, Result};
use gitaverse_ports::{DirEntry, FileKind, HookInfo, HooksPort, Platform};

use crate::internal::{WriteContext, engine_error, invalid_argument, text};

/// Every hook name git runs (githooks(5), git 2.39–2.47).
pub(crate) const GIT_HOOK_NAMES: [&str; 28] = [
    "applypatch-msg",
    "pre-applypatch",
    "post-applypatch",
    "pre-commit",
    "pre-merge-commit",
    "prepare-commit-msg",
    "commit-msg",
    "post-commit",
    "pre-rebase",
    "post-checkout",
    "post-merge",
    "pre-push",
    "pre-receive",
    "update",
    "proc-receive",
    "post-receive",
    "post-update",
    "reference-transaction",
    "push-to-checkout",
    "pre-auto-gc",
    "post-rewrite",
    "sendemail-validate",
    "fsmonitor-watchman",
    "p4-changelist",
    "p4-prepare-changelist",
    "p4-post-changelist",
    "p4-pre-submit",
    "post-index-change",
];

const SAMPLE_SUFFIX: &str = ".sample";

/// True when `name` is a single, harmless path component: no separator, no `..`, no NUL or
/// other control character, no leading `.` and not empty.
pub(crate) fn is_safe_hook_name(name: &str) -> bool {
    !name.is_empty()
        && !name.starts_with('.')
        && !name.contains('/')
        && !name.contains('\\')
        && !name.contains("..")
        && !name
            .chars()
            .any(|c| matches!(c, '\u{0}'..='\u{1f}' | '\u{7f}'))
}

/// An executable bit is set, or the platform has no permission bits: git on Windows runs any
/// hook file, and `FileStat::mode` is 0 there (checked by platform too, so a port that reports
/// Windows' nominal `0o666` cannot hide every hook).
fn is_executable(mode: u32, platform: Platform) -> bool {
    platform == Platform::Win32 || mode == 0 || (mode & 0o111) != 0
}

#[derive(Default)]
struct Slot {
    active: Option<DirEntry>,
    sample: Option<DirEntry>,
}

/// Git CLI + file system implementation of [`HooksPort`].
#[derive(Debug, Clone)]
pub(crate) struct HooksCli {
    ctx: Arc<WriteContext>,
}

impl HooksCli {
    pub(crate) fn new(ctx: Arc<WriteContext>) -> Self {
        Self { ctx }
    }

    /// `core.hooksPath` (`git config --type=path`, so `~/` is expanded) resolved against the
    /// worktree root (the git directory of a bare repository), or `<common dir>/hooks`.
    pub(crate) async fn hooks_path_impl(
        &self,
        repo: &RepositoryInfo,
        opts: &CallOptions,
    ) -> Result<PathBuf> {
        let out = self
            .ctx
            .run(
                self.ctx
                    .git(repo)
                    .sub("config")
                    .flag("--type=path")
                    .flag("--get")
                    .arg("core.hooksPath")
                    .expect_exit(&[0, 1]),
                opts,
                &[],
            )
            .await?;
        let p = self.ctx.path();
        let configured = if out.exit_code == 0 {
            let t = text(&out.stdout);
            let t = t.strip_suffix('\n').unwrap_or(&t);
            t.strip_suffix('\r').unwrap_or(t).to_owned()
        } else {
            String::new()
        };
        if configured.is_empty() {
            return Ok(PathBuf::from(p.join(&[repo.common_dir.as_str(), "hooks"])));
        }
        if p.is_absolute(&configured) {
            return Ok(PathBuf::from(p.normalize(&configured)));
        }
        let base = repo.worktree.as_ref().unwrap_or(&repo.git_dir);
        Ok(PathBuf::from(p.resolve(base.as_str(), &configured)))
    }

    /// Known hooks present in the hooks directory, sorted by name (empty when it is missing).
    pub(crate) async fn list_impl(
        &self,
        repo: &RepositoryInfo,
        opts: &CallOptions,
    ) -> Result<Vec<HookInfo>> {
        let dir = self.hooks_path_impl(repo, opts).await?;
        let entries = match self.ctx.fs().read_dir(&dir, opts).await {
            Ok(e) => e,
            Err(e) if e.code() == ErrorCode::NotFound => return Ok(Vec::new()),
            Err(e) => return Err(e),
        };
        let mut names: BTreeMap<String, Slot> = BTreeMap::new();
        for e in entries {
            if e.kind == FileKind::Directory {
                continue;
            }
            let file = e.name.to_string_lossy().into_owned();
            let (name, is_sample) = match file.strip_suffix(SAMPLE_SUFFIX) {
                Some(stem) => (stem.to_owned(), true),
                None => (file.clone(), false),
            };
            if !GIT_HOOK_NAMES.contains(&name.as_str()) {
                continue;
            }
            let slot = names.entry(name).or_default();
            if is_sample {
                slot.sample = Some(e);
            } else {
                slot.active = Some(e);
            }
        }
        let p = self.ctx.path();
        let dir_text = dir.to_string_lossy().into_owned();
        let platform = self.ctx.deps().installation.platform;
        let mut out = Vec::new();
        for (name, slot) in names {
            if let Some(active) = &slot.active {
                let path = p.join(&[&dir_text, &active.name.to_string_lossy()]);
                // A dangling symbolic link reads as missing: git cannot run it either.
                if let Some(st) = self.ctx.fs().stat(Path::new(&path), opts).await? {
                    out.push(HookInfo {
                        name,
                        path: PathBuf::from(path),
                        enabled: st.kind == FileKind::File && is_executable(st.mode, platform),
                    });
                    continue;
                }
            }
            if let Some(sample) = &slot.sample {
                out.push(HookInfo {
                    name,
                    path: PathBuf::from(p.join(&[&dir_text, &sample.name.to_string_lossy()])),
                    enabled: false,
                });
            }
        }
        Ok(out)
    }

    /// Renames `<name>.sample` to `<name>` (enable) or back (disable). Idempotent: enabling an
    /// active hook or disabling a hook that only exists as a sample does nothing. Disabling a
    /// hook when a sample of the same name exists replaces that sample (git's stock samples are
    /// inert).
    async fn set_enabled_impl(
        &self,
        repo: &RepositoryInfo,
        name: &str,
        enabled: bool,
        opts: &CallOptions,
    ) -> Result<()> {
        if !is_safe_hook_name(name) {
            return Err(invalid_argument(
                "error.write.hookName",
                "A hook name must be a single file name.",
                &[],
            ));
        }
        let dir = self.hooks_path_impl(repo, opts).await?;
        let active = self.ctx.path().join(&[&dir.to_string_lossy(), name]);
        let sample = format!("{active}{SAMPLE_SUFFIX}");
        let (active, sample) = (PathBuf::from(active), PathBuf::from(sample));
        let has_active = self.ctx.fs().exists(&active, opts).await;
        let has_sample = self.ctx.fs().exists(&sample, opts).await;
        if !has_active && !has_sample {
            return Err(engine_error(
                ErrorCode::NotFound,
                "error.write.hookMissing",
                "The hook {name} does not exist.",
                Vec::new(),
                &[("name", MessageParam::from(name))],
            ));
        }
        if enabled {
            if has_active {
                return Ok(());
            }
            return self.ctx.fs().rename(&sample, &active, opts).await;
        }
        if !has_active {
            return Ok(());
        }
        self.ctx.fs().rename(&active, &sample, opts).await
    }
}

impl HooksPort for HooksCli {
    fn list<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Vec<HookInfo>>> {
        Box::pin(self.list_impl(repo, opts))
    }

    fn hooks_path<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<PathBuf>> {
        Box::pin(self.hooks_path_impl(repo, opts))
    }

    fn set_enabled<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        name: &'a str,
        enabled: bool,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<()>> {
        Box::pin(self.set_enabled_impl(repo, name, enabled, opts))
    }
}
