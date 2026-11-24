//! The editor's History panel: the commits that changed the open drawing (git log over its
//! `drawing.json`, following renames), each with a thumbnail of that version, and a "Working
//! copy" entry when there are uncommitted changes.
//!
//! Choosing a version compares it with the one before (or with a base chosen with "Compare
//! against"): the canvas shows the newer version dimmed, strokes only in the older one as red
//! ghosts and strokes only in the newer one with a green halo, and the layer changes are
//! listed (see [`crate::diff`]). "Restore this version" makes the chosen version the current
//! drawing: one undoable edit, saved as an ordinary uncommitted change. In a drawing with
//! several pages, chips name the changed pages and draw each one's compare, and "Restore this
//! page" brings back only the current page.
//!
//! Versions are read through the injected [`ImaginationGit`] and parsed, diffed and drawn on
//! GPUI's background executor.
//!
//! In a folder that is not a git repository ([`ImaginationView::without_git`]) the panel shows
//! one line, [`NO_GIT_HISTORY`], with an "Initialize git…" button, and nothing can be compared.

#![allow(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    clippy::cast_precision_loss,
    reason = "thumbnail sizes are small positive values"
)]

use std::collections::HashMap;
use std::sync::Arc;

use gpui::prelude::FluentBuilder as _;
use gpui::{
    AnyElement, AppContext as _, Context, InteractiveElement as _, IntoElement, ObjectFit,
    ParentElement as _, RenderImage, Role, SharedString, StatefulInteractiveElement as _,
    Styled as _, StyledImage as _, Task, div, img, px,
};

use gitaverse_ui_model::PathCommit;
use gitaverse_ui_model::imagination::{ImaginationGit, NO_GIT_HISTORY};
use gitaverse_ui_theme::metrics::{font, icon, radius, space};
use gitaverse_ui_theme::widgets::{
    Button, IconButton, eyebrow, labelled, scroll_area, static_text,
};
use gitaverse_ui_theme::{Icon, IconName, Theme};

use super::canvas::straight_image;
use super::{ImaginationView, Mode};
use crate::diff::{NotebookDiff, diff_notebooks, page_pair, render_compare};
use crate::export;
use crate::format;
use crate::model::{Notebook, PageId};

/// The long side of a history thumbnail, in image pixels.
const THUMB_SIDE: u32 = 160;
/// The long side of the compare picture.
const COMPARE_SIDE: u32 = 1600;
/// The history panel's width.
const PANEL_WIDTH: f32 = 300.0;
/// A thumbnail's box in the list.
const THUMB_BOX: (f32, f32) = (80.0, 50.0);
/// The id of the working copy's entry.
pub const WORKING_COPY: &str = "working-copy";

/// One version of the drawing in the History panel.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Version {
    /// A commit's id, or [`WORKING_COPY`].
    pub id: String,
    /// The commit (`None` for the working copy).
    pub commit: Option<PathCommit>,
}

impl Version {
    /// The entry's title: the commit's summary, or "Working copy".
    pub fn title(&self) -> String {
        self.commit
            .as_ref()
            .map_or_else(|| "Working copy".to_owned(), |c| c.summary.clone())
    }

    /// The entry's second line: author and date, or what the working copy is.
    pub fn byline(&self) -> String {
        self.commit.as_ref().map_or_else(
            || "Uncommitted changes".to_owned(),
            |c| format!("{} · {}", c.author, format_time(c.time_ms)),
        )
    }

    /// A short name for the compare bar: the summary, or "the working copy".
    fn short(&self) -> String {
        self.commit.as_ref().map_or_else(
            || "the working copy".to_owned(),
            |c| format!("“{}” ({})", c.summary, &c.oid[..c.oid.len().min(7)]),
        )
    }
}

/// The compare view: two versions and their diff, drawn.
pub(crate) struct Compare {
    /// The newer version's index in the list.
    pub(crate) newer: usize,
    /// The older version's index (`None`: compared with an empty drawing).
    pub(crate) older: Option<usize>,
    /// The picture, once drawn.
    pub(crate) image: Option<Arc<RenderImage>>,
    /// "3 strokes added · 1 removed".
    pub(crate) summary: String,
    /// The layer changes, as sentences.
    pub(crate) changes: Vec<String>,
    /// The error, if a version could not be read.
    pub(crate) error: Option<String>,
    /// The changed pages a chip can show: index into the diff's pages, and label (empty
    /// for a notebook with one page).
    pub(crate) pages: Vec<(usize, String)>,
    /// The page drawn (index into the diff's pages).
    pub(crate) page: usize,
    /// The two versions and their diff, once read.
    pub(crate) versions: Option<Arc<CompareVersions>>,
    /// Draws the picture; dropped (cancelled) with the compare.
    task: Option<Task<()>>,
}

/// The two versions of a compare and their diff.
pub(crate) struct CompareVersions {
    pub(crate) old: Notebook,
    pub(crate) new: Notebook,
    pub(crate) diff: NotebookDiff,
}

/// Draws page `page` (index into the diff's pages) of a compare: the picture and the layer
/// changes.
fn draw_compare_page(v: &CompareVersions, page: usize) -> (Option<Arc<RenderImage>>, Vec<String>) {
    let pair = v
        .diff
        .pages
        .get(page)
        .and_then(|p| page_pair(&v.old, &v.new, p).map(|pair| (pair, &p.diff)));
    let image = pair.as_ref().and_then(|((o, n), d)| {
        render_compare(o, n, d, COMPARE_SIDE).and_then(|p| straight_image(&p))
    });
    let changes = pair
        .map(|(_, d)| {
            d.layers
                .iter()
                .map(crate::diff::LayerChange::describe)
                .collect()
        })
        .unwrap_or_default();
    (image, changes)
}

/// The History panel of the open drawing.
pub(crate) struct HistoryPanel {
    /// The drawing's `drawing.json`, repository-relative.
    pub(crate) path: String,
    /// The versions, newest first (the working copy first when it differs).
    pub(crate) versions: Vec<Version>,
    pub(crate) loading: bool,
    pub(crate) error: Option<String>,
    /// The chosen version.
    pub(crate) selected: Option<usize>,
    /// The version compared against, when chosen ("Compare against"); else the one before.
    pub(crate) base: Option<usize>,
    pub(crate) thumbs: HashMap<String, Arc<RenderImage>>,
    pub(crate) compare: Option<Compare>,
    task: Option<Task<()>>,
}

/// `YYYY-MM-DD HH:MM` (UTC) of a time in milliseconds since the Unix epoch.
pub fn format_time(ms: i64) -> String {
    let secs = ms.div_euclid(1000);
    let days = secs.div_euclid(86_400);
    let rem = secs.rem_euclid(86_400);
    // Howard Hinnant's civil-from-days.
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!(
        "{y:04}-{m:02}-{d:02} {:02}:{:02}",
        rem / 3600,
        (rem % 3600) / 60
    )
}

/// Reads a version: the working copy is `current`, a commit is read through `git`.
async fn load_version(
    git: Option<Arc<dyn ImaginationGit>>,
    current: Notebook,
    version: Version,
) -> Result<Notebook, String> {
    let Some(commit) = version.commit else {
        return Ok(current);
    };
    let git = git.ok_or_else(|| "No history here".to_owned())?;
    let bytes = git
        .read_at(commit.oid.clone(), commit.path.clone())
        .await
        .map_err(|e| e.message)?
        .ok_or_else(|| format!("The drawing is not in {}", commit.oid))?;
    format::from_json(&bytes).map_err(|e| e.to_string())
}

impl ImaginationView {
    /// Whether the History panel is open.
    pub fn history_open(&self) -> bool {
        matches!(&self.mode, Mode::Editor(p) if p.history.is_some())
    }

    /// The History panel's versions (newest first), empty when it is closed.
    pub fn history_versions(&self) -> Vec<Version> {
        match &self.mode {
            Mode::Editor(p) => p
                .history
                .as_ref()
                .map(|h| h.versions.clone())
                .unwrap_or_default(),
            Mode::Gallery => Vec::new(),
        }
    }

    /// The compare view's summary and layer changes, once the diff is drawn.
    pub fn compare_summary(&self) -> Option<(String, Vec<String>)> {
        let Mode::Editor(p) = &self.mode else {
            return None;
        };
        let c = p.history.as_ref()?.compare.as_ref()?;
        c.image
            .as_ref()
            .map(|_| (c.summary.clone(), c.changes.clone()))
    }

    /// Whether the History panel is still loading the list.
    pub fn history_loading(&self) -> bool {
        matches!(&self.mode, Mode::Editor(p) if p.history.as_ref().is_some_and(|h| h.loading))
    }

    /// Shows or hides the History panel (H).
    pub fn toggle_history(&mut self, cx: &mut Context<'_, Self>) {
        let no_git = self.no_git.is_some();
        let mut retired = Vec::new();
        let Mode::Editor(pane) = &mut self.mode else {
            return;
        };
        if let Some(old) = pane.history.take() {
            retired.extend(old.thumbs.into_values());
            retired.extend(old.compare.and_then(|c| c.image));
            self.retired.extend(retired);
            self.changed(cx);
            return;
        }
        pane.history = Some(HistoryPanel {
            path: pane.reference.repo_path(),
            versions: Vec::new(),
            // Without git there is nothing to read.
            loading: !no_git,
            error: None,
            selected: None,
            base: None,
            thumbs: HashMap::new(),
            compare: None,
            task: None,
        });
        if !no_git {
            self.load_history(cx);
        }
        self.changed(cx);
    }

    /// Reads the open History panel's list again (git was attached).
    pub(super) fn reload_history(&mut self, cx: &mut Context<'_, Self>) {
        let mut retired = Vec::new();
        let Some(h) = self.history_mut() else {
            return;
        };
        h.versions.clear();
        h.loading = true;
        h.error = None;
        h.selected = None;
        h.base = None;
        retired.extend(h.thumbs.drain().map(|(_, image)| image));
        retired.extend(h.compare.take().and_then(|c| c.image));
        h.task = None;
        self.retired.extend(retired);
        self.load_history(cx);
        self.changed(cx);
    }

    fn history_mut(&mut self) -> Option<&mut HistoryPanel> {
        self.pane_mut()?.history.as_mut()
    }

    /// Reads the list of versions and draws their thumbnails.
    fn load_history(&mut self, cx: &mut Context<'_, Self>) {
        let git = self.git.clone();
        let Some(pane) = self.pane_mut() else {
            return;
        };
        let dirty = pane.editor.is_dirty();
        let current = pane.editor.notebook().clone();
        let Some(h) = pane.history.as_mut() else {
            return;
        };
        let path = h.path.clone();
        let dir = pane.reference.repo_dir();
        let task = cx.spawn(async move |this, cx| {
            let listed = match &git {
                Some(git) => {
                    let commits = git.history(path.clone()).await;
                    let changed = git.uncommitted(dir.clone()).await.unwrap_or_default();
                    commits.map(|c| (c, !changed.is_empty()))
                }
                None => Err(gitaverse_ui_model::imagination::FsError::new(
                    gitaverse_ui_model::imagination::FsErrorKind::Other,
                    "This sketchbook has no git history",
                )),
            };
            let versions = match listed {
                Ok((commits, uncommitted)) => {
                    let mut v = Vec::with_capacity(commits.len() + 1);
                    if uncommitted || dirty || commits.is_empty() {
                        v.push(Version {
                            id: WORKING_COPY.to_owned(),
                            commit: None,
                        });
                    }
                    v.extend(commits.into_iter().map(|c| Version {
                        id: c.oid.clone(),
                        commit: Some(c),
                    }));
                    Ok(v)
                }
                Err(e) => Err(e.message),
            };
            let Ok(list) = this.update(cx, |view, cx| {
                let Some(h) = view.history_mut() else {
                    return Vec::new();
                };
                h.loading = false;
                match versions {
                    Ok(v) => {
                        h.versions.clone_from(&v);
                        cx.notify();
                        v
                    }
                    Err(e) => {
                        h.error = Some(e);
                        cx.notify();
                        Vec::new()
                    }
                }
            }) else {
                return;
            };
            // Thumbnails, one at a time in the background, newest first.
            for v in list {
                let git = git.clone();
                let current = current.clone();
                let id = v.id.clone();
                let thumb = cx
                    .background_spawn(async move {
                        let nb = load_version(git, current, v).await.ok()?;
                        let first = &nb.pages.first()?.drawing;
                        straight_image(&export::thumbnail(first, THUMB_SIDE)?)
                    })
                    .await;
                let Some(thumb) = thumb else { continue };
                let alive = this.update(cx, |view, cx| {
                    let mut old = None;
                    if let Some(h) = view.history_mut() {
                        old = h.thumbs.insert(id, thumb);
                    }
                    view.retired.extend(old);
                    cx.notify();
                });
                if alive.is_err() {
                    return;
                }
            }
        });
        if let Some(h) = self.history_mut() {
            h.task = Some(task);
        }
    }

    /// Chooses version `i` and compares it with the one before it.
    pub fn select_version(&mut self, i: usize, cx: &mut Context<'_, Self>) {
        let Some(h) = self.history_mut() else {
            return;
        };
        if i >= h.versions.len() {
            return;
        }
        h.selected = Some(i);
        h.base = None;
        self.start_compare(cx);
    }

    /// Compares the chosen version against version `i` instead of the one before it.
    pub fn compare_against(&mut self, i: usize, cx: &mut Context<'_, Self>) {
        let Some(h) = self.history_mut() else {
            return;
        };
        if i >= h.versions.len() || h.selected == Some(i) {
            return;
        }
        if h.selected.is_none() {
            h.selected = Some(0);
        }
        h.base = Some(i);
        self.start_compare(cx);
    }

    /// Leaves the compare view (the canvas shows the drawing again).
    pub fn close_compare(&mut self, cx: &mut Context<'_, Self>) {
        let old = self
            .history_mut()
            .and_then(|h| h.compare.take())
            .and_then(|c| c.image);
        self.retired.extend(old);
        self.changed(cx);
    }

    /// Diffs and draws the chosen pair of versions in the background.
    fn start_compare(&mut self, cx: &mut Context<'_, Self>) {
        let git = self.git.clone();
        let Some(pane) = self.pane_mut() else {
            return;
        };
        let current = pane.editor.notebook().clone();
        let current_page: Option<PageId> = current.page(pane.editor.page()).map(|p| p.id);
        let Some(h) = pane.history.as_mut() else {
            return;
        };
        let Some(selected) = h.selected else {
            return;
        };
        // The base: chosen, or the version before the selected one. Older versions are lower
        // in the list; a base above the selection is the newer side.
        let base = h
            .base
            .or_else(|| (selected + 1 < h.versions.len()).then_some(selected + 1));
        let (newer, older) = match base {
            Some(b) if b < selected => (b, Some(selected)),
            other => (selected, other),
        };
        let newer_v = h.versions[newer].clone();
        let older_v = older.map(|o| h.versions[o].clone());
        let old_image = h.compare.take().and_then(|c| c.image);
        let task = cx.spawn(async move |this, cx| {
            let result = cx
                .background_spawn(async move {
                    let new = load_version(git.clone(), current.clone(), newer_v).await?;
                    let old = if let Some(v) = older_v {
                        load_version(git, current, v).await?
                    } else {
                        let mut empty = new.clone();
                        for p in &mut empty.pages {
                            p.drawing = p.drawing.emptied();
                        }
                        empty
                    };
                    let diff = diff_notebooks(&old, &new);
                    // The current page when it changed, else the first changed page.
                    let shown = diff
                        .changed()
                        .find(|(_, p)| Some(p.id) == current_page)
                        .map(|(i, _)| i)
                        .or_else(|| diff.first_changed())
                        .unwrap_or(0);
                    let multi = diff.pages.len() > 1 || diff.changed().count() > 1;
                    let pages: Vec<(usize, String)> = if multi {
                        diff.changed().map(|(i, p)| (i, p.label())).collect()
                    } else {
                        Vec::new()
                    };
                    let summary = diff.summary();
                    let versions = Arc::new(CompareVersions { old, new, diff });
                    let (image, changes) = draw_compare_page(&versions, shown);
                    Ok::<_, String>((summary, changes, image, pages, shown, versions))
                })
                .await;
            this.update(cx, |view, cx| {
                let mut old = None;
                if let Some(c) = view.history_mut().and_then(|h| h.compare.as_mut()) {
                    match result {
                        Ok((summary, changes, image, pages, shown, versions)) => {
                            c.summary = summary;
                            c.changes = changes;
                            c.pages = pages;
                            c.page = shown;
                            c.versions = Some(versions);
                            old = std::mem::replace(&mut c.image, image);
                        }
                        Err(e) => c.error = Some(e),
                    }
                }
                view.retired.extend(old);
                view.changed(cx);
            })
            .ok();
        });
        h.compare = Some(Compare {
            newer,
            older,
            image: None,
            summary: String::new(),
            changes: Vec::new(),
            error: None,
            pages: Vec::new(),
            page: 0,
            versions: None,
            task: Some(task),
        });
        self.retired.extend(old_image);
        self.changed(cx);
    }

    /// The compare's page chips (labels of the changed pages), empty for one page.
    pub fn compare_pages(&self) -> Vec<String> {
        let Mode::Editor(p) = &self.mode else {
            return Vec::new();
        };
        p.history
            .as_ref()
            .and_then(|h| h.compare.as_ref())
            .map(|c| c.pages.iter().map(|(_, l)| l.clone()).collect())
            .unwrap_or_default()
    }

    /// Draws chip `i` of the compare's changed pages.
    pub fn select_compare_page(&mut self, i: usize, cx: &mut Context<'_, Self>) {
        let Some(c) = self.history_mut().and_then(|h| h.compare.as_mut()) else {
            return;
        };
        let Some(&(page, _)) = c.pages.get(i) else {
            return;
        };
        let Some(versions) = c.versions.clone() else {
            return;
        };
        c.page = page;
        let task = cx.spawn(async move |this, cx| {
            let (image, changes) = cx
                .background_spawn(async move { draw_compare_page(&versions, page) })
                .await;
            this.update(cx, |view, cx| {
                let mut old = None;
                if let Some(c) = view.history_mut().and_then(|h| h.compare.as_mut())
                    && c.page == page
                {
                    c.changes = changes;
                    old = std::mem::replace(&mut c.image, image);
                }
                view.retired.extend(old);
                view.changed(cx);
            })
            .ok();
        });
        c.task = Some(task);
        self.changed(cx);
    }

    /// The page of the selected version that "Restore this page" would bring back: the one
    /// with the current page's id, when the canvas sizes match.
    fn restorable_page(&self) -> Option<crate::model::Page> {
        let Mode::Editor(p) = &self.mode else {
            return None;
        };
        let h = p.history.as_ref()?;
        let c = h.compare.as_ref()?;
        let v = c.versions.as_ref()?;
        let selected = h.selected?;
        h.versions.get(selected)?.commit.as_ref()?;
        let nb = if selected == c.newer {
            &v.new
        } else if c.older == Some(selected) {
            &v.old
        } else {
            return None;
        };
        let current = p.editor.notebook();
        let id = current.page(p.editor.page())?.id;
        if nb.width() != current.width() || nb.height() != current.height() {
            return None;
        }
        nb.index_of(id).and_then(|i| nb.page(i)).cloned()
    }

    /// Whether "Restore this page" is offered for the chosen version.
    pub fn can_restore_page(&self) -> bool {
        self.restorable_page().is_some()
    }

    /// Replaces the current page with the same page of the chosen version (undoable).
    pub fn restore_page(&mut self, cx: &mut Context<'_, Self>) {
        let Some(page) = self.restorable_page() else {
            return;
        };
        let name = page.name.clone();
        let restored = self.with_editor(cx, |e| {
            let index = e.page();
            e.replace_page(index, page)
        });
        if restored {
            self.close_compare(cx);
            self.set_status(format!("Restored page “{name}” (Ctrl+Z undoes)"), false);
        }
        cx.notify();
    }

    /// Makes the chosen version the current drawing (undoable; saved as an uncommitted change).
    pub fn restore_selected(&mut self, cx: &mut Context<'_, Self>) {
        let git = self.git.clone();
        let Some(pane) = self.pane_mut() else {
            return;
        };
        let current = pane.editor.notebook().clone();
        let Some(h) = pane.history.as_ref() else {
            return;
        };
        let Some(v) = h.selected.and_then(|i| h.versions.get(i)).cloned() else {
            return;
        };
        if v.commit.is_none() {
            return;
        }
        let title = v.title();
        cx.spawn(async move |this, cx| {
            let loaded = cx
                .background_spawn(async move { load_version(git, current, v).await })
                .await;
            this.update(cx, |view, cx| {
                match loaded {
                    Ok(d) => {
                        if let Some(p) = view.pane_mut() {
                            p.editor.replace_notebook(d);
                        }
                        view.close_compare(cx);
                        view.set_status(format!("Restored “{title}” (Ctrl+Z undoes)"), false);
                        view.edited(cx);
                    }
                    Err(e) => view.set_status(e, true),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// The History panel (in place of the brush and layer panel).
    pub(super) fn history_panel(&self, t: &Theme, cx: &mut Context<'_, Self>) -> AnyElement {
        let Mode::Editor(pane) = &self.mode else {
            return div().into_any_element();
        };
        let Some(h) = pane.history.as_ref() else {
            return div().into_any_element();
        };
        if let Some(init) = self.no_git.clone() {
            return Self::no_git_history_panel(t, init, cx);
        }
        let compare = h.compare.as_ref();
        let in_compare = |i: usize| compare.is_some_and(|c| c.newer == i || c.older == Some(i));
        let mut list = div()
            .id("history-list")
            .debug_selector(|| "history-list".to_owned())
            .role(Role::List)
            .aria_label("Versions of the drawing")
            .flex()
            .flex_col()
            .gap(space::PX4);
        for (i, v) in h.versions.iter().enumerate() {
            let selected = h.selected == Some(i);
            // The other side of the comparison: the base the list marks.
            let is_base = compare.and_then(|c| {
                if h.selected == Some(c.newer) {
                    c.older
                } else {
                    Some(c.newer)
                }
            }) == Some(i);
            let title = v.title();
            let byline = v.byline();
            let picture: AnyElement = match h.thumbs.get(&v.id) {
                Some(image) => img(image.clone())
                    .size_full()
                    .object_fit(ObjectFit::Contain)
                    .into_any_element(),
                None => Icon::new(IconName::HourglassTop)
                    .size(icon::DEFAULT)
                    .color(t.faint)
                    .into_any_element(),
            };
            let selector = format!("history-entry-{i}");
            list = list.child(
                div()
                    .flex()
                    .items_center()
                    .gap(space::PX8)
                    .p(space::PX4)
                    .rounded(radius::ROW)
                    .when(selected, |d| d.bg(t.accent_soft))
                    .when(!selected && in_compare(i), |d| {
                        d.border_1().border_color(t.line2)
                    })
                    .child(
                        div()
                            .id(("history-entry", i))
                            .debug_selector(move || selector.clone())
                            .role(Role::ListItem)
                            .aria_label(format!("{title}, {byline}"))
                            .aria_selected(selected)
                            .tab_index(0)
                            .flex()
                            .flex_1()
                            .min_w_0()
                            .items_center()
                            .gap(space::PX8)
                            .cursor_pointer()
                            .child(
                                div()
                                    .flex()
                                    .flex_none()
                                    .items_center()
                                    .justify_center()
                                    .w(px(THUMB_BOX.0))
                                    .h(px(THUMB_BOX.1))
                                    .rounded(radius::XS)
                                    .overflow_hidden()
                                    .bg(t.surface)
                                    .border_1()
                                    .border_color(t.line)
                                    .child(picture),
                            )
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .min_w_0()
                                    .gap(space::PX2)
                                    .child(
                                        div()
                                            .truncate()
                                            .text_size(font::UI)
                                            .font_weight(if selected {
                                                font::SEMIBOLD
                                            } else {
                                                font::MEDIUM
                                            })
                                            .when(v.commit.is_none(), |d| d.text_color(t.accent))
                                            .child(title.clone()),
                                    )
                                    .child(
                                        div()
                                            .truncate()
                                            .text_size(font::CAPTION)
                                            .text_color(t.muted)
                                            .child(byline.clone()),
                                    ),
                            )
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.select_version(i, cx);
                            })),
                    )
                    .child(
                        IconButton::new(
                            ("history-base", i),
                            if is_base {
                                IconName::RadioButtonChecked
                            } else {
                                IconName::RadioButtonUnchecked
                            },
                            format!("Compare against {title}"),
                        )
                        .selected(is_base)
                        .title("Compare against this version")
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.compare_against(i, cx);
                        })),
                    ),
            );
        }
        let can_restore = h
            .selected
            .and_then(|i| h.versions.get(i))
            .is_some_and(|v| v.commit.is_some());
        let can_restore_page = self.can_restore_page();
        let body: AnyElement = if h.loading {
            static_text("history-loading", "Reading the history…")
                .text_size(font::SMALL)
                .text_color(t.muted)
                .into_any_element()
        } else if let Some(e) = &h.error {
            static_text("history-error", e.clone())
                .text_size(font::SMALL)
                .text_color(t.del)
                .into_any_element()
        } else {
            list.into_any_element()
        };
        let count = h.versions.iter().filter(|v| v.commit.is_some()).count();
        div()
            .flex()
            .flex_col()
            .flex_none()
            .w(px(PANEL_WIDTH))
            .min_h_0()
            .border_l_1()
            .border_color(t.line)
            .bg(t.panel)
            .child(Self::history_head(Some(count), t, cx))
            .child(
                div()
                    .px(space::PX12)
                    .py(space::PX6)
                    .text_size(font::CAPTION)
                    .text_color(t.faint)
                    .child("Choose a version to compare it with the one before; ◉ picks another to compare against."),
            )
            .child(
                scroll_area("history-scroll")
                    .flex_1()
                    .px(space::PX8)
                    .pb(space::PX8)
                    .child(body),
            )
            .child(
                div()
                    .flex()
                    .gap(space::PX8)
                    .p(space::PX12)
                    .border_t_1()
                    .border_color(t.line)
                    .child(
                        Button::new("history-restore", "Restore this version")
                            .icon(IconName::RestorePage)
                            .small()
                            .when(can_restore, Button::primary)
                            .disabled(!can_restore)
                            .title("Make the chosen version the current drawing (Ctrl+Z undoes)")
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.restore_selected(cx);
                                window.focus(&this.focus, cx);
                            })),
                    )
                    .when(can_restore_page, |d| {
                        d.child(
                            Button::new("history-restore-page", "Restore this page")
                                .small()
                                .title("Make the chosen version's copy of this page the current page (Ctrl+Z undoes)")
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.restore_page(cx);
                                    window.focus(&this.focus, cx);
                                })),
                        )
                    })
                    .when(compare.is_some(), |d| {
                        d.child(
                            Button::new("history-close-compare", "Show drawing")
                                .small()
                                .ghost()
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.close_compare(cx);
                                    window.focus(&this.focus, cx);
                                })),
                        )
                    }),
            )
            .into_any_element()
    }

    /// The History panel's head: its title, an optional count and the close button.
    fn history_head(count: Option<usize>, t: &Theme, cx: &mut Context<'_, Self>) -> AnyElement {
        div()
            .flex()
            .items_center()
            .justify_between()
            .px(space::PX12)
            .pt(space::PX12)
            .child(
                labelled("history-title", "History")
                    .flex()
                    .items_center()
                    .gap(space::PX6)
                    .child(eyebrow("History", t))
                    .children(count.map(|count| {
                        div()
                            .text_size(font::CAPTION)
                            .text_color(t.faint)
                            .child(format!(
                                "{count} commit{}",
                                if count == 1 { "" } else { "s" }
                            ))
                    })),
            )
            .child(
                IconButton::new("history-close", IconName::Close, "Close the history")
                    .title("Close the history (H)")
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.run(crate::keys::Command::History, window, cx);
                    })),
            )
            .into_any_element()
    }

    /// The History panel of a folder without git: why there is no history, and the way to
    /// start one.
    fn no_git_history_panel(
        t: &Theme,
        init: super::NoGitAction,
        cx: &mut Context<'_, Self>,
    ) -> AnyElement {
        div()
            .flex()
            .flex_col()
            .flex_none()
            .w(px(PANEL_WIDTH))
            .min_h_0()
            .border_l_1()
            .border_color(t.line)
            .bg(t.panel)
            .child(Self::history_head(None, t, cx))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .items_start()
                    .gap(space::PX10)
                    .p(space::PX12)
                    .child(
                        static_text("history-no-git", NO_GIT_HISTORY)
                            .debug_selector(|| "history-no-git".to_owned())
                            .text_size(font::SMALL)
                            .text_color(t.muted)
                            .whitespace_normal(),
                    )
                    .child(
                        Button::new("history-init-git", "Initialize git…")
                            .icon(IconName::AddBox)
                            .small()
                            .primary()
                            .title("Make this folder a git repository")
                            .on_click(move |_, window, cx| init(window, cx)),
                    ),
            )
            .into_any_element()
    }

    /// The compare view, in place of the canvas.
    pub(super) fn compare_view(&self, t: &Theme, cx: &mut Context<'_, Self>) -> Option<AnyElement> {
        let Mode::Editor(pane) = &self.mode else {
            return None;
        };
        let h = pane.history.as_ref()?;
        let c = h.compare.as_ref()?;
        let newer = h.versions.get(c.newer)?.short();
        let older = c
            .older
            .and_then(|o| h.versions.get(o))
            .map_or_else(|| "an empty drawing".to_owned(), Version::short);
        let heading = format!("Comparing {newer} with {older}");
        let page_label = c
            .pages
            .iter()
            .find(|(i, _)| *i == c.page)
            .map(|(_, l)| l.clone());
        let mut chips = div().flex().flex_wrap().gap(space::PX4);
        for (k, (i, label)) in c.pages.iter().enumerate() {
            chips = chips.child(
                gitaverse_ui_theme::widgets::ChipButton::new(("compare-page", k), label.clone())
                    .on(*i == c.page)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.select_compare_page(k, cx);
                    })),
            );
        }
        let has_chips = !c.pages.is_empty();
        let status = match (&c.error, &c.image) {
            (Some(e), _) => e.clone(),
            (None, Some(_)) => c.summary.clone(),
            (None, None) => "Comparing…".to_owned(),
        };
        let picture = c.image.clone().map(|image| {
            img(image)
                .size_full()
                .object_fit(ObjectFit::Contain)
                .into_any_element()
        });
        let legend = |color: gpui::Rgba, label: &'static str| {
            div()
                .flex()
                .items_center()
                .gap(space::PX4)
                .child(div().size(px(10.0)).rounded_full().bg(color))
                .child(label)
        };
        let rgba = |c: crate::model::Rgb8| gpui::Rgba {
            r: f32::from(c.r) / 255.0,
            g: f32::from(c.g) / 255.0,
            b: f32::from(c.b) / 255.0,
            a: 1.0,
        };
        Some(
            div()
                .id("history-compare")
                .debug_selector(|| "history-compare".to_owned())
                .role(Role::Figure)
                .aria_label(match &page_label {
                    Some(l) => format!("{heading}: {status} · {l}"),
                    None => format!("{heading}: {status}"),
                })
                .relative()
                .flex()
                .flex_col()
                .flex_1()
                .min_w_0()
                .min_h_0()
                .bg(t.bg)
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(space::PX4)
                        .px(space::PX16)
                        .py(space::PX10)
                        .border_b_1()
                        .border_color(t.line)
                        .bg(t.panel)
                        .child(
                            static_text("compare-heading", heading)
                                .text_size(font::UI)
                                .font_weight(font::SEMIBOLD),
                        )
                        .child(
                            div()
                                .flex()
                                .flex_wrap()
                                .items_center()
                                .gap(space::PX12)
                                .text_size(font::SMALL)
                                .text_color(t.muted)
                                .child(
                                    labelled("compare-summary", status.clone())
                                        .text_color(if c.error.is_some() { t.del } else { t.text })
                                        .child(status),
                                )
                                .child(legend(rgba(crate::diff::ADDED), "Added"))
                                .child(legend(rgba(crate::diff::REMOVED), "Removed")),
                        )
                        .when(has_chips, |d| d.child(chips))
                        .children(c.changes.iter().enumerate().map(|(i, change)| {
                            static_text(
                                SharedString::from(format!("compare-change-{i}")),
                                change.clone(),
                            )
                            .text_size(font::SMALL)
                            .text_color(t.muted)
                        })),
                )
                .child(
                    div()
                        .flex()
                        .flex_1()
                        .min_h_0()
                        .items_center()
                        .justify_center()
                        .p(space::PX16)
                        .children(picture),
                )
                .into_any_element(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn times_format_as_utc_dates() {
        assert_eq!(format_time(0), "1970-01-01 00:00");
        // 2026-11-08 13:45:30 UTC.
        assert_eq!(format_time(1_794_145_530_000), "2026-11-08 13:45");
        assert_eq!(format_time(951_782_400_000), "2000-02-29 00:00");
    }

    #[test]
    fn versions_have_titles_and_bylines() {
        let wc = Version {
            id: WORKING_COPY.to_owned(),
            commit: None,
        };
        assert_eq!(wc.title(), "Working copy");
        assert_eq!(wc.byline(), "Uncommitted changes");
        let c = Version {
            id: "abc".to_owned(),
            commit: Some(PathCommit {
                oid: "0123456789abcdef".to_owned(),
                summary: "Add stars".to_owned(),
                author: "Ana".to_owned(),
                time_ms: 0,
                path: ".imagination/x/drawing.json".to_owned(),
            }),
        };
        assert_eq!(c.title(), "Add stars");
        assert_eq!(c.byline(), "Ana · 1970-01-01 00:00");
        assert_eq!(c.short(), "“Add stars” (0123456)");
    }
}
