//! The evidence windows of a flows request: which lines of which files go, chosen from the model
//! and read again from the working folder.
//!
//! Sources (ADR-0009, "Flows with Claude"): the evidence of every entry point, and the evidence
//! of the relations of kind calls, reads and writes, publishes, consumes, sends, authenticates and
//! webhook, when it lies in source code (a file the detectors read as source). Pipelines and their
//! workflow files are never a source: the deploy flow is already known, and a workflow's `env:`
//! block can hold a value. Evidence without lines is never a window.
//!
//! A window is the cited lines with [`CONTEXT_LINES`] before and after, merged with the next when
//! they touch, at most [`MAX_WINDOW_LINES`] lines. A short file can so go whole: its window spans
//! line 1 to its last line, and [`Window::whole_file`] says so (the dialog marks it). Windows are
//! ordered by container, then path, then line; the prompt numbers them W1, W2, ... in that order.
//!
//! Each file is checked before its lines are read: a path the credential rules name, a file the
//! user left out, a path that leaves the working folder or passes a symbolic link (a linked
//! folder inside the repository too, checked before git is asked), a submodule,
//! a missing file, a file larger than the excerpt limit, an ignored file (git's own answer; if it
//! cannot answer, nothing is prepared), a binary file, and finally a window that holds a
//! credential-looking line. A missing file (a link and a path outside the folder included) gives
//! no window and is listed apart, as unreadable.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use gitaverse_app_analysis::secrets::{scan_text, secret_path_rule};
use gitaverse_app_analysis::{ExcludeDetail, ExcludeReason, Excluded, errors};
use gitaverse_arch_detect::{Budget, plan};
use gitaverse_domain::RepositoryInfo;
use gitaverse_kernel::{CallOptions, ErrorCode, Result};
use gitaverse_ports::{FileKind, FileSystemPort, GitEngine};

use crate::excerpt::{MAX_EXCERPT_BYTES, MAX_LINE_CHARS};
use crate::model::{
    ArchModel, ElementId, ElementKind, Evidence, FileRole, RelationKind, TreeEntry,
};
use crate::paths::{Root, check_relative, ensure_inside, is_binary};

/// Lines of context before and after the cited lines.
pub(crate) const CONTEXT_LINES: u32 = 12;

/// The most lines of one window.
pub(crate) const MAX_WINDOW_LINES: u32 = 120;

/// The relations whose evidence gives windows.
pub(crate) const WINDOW_RELATIONS: [RelationKind; 7] = [
    RelationKind::Calls,
    RelationKind::ReadsWrites,
    RelationKind::Publishes,
    RelationKind::Consumes,
    RelationKind::Sends,
    RelationKind::Authenticates,
    RelationKind::Webhook,
];

/// Cited lines of a file (1-based, inclusive) and the container they belong to.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct Cited {
    /// The repository-relative path.
    pub(crate) path: Arc<str>,
    /// The container whose entry point or relation cites them.
    pub(crate) container: ElementId,
    /// The first cited line.
    pub(crate) start: u32,
    /// The last cited line.
    pub(crate) end: u32,
}

/// The lines of a file that go, with the container they belong to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Window {
    /// The container (of the smallest id when several cite the file).
    pub(crate) container: ElementId,
    /// The repository-relative path.
    pub(crate) path: Arc<str>,
    /// The number of the first line (1-based).
    pub(crate) start: u32,
    /// The lines, each cut at [`MAX_LINE_CHARS`] characters, control characters replaced.
    pub(crate) lines: Vec<String>,
    /// True when it spans line 1 to the file's last line: the whole file goes.
    pub(crate) whole_file: bool,
}

impl Window {
    /// How many lines it holds.
    pub(crate) fn len(&self) -> u32 {
        u32::try_from(self.lines.len()).unwrap_or(u32::MAX)
    }

    /// The number of its last line.
    pub(crate) fn end(&self) -> u32 {
        self.start
            .saturating_add(self.len())
            .saturating_sub(1)
            .max(self.start)
    }

    /// The bytes of its lines as the prompt writes them (number, space, text, line end).
    pub(crate) fn bytes(&self) -> u64 {
        let mut n = 0_u64;
        for (i, l) in self.lines.iter().enumerate() {
            let number = u64::from(self.start).saturating_add(u64::try_from(i).unwrap_or(0));
            let digits = u64::try_from(number.to_string().len()).unwrap_or(0);
            n = n.saturating_add(digits + 2 + u64::try_from(l.len()).unwrap_or(u64::MAX));
        }
        n
    }
}

/// What [`select`] chose.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct Selected {
    /// The windows, ordered by container, path and line.
    pub(crate) windows: Vec<Window>,
    /// Files left out, with the reason, sorted by path.
    pub(crate) excluded: Vec<Excluded>,
    /// Files that are missing, behind a symbolic link or outside the working folder, sorted.
    pub(crate) unreadable: Vec<String>,
    /// Files left out as too large.
    pub(crate) too_large: Vec<Arc<str>>,
}

/// The container a relation's evidence belongs to: its start when that is a container, else its
/// end (an external system or an actor calling in, as a webhook does).
pub(crate) fn calling_container<'a>(
    from: &'a ElementId,
    to: &'a ElementId,
) -> Option<&'a ElementId> {
    if from.kind() == ElementKind::Container {
        Some(from)
    } else if to.kind() == ElementKind::Container {
        Some(to)
    } else {
        None
    }
}

/// True when the detectors read the file at `path` as source code (not a manifest, deployment
/// file, pipeline, schema, env file, test or example).
pub(crate) fn is_source(path: &str) -> bool {
    let tree = [TreeEntry {
        path: Arc::from(path),
        size: None,
    }];
    plan(&tree, &Budget::default())
        .wanted
        .iter()
        .any(|w| w.role == FileRole::Source)
}

/// The cited lines of the model that may give windows, sorted by path, container and line.
pub(crate) fn cited(model: &ArchModel) -> Vec<Cited> {
    let pipelines: BTreeSet<&str> = model.pipelines.iter().map(|p| &*p.path).collect();
    let mut source: BTreeMap<Arc<str>, bool> = BTreeMap::new();
    let mut out: BTreeSet<Cited> = BTreeSet::new();
    let mut push = |container: &ElementId, e: &Evidence| {
        let Some(lines) = e.lines else {
            return;
        };
        if pipelines.contains(&*e.path) {
            return;
        }
        let ok = *source
            .entry(Arc::clone(&e.path))
            .or_insert_with(|| is_source(&e.path));
        if !ok {
            return;
        }
        let start = lines.start.max(1);
        out.insert(Cited {
            path: Arc::clone(&e.path),
            container: container.clone(),
            start,
            end: start.saturating_add(lines.lines.max(1) - 1),
        });
    };
    for c in &model.containers {
        for e in &c.entrypoints {
            push(&c.id, &e.evidence);
        }
    }
    for r in &model.relations {
        if !WINDOW_RELATIONS.contains(&r.kind) {
            continue;
        }
        let Some(container) = calling_container(&r.from, &r.to) else {
            continue;
        };
        for e in &r.evidence {
            push(container, e);
        }
    }
    out.into_iter().collect()
}

/// The windows of a file of `total` lines over the cited ranges (1-based, inclusive): each with
/// [`CONTEXT_LINES`] around it, merged with the next when they touch, at most
/// [`MAX_WINDOW_LINES`] lines (a longer one is cut, and the next starts after it). Ranges past
/// the end of the file are clamped or dropped (an evidence may be older than the file).
pub(crate) fn spans(cited: &[(u32, u32)], total: u32) -> Vec<(u32, u32)> {
    let mut ranges: Vec<(u32, u32)> = cited
        .iter()
        .filter_map(|&(s, e)| {
            let s = s.max(1);
            if total == 0 || s > total {
                return None;
            }
            let e = e.max(s).min(total);
            Some((
                s.saturating_sub(CONTEXT_LINES).max(1),
                e.saturating_add(CONTEXT_LINES).min(total),
            ))
        })
        .collect();
    ranges.sort_unstable();
    let cut = |s: u32, e: u32| (s, e.min(s.saturating_add(MAX_WINDOW_LINES - 1)));
    let mut out: Vec<(u32, u32)> = Vec::new();
    for (s, e) in ranges {
        if let Some(last) = out.last_mut()
            && s <= last.1.saturating_add(1)
        {
            if e <= last.1 {
                continue;
            }
            if e - last.0 < MAX_WINDOW_LINES {
                last.1 = e;
                continue;
            }
            let next = last.1 + 1;
            out.push(cut(next, e));
            continue;
        }
        out.push(cut(s, e));
    }
    out
}

/// One line as a window holds it: cut at [`MAX_LINE_CHARS`] characters, every control character
/// but the tab (and the Unicode line separators) replaced by a space.
fn clean_line(line: &str) -> String {
    line.chars()
        .take(MAX_LINE_CHARS)
        .map(|c| {
            if (c.is_control() && c != '\t') || c == '\u{2028}' || c == '\u{2029}' {
                ' '
            } else {
                c
            }
        })
        .collect()
}

/// The lines of `text` (a final line end does not start one more line).
fn lines_of(text: &str) -> Vec<&str> {
    let mut all: Vec<&str> = text
        .split('\n')
        .map(|l| l.strip_suffix('\r').unwrap_or(l))
        .collect();
    if text.is_empty() || text.ends_with('\n') {
        all.pop();
    }
    all
}

/// The windows of one file's text for its cited ranges.
pub(crate) fn windows_of(
    path: &Arc<str>,
    container: &ElementId,
    text: &str,
    cited: &[(u32, u32)],
) -> Vec<Window> {
    let all = lines_of(text);
    let total = u32::try_from(all.len()).unwrap_or(u32::MAX);
    spans(cited, total)
        .into_iter()
        .map(|(s, e)| Window {
            container: container.clone(),
            path: Arc::clone(path),
            whole_file: s == 1 && e == total,
            start: s,
            lines: all
                .iter()
                .skip(usize::try_from(s - 1).unwrap_or(usize::MAX))
                .take(usize::try_from(e - s + 1).unwrap_or(0))
                .map(|l| clean_line(l))
                .collect(),
        })
        .collect()
}

/// A file left out. Only the user's own choice can be undone: flows have no override of a size
/// limit.
fn excluded(path: &Arc<str>, reason: ExcludeReason, detail: Option<ExcludeDetail>) -> Excluded {
    Excluded {
        path: Arc::clone(path),
        reason,
        detail,
        overridable: reason == ExcludeReason::UserExcluded,
    }
}

/// True when a folder between `root` and the file at `rel` holds a `.git` entry: the file
/// belongs to a submodule (or another repository nested in this one).
async fn in_submodule(
    fs: &dyn FileSystemPort,
    root: &Root,
    rel: &str,
    opts: &CallOptions,
) -> Result<bool> {
    let parts: Vec<&str> = rel.split('/').collect();
    let mut dir = String::new();
    for part in parts.iter().take(parts.len().saturating_sub(1)) {
        opts.cancel.check()?;
        if !dir.is_empty() {
            dir.push('/');
        }
        dir.push_str(part);
        if fs
            .stat(&root.join(&format!("{dir}/.git")), opts)
            .await?
            .is_some()
        {
            return Ok(true);
        }
    }
    Ok(false)
}

/// True when a folder between `root` and the file at `rel` is a symbolic link, even one that
/// points inside the repository: git refuses such a path ("beyond a symbolic link"), so it is
/// never asked about it. `links` remembers the folders already looked at.
async fn passes_linked_folder(
    fs: &dyn FileSystemPort,
    root: &Root,
    rel: &str,
    links: &mut BTreeMap<String, bool>,
    opts: &CallOptions,
) -> Result<bool> {
    let parts: Vec<&str> = rel.split('/').collect();
    let mut dir = String::new();
    for part in parts.iter().take(parts.len().saturating_sub(1)) {
        opts.cancel.check()?;
        let parent = dir.clone();
        if !dir.is_empty() {
            dir.push('/');
        }
        dir.push_str(part);
        let linked = if let Some(&linked) = links.get(&dir) {
            linked
        } else {
            let folder = if parent.is_empty() {
                root.path.clone()
            } else {
                root.join(&parent)
            };
            let linked = fs
                .read_dir(&folder, opts)
                .await?
                .into_iter()
                .any(|e| e.name == *part && e.kind == FileKind::Symlink);
            links.insert(dir.clone(), linked);
            linked
        };
        if linked {
            return Ok(true);
        }
    }
    Ok(false)
}

/// The error passes when it is a cancellation; any other makes the file unreadable.
fn unreadable_or(e: gitaverse_kernel::AppError) -> Result<()> {
    if e.code() == ErrorCode::Cancelled {
        Err(e)
    } else {
        Ok(())
    }
}

/// The container a file belongs to (the smallest id that cites it) and its cited ranges.
type CitedFile = (ElementId, Vec<(u32, u32)>);

/// A file whose cited lines may go.
struct Candidate {
    path: Arc<str>,
    container: ElementId,
    ranges: Vec<(u32, u32)>,
}

/// Chooses the windows of `model` in the working folder `root` of the repository `info`: the
/// checks of the module documentation, then the lines. `toggled` names the files the user left
/// out.
///
/// # Errors
///
/// `Cancelled`; `PreconditionFailed` (`ignore_check_failed`) when git cannot say which files are
/// ignored (nothing may be sent then).
pub(crate) async fn select(
    fs: &dyn FileSystemPort,
    root: &Root,
    info: &RepositoryInfo,
    engine: &GitEngine,
    model: &ArchModel,
    toggled: &[String],
    opts: &CallOptions,
) -> Result<Selected> {
    let user: BTreeSet<&str> = toggled.iter().map(String::as_str).collect();
    let mut by_path: BTreeMap<Arc<str>, CitedFile> = BTreeMap::new();
    for c in cited(model) {
        let entry = by_path
            .entry(Arc::clone(&c.path))
            .or_insert_with(|| (c.container.clone(), Vec::new()));
        if c.container < entry.0 {
            entry.0 = c.container.clone();
        }
        entry.1.push((c.start, c.end));
    }
    let mut out = Selected::default();
    let mut candidates: Vec<Candidate> = Vec::new();
    let mut links: BTreeMap<String, bool> = BTreeMap::new();
    for (path, (container, ranges)) in by_path {
        opts.cancel.check()?;
        if check_relative(&path).is_err() {
            out.unreadable.push(path.to_string());
            continue;
        }
        if let Some(rule) = secret_path_rule(&path) {
            out.excluded.push(excluded(
                &path,
                ExcludeReason::SecretPath,
                Some(ExcludeDetail {
                    rule: rule.to_owned(),
                    line: None,
                }),
            ));
            continue;
        }
        if user.contains(&*path) {
            out.excluded
                .push(excluded(&path, ExcludeReason::UserExcluded, None));
            continue;
        }
        if let Err(e) = ensure_inside(fs, root, &path, opts).await {
            unreadable_or(e)?;
            out.unreadable.push(path.to_string());
            continue;
        }
        match passes_linked_folder(fs, root, &path, &mut links, opts).await {
            Ok(false) => {}
            Ok(true) => {
                out.unreadable.push(path.to_string());
                continue;
            }
            Err(e) => {
                unreadable_or(e)?;
                out.unreadable.push(path.to_string());
                continue;
            }
        }
        match in_submodule(fs, root, &path, opts).await {
            Ok(true) => {
                out.excluded
                    .push(excluded(&path, ExcludeReason::Submodule, None));
                continue;
            }
            Ok(false) => {}
            Err(e) => {
                unreadable_or(e)?;
                out.unreadable.push(path.to_string());
                continue;
            }
        }
        let stat = match fs.stat(&root.join(&path), opts).await {
            Ok(Some(stat)) if stat.kind == FileKind::File => stat,
            Ok(_) => {
                out.unreadable.push(path.to_string());
                continue;
            }
            Err(e) => {
                unreadable_or(e)?;
                out.unreadable.push(path.to_string());
                continue;
            }
        };
        if stat.size > MAX_EXCERPT_BYTES {
            out.excluded
                .push(excluded(&path, ExcludeReason::TooLarge, None));
            out.too_large.push(Arc::clone(&path));
            continue;
        }
        candidates.push(Candidate {
            path,
            container,
            ranges,
        });
    }

    if !candidates.is_empty() {
        let paths: Vec<String> = candidates.iter().map(|c| c.path.to_string()).collect();
        let ignored: BTreeSet<String> = engine
            .status
            .ignored_paths(info, &paths, opts)
            .await
            .map_err(|e| {
                if e.code() == ErrorCode::Cancelled {
                    e
                } else {
                    errors::ignore_check_failed(&e)
                }
            })?
            .into_iter()
            .collect();
        for c in candidates {
            opts.cancel.check()?;
            if ignored.contains(&*c.path) {
                out.excluded
                    .push(excluded(&c.path, ExcludeReason::Ignored, None));
                continue;
            }
            let bytes = match fs.read_file(&root.join(&c.path), opts).await {
                Ok(bytes) => bytes,
                Err(e) => {
                    unreadable_or(e)?;
                    out.unreadable.push(c.path.to_string());
                    continue;
                }
            };
            if is_binary(&bytes) {
                out.excluded
                    .push(excluded(&c.path, ExcludeReason::Binary, None));
                continue;
            }
            let text = String::from_utf8_lossy(&bytes);
            let windows = windows_of(&c.path, &c.container, &text, &c.ranges);
            let hit = windows.iter().find_map(|w| {
                scan_text(&w.lines.join("\n")).map(|h| (h.rule, w.start + h.line - 1))
            });
            if let Some((rule, line)) = hit {
                out.excluded.push(excluded(
                    &c.path,
                    ExcludeReason::SecretContent,
                    Some(ExcludeDetail {
                        rule: rule.to_owned(),
                        line: Some(line),
                    }),
                ));
                continue;
            }
            out.windows.extend(windows);
        }
    }
    out.windows
        .sort_by(|a, b| (&a.container, &a.path, a.start).cmp(&(&b.container, &b.path, b.start)));
    out.excluded.sort_by(|a, b| {
        (&a.path, a.detail.as_ref().and_then(|d| d.line))
            .cmp(&(&b.path, b.detail.as_ref().and_then(|d| d.line)))
    });
    out.unreadable.sort();
    out.unreadable.dedup();
    Ok(out)
}

#[cfg(test)]
#[path = "windows_tests.rs"]
mod tests;
