//! `ConflictService` (F-090 to F-093): the conflicted paths with branch-named sides, their
//! stages, the parsed conflict model of a file, and resolutions (take a side, a merged result
//! from the conflict model or free text, a deletion, mark resolved, an external merge tool).
//! Port of `rewrite/services/conflicts.ts`.

use std::fmt;
use std::path::Path;
use std::sync::Arc;

use gitaverse_app_commands::{CommandResult, RunOptions};
use gitaverse_app_session::RepositorySession;
use gitaverse_domain::{RepoRelativePath, RepositoryOperationState};
use gitaverse_kernel::{CallOptions, ErrorCode, Result};
use gitaverse_patch::{
    ConflictFile, ParseConflictsOptions, SideLabelHints, SideLabels, assemble_result,
    parse_conflicts, side_labels,
};
use gitaverse_ports::{
    ConflictEntry, ConflictEntryType, ConflictSide, ConflictStages, FileSystemPort,
    MergeToolCommand, MergeToolResult, StageReadOptions,
};

use super::facade::{RewriteFacade, RewriteServiceDeps};
use crate::internal::sides::{ConflictSides, read_sides};
use crate::internal::support::{rewrite_error, to_repo_relative, to_repo_relative_list};
use crate::types::{
    MarkResolvedParams, ResolveParams, ResolvedContent, ResolvedResult, TakeSideParams,
};

/// The conflicted paths of the repository and what the sides are (TS `ConflictList`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConflictList {
    /// The operation in progress.
    pub operation: RepositoryOperationState,
    /// The conflicted paths, sorted as git lists them.
    pub entries: Vec<ConflictEntry>,
    /// The side names.
    pub sides: ConflictSides,
}

/// A conflicted text file parsed into regions (the 3-pane merge tool's model, F-092; TS
/// `ConflictFileView`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConflictFileView {
    /// The repository-relative path.
    pub path: String,
    /// The parsed file.
    pub file: ConflictFile,
    /// Marker labels, with the branch names of the operation as display names.
    pub labels: SideLabels,
}

/// How to resolve one conflicted path (TS `ConflictResolution`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ConflictResolution {
    /// The whole current version (F-091).
    Ours,
    /// The whole incoming version (F-091).
    Theirs,
    /// The merged result of a conflict model whose every region is resolved (F-092).
    File(ConflictFile),
    /// Free text, e.g. the edited output pane (F-093); written as UTF-8 exactly as given.
    Text(String),
    /// The path is deleted.
    Delete,
}

/// Largest conflicted file [`ConflictService::parse`] reads (TS `conflictParseMaxBytes`).
pub const CONFLICT_PARSE_MAX_BYTES: u64 = 32 * 1024 * 1024;

/// Conflicted paths and their resolution.
#[derive(Clone)]
pub struct ConflictService {
    facade: RewriteFacade,
    fs: Option<Arc<dyn FileSystemPort>>,
}

impl fmt::Debug for ConflictService {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ConflictService")
            .field("facade", &self.facade)
            .field("fs", &self.fs.is_some())
            .finish()
    }
}

fn not_conflicted(path: &str) -> gitaverse_kernel::AppError {
    rewrite_error(
        ErrorCode::NotFound,
        "rewrite.conflict.notConflicted",
        "The path is not conflicted.",
    )
    .with_detail("path", path)
}

impl ConflictService {
    /// A service over `deps` (`deps.fs` enables [`parse`](Self::parse)).
    pub fn new(deps: &RewriteServiceDeps) -> Self {
        Self {
            facade: RewriteFacade::new(deps),
            fs: deps.fs.clone(),
        }
    }

    fn worktree(session: &RepositorySession) -> Option<&str> {
        session
            .info
            .worktree
            .as_ref()
            .map(gitaverse_domain::RepoPath::as_str)
    }

    /// The conflicted paths (sorted as git lists them) and the side names.
    ///
    /// # Errors
    ///
    /// `Unsupported` without rewrite ports; the engine's errors.
    pub async fn list(
        &self,
        session: &Arc<RepositorySession>,
        o: &CallOptions,
    ) -> Result<ConflictList> {
        let ports = self.facade.ports(session)?;
        let state = ports.sequencer.state(&session.info, o).await?;
        let sides = read_sides(session, &state.operation, o).await?;
        Ok(ConflictList {
            operation: state.operation,
            entries: state.conflicts,
            sides,
        })
    }

    /// The base, ours and theirs stages of one path with their contents (at most `max_bytes`
    /// each; 16 MiB when `None`).
    ///
    /// # Errors
    ///
    /// `InvalidArgument` for a path outside the worktree, `NotFound` when it is not
    /// conflicted, `Unsupported` without rewrite ports.
    pub async fn stages(
        &self,
        session: &Arc<RepositorySession>,
        path: &str,
        max_bytes: Option<u64>,
        o: &CallOptions,
    ) -> Result<ConflictStages> {
        let ports = self.facade.ports(session)?;
        let rel = to_repo_relative(Self::worktree(session), path)?;
        let parsed = RepoRelativePath::parse(&rel)?;
        ports
            .conflicts
            .stages(&session.info, &parsed, &StageReadOptions { max_bytes }, o)
            .await
    }

    /// The worktree file of a conflicted path parsed into regions (`merge`, `diff3` and
    /// `zdiff3` markers), with side labels named after the operation's branches.
    ///
    /// # Errors
    ///
    /// `NotFound` when the path is not conflicted or the file is missing, `PreconditionFailed`
    /// for a binary, non-UTF-8, symbolic link or submodule conflict or a file above 32 MiB,
    /// `Unsupported` without a file system, `InvalidArgument` for a path outside the worktree.
    pub async fn parse(
        &self,
        session: &Arc<RepositorySession>,
        path: &str,
        o: &CallOptions,
    ) -> Result<ConflictFileView> {
        let Some(fs) = &self.fs else {
            return Err(rewrite_error(
                ErrorCode::Unsupported,
                "rewrite.conflict.noFileSystem",
                "Reading files is not available.",
            ));
        };
        let Some(root) = &session.info.worktree else {
            return Err(rewrite_error(
                ErrorCode::PreconditionFailed,
                "rewrite.bareRepository",
                "This needs a working tree.",
            ));
        };
        let rel = to_repo_relative(Some(root.as_str()), path)?;
        let parsed = RepoRelativePath::parse(&rel)?;
        let listed = self.list(session, o).await?;
        let Some(entry) = listed.entries.iter().find(|e| e.path == parsed) else {
            return Err(not_conflicted(&rel));
        };
        if entry.entry_type != ConflictEntryType::File {
            return Err(rewrite_error(
                ErrorCode::PreconditionFailed,
                "rewrite.conflict.notText",
                "Only file conflicts have text.",
            )
            .with_detail("path", rel.as_str())
            .with_detail(
                "type",
                if entry.entry_type == ConflictEntryType::Symlink {
                    "symlink"
                } else {
                    "submodule"
                },
            ));
        }
        let abs = root.join(&parsed);
        let abs = Path::new(abs.as_str());
        let Some(st) = fs.stat(abs, o).await? else {
            return Err(rewrite_error(
                ErrorCode::NotFound,
                "rewrite.conflict.fileMissing",
                "The conflicted file is missing.",
            )
            .with_detail("path", rel.as_str()));
        };
        if st.size > CONFLICT_PARSE_MAX_BYTES {
            return Err(rewrite_error(
                ErrorCode::PreconditionFailed,
                "rewrite.conflict.tooLarge",
                "The file is too large to merge here.",
            )
            .with_detail("path", rel.as_str()));
        }
        let bytes = fs.read_file(abs, o).await?;
        let Ok(text) = String::from_utf8(bytes) else {
            // Not UTF-8: an expected input, not a defect.
            return Err(rewrite_error(
                ErrorCode::PreconditionFailed,
                "rewrite.conflict.notText",
                "The file is not UTF-8 text.",
            )
            .with_detail("path", rel.as_str()));
        };
        if text.contains('\0') {
            return Err(rewrite_error(
                ErrorCode::PreconditionFailed,
                "rewrite.conflict.binary",
                "The file is binary.",
            )
            .with_detail("path", rel.as_str()));
        }
        let file = parse_conflicts(&text, None, ParseConflictsOptions::default())?;
        let sides = &listed.sides;
        let labels = side_labels(
            &file,
            &SideLabelHints {
                ours_branch: (!sides.ours.is_empty()).then(|| sides.ours.clone()),
                theirs_branch: (!sides.theirs.is_empty()).then(|| sides.theirs.clone()),
                paths: vec![rel.clone()],
            },
        );
        Ok(ConflictFileView {
            path: rel,
            file,
            labels,
        })
    }

    /// Resolves one path (see [`ConflictResolution`]); a conflict model must have every region
    /// resolved (`Conflict` otherwise, nothing written).
    ///
    /// # Errors
    ///
    /// `InvalidArgument` for a path outside the worktree, `Conflict` for an unresolved model,
    /// the `conflict.takeSide` / `conflict.resolve` commands' errors.
    pub async fn resolve(
        &self,
        session: &Arc<RepositorySession>,
        path: &str,
        resolution: &ConflictResolution,
        o: &RunOptions,
    ) -> Result<CommandResult<ResolvedResult>> {
        let rel = to_repo_relative(Self::worktree(session), path);
        let side = match resolution {
            ConflictResolution::Ours => Some(ConflictSide::Ours),
            ConflictResolution::Theirs => Some(ConflictSide::Theirs),
            ConflictResolution::File(_)
            | ConflictResolution::Text(_)
            | ConflictResolution::Delete => None,
        };
        if let Some(side) = side {
            return self
                .facade
                .command_with(
                    rel,
                    session,
                    "conflict.takeSide",
                    |p| TakeSideParams {
                        paths: vec![p],
                        side,
                    },
                    o,
                )
                .await;
        }
        let content = match resolution {
            ConflictResolution::Text(text) => Ok(ResolvedContent::Text { text: text.clone() }),
            ConflictResolution::File(file) => {
                assemble_result(file).map(|text| ResolvedContent::Text { text })
            }
            ConflictResolution::Delete | ConflictResolution::Ours | ConflictResolution::Theirs => {
                Ok(ResolvedContent::Delete)
            }
        };
        let both = rel.and_then(|p| content.map(|c| (p, c)));
        self.facade
            .command_with(
                both,
                session,
                "conflict.resolve",
                |(path, content)| ResolveParams { path, content },
                o,
            )
            .await
    }

    /// Takes one side for several paths (F-091 bulk).
    ///
    /// # Errors
    ///
    /// `InvalidArgument` for a path outside the worktree; the `conflict.takeSide` command's
    /// errors.
    pub async fn take_side(
        &self,
        session: &Arc<RepositorySession>,
        paths: &[String],
        side: ConflictSide,
        o: &RunOptions,
    ) -> Result<CommandResult<ResolvedResult>> {
        self.facade
            .command_with(
                to_repo_relative_list(Self::worktree(session), paths),
                session,
                "conflict.takeSide",
                |p| TakeSideParams { paths: p, side },
                o,
            )
            .await
    }

    /// Stages the worktree state of the paths (warns when conflict markers remain).
    ///
    /// # Errors
    ///
    /// `InvalidArgument` for a path outside the worktree; the `conflict.markResolved`
    /// command's errors.
    pub async fn mark_resolved(
        &self,
        session: &Arc<RepositorySession>,
        paths: &[String],
        o: &RunOptions,
    ) -> Result<CommandResult<ResolvedResult>> {
        self.facade
            .command_with(
                to_repo_relative_list(Self::worktree(session), paths),
                session,
                "conflict.markResolved",
                |p| MarkResolvedParams { paths: p },
                o,
            )
            .await
    }

    /// Runs an external merge tool on one conflicted file and waits for it (F-097); the path
    /// stays conflicted until [`mark_resolved`](Self::mark_resolved).
    ///
    /// # Errors
    ///
    /// `Unsupported` when the engine cannot launch tools, `InvalidArgument` for a path outside
    /// the worktree, the tool port's errors.
    pub async fn launch_tool(
        &self,
        session: &Arc<RepositorySession>,
        path: &str,
        tool: &MergeToolCommand,
        o: &CallOptions,
    ) -> Result<MergeToolResult> {
        let ports = self.facade.ports(session)?;
        let Some(merge_tool) = &ports.merge_tool else {
            return Err(rewrite_error(
                ErrorCode::Unsupported,
                "rewrite.conflict.noMergeTool",
                "External merge tools are not available.",
            ));
        };
        let rel = to_repo_relative(Self::worktree(session), path)?;
        let parsed = RepoRelativePath::parse(&rel)?;
        merge_tool.launch(&session.info, &parsed, tool, o).await
    }
}
