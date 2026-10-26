//! Pure parsers of the rewrite engine (port of `rewrite/parse.ts`): unmerged index entries
//! (`git ls-files -u -z`) grouped per path, and `git merge-tree --write-tree -z` output.

use std::collections::HashMap;

use gitaverse_domain::{ConflictKind, Oid, RepoRelativePath};
use gitaverse_git_parsers::{LsFilesParser, LsFilesParserOptions, StreamingParser};
use gitaverse_kernel::{AppError, ErrorCode, Message, Result};
use gitaverse_ports::{ConflictEntry, ConflictEntryType, MergeMessage, StageInfo};
use serde::Serialize;

/// `git status`' classification of an unmerged path by the stages it has (TS `conflictKindOf`,
/// whose stage mask has bit 0 = stage 1); `None` when it has none.
pub(crate) fn conflict_kind_of(base: bool, ours: bool, theirs: bool) -> Option<ConflictKind> {
    match (base, ours, theirs) {
        (false, false, false) => None,
        (true, false, false) => Some(ConflictKind::BothDeleted),
        (false, true, false) => Some(ConflictKind::AddedByUs),
        (true, true, false) => Some(ConflictKind::DeletedByThem),
        (false, false, true) => Some(ConflictKind::AddedByThem),
        (true, false, true) => Some(ConflictKind::DeletedByUs),
        (false, true, true) => Some(ConflictKind::BothAdded),
        (true, true, true) => Some(ConflictKind::BothModified),
    }
}

/// The object type of a conflicted path from the modes of its stages.
pub(crate) fn entry_type_of(stages: &[Option<&StageInfo>]) -> ConflictEntryType {
    let modes = || stages.iter().flatten().map(|s| s.mode.as_str());
    if modes().any(|m| m == "160000") {
        ConflictEntryType::Submodule
    } else if modes().any(|m| m == "120000") {
        ConflictEntryType::Symlink
    } else {
        ConflictEntryType::File
    }
}

fn parse_failure(what: &str, near: &str) -> AppError {
    let near: String = near.chars().take(120).collect();
    AppError::new(
        ErrorCode::ParseError,
        Message::new("error.rewrite.parse", "Unexpected output of git {what}.")
            .with_param("what", what.to_owned()),
    )
    .with_detail("parser", what.to_owned())
    .with_detail("near", near)
}

/// One index stage of a path, as `ls-files -u` or `merge-tree` print it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct StagedEntry {
    pub(crate) path: RepoRelativePath,
    pub(crate) path_lossy: bool,
    pub(crate) mode: String,
    pub(crate) oid: Oid,
    pub(crate) stage: u8,
}

#[derive(Debug)]
struct StageSlot {
    path: RepoRelativePath,
    path_lossy: bool,
    stages: [Option<StageInfo>; 3],
}

/// Groups stage entries (any order, as `ls-files -u` or merge-tree print them) into one
/// [`ConflictEntry`] per path, in first-seen order.
///
/// # Errors
///
/// `ParseError` for a stage outside 1..=3 or a stage given twice for one path.
pub(crate) fn group_stages(entries: Vec<StagedEntry>, what: &str) -> Result<Vec<ConflictEntry>> {
    let mut slots: Vec<StageSlot> = Vec::new();
    let mut by_path: HashMap<String, usize> = HashMap::new();
    for e in entries {
        let Some(index) = usize::from(e.stage).checked_sub(1).filter(|i| *i < 3) else {
            return Err(parse_failure(what, &format!("stage {}", e.stage)));
        };
        let at = if let Some(at) = by_path.get(e.path.as_str()) {
            *at
        } else {
            by_path.insert(e.path.as_str().to_owned(), slots.len());
            slots.push(StageSlot {
                path: e.path.clone(),
                path_lossy: e.path_lossy,
                stages: [None, None, None],
            });
            slots.len() - 1
        };
        let Some(slot) = slots.get_mut(at).and_then(|s| s.stages.get_mut(index)) else {
            return Err(AppError::internal("group_stages: slot index out of range"));
        };
        if slot.is_some() {
            return Err(parse_failure(what, &format!("duplicate stage {}", e.path)));
        }
        *slot = Some(StageInfo {
            mode: e.mode,
            oid: e.oid,
        });
    }
    Ok(slots
        .into_iter()
        .map(|slot| {
            let [base, ours, theirs] = slot.stages;
            // Every slot has at least one stage (it was created for one), so the kind exists.
            let kind = conflict_kind_of(base.is_some(), ours.is_some(), theirs.is_some())
                .unwrap_or(ConflictKind::BothModified);
            let entry_type = entry_type_of(&[base.as_ref(), ours.as_ref(), theirs.as_ref()]);
            ConflictEntry {
                path: slot.path,
                path_lossy: slot.path_lossy,
                kind,
                entry_type,
                base,
                ours,
                theirs,
            }
        })
        .collect())
}

/// Parses `git ls-files -u -z` (`mode SP oid SP stage TAB path NUL`) into conflict entries
/// (TS `parseUnmerged`, exported as `parseUnmergedEntries`).
///
/// # Errors
///
/// `ParseError` for malformed or unterminated output, a stage-0 entry or a stage given twice.
pub fn parse_unmerged_entries(bytes: &[u8]) -> Result<Vec<ConflictEntry>> {
    let parsed = LsFilesParser::new(LsFilesParserOptions { stage: true }).parse_all(bytes)?;
    let mut staged = Vec::with_capacity(parsed.len());
    for e in parsed {
        let (Some(mode), Some(oid), Some(stage)) = (e.mode, e.oid, e.stage) else {
            return Err(parse_failure("ls-files -u", e.path.as_str()));
        };
        staged.push(StagedEntry {
            path: e.path,
            path_lossy: e.path_lossy,
            mode,
            oid,
            stage,
        });
    }
    group_stages(staged, "ls-files -u")
}

/// Strict UTF-8, or the lossy decoding flagged as lossy.
fn decode_path(bytes: &[u8]) -> (String, bool) {
    match std::str::from_utf8(bytes) {
        Ok(s) => (s.to_owned(), false),
        Err(_) => (String::from_utf8_lossy(bytes).into_owned(), true),
    }
}

fn lossy(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

/// Splits NUL-terminated tokens; the last token is what follows the final NUL.
fn split_nul(bytes: &[u8]) -> Vec<&[u8]> {
    bytes.split(|b| *b == 0).collect()
}

/// `<mode> SP <oid> SP <stage> TAB` exactly (TS `stageLine`): the mode, oid and stage.
fn stage_head(head: &[u8]) -> Option<(String, String, u8)> {
    let head = head.strip_suffix(b"\t")?;
    let mut parts = head.split(|b| *b == b' ');
    let (mode, oid, stage) = (parts.next()?, parts.next()?, parts.next()?);
    if parts.next().is_some() {
        return None;
    }
    let mode_ok = mode.len() == 6 && mode.iter().all(|b| (b'0'..=b'7').contains(b));
    let oid_ok = (oid.len() == 40 || oid.len() == 64)
        && oid
            .iter()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(b));
    let stage = match stage {
        b"1" => 1,
        b"2" => 2,
        b"3" => 3,
        _ => return None,
    };
    (mode_ok && oid_ok).then(|| (lossy(mode), lossy(oid), stage))
}

/// Parsed `git merge-tree --write-tree -z` output (TS `MergeTreeOutput`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MergeTreeOutput {
    /// The merged tree.
    pub tree: Oid,
    /// The conflicted paths.
    pub conflicts: Vec<ConflictEntry>,
    /// git's informational messages.
    pub messages: Vec<MergeMessage>,
}

/// Parses `git merge-tree --write-tree -z` (with conflicted file info and messages; TS
/// `parseMergeTree`, exported as `parseMergeTreeOutput`):
///
/// ```text
/// <tree>NUL ( <mode> SP <oid> SP <stage> TAB <path> NUL )* NUL
/// ( <count> NUL <path> NUL{count} <type> NUL <message> NUL )* [<advice text> NUL]
/// ```
///
/// A clean merge prints only `<tree>NUL` (the conflict and message sections are absent).
///
/// # Errors
///
/// `ParseError` for output that does not follow that layout.
pub fn parse_merge_tree_output(bytes: &[u8]) -> Result<MergeTreeOutput> {
    const WHAT: &str = "merge-tree";
    let mut tokens = split_nul(bytes);
    // Every record ends with NUL, except git's trailing free-form advice (kept as a note).
    if tokens.last().is_some_and(|t| t.is_empty()) {
        tokens.pop();
    } else if tokens.len() < 2 {
        return Err(parse_failure(WHAT, "output does not end with NUL"));
    }
    let tree_text = lossy(tokens.first().copied().unwrap_or_default());
    let tree = Oid::parse(&tree_text).map_err(|_| parse_failure(WHAT, &tree_text))?;
    let mut i = 1;
    let mut stages = Vec::new();
    while let Some(t) = tokens.get(i) {
        i += 1;
        if t.is_empty() {
            break;
        }
        let head = t
            .iter()
            .position(|b| *b == b'\t')
            .and_then(|tab| t.get(..=tab))
            .unwrap_or_default();
        let Some((mode, oid_text, stage)) = stage_head(head) else {
            return Err(parse_failure(WHAT, &lossy(t)));
        };
        let (path_text, path_lossy) = decode_path(t.get(head.len()..).unwrap_or_default());
        let (Ok(oid), Ok(path)) = (Oid::parse(&oid_text), RepoRelativePath::parse(&path_text))
        else {
            return Err(parse_failure(WHAT, &lossy(t)));
        };
        stages.push(StagedEntry {
            path,
            path_lossy,
            mode,
            oid,
            stage,
        });
    }
    let conflicts = group_stages(stages, WHAT)?;
    let mut messages = Vec::new();
    while let Some(count_token) = tokens.get(i) {
        let count_text = lossy(count_token);
        let is_count =
            (1..=9).contains(&count_text.len()) && count_text.bytes().all(|b| b.is_ascii_digit());
        if !is_count {
            // git appends free-form advice (e.g. how to resolve submodule conflicts) without
            // the count/type framing: keep it as one trailing note.
            let note = tokens
                .get(i..)
                .unwrap_or_default()
                .iter()
                .map(|t| lossy(t))
                .collect::<Vec<_>>()
                .join("\n");
            messages.push(MergeMessage {
                paths: Vec::new(),
                message_type: "note".to_owned(),
                message: note.trim().to_owned(),
            });
            break;
        }
        let count: usize = count_text
            .parse()
            .map_err(|_| parse_failure(WHAT, &count_text))?;
        if i + count + 2 >= tokens.len() {
            return Err(parse_failure(WHAT, "truncated message"));
        }
        let mut paths = Vec::with_capacity(count);
        for k in 1..=count {
            let (text, _) = decode_path(tokens.get(i + k).copied().unwrap_or_default());
            let path =
                RepoRelativePath::parse(&text).map_err(|_| parse_failure(WHAT, "message path"))?;
            paths.push(path);
        }
        let message_type = lossy(tokens.get(i + count + 1).copied().unwrap_or_default());
        let message = lossy(tokens.get(i + count + 2).copied().unwrap_or_default())
            .trim_end_matches('\n')
            .to_owned();
        messages.push(MergeMessage {
            paths,
            message_type,
            message,
        });
        i += count + 3;
    }
    Ok(MergeTreeOutput {
        tree,
        conflicts,
        messages,
    })
}
