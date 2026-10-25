//! Building patches from hunk/line selections. Port of `patch/build.ts`.

use gitaverse_domain::{DiffLineKind, DiffStatus, FileDiff, Hunk};
use gitaverse_kernel::{ErrorCode, Result};

use super::hunk_ops::{
    TrackedLine, check_line_indices, classify, fix_no_newline, make_hunk, positions_of,
};
use super::render::{FileChange, PatchWriter, file_change_of};
use super::types::{HunkSelection, PatchMode};
use crate::errors::{Param, make_error, num, text};

/// A run of selected lines placed on the real side of the target.
struct Group {
    lines: Vec<TrackedLine>,
    real_pos: u32,
    real_count: u32,
    virtual_count: u32,
    has_changes: bool,
    section: Option<String>,
}

/// The selected line mask of every hunk (`None`: the hunk is not selected).
type Picked = Vec<Option<Vec<bool>>>;

fn invalid(
    key: &'static str,
    fallback: &'static str,
    params: Vec<Param>,
) -> gitaverse_kernel::AppError {
    make_error(ErrorCode::InvalidArgument, key, fallback, params)
}

fn unsupported(
    key: &'static str,
    fallback: &'static str,
    params: Vec<Param>,
) -> gitaverse_kernel::AppError {
    make_error(ErrorCode::Unsupported, key, fallback, params)
}

fn change_mask(h: &Hunk) -> Vec<bool> {
    h.lines
        .iter()
        .map(|l| l.kind != DiffLineKind::Context)
        .collect()
}

fn check_file(file: &FileDiff, sel: &HunkSelection) -> Result<()> {
    let s = &file.summary;
    let path = || text("path", s.path.as_str());
    if sel.path != s.path {
        return Err(invalid(
            "patch.pathMismatch",
            "The selection belongs to a different file.",
            vec![path(), text("selected", sel.path.as_str())],
        ));
    }
    if s.binary {
        return Err(unsupported(
            "patch.binary",
            "Binary files cannot be patched by lines.",
            vec![path()],
        ));
    }
    if file.truncated {
        return Err(unsupported(
            "patch.truncated",
            "The diff of this file was truncated; load it in full first.",
            vec![path()],
        ));
    }
    if matches!(
        s.status,
        DiffStatus::TypeChanged | DiffStatus::Unmerged | DiffStatus::Unknown
    ) {
        return Err(unsupported(
            "patch.status",
            "Type changes and unmerged files cannot be patched by lines.",
            vec![path(), text("status", s.status.as_char().to_string())],
        ));
    }
    if file
        .hunks
        .iter()
        .flat_map(|h| &h.lines)
        .any(|l| l.text.contains('\n'))
    {
        return Err(invalid(
            "patch.lineBreakInLine",
            "A diff line contains a line break.",
            vec![path()],
        ));
    }
    Ok(())
}

fn pick(file: &FileDiff, sel: &HunkSelection) -> Result<Picked> {
    let mut picked: Picked = vec![None; file.hunks.len()];
    for entry in &sel.hunks {
        let (Some(h), Some(slot)) = (file.hunks.get(entry.index), picked.get_mut(entry.index))
        else {
            return Err(invalid(
                "patch.hunkOutOfRange",
                "The selection names a hunk that is not in the diff.",
                vec![num("hunk", entry.index), num("hunks", file.hunks.len())],
            ));
        };
        if slot.is_some() {
            return Err(invalid(
                "patch.duplicateHunk",
                "A hunk is selected twice.",
                vec![num("hunk", entry.index)],
            ));
        }
        *slot = Some(match &entry.lines {
            None => change_mask(h),
            Some(lines) => check_line_indices(lines, h.lines.len(), entry.index)?,
        });
    }
    Ok(picked)
}

fn is_whole(file: &FileDiff, picked: &Picked) -> bool {
    file.hunks.iter().zip(picked).all(|(h, mask)| {
        mask.as_ref().is_some_and(|mask| {
            h.lines
                .iter()
                .zip(mask)
                .all(|(l, &selected)| l.kind == DiffLineKind::Context || selected)
        })
    })
}

fn is_move(file: &FileDiff) -> bool {
    matches!(
        file.summary.status,
        DiffStatus::Renamed | DiffStatus::Copied
    ) && file.summary.orig_path.is_some()
}

/// Whether a whole-file selection without hunks still carries a change `git apply` accepts
/// (`git apply` rejects a bare `diff --git` header: "No valid patches in input").
fn has_file_level_change(file: &FileDiff) -> bool {
    let s = &file.summary;
    if matches!(s.status, DiffStatus::Added | DiffStatus::Deleted) || is_move(file) {
        return true;
    }
    matches!((&s.mode_old, &s.mode_new), (Some(o), Some(n)) if o != n)
}

/// Groups the selected hunks on the real side. Hunks that touch there (for example the two
/// halves of `split_hunk`) are joined, so context next to a selected change is never lost; an
/// unselected hunk still contributes its context to a neighbour it touches.
fn group_hunks(file: &FileDiff, picked: &Picked, forward: bool) -> Result<Vec<Group>> {
    let mut groups: Vec<Group> = Vec::new();
    let mut real_end: u32 = 0;
    for (i, h) in file.hunks.iter().enumerate() {
        let mask = picked.get(i).and_then(Option::as_deref).unwrap_or(&[]);
        let tracked = classify(h, mask, forward);
        let pos = positions_of(&h.header);
        let real_pos = if forward { pos.old_pos } else { pos.new_pos };
        if real_pos < real_end {
            return Err(invalid(
                "patch.overlappingHunks",
                "The hunks of the diff overlap or are out of order.",
                vec![num("hunk", i)],
            ));
        }
        let joins = !groups.is_empty() && real_pos == real_end;
        if !joins {
            groups.push(Group {
                lines: Vec::new(),
                real_pos,
                real_count: 0,
                virtual_count: 0,
                has_changes: false,
                section: h.header.section.clone(),
            });
        }
        let Some(group) = groups.last_mut() else {
            debug_assert!(false, "a group was just pushed");
            return Err(gitaverse_kernel::AppError::internal(
                "group_hunks: no current group",
            ));
        };
        group.lines.reserve(tracked.len());
        for entry in tracked {
            match entry.line.kind {
                DiffLineKind::Context => {
                    group.real_count += 1;
                    group.virtual_count += 1;
                }
                kind => {
                    group.has_changes = true;
                    let is_real = if forward {
                        kind == DiffLineKind::Del
                    } else {
                        kind == DiffLineKind::Add
                    };
                    if is_real {
                        group.real_count += 1;
                    } else {
                        group.virtual_count += 1;
                    }
                }
            }
            group.lines.push(entry);
        }
        real_end = group.real_pos.saturating_add(group.real_count);
    }
    groups.retain(|g| g.has_changes);
    Ok(groups)
}

fn place(groups: Vec<Group>, forward: bool) -> Vec<Hunk> {
    let mut delta: i64 = 0;
    groups
        .into_iter()
        .map(|g| {
            let virtual_pos = i64::from(g.real_pos) + delta;
            delta += i64::from(g.virtual_count) - i64::from(g.real_count);
            // Consistent hunks never place the virtual side before the start of the file.
            let virtual_pos = u32::try_from(virtual_pos.max(0)).unwrap_or(u32::MAX);
            let lines = fix_no_newline(g.lines, forward).into_iter().map(|t| t.line);
            if forward {
                make_hunk(lines, g.real_pos, virtual_pos, g.section)
            } else {
                make_hunk(lines, virtual_pos, g.real_pos, g.section)
            }
        })
        .collect()
}

/// The file-level part of the patch. A whole-file selection carries the full change (mode change,
/// creation, deletion, rename, copy). A partial one is a plain content change of the file on the
/// real side, unless that file does not exist there (a creation, rename or copy applied forwards;
/// a deletion applied in reverse), in which case the creation/deletion/rename/copy is kept and
/// only the mode change is left out.
fn change_for(file: &FileDiff, whole: bool, forward: bool) -> Result<FileChange> {
    let s = &file.summary;
    if !forward && s.status == DiffStatus::Copied && whole && s.orig_path.is_some() {
        return Err(unsupported(
            "patch.reverseCopy",
            "A whole copied file cannot be reverted by a patch; remove the copy instead.",
            vec![text("path", s.path.as_str())],
        ));
    }
    if whole {
        return Ok(file_change_of(file, true));
    }
    let real_exists = if forward {
        s.status != DiffStatus::Added && !is_move(file)
    } else {
        s.status != DiffStatus::Deleted
    };
    if !real_exists {
        return Ok(file_change_of(file, false));
    }
    let real_path = if forward {
        s.orig_path.as_ref().unwrap_or(&s.path)
    } else {
        &s.path
    };
    Ok(FileChange::Modify {
        path: real_path.to_string(),
        modes: None,
    })
}

/// Builds the patch that applies the selected hunks/lines of `file` for `mode` (see
/// [`PatchMode`] for the `git apply` flags each mode is meant for).
///
/// The patch keeps every context line of the source hunks, recomputes all hunk headers, writes
/// line text byte for byte (CRLF survives) and keeps `\ No newline at end of file` valid. A file
/// without hunks (pure mode change, rename or empty new file) is selected with no hunks.
///
/// # Errors
///
/// `InvalidArgument` when the selection names another file, a missing or duplicate hunk or a
/// line outside its hunk, selects no change, or the hunks overlap; `Unsupported` for binary,
/// truncated, type-changed or unmerged files, line-level selections in submodule diffs, and
/// reverting a whole copy.
pub(crate) fn build(file: &FileDiff, sel: &HunkSelection, mode: PatchMode) -> Result<String> {
    check_file(file, sel)?;
    let picked = pick(file, sel)?;
    let forward = mode.is_forward();
    let whole = is_whole(file, &picked);
    if file.summary.submodule == Some(true) && !whole {
        return Err(unsupported(
            "patch.submodulePartial",
            "A submodule change can only be selected as a whole.",
            vec![text("path", file.summary.path.as_str())],
        ));
    }
    let groups = group_hunks(file, &picked, forward)?;
    let hunks = place(groups, forward);
    if hunks.is_empty() && !(whole && has_file_level_change(file)) {
        return Err(invalid(
            "patch.emptySelection",
            "The selection contains no change.",
            vec![text("path", file.summary.path.as_str())],
        ));
    }
    let change = change_for(file, whole, forward)?;
    let mut w = PatchWriter::new();
    w.file(&change, &hunks);
    Ok(w.build())
}
