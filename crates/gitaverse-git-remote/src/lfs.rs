//! Git LFS basics (F-068; port of `remote/lfs.ts`) that need no `git lfs` invocation: whether
//! the LFS filter is configured and which root `.gitattributes` patterns route through it.
//! (`lfs` is not in the git-exec subcommand allowlist; see the crate documentation.)

use std::path::Path;

use gitaverse_domain::{RepositoryInfo, Revspec};
use gitaverse_git_write::internal::text;
use gitaverse_kernel::{CallOptions, ErrorCode, Result};
use gitaverse_ports::LfsStatus;

use crate::context::RemoteContext;

/// The `filter=lfs` patterns of a `.gitattributes` text (comments, macros and unset ignored).
pub(crate) fn lfs_patterns(attributes: &str) -> Vec<String> {
    let mut out = Vec::new();
    for raw in attributes.split('\n') {
        let line = raw.strip_suffix('\r').unwrap_or(raw).trim();
        if line.is_empty() || line.starts_with('#') || line.starts_with("[attr]") {
            continue;
        }
        let (pattern, rest) = if let Some(quoted) = line.strip_prefix('"') {
            let Some(close) = quoted.find('"') else {
                continue;
            };
            (
                quoted.get(..close).unwrap_or(""),
                quoted.get(close + 1..).unwrap_or(""),
            )
        } else {
            let Some(ws) = line.find(char::is_whitespace) else {
                continue;
            };
            (line.get(..ws).unwrap_or(""), line.get(ws..).unwrap_or(""))
        };
        if rest.split_whitespace().any(|a| a == "filter=lfs") {
            out.push(pattern.to_owned());
        }
    }
    out
}

/// See `RemotePort::lfs_status`.
pub(crate) async fn lfs_status(
    ctx: &RemoteContext,
    repo: &RepositoryInfo,
    opts: &CallOptions,
) -> Result<LfsStatus> {
    let cfg = ctx
        .run(
            &ctx.git(Some(repo))
                .sub("config")
                .flag("-z")
                .flag("--get-regexp")
                .arg("^filter\\.lfs\\.(process|smudge)$")
                .read_only()
                .expect_exit(&[0, 1]),
            opts,
            &[],
        )
        .await?;
    let installed = cfg.exit_code == 0;
    let mut attributes = String::new();
    if let Some(worktree) = &repo.worktree {
        let file = ctx.path.join(&[worktree.as_str(), ".gitattributes"]);
        match ctx.fs().read_text(Path::new(&file), opts).await {
            Ok(content) => attributes = content,
            Err(e) if e.code() == ErrorCode::NotFound => {}
            Err(e) => return Err(e),
        }
    } else {
        // A fixed, valid revision expression (no leading '-', no control character).
        let rev = Revspec::parse("HEAD:.gitattributes")?;
        let blob = ctx
            .run(
                &ctx.git(Some(repo))
                    .sub("cat-file")
                    .flag("-p")
                    .rev(&rev)
                    .read_only()
                    .expect_exit(&[0, 128]),
                opts,
                &[],
            )
            .await?;
        if blob.exit_code == 0 {
            attributes = text(&blob.stdout);
        }
    }
    let patterns = lfs_patterns(&attributes);
    Ok(LfsStatus {
        installed,
        tracked: !patterns.is_empty(),
        patterns,
    })
}
