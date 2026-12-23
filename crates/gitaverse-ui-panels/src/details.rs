//! What the right panel shows, computed from the state without GPUI (TS `RightPanel.tsx`): its
//! mode, the commit details (signature, star, file groups, dates), the working changes and the
//! commit form (summary counter, amend notice, commit button).

use gitaverse_ui_model::demo::{
    files_for, format_date_at, hash, is_object_id, relative_date, short_sha,
};
use gitaverse_ui_model::graph::{head_of, node_size};
use gitaverse_ui_model::{
    AppState, Commit, FileChange, FileSource, RightPanelMode, Selection, SizeBy, StageState,
    WipFile,
};

/// What the right panel shows (TS `mode`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RightMode {
    /// The pull request (`rp: 'pr'`).
    PullRequest,
    /// The demo's conflicted rebase while the working changes are selected.
    Conflict,
    /// The selected commit.
    Commit,
    /// The working changes and the commit form.
    Wip,
}

/// The panel's mode and, in [`RightMode::Commit`], the selected commit.
pub fn right_mode(s: &AppState) -> (RightMode, Option<&Commit>) {
    let selected = match &s.sel {
        Selection::Commit(id) => s.commit(id),
        Selection::Wip => None,
    };
    if s.rp == RightPanelMode::PullRequest {
        (RightMode::PullRequest, None)
    } else if s.rebase.is_some() && s.sel == Selection::Wip {
        (RightMode::Conflict, None)
    } else if selected.is_some() {
        (RightMode::Commit, selected)
    } else {
        (RightMode::Wip, None)
    }
}

// ------------------------------------------------------------------ commit details

/// Whether a commit shows "Verified": a real commit's checked signature, or the demo's
/// deterministic pattern (two commits in three).
pub fn is_signed(c: &Commit) -> bool {
    c.signed
        .unwrap_or_else(|| !is_object_id(&c.id) && !hash(&c.id).is_multiple_of(3))
}

/// The tooltip of the "Verified" mark.
pub const SIGNATURE_TITLE: &str = "Good SSH signature · ed25519";

/// The largest star next to the churn: larger than the graph's, which share a row with labels.
const MAX_STAR_PX: f64 = 30.0;

/// The diameter of the star next to the churn, in pixels: it grows as the graph's do, from 12
/// to 30. `c` is the commit with what was loaded for it ([`AppState::detailed`]).
pub fn star_px(c: &Commit, size_by: SizeBy) -> f64 {
    node_size(c, None, size_by, MAX_STAR_PX)
}

/// `1 changed file`, `3 changed files`.
pub fn changed_files_label(n: usize) -> String {
    format!(
        "{n} {}",
        if n == 1 {
            "changed file"
        } else {
            "changed files"
        }
    )
}

/// The directory of a path with its trailing slash, `./` for a top-level file (the tree
/// view's folder rows).
pub fn dir_of(p: &str) -> String {
    match p.rfind('/') {
        Some(i) => format!("{}/", &p[..i]),
        None => "./".to_owned(),
    }
}

/// The file name of a path.
pub fn file_name(p: &str) -> &str {
    p.rsplit('/').next().unwrap_or(p)
}

/// A commit's files grouped by directory, directories in sorted order, files in commit order.
pub fn file_groups(files: &[FileChange]) -> Vec<(String, Vec<FileChange>)> {
    let mut groups: Vec<(String, Vec<FileChange>)> = Vec::new();
    for f in files {
        let dir = dir_of(&f.p);
        match groups.iter_mut().find(|(d, _)| *d == dir) {
            Some((_, list)) => list.push(f.clone()),
            None => groups.push((dir, vec![f.clone()])),
        }
    }
    groups.sort_by(|(a, _), (b, _)| a.cmp(b));
    groups
}

/// The files of the selected commit (TS `filesFor`).
pub fn commit_files(c: &Commit) -> Vec<FileChange> {
    files_for(c)
}

/// The author line: `authored 3 days ago · Oct 19, 2026 · 14:02` (dates at `utc_offset`
/// minutes, relative to `now` in milliseconds since the epoch).
pub fn authored_line(c: &Commit, now: i64, utc_offset_minutes: i64) -> String {
    format!(
        "authored {} · {}",
        relative_date(c.ts, now),
        format_date_at(c.ts, utc_offset_minutes)
    )
}

/// The toast after "Restore this file from the commit": not connected for real repositories,
/// simulated (with Undo) in the demo.
pub fn restore_message(
    s: &AppState,
    c: &Commit,
    f: &FileChange,
) -> (String, Option<&'static str>, bool) {
    if s.repo.is_some() {
        (
            "Restoring a file from a commit isn't connected yet.".to_owned(),
            Some("construction"),
            false,
        )
    } else {
        (
            format!("Restored {} from {}", f.p, short_sha(&c.id)),
            None,
            true,
        )
    }
}

/// Whether a commit file row is the selected file.
pub fn commit_file_selected(s: &AppState, f: &FileChange) -> bool {
    s.sel_file
        .as_ref()
        .is_some_and(|sf| sf.p == f.p && sf.src == FileSource::Commit)
}

/// The horizontal shift of the "More actions" menu from its button, in pixels (TS `r.left -
/// 160`), and the gap below it (TS `r.bottom + 4`).
pub const MORE_MENU_SHIFT: f64 = 160.0;
/// The gap between the "More actions" button and its menu.
pub const MORE_MENU_GAP: f64 = 4.0;

// ------------------------------------------------------------------ working changes

/// The unstaged side: files that are not fully staged.
pub fn unstaged(wip: &[WipFile]) -> Vec<&WipFile> {
    wip.iter().filter(|f| f.st != StageState::Staged).collect()
}

/// The staged side: files that are not fully unstaged.
pub fn staged(wip: &[WipFile]) -> Vec<&WipFile> {
    wip.iter()
        .filter(|f| f.st != StageState::Unstaged)
        .collect()
}

/// Whether a working-copy row on the staged (or unstaged) side is the selected file.
pub fn wip_file_selected(s: &AppState, f: &WipFile, staged_side: bool) -> bool {
    let area = if staged_side {
        gitaverse_ui_model::FileArea::Staged
    } else {
        gitaverse_ui_model::FileArea::Unstaged
    };
    s.sel_file.as_ref().is_some_and(|sf| {
        sf.p == f.p
            && sf.src == FileSource::Wip
            && sf.area.unwrap_or(gitaverse_ui_model::FileArea::Unstaged) == area
    })
}

/// The commit summary's suggested and hard lengths.
pub const SUMMARY_SOFT: usize = 50;
/// The length git tools wrap at; the counter shows `n / 72`.
pub const SUMMARY_MAX: usize = 72;

/// The summary's length as TS counted it (UTF-16 code units).
pub fn summary_len(summary: &str) -> usize {
    summary.encode_utf16().count()
}

/// The counter text: `20 / 72`.
pub fn summary_counter(summary: &str) -> String {
    format!("{} / {SUMMARY_MAX}", summary_len(summary))
}

/// How the summary length is coloured.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SummaryTone {
    /// Up to 50: faint counter, accent guide.
    Fine,
    /// 51 to 72: warning colour.
    Long,
    /// Over 72: the deletion colour.
    TooLong,
}

/// The tone of a summary of `len` units.
pub fn summary_tone(len: usize) -> SummaryTone {
    if len > SUMMARY_MAX {
        SummaryTone::TooLong
    } else if len > SUMMARY_SOFT {
        SummaryTone::Long
    } else {
        SummaryTone::Fine
    }
}

/// The share of the guide bar under the summary (0 to 1).
#[expect(
    clippy::cast_precision_loss,
    reason = "summary lengths are far below 2^23"
)]
pub fn guide_fraction(len: usize) -> f32 {
    (len as f32 / SUMMARY_MAX as f32).min(1.0)
}

/// Whether HEAD is already on its remote (amending then needs a force push): the lane's
/// remote marker is at or after HEAD.
pub fn is_published(s: &AppState) -> bool {
    let Some(l) = s.lanes.get(s.head) else {
        return false;
    };
    let remote = l.remote.as_ref().and_then(|id| s.commit(id));
    let hd = head_of(&s.commits, s.head);
    matches!((remote, hd), (Some(r), Some(h)) if r.seq >= h.seq)
}

/// The notice under the options while Amend is ticked.
pub fn amend_notice(published: bool) -> &'static str {
    if published {
        "HEAD is pushed — amending will need a force push (with lease)"
    } else {
        "HEAD is not pushed yet — safe to amend"
    }
}

/// The commit button's text: `Amend commit`, `Commit 1 file`, `Commit 3 files`.
pub fn commit_label(s: &AppState) -> String {
    if s.amend {
        return "Amend commit".to_owned();
    }
    let n = staged(&s.wip).len();
    format!("Commit {n}{}", if n == 1 { " file" } else { " files" })
}

/// The demo's pre-commit hook output (TS `HOOK_LOG`).
pub const HOOK_LOG: &str = "✖ eslint --fix
src/palette/rank.ts
  14:58  error  'limit' is assigned a value but never used  no-unused-vars
✖ 1 problem (1 error, 0 warnings)";

/// The message of a clean working copy.
pub const CLEAN_TITLE: &str = "Working copy is clean.";
/// Its second line.
pub const CLEAN_HINT: &str = "Edit a file or pop a stash to see changes here.";

/// The description's placeholder.
pub const DESCRIPTION_PLACEHOLDER: &str =
    "Description — wrap at 72 · Co-authored-by: trailers welcome";

#[cfg(test)]
mod tests;
