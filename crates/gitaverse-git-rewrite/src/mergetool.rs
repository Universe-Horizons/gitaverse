//! `MergeToolCli`: launches an external merge tool on one conflicted file (F-097), the way
//! `git mergetool` does but without a shell: the base, ours and theirs stages are written to
//! temporary files next to the git directory, the tool runs with an argument template, and the
//! temporary files are removed when it exits. (`git mergetool` itself is not on the subcommand
//! allowlist: it runs configured shell strings.) Port of `rewrite/mergetool.ts`.

use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use futures_lite::{StreamExt, future};
use gitaverse_domain::{ConflictKind, RepoRelativePath, RepositoryInfo};
use gitaverse_git_exec::ObjectReadOptions;
use gitaverse_git_write::internal::aborted;
use gitaverse_kernel::{BoxFuture, BoxStream, CallOptions, ErrorCode, Result};
use gitaverse_ports::{
    ConflictEntryType, KillMode, MergeToolCommand, MergeToolPort, MergeToolResult,
    ProcessSpawnerPort, ProcessSpec, ProcessStdin, RemoveOptions, StageInfo,
};

use crate::conflicts::{check_paths, not_conflicted};
use crate::context::{RewriteContext, bare_error, engine_error, invalid_argument};

/// Largest stage the tool is given (bigger files are refused, not truncated).
pub const MERGE_TOOL_MAX_BYTES: u64 = 256 * 1024 * 1024;

/// Placeholders of a [`MergeToolCommand`] argument template.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct MergeToolFiles {
    /// `$BASE`: the common ancestor's version.
    pub base: String,
    /// `$LOCAL`: ours.
    pub local: String,
    /// `$REMOTE`: theirs.
    pub remote: String,
    /// `$MERGED`: the worktree file.
    pub merged: String,
}

impl MergeToolFiles {
    fn get(&self, name: &str) -> Option<&str> {
        match name {
            "BASE" => Some(&self.base),
            "LOCAL" => Some(&self.local),
            "REMOTE" => Some(&self.remote),
            "MERGED" => Some(&self.merged),
            _ => None,
        }
    }
}

/// The TS name of a conflict kind (`details.kind`).
fn conflict_kind_name(kind: ConflictKind) -> &'static str {
    match kind {
        ConflictKind::BothDeleted => "bothDeleted",
        ConflictKind::AddedByUs => "addedByUs",
        ConflictKind::DeletedByThem => "deletedByThem",
        ConflictKind::AddedByThem => "addedByThem",
        ConflictKind::DeletedByUs => "deletedByUs",
        ConflictKind::BothAdded => "bothAdded",
        ConflictKind::BothModified => "bothModified",
    }
}

/// The TS name of an entry type (`details.type`).
fn entry_type_name(t: ConflictEntryType) -> &'static str {
    match t {
        ConflictEntryType::File => "file",
        ConflictEntryType::Symlink => "symlink",
        ConflictEntryType::Submodule => "submodule",
    }
}

const PLACEHOLDERS: [&str; 4] = ["BASE", "LOCAL", "REMOTE", "MERGED"];

fn is_word(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '_'
}

/// The placeholder at the start of `rest` (the text after a `$`) and its length: `{NAME}`, or
/// `NAME` not followed by a word character.
fn placeholder_at(rest: &str) -> Option<(&'static str, usize)> {
    for name in PLACEHOLDERS {
        if let Some(after) = rest.strip_prefix('{').and_then(|r| r.strip_prefix(name))
            && after.starts_with('}')
        {
            return Some((name, name.len() + 2));
        }
        if let Some(after) = rest.strip_prefix(name)
            && !after.starts_with(is_word)
        {
            return Some((name, name.len()));
        }
    }
    None
}

/// Replaces `$BASE`/`${BASE}` (and LOCAL, REMOTE, MERGED) in every argument.
pub fn expand_tool_args(args: &[String], files: &MergeToolFiles) -> Vec<String> {
    args.iter()
        .map(|arg| {
            let mut out = String::with_capacity(arg.len());
            let mut rest = arg.as_str();
            while let Some(at) = rest.find('$') {
                out.push_str(rest.get(..at).unwrap_or_default());
                let after = rest.get(at + 1..).unwrap_or_default();
                if let Some((value, len)) =
                    placeholder_at(after).and_then(|(name, len)| Some((files.get(name)?, len)))
                {
                    out.push_str(value);
                    rest = after.get(len..).unwrap_or_default();
                } else {
                    out.push('$');
                    rest = after;
                }
            }
            out.push_str(rest);
            out
        })
        .collect()
}

/// `name.ext` → `name_<TAG>_<n>.ext` (tools pick syntax highlighting from the extension).
pub fn stage_file_name(path: &str, tag: &str, n: u64) -> String {
    let base = path.rsplit('/').next().unwrap_or(path);
    match base.rfind('.') {
        Some(dot) if dot > 0 => {
            let (stem, ext) = base.split_at(dot);
            format!("{stem}_{tag}_{n}{ext}")
        }
        _ => format!("{base}_{tag}_{n}"),
    }
}

/// Reads a pipe to its end (so the tool never blocks on a full pipe); returns the byte count.
async fn drain(mut stream: BoxStream<'static, Vec<u8>>) -> usize {
    let mut bytes = 0;
    while let Some(chunk) = stream.next().await {
        bytes += chunk.len();
    }
    bytes
}

/// Git CLI implementation of [`MergeToolPort`].
#[derive(Debug)]
pub(crate) struct MergeToolCli {
    ctx: Arc<RewriteContext>,
    counter: AtomicU64,
}

fn check_tool(tool: &MergeToolCommand) -> Result<()> {
    let exe = tool.executable.as_os_str().to_string_lossy();
    if exe.trim().is_empty() || exe.contains('\0') || tool.args.iter().any(|a| a.contains('\0')) {
        return Err(invalid_argument(
            "error.rewrite.mergeTool",
            "The merge tool command is invalid.",
            &[],
        ));
    }
    Ok(())
}

impl MergeToolCli {
    pub(crate) fn new(ctx: Arc<RewriteContext>) -> Self {
        Self {
            ctx,
            counter: AtomicU64::new(0),
        }
    }

    async fn stage_bytes(
        &self,
        repo: &RepositoryInfo,
        stage: Option<&StageInfo>,
        opts: &CallOptions,
    ) -> Result<Vec<u8>> {
        let Some(stage) = stage else {
            return Ok(Vec::new());
        };
        let read = self
            .ctx
            .pool(repo)
            .read(
                stage.oid.as_str(),
                ObjectReadOptions {
                    max_bytes: Some(MERGE_TOOL_MAX_BYTES),
                },
                opts,
            )
            .await?;
        let complete = u64::try_from(read.body.len()).is_ok_and(|n| n >= read.size);
        if read.truncated || !complete {
            return Err(engine_error(
                ErrorCode::PreconditionFailed,
                "error.rewrite.mergeToolTooLarge",
                "The file is too large for the merge tool.",
                vec![("reason", "mergeToolUnsupported".into())],
                &[],
            ));
        }
        Ok(read.body)
    }

    async fn launch_impl(
        &self,
        repo: &RepositoryInfo,
        path: &RepoRelativePath,
        tool: &MergeToolCommand,
        opts: &CallOptions,
    ) -> Result<MergeToolResult> {
        check_paths(std::slice::from_ref(path))?;
        check_tool(tool)?;
        let Some(spawner) = self.ctx.deps().spawner.clone() else {
            return Err(engine_error(
                ErrorCode::Unsupported,
                "error.rewrite.mergeToolUnavailable",
                "This host cannot start merge tools.",
                Vec::new(),
                &[],
            ));
        };
        let Some(worktree) = &repo.worktree else {
            return Err(bare_error());
        };
        let listed = self
            .ctx
            .conflicts(repo, Some(std::slice::from_ref(path)), opts)
            .await?;
        let Some(entry) = listed.into_iter().find(|e| &e.path == path) else {
            return Err(not_conflicted(path.as_str(), false));
        };
        if entry.entry_type != ConflictEntryType::File
            || entry.ours.is_none()
            || entry.theirs.is_none()
        {
            return Err(engine_error(
                ErrorCode::PreconditionFailed,
                "error.rewrite.mergeToolUnsupported",
                "A merge tool can only merge two versions of a file.",
                vec![
                    ("reason", "mergeToolUnsupported".into()),
                    ("kind", conflict_kind_name(entry.kind).into()),
                    ("type", entry_type_name(entry.entry_type).into()),
                ],
                &[],
            ));
        }
        let base = self.stage_bytes(repo, entry.base.as_ref(), opts).await?;
        let local = self.stage_bytes(repo, entry.ours.as_ref(), opts).await?;
        let remote = self.stage_bytes(repo, entry.theirs.as_ref(), opts).await?;

        let n = self.counter.fetch_add(1, Ordering::Relaxed) + 1;
        let path_api = self.ctx.path();
        let dir = self
            .ctx
            .git_dir_file(repo, &["gitaverse", "mergetool", &n.to_string()]);
        let mut merged_parts = vec![worktree.as_str()];
        merged_parts.extend(path.as_str().split('/'));
        let stage_file =
            |tag: &str| path_api.join(&[&dir, &stage_file_name(path.as_str(), tag, n)]);
        let files = MergeToolFiles {
            base: stage_file("BASE"),
            local: stage_file("LOCAL"),
            remote: stage_file("REMOTE"),
            merged: path_api.join(&merged_parts),
        };
        let result = self
            .run_tool(
                spawner.as_ref(),
                worktree.as_str(),
                &dir,
                &files,
                [&base, &local, &remote],
                tool,
                opts,
            )
            .await;
        let removed = self
            .ctx
            .fs()
            .remove(
                Path::new(&dir),
                &RemoveOptions { recursive: true },
                &CallOptions::default(),
            )
            .await;
        if let Err(e) = removed {
            tracing::warn!(code = %e.code(), "rewrite.mergeTool.cleanupFailed");
        }
        result
    }

    #[expect(
        clippy::too_many_arguments,
        reason = "the body of TS `launch` between its try and finally"
    )]
    async fn run_tool(
        &self,
        spawner: &dyn ProcessSpawnerPort,
        worktree: &str,
        dir: &str,
        files: &MergeToolFiles,
        stages: [&[u8]; 3],
        tool: &MergeToolCommand,
        opts: &CallOptions,
    ) -> Result<MergeToolResult> {
        let fs = self.ctx.fs();
        fs.mkdirp(Path::new(dir), opts).await?;
        let [base, local, remote] = stages;
        for (file, bytes) in [
            (&files.base, base),
            (&files.local, local),
            (&files.remote, remote),
        ] {
            fs.write_file_atomic(Path::new(file), bytes, opts).await?;
        }
        let quiet = CallOptions::default();
        let before = fs.read_file(Path::new(&files.merged), &quiet).await.ok();
        if let Some(stop) = aborted(opts) {
            return Err(stop);
        }
        let spec = ProcessSpec {
            executable: tool.executable.clone(),
            args: expand_tool_args(&tool.args, files),
            cwd: Some(worktree.into()),
            env: self.ctx.deps().installation.env.clone(),
            stdin: ProcessStdin::Ignore,
            windows_hide: Some(false),
        };
        let handle = spawner.spawn(&spec, opts)?;
        let control = Arc::clone(&handle.control);
        let release = opts.cancel.on_cancel(move |_| control.kill(KillMode::Tree));
        let ((exit, _), _) = future::zip(
            future::zip(handle.exit, drain(handle.stdout)),
            drain(handle.stderr),
        )
        .await;
        drop(release);
        if let Some(stop) = aborted(opts) {
            return Err(stop);
        }
        let resolved = if tool.trust_exit_code {
            exit.code == Some(0)
        } else {
            match fs.read_file(Path::new(&files.merged), &quiet).await {
                Ok(after) => before.as_ref() != Some(&after),
                Err(_) => false,
            }
        };
        Ok(MergeToolResult {
            exit_code: exit.code,
            resolved,
        })
    }
}

impl MergeToolPort for MergeToolCli {
    fn launch<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        path: &'a RepoRelativePath,
        tool: &'a MergeToolCommand,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<MergeToolResult>> {
        Box::pin(self.launch_impl(repo, path, tool, opts))
    }
}
