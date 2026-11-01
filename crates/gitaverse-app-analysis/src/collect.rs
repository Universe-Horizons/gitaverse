//! Reads a change for analysis: which files go and which do not (and why), their hunks, the old
//! and new texts the evidence extractor parses, and the commit message.
//!
//! The diff always uses fixed options (3 lines of context, whitespace compared, renames
//! detected), never the user's diff-view settings, so the same change gives the same evidence
//! and the same cache key. Only hunks are ever sent; the texts feed the extractor alone.

use std::collections::HashSet;
use std::sync::Arc;

use gitaverse_change_map::LayerMap;
use gitaverse_domain::{
    DiffLineKind, DiffOptions, DiffStatus, FileDiffSummary, Hunk, IgnoreWhitespace, Oid,
    RepoRelativePath, RepositoryInfo, Revspec,
};
use gitaverse_kernel::{CallOptions, Result};
use gitaverse_ports::{BlobReadOptions, DiffSpec, GitEngine};

use crate::errors;
use crate::model::{Cuts, ExcludeDetail, ExcludeReason, Excluded};
use crate::secrets::{scan_line, secret_path_rule};

/// A file's diff above this is left out as too large (overridable).
pub const MAX_FILE_DIFF_BYTES: u64 = 256 * 1024;

/// The cap when the user sends a too-large file anyway.
pub const MAX_OVERRIDE_DIFF_BYTES: u64 = 2 * 1024 * 1024;

/// The largest old text read for the extractor.
pub const MAX_TEXT_BYTES: u64 = 1024 * 1024;

/// Lock files and minified output.
fn is_generated(path: &str) -> bool {
    let name = path.rsplit('/').next().unwrap_or(path);
    matches!(
        name,
        "Cargo.lock" | "package-lock.json" | "yarn.lock" | "pnpm-lock.yaml" | "go.sum"
    ) || name.ends_with(".min.js")
}

/// The diff options every analysis uses.
pub fn evidence_diff_options(max_bytes: Option<u64>) -> DiffOptions {
    DiffOptions {
        ignore_whitespace: Some(IgnoreWhitespace::None),
        context: Some(3),
        renames: Some(true),
        copies: Some(false),
        rename_limit: None,
        algorithm: None,
        max_bytes,
    }
}

/// A file that will be sent.
#[derive(Debug, Clone)]
pub struct CollectedFile {
    /// Path.
    pub path: Arc<str>,
    /// Source of a rename.
    pub orig_path: Option<Arc<str>>,
    /// Change letter.
    pub status: DiffStatus,
    /// Its hunks (only these are sent).
    pub hunks: Vec<Hunk>,
    /// The old text, for the extractor only.
    pub old_text: Option<String>,
    /// The new text (rebuilt from the old one and the hunks), for the extractor only.
    pub new_text: Option<String>,
    /// Change-map layer.
    pub layer: Arc<str>,
}

/// What [`collect`] found.
#[derive(Debug, Clone, Default)]
pub struct Collected {
    /// Files that go, in path order.
    pub files: Vec<CollectedFile>,
    /// Files that do not.
    pub excluded: Vec<Excluded>,
    /// The commit message (commit analyses only).
    pub message: Option<String>,
    /// Cuts so far.
    pub cuts: Cuts,
}

/// The kind of change, for the prompt and the cache.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Target {
    /// A commit against its first parent.
    Commit(Oid),
    /// HEAD → index.
    Staged,
    /// Index → worktree.
    Unstaged,
}

impl Target {
    /// The target of `spec`.
    ///
    /// # Errors
    ///
    /// `InvalidArgument` (`unsupported_spec`) for ranges, stashes and the other kinds.
    pub fn of(spec: &DiffSpec) -> Result<Self> {
        match spec {
            DiffSpec::Commit { oid, parent: None } => Ok(Self::Commit(oid.clone())),
            DiffSpec::Index => Ok(Self::Staged),
            DiffSpec::Worktree => Ok(Self::Unstaged),
            _ => Err(errors::unsupported_spec()),
        }
    }

    /// The diff spec.
    pub fn spec(&self) -> DiffSpec {
        match self {
            Self::Commit(oid) => DiffSpec::Commit {
                oid: oid.clone(),
                parent: None,
            },
            Self::Staged => DiffSpec::Index,
            Self::Unstaged => DiffSpec::Worktree,
        }
    }

    /// `commit`, `staged` or `unstaged`.
    pub fn kind(&self) -> &'static str {
        match self {
            Self::Commit(_) => "commit",
            Self::Staged => "staged",
            Self::Unstaged => "unstaged",
        }
    }

    /// The revision the old side of a file is read at (`:0` is the index).
    fn old_rev(&self) -> Option<Revspec> {
        let text = match self {
            Self::Commit(oid) => format!("{oid}^1"),
            Self::Staged => "HEAD".to_owned(),
            Self::Unstaged => ":0".to_owned(),
        };
        Revspec::parse(&text).ok()
    }

    /// The revision the dependents are searched at.
    pub fn tree_rev(&self) -> Option<Revspec> {
        let text = match self {
            Self::Commit(oid) => oid.to_string(),
            Self::Staged | Self::Unstaged => "HEAD".to_owned(),
        };
        Revspec::parse(&text).ok()
    }
}

fn excluded(path: &str, reason: ExcludeReason, detail: Option<ExcludeDetail>) -> Excluded {
    Excluded {
        path: Arc::from(path),
        reason,
        detail,
        overridable: reason.overridable(),
    }
}

fn rule(rule: &str, line: Option<u32>) -> ExcludeDetail {
    ExcludeDetail {
        rule: rule.to_owned(),
        line,
    }
}

/// The first credential-looking line of `hunks` (added, removed or context), with its line
/// number in the side it belongs to.
pub fn scan_hunks(hunks: &[Hunk]) -> Option<(&'static str, u32)> {
    hunks
        .iter()
        .flat_map(|h| &h.lines)
        .find_map(|l| scan_line(&l.text).map(|r| (r, l.new_no.or(l.old_no).unwrap_or(0))))
}

/// Rebuilds the new text from the old one and complete hunks (3 lines of context). `None` when
/// the hunks do not fit the old text.
pub fn apply_hunks(old: &str, hunks: &[Hunk]) -> Option<String> {
    let old_lines: Vec<&str> = old.lines().collect();
    let mut out: Vec<&str> = Vec::with_capacity(old_lines.len());
    let mut next = 0_usize;
    for h in hunks {
        // `old_start` is 1-based; 0 means an empty old side.
        let start = usize::try_from(h.header.old_start.saturating_sub(1)).ok()?;
        let start = if h.header.old_lines == 0 && h.header.old_start > 0 {
            start + 1
        } else {
            start
        };
        if start < next || start > old_lines.len() {
            return None;
        }
        out.extend_from_slice(old_lines.get(next..start)?);
        next = start;
        for l in &h.lines {
            match l.kind {
                DiffLineKind::Context => {
                    if old_lines.get(next).copied() != Some(l.text.as_str()) {
                        return None;
                    }
                    out.push(&l.text);
                    next += 1;
                }
                DiffLineKind::Del => {
                    if old_lines.get(next).copied() != Some(l.text.as_str()) {
                        return None;
                    }
                    next += 1;
                }
                DiffLineKind::Add => out.push(&l.text),
            }
        }
    }
    out.extend_from_slice(old_lines.get(next..)?);
    let mut text = out.join("\n");
    text.push('\n');
    Some(text)
}

struct Candidate {
    summary: FileDiffSummary,
    /// The user sends an overridable exclusion anyway.
    forced: bool,
}

/// Reads the change `target` of `repo`. `toggled` flips the user's choice for a path: an
/// included path is left out, an overridable exclusion is sent anyway.
///
/// # Errors
///
/// The engine's errors; `PreconditionFailed` (`ignore_check_failed`) when the ignore rules
/// cannot be checked (nothing may be sent then).
pub async fn collect(
    engine: &GitEngine,
    repo: &RepositoryInfo,
    target: &Target,
    toggled: &[String],
    layers: &LayerMap,
    opts: &CallOptions,
) -> Result<Collected> {
    let toggled: HashSet<&str> = toggled.iter().map(String::as_str).collect();
    let spec = target.spec();
    let summary = engine
        .diff
        .summary(repo, &spec, &evidence_diff_options(None), opts)
        .await?;
    let mut out = Collected::default();
    let mut candidates: Vec<Candidate> = Vec::new();
    for file in summary.files {
        let path = file.path.as_str().to_owned();
        let user = toggled.contains(path.as_str());
        if file.submodule == Some(true) {
            out.excluded
                .push(excluded(&path, ExcludeReason::Submodule, None));
        } else if file.binary {
            out.excluded
                .push(excluded(&path, ExcludeReason::Binary, None));
        } else if let Some(r) = secret_path_rule(&path).or_else(|| {
            file.orig_path
                .as_ref()
                .and_then(|o| secret_path_rule(o.as_str()))
        }) {
            out.excluded.push(excluded(
                &path,
                ExcludeReason::SecretPath,
                Some(rule(r, None)),
            ));
        } else if is_generated(&path) && !user {
            out.excluded.push(excluded(
                &path,
                ExcludeReason::Generated,
                Some(rule("generated", None)),
            ));
        } else if user && !is_generated(&path) {
            out.excluded
                .push(excluded(&path, ExcludeReason::UserExcluded, None));
        } else {
            candidates.push(Candidate {
                summary: file,
                forced: user,
            });
        }
    }

    let paths: Vec<String> = candidates
        .iter()
        .flat_map(|c| {
            std::iter::once(c.summary.path.as_str().to_owned())
                .chain(c.summary.orig_path.as_ref().map(|o| o.as_str().to_owned()))
        })
        .collect();
    let ignored: HashSet<String> = engine
        .status
        .ignored_paths(repo, &paths, opts)
        .await
        .map_err(|e| errors::ignore_check_failed(&e))?
        .into_iter()
        .collect();

    let old_rev = target.old_rev();
    for c in candidates {
        let path = c.summary.path.as_str().to_owned();
        let orig_ignored = c
            .summary
            .orig_path
            .as_ref()
            .is_some_and(|o| ignored.contains(o.as_str()));
        if ignored.contains(&path) || orig_ignored {
            out.excluded
                .push(excluded(&path, ExcludeReason::Ignored, None));
            continue;
        }
        let cap = if c.forced {
            MAX_OVERRIDE_DIFF_BYTES
        } else {
            MAX_FILE_DIFF_BYTES
        };
        let diff = engine
            .diff
            .file(
                repo,
                &spec,
                &c.summary.path,
                &evidence_diff_options(Some(cap)),
                opts,
            )
            .await?;
        if diff.truncated {
            let mut e = excluded(&path, ExcludeReason::TooLarge, None);
            if c.forced {
                // Larger than even the override cap: final.
                e.overridable = false;
            }
            out.cuts.too_large.push(Arc::from(path.as_str()));
            out.excluded.push(e);
            continue;
        }
        if let Some((r, line)) = scan_hunks(&diff.hunks) {
            out.excluded.push(excluded(
                &path,
                ExcludeReason::SecretContent,
                Some(rule(r, Some(line))),
            ));
            continue;
        }
        let old_path = c.summary.orig_path.as_ref().unwrap_or(&c.summary.path);
        let old_text = if c.summary.status == DiffStatus::Added {
            Some(String::new())
        } else {
            read_text(engine, repo, old_rev.as_ref(), old_path, opts).await
        };
        let new_text = if c.summary.status == DiffStatus::Deleted {
            None
        } else {
            old_text
                .as_deref()
                .and_then(|o| apply_hunks(o, &diff.hunks))
        };
        out.files.push(CollectedFile {
            path: Arc::from(path.as_str()),
            orig_path: c.summary.orig_path.as_ref().map(|o| Arc::from(o.as_str())),
            status: c.summary.status,
            hunks: diff.hunks,
            old_text: old_text.filter(|_| c.summary.status != DiffStatus::Added),
            new_text,
            layer: Arc::from(layers.layer_of(&path)),
        });
    }
    out.files.sort_by(|a, b| a.path.cmp(&b.path));
    out.excluded.sort_by(|a, b| a.path.cmp(&b.path));
    if let Target::Commit(oid) = target {
        let commit = engine.log.commit(repo, oid, opts).await?;
        out.message = Some(if commit.body.is_empty() {
            commit.subject
        } else {
            format!("{}\n\n{}", commit.subject, commit.body)
        });
    }
    Ok(out)
}

async fn read_text(
    engine: &GitEngine,
    repo: &RepositoryInfo,
    rev: Option<&Revspec>,
    path: &RepoRelativePath,
    opts: &CallOptions,
) -> Option<String> {
    let rev = rev?;
    let blob = engine
        .blob
        .read(
            repo,
            rev,
            path,
            &BlobReadOptions {
                max_bytes: Some(MAX_TEXT_BYTES),
            },
            opts,
        )
        .await
        .ok()?;
    if blob.truncated || blob.info.is_binary {
        return None;
    }
    String::from_utf8(blob.bytes).ok()
}

#[cfg(test)]
mod tests {
    use gitaverse_domain::{DiffLine, HunkHeader};

    use super::*;

    fn line(kind: DiffLineKind, text: &str) -> DiffLine {
        DiffLine {
            kind,
            text: text.to_owned(),
            old_no: None,
            new_no: Some(1),
            no_newline: None,
        }
    }

    fn hunk(old_start: u32, old_lines: u32, lines: Vec<DiffLine>) -> Hunk {
        Hunk {
            header: HunkHeader {
                old_start,
                old_lines,
                new_start: old_start,
                new_lines: 0,
                section: None,
            },
            lines,
        }
    }

    #[test]
    fn rebuilds_the_new_text_from_the_old_text_and_the_hunks() {
        use DiffLineKind::{Add, Context, Del};
        let old = "a\nb\nc\nd\ne\n";
        let hunks = vec![
            hunk(
                1,
                2,
                vec![line(Context, "a"), line(Del, "b"), line(Add, "B")],
            ),
            hunk(5, 1, vec![line(Context, "e"), line(Add, "f")]),
        ];
        assert_eq!(
            apply_hunks(old, &hunks).as_deref(),
            Some("a\nB\nc\nd\ne\nf\n")
        );
        // An added file: empty old side.
        let added = vec![hunk(0, 0, vec![line(Add, "x"), line(Add, "y")])];
        assert_eq!(apply_hunks("", &added).as_deref(), Some("x\ny\n"));
        // Hunks that do not fit.
        let wrong = vec![hunk(1, 1, vec![line(Context, "zzz")])];
        assert_eq!(apply_hunks(old, &wrong), None);
    }

    #[test]
    fn generated_files_and_targets() {
        assert!(is_generated("Cargo.lock"));
        assert!(is_generated("web/dist/app.min.js"));
        assert!(!is_generated("src/lock.rs"));
        let oid = Oid::parse("0123456789abcdef0123456789abcdef01234567").unwrap();
        let t = Target::of(&DiffSpec::Commit {
            oid: oid.clone(),
            parent: None,
        })
        .unwrap();
        assert_eq!(t.kind(), "commit");
        assert_eq!(t.old_rev().unwrap().as_str(), format!("{oid}^1"));
        assert_eq!(Target::of(&DiffSpec::Index).unwrap().kind(), "staged");
        assert_eq!(
            Target::of(&DiffSpec::Worktree)
                .unwrap()
                .old_rev()
                .unwrap()
                .as_str(),
            ":0"
        );
        assert!(Target::of(&DiffSpec::Head).is_err());
    }
}
