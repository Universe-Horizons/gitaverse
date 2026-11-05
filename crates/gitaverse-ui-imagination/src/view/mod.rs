//! The GPUI view: the gallery of a repository's drawings and ideas, and the canvas editor.
//!
//! [`ImaginationView::new`] takes the repository root. The gallery lists `.imagination/`;
//! opening a drawing switches to the editor (tool rail, canvas, brush and colour panel,
//! layers). Edits are saved in the background a moment after the last change, when leaving
//! the editor, with Ctrl+S, when the view is released (its tab closes) and when the app quits.
//!
//! Every file operation goes through the injected
//! [`ImaginationFs`](gitaverse_ui_model::imagination::ImaginationFs) and is awaited in a task,
//! never on the foreground thread; serialization, PNG encoding, writes and thumbnail decoding
//! run on GPUI's background executor.

mod canvas;
mod export;
mod gallery;
mod history;
mod panels;

pub use history::{Version, WORKING_COPY, format_time};

use std::collections::HashMap;
use std::future::Future;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use gpui::{
    App, AppContext as _, Context, Entity, FocusHandle, Focusable, InteractiveElement as _,
    IntoElement, KeyDownEvent, KeyUpEvent, ModifiersChangedEvent, ParentElement as _, Pixels,
    Point, Render, RenderImage, Styled as _, Subscription, Task, Window, div,
};
use gpui_component::input::{InputEvent, InputState};

use gitaverse_ui_theme::{fonts, theme};

use crate::editor::{Editor, Tool};
use crate::export::ExportOptions;
use crate::format;
use crate::keys::{self, Command, Mods};
use crate::model::Drawing;
use crate::preview;
use crate::storage::{Catalog, DrawingRef, ImaginationFs, Library, StorageError};
use crate::viewport::Viewport;
use gitaverse_ui_model::imagination::ImaginationGit;

/// Delay between the last edit and the automatic save.
pub const AUTOSAVE_DELAY: Duration = Duration::from_millis(1500);
/// The width thumbnails are decoded to for the gallery.
pub const THUMB_WIDTH: u32 = 240;

/// What a rename field is renaming.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RenameTarget {
    /// A drawing.
    Drawing(DrawingRef),
    /// An idea folder.
    Idea(String),
    /// A layer of the open drawing.
    Layer(usize),
}

/// What waits for a delete confirmation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DeleteTarget {
    /// A drawing.
    Drawing(DrawingRef),
    /// An idea with its drawings.
    Idea(String),
}

struct Rename {
    target: RenameTarget,
    input: Entity<InputState>,
    _subscription: Subscription,
}

/// What the pointer is dragging.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum Drag {
    /// Drawing a stroke.
    Draw,
    /// Panning (Space or the middle button).
    Pan(Point<Pixels>),
    /// Rotating (Shift+Space): the last pointer angle around the view centre.
    Rotate(f32),
    /// Picking colours.
    Eyedrop,
    /// The colour wheel: on the hue ring (`true`) or the square.
    Wheel(bool),
    /// A slider.
    Slider(Slider),
}

/// What a drawing's gallery card says about git: how many commits changed it, and whether it
/// has uncommitted changes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct GitBadge {
    /// Commits that changed the drawing (following renames).
    pub commits: usize,
    /// The drawing's folder has uncommitted changes.
    pub uncommitted: bool,
}

/// The sliders of the brush and layer panel.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Slider {
    /// Brush size.
    Size,
    /// Brush opacity.
    Opacity,
    /// The active layer's opacity.
    LayerOpacity,
    /// The paint bucket's tolerance.
    Tolerance,
}

/// The open drawing.
#[expect(
    clippy::struct_excessive_bools,
    reason = "independent modifier and layout flags of the pane"
)]
pub(crate) struct EditorPane {
    pub(crate) reference: DrawingRef,
    pub(crate) editor: Editor,
    pub(crate) viewport: Viewport,
    pub(crate) image: Option<Arc<RenderImage>>,
    pub(crate) frame_dirty: bool,
    pub(crate) frame_size: (u32, u32),
    pub(crate) canvas_bounds: Option<gpui::Bounds<Pixels>>,
    pub(crate) sized: bool,
    pub(crate) drag: Option<Drag>,
    pub(crate) cursor: Option<Point<Pixels>>,
    pub(crate) space: bool,
    pub(crate) alt: bool,
    pub(crate) shift: bool,
    pub(crate) wheel: Option<(u32, Arc<RenderImage>)>,
    pub(crate) bounds: HashMap<&'static str, gpui::Bounds<Pixels>>,
    /// The History panel, when open (H).
    pub(crate) history: Option<history::HistoryPanel>,
    /// The export options, while the export popover is open.
    pub(crate) export: Option<ExportOptions>,
}

pub(crate) enum Mode {
    Gallery,
    Editor(Box<EditorPane>),
}

/// The Imagination view of one repository.
pub struct ImaginationView {
    library: Library,
    /// The repository's history of the drawings, when there is one.
    git: Option<Arc<dyn ImaginationGit>>,
    /// The gallery's git badges, by drawing key.
    badges: HashMap<String, GitBadge>,
    /// The repository root (the export dialog starts there).
    repo_root: std::path::PathBuf,
    /// Where exports are written (`None`: through the sketchbook's file access).
    export_fs: Option<Arc<dyn ImaginationFs>>,
    repo_name: String,
    focus: FocusHandle,
    pub(crate) mode: Mode,
    catalog: Catalog,
    thumbs: HashMap<String, Arc<RenderImage>>,
    retired: Vec<Arc<RenderImage>>,
    status: Option<(String, bool)>,
    pen: Option<crate::pressure::PenInput>,
    rename: Option<Rename>,
    confirm_delete: Option<DeleteTarget>,
    moving: Option<DrawingRef>,
    autosave: Option<Task<()>>,
    saving: Option<Task<()>>,
    save_again: bool,
    /// The listing and thumbnail reload in progress (a newer refresh replaces it).
    refresh_task: Option<Task<()>>,
    /// The drawing being opened (opening another one replaces it).
    open_task: Option<Task<()>>,
    _release: [Subscription; 2],
}

impl ImaginationView {
    /// The view of the repository at `repo_root` (its `.imagination/` folder), reading and
    /// writing through `fs`.
    pub fn new(
        repo_root: impl AsRef<Path>,
        fs: Arc<dyn ImaginationFs>,
        window: &mut Window,
        cx: &mut Context<'_, Self>,
    ) -> Self {
        Self::with_library(
            Library::new(repo_root.as_ref(), fs),
            repo_root.as_ref(),
            window,
            cx,
        )
    }

    /// The view over `library`.
    pub fn with_library(
        library: Library,
        repo_root: &Path,
        _window: &mut Window,
        cx: &mut Context<'_, Self>,
    ) -> Self {
        let repo_name = repo_root.file_name().map_or_else(
            || repo_root.display().to_string(),
            |n| n.to_string_lossy().into_owned(),
        );
        let mut view = Self {
            library,
            git: None,
            badges: HashMap::new(),
            repo_root: repo_root.to_path_buf(),
            export_fs: None,
            repo_name,
            focus: cx.focus_handle(),
            mode: Mode::Gallery,
            catalog: Catalog::default(),
            thumbs: HashMap::new(),
            retired: Vec::new(),
            status: None,
            pen: None,
            rename: None,
            confirm_delete: None,
            moving: None,
            autosave: None,
            saving: None,
            save_again: false,
            refresh_task: None,
            open_task: None,
            // Unsaved edits are written when the view goes away (its tab closed) and when the
            // app quits; GPUI waits for the quit hook's future.
            _release: [
                cx.on_release(|this, cx| {
                    if let Some(save) = this.flush() {
                        cx.background_spawn(save).detach();
                    }
                }),
                cx.on_app_quit(|this, _| {
                    let save = this.flush();
                    async move {
                        if let Some(save) = save {
                            save.await;
                        }
                    }
                }),
            ],
        };
        view.refresh(cx);
        view
    }

    /// The view with the repository's history of its drawings: the editor's History panel
    /// and the gallery's commit counts and uncommitted badges.
    #[must_use]
    pub fn with_git(mut self, git: Arc<dyn ImaginationGit>, cx: &mut Context<'_, Self>) -> Self {
        self.git = Some(git);
        self.refresh(cx);
        self
    }

    /// The gallery's git badge of a drawing (`None` before it is known, or without git).
    pub fn badge(&self, r: &DrawingRef) -> Option<GitBadge> {
        self.badges.get(&r.key()).copied()
    }

    /// Opens the drawing whose `drawing.json` is the repository-relative `path` ("Open in
    /// Imagination" from the diff pane); `false` when the path is not a drawing.
    pub fn open_repo_path(
        &mut self,
        path: &str,
        window: &mut Window,
        cx: &mut Context<'_, Self>,
    ) -> bool {
        let Some(r) = DrawingRef::from_repo_path(path) else {
            return false;
        };
        if self.open_drawing() != Some(&r) {
            self.open(&r, window, cx);
        }
        true
    }

    /// Fills around canvas point `p` of the open drawing with `color`, sampling every visible
    /// layer or the active one (the paint bucket as a click runs it); `false` when nothing was
    /// filled.
    pub fn fill_with(
        &mut self,
        p: (f32, f32),
        color: crate::model::Rgb8,
        sample_all: bool,
        cx: &mut Context<'_, Self>,
    ) -> bool {
        let Some(pane) = self.pane_mut() else {
            return false;
        };
        pane.editor.set_tool(Tool::Fill);
        pane.editor.set_rgb(color);
        pane.editor.set_fill_sample_all(sample_all);
        let filled = pane.editor.fill_at(p) == Ok(true);
        if filled {
            self.edited(cx);
        } else {
            self.changed(cx);
        }
        filled
    }

    /// The `.imagination/` folder.
    pub fn library(&self) -> &Library {
        &self.library
    }

    /// The gallery's listing.
    pub fn catalog(&self) -> &Catalog {
        &self.catalog
    }

    /// The open drawing's editor, if one is open.
    pub fn editor(&self) -> Option<&Editor> {
        match &self.mode {
            Mode::Editor(p) => Some(&p.editor),
            Mode::Gallery => None,
        }
    }

    /// The open drawing, if one is open.
    pub fn open_drawing(&self) -> Option<&DrawingRef> {
        match &self.mode {
            Mode::Editor(p) => Some(&p.reference),
            Mode::Gallery => None,
        }
    }

    /// The status line (message, is-error).
    pub fn status(&self) -> Option<&(String, bool)> {
        self.status.as_ref()
    }

    /// What the editor's top bar says about pen pressure (`None` before a drawing was opened).
    pub fn pen_status(&self) -> Option<String> {
        self.pen.as_ref().map(crate::pressure::PenInput::status)
    }

    /// Whether a background save is running.
    pub fn is_saving(&self) -> bool {
        self.saving.is_some()
    }

    /// Whether the open drawing has edits that are not saved yet.
    pub fn has_unsaved_changes(&self) -> bool {
        self.editor().is_some_and(Editor::is_dirty)
    }

    pub(crate) fn pane_mut(&mut self) -> Option<&mut EditorPane> {
        match &mut self.mode {
            Mode::Editor(p) => Some(p),
            Mode::Gallery => None,
        }
    }

    fn set_status(&mut self, msg: impl Into<String>, error: bool) {
        self.status = Some((msg.into(), error));
    }

    fn report(&mut self, result: Result<(), StorageError>) -> bool {
        match result {
            Ok(()) => true,
            Err(e) => {
                tracing::warn!(error = %e, "ui.imagination.storageFailed");
                self.set_status(e.to_string(), true);
                false
            }
        }
    }

    // ------------------------------------------------------------ gallery data

    /// Re-reads `.imagination/` and reloads the thumbnails in the background.
    pub fn refresh(&mut self, cx: &mut Context<'_, Self>) {
        let library = self.library.clone();
        self.refresh_task = Some(cx.spawn(async move |this, cx| {
            let listed = library.catalog().await;
            let Ok(jobs) = this.update(cx, |view, cx| {
                match listed {
                    Ok(c) => view.catalog = c,
                    Err(e) => view.set_status(e.to_string(), true),
                }
                view.prune_thumbs();
                cx.notify();
                view.catalog.all().cloned().collect::<Vec<DrawingRef>>()
            }) else {
                return;
            };
            let decoded = cx
                .background_spawn(async move {
                    let mut out = Vec::new();
                    for r in jobs {
                        if let Some(bytes) = library.preview(&r).await
                            && let Some(img) = decode_thumbnail(&bytes)
                        {
                            out.push((r.key(), img));
                        }
                    }
                    out
                })
                .await;
            let Ok((git, drawings)) = this.update(cx, |view, cx| {
                for (key, img) in decoded {
                    if let Some(old) = view.thumbs.insert(key, img) {
                        view.retired.push(old);
                    }
                }
                cx.notify();
                (
                    view.git.clone(),
                    view.catalog.all().cloned().collect::<Vec<DrawingRef>>(),
                )
            }) else {
                return;
            };
            // The git badges: one history read per drawing and one status read.
            if let Some(git) = git {
                let badges = cx
                    .background_spawn(async move {
                        let changed = git
                            .uncommitted(format!("{}/", crate::storage::FOLDER))
                            .await
                            .unwrap_or_default();
                        let mut out = HashMap::new();
                        for r in drawings {
                            let commits = git.history(r.repo_path()).await.map_or(0, |h| h.len());
                            let dir = r.repo_dir();
                            let uncommitted = changed
                                .iter()
                                .any(|p| p.starts_with(&dir) || dir.starts_with(p.as_str()));
                            out.insert(
                                r.key(),
                                GitBadge {
                                    commits,
                                    uncommitted,
                                },
                            );
                        }
                        out
                    })
                    .await;
                this.update(cx, |view, cx| {
                    view.badges = badges;
                    cx.notify();
                })
                .ok();
            }
            this.update(cx, |view, _| view.refresh_task = None).ok();
        }));
    }

    /// Drops the thumbnails of drawings the catalog no longer lists.
    fn prune_thumbs(&mut self) {
        let keys: Vec<String> = self.catalog.all().map(DrawingRef::key).collect();
        let stale: Vec<String> = self
            .thumbs
            .keys()
            .filter(|k| !keys.contains(k))
            .cloned()
            .collect();
        for k in stale {
            if let Some(img) = self.thumbs.remove(&k) {
                self.retired.push(img);
            }
        }
    }

    /// Creates a drawing (in `idea`, or loose) and opens it.
    pub fn new_drawing(
        &mut self,
        idea: Option<&str>,
        window: &mut Window,
        cx: &mut Context<'_, Self>,
    ) {
        let library = self.library.clone();
        let idea = idea.map(str::to_owned);
        cx.spawn_in(window, async move |this, cx| {
            let created = match library.free_name(idea.as_deref(), "Untitled sketch").await {
                Ok(name) => {
                    library
                        .create_drawing(idea.as_deref(), &name, &Drawing::default())
                        .await
                }
                Err(e) => Err(e),
            };
            this.update_in(cx, |view, window, cx| match created {
                Ok(r) => {
                    view.refresh(cx);
                    view.open(&r, window, cx);
                }
                Err(e) => {
                    view.report(Err(e));
                    cx.notify();
                }
            })
            .ok();
        })
        .detach();
    }

    /// Creates an idea folder and starts renaming it.
    pub fn new_idea(&mut self, window: &mut Window, cx: &mut Context<'_, Self>) {
        let library = self.library.clone();
        cx.spawn_in(window, async move |this, cx| {
            let created = match library.free_name(None, "New idea").await {
                Ok(name) => library.create_idea(&name).await,
                Err(e) => Err(e),
            };
            this.update_in(cx, |view, window, cx| match created {
                Ok(name) => {
                    view.refresh(cx);
                    view.start_rename(RenameTarget::Idea(name.clone()), &name, window, cx);
                }
                Err(e) => {
                    view.report(Err(e));
                    cx.notify();
                }
            })
            .ok();
        })
        .detach();
    }

    /// Opens a drawing in the editor (once it is read).
    pub fn open(
        &mut self,
        reference: &DrawingRef,
        window: &mut Window,
        cx: &mut Context<'_, Self>,
    ) {
        self.leave_editor(cx);
        let library = self.library.clone();
        let reference = reference.clone();
        self.open_task = Some(cx.spawn_in(window, async move |this, cx| {
            let loaded = library.load(&reference).await;
            this.update_in(cx, |view, window, cx| {
                view.open_task = None;
                match loaded {
                    Ok(drawing) => view.show_editor(reference, drawing, window, cx),
                    Err(e) => {
                        view.report(Err(e));
                    }
                }
                cx.notify();
            })
            .ok();
        }));
    }

    fn show_editor(
        &mut self,
        reference: DrawingRef,
        drawing: Drawing,
        window: &mut Window,
        cx: &mut Context<'_, Self>,
    ) {
        if self.pen.is_none() {
            self.pen = Some(crate::pressure::PenInput::for_window(window));
        }
        let editor = Editor::new(drawing, (1200.0, 800.0));
        self.mode = Mode::Editor(Box::new(EditorPane {
            reference,
            editor,
            viewport: Viewport::default(),
            image: None,
            frame_dirty: true,
            frame_size: (0, 0),
            canvas_bounds: None,
            sized: false,
            drag: None,
            cursor: None,
            space: false,
            alt: false,
            shift: false,
            wheel: None,
            bounds: HashMap::new(),
            history: None,
            export: None,
        }));
        self.status = None;
        window.focus(&self.focus, cx);
    }

    /// Saves (if needed) and goes back to the gallery.
    pub fn leave_editor(&mut self, cx: &mut Context<'_, Self>) {
        if !matches!(self.mode, Mode::Editor(_)) {
            return;
        }
        self.autosave = None;
        self.save(cx);
        if let Mode::Editor(pane) = std::mem::replace(&mut self.mode, Mode::Gallery) {
            let pane = *pane;
            if let Some(img) = pane.image {
                self.retired.push(img);
            }
            if let Some((_, img)) = pane.wheel {
                self.retired.push(img);
            }
            if let Some(h) = pane.history {
                self.retired.extend(h.thumbs.into_values());
                self.retired.extend(h.compare.and_then(|c| c.image));
            }
        }
        self.rename = None;
        self.refresh(cx);
    }

    // ------------------------------------------------------------ saving

    /// Saves the open drawing in the background when it has unsaved changes.
    pub fn save(&mut self, cx: &mut Context<'_, Self>) {
        let Some(pane) = self.pane_mut() else {
            return;
        };
        if !pane.editor.is_dirty() {
            return;
        }
        if self.saving.is_some() {
            self.save_again = true;
            return;
        }
        let Some(pane) = self.pane_mut() else {
            return;
        };
        pane.editor.cancel_stroke();
        pane.editor.ensure_cache();
        let revision = pane.editor.revision();
        let drawing = pane.editor.drawing().clone();
        let thumb = preview::render(pane.editor.cache(), pane.editor.drawing());
        let reference = pane.reference.clone();
        let library = self.library.clone();
        self.saving = Some(cx.spawn(async move |this, cx| {
            let key = reference.key();
            let result = cx
                .background_spawn(async move {
                    let json = format::to_json(&drawing);
                    let png = thumb.as_ref().and_then(preview::encode_png);
                    let decoded = png.as_deref().and_then(decode_thumbnail);
                    library.save(&reference, json.into_bytes(), png).await?;
                    Ok::<_, StorageError>(decoded)
                })
                .await;
            this.update(cx, |view, cx| {
                view.saving = None;
                match result {
                    Ok(thumb) => {
                        if let Some(pane) = view.pane_mut().filter(|p| p.reference.key() == key) {
                            pane.editor.mark_saved(revision);
                        }
                        if let Some(img) = thumb
                            && let Some(old) = view.thumbs.insert(key, img)
                        {
                            view.retired.push(old);
                        }
                        view.set_status("Saved", false);
                    }
                    Err(e) => {
                        view.report(Err(e));
                    }
                }
                if std::mem::take(&mut view.save_again) {
                    view.save(cx);
                }
                cx.notify();
            })
            .ok();
        }));
    }

    /// The save of the open drawing's unsaved edits, to run on any executor (the view goes
    /// away or the app quits); `None` when everything is saved. The edits count as saved from
    /// here on; a failure is logged.
    pub fn flush(&mut self) -> Option<impl Future<Output = ()> + Send + use<>> {
        let library = self.library.clone();
        let pane = self.pane_mut()?;
        if !pane.editor.is_dirty() {
            return None;
        }
        pane.editor.cancel_stroke();
        pane.editor.ensure_cache();
        let json = format::to_json(pane.editor.drawing());
        let thumb = preview::render(pane.editor.cache(), pane.editor.drawing());
        let reference = pane.reference.clone();
        let revision = pane.editor.revision();
        pane.editor.mark_saved(revision);
        Some(async move {
            let png = thumb.as_ref().and_then(preview::encode_png);
            if let Err(e) = library.save(&reference, json.into_bytes(), png).await {
                tracing::warn!(error = %e, "ui.imagination.saveOnCloseFailed");
            }
        })
    }

    pub(crate) fn schedule_autosave(&mut self, cx: &mut Context<'_, Self>) {
        self.autosave = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(AUTOSAVE_DELAY).await;
            this.update(cx, |view, cx| {
                view.autosave = None;
                view.save(cx);
            })
            .ok();
        }));
    }

    /// Marks the frame for re-composition and asks for a render.
    pub(crate) fn changed(&mut self, cx: &mut Context<'_, Self>) {
        if let Some(p) = self.pane_mut() {
            p.frame_dirty = true;
        }
        cx.notify();
    }

    /// After an edit of the drawing: new frame and an autosave.
    pub(crate) fn edited(&mut self, cx: &mut Context<'_, Self>) {
        self.changed(cx);
        self.schedule_autosave(cx);
    }

    // ------------------------------------------------------------ renaming and deleting

    pub(crate) fn start_rename(
        &mut self,
        target: RenameTarget,
        current: &str,
        window: &mut Window,
        cx: &mut Context<'_, Self>,
    ) {
        let input = cx.new(|cx| InputState::new(window, cx).default_value(current.to_owned()));
        let subscription =
            cx.subscribe_in(
                &input,
                window,
                |this, input, event, window, cx| match event {
                    InputEvent::PressEnter { .. } => {
                        let value = input.read(cx).value().to_string();
                        this.finish_rename(&value, window, cx);
                    }
                    InputEvent::Blur => {
                        this.rename = None;
                        window.focus(&this.focus, cx);
                        cx.notify();
                    }
                    InputEvent::Change | InputEvent::Focus => {}
                },
            );
        input.update(cx, |i, cx| i.focus(window, cx));
        self.rename = Some(Rename {
            target,
            input,
            _subscription: subscription,
        });
        cx.notify();
    }

    /// Applies the rename in progress with `value`.
    pub fn finish_rename(&mut self, value: &str, window: &mut Window, cx: &mut Context<'_, Self>) {
        let Some(rename) = self.rename.take() else {
            return;
        };
        match rename.target {
            RenameTarget::Drawing(r) => {
                let library = self.library.clone();
                let value = value.to_owned();
                cx.spawn(async move |this, cx| {
                    let renamed = library.rename_drawing(&r, &value).await;
                    this.update(cx, |view, cx| {
                        match renamed {
                            Ok(new) => {
                                if let Some(p) = view.pane_mut().filter(|p| p.reference == r) {
                                    p.reference = new;
                                }
                                view.refresh(cx);
                            }
                            Err(e) => {
                                view.report(Err(e));
                            }
                        }
                        cx.notify();
                    })
                    .ok();
                })
                .detach();
            }
            RenameTarget::Idea(name) => {
                let library = self.library.clone();
                let value = value.to_owned();
                cx.spawn(async move |this, cx| {
                    let renamed = library.rename_idea(&name, &value).await;
                    this.update(cx, |view, cx| {
                        match renamed {
                            Ok(new) => {
                                if let Some(p) = view.pane_mut()
                                    && p.reference.idea.as_deref() == Some(name.as_str())
                                {
                                    p.reference.idea = Some(new);
                                }
                                view.refresh(cx);
                            }
                            Err(e) => {
                                view.report(Err(e));
                            }
                        }
                        cx.notify();
                    })
                    .ok();
                })
                .detach();
            }
            RenameTarget::Layer(i) => {
                if let Some(p) = self.pane_mut() {
                    p.editor.rename_layer(i, value);
                }
                self.edited(cx);
            }
        }
        window.focus(&self.focus, cx);
        cx.notify();
    }

    /// Asks to confirm deleting `target`.
    pub fn ask_delete(&mut self, target: DeleteTarget, cx: &mut Context<'_, Self>) {
        self.confirm_delete = Some(target);
        cx.notify();
    }

    /// Deletes what waits for confirmation.
    pub fn confirm_delete(&mut self, cx: &mut Context<'_, Self>) {
        let Some(target) = self.confirm_delete.take() else {
            return;
        };
        let library = self.library.clone();
        cx.spawn(async move |this, cx| {
            let result = match &target {
                DeleteTarget::Drawing(r) => library.delete_drawing(r).await,
                DeleteTarget::Idea(name) => library.delete_idea(name).await,
            };
            this.update(cx, |view, cx| {
                if view.report(result) {
                    view.set_status("Deleted", false);
                }
                view.refresh(cx);
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    /// Moves a drawing into `idea` (or out of any idea).
    pub fn move_drawing(&mut self, r: &DrawingRef, idea: Option<&str>, cx: &mut Context<'_, Self>) {
        self.moving = None;
        let library = self.library.clone();
        let (r, idea) = (r.clone(), idea.map(str::to_owned));
        cx.spawn(async move |this, cx| {
            let result = library.move_drawing(&r, idea.as_deref()).await.map(|_| ());
            this.update(cx, |view, cx| {
                view.report(result);
                view.refresh(cx);
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    // ------------------------------------------------------------ keyboard

    fn on_key_down(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<'_, Self>,
    ) {
        let key = event.keystroke.key.as_str();
        if self.rename.is_some() {
            if key == "escape" {
                self.rename = None;
                window.focus(&self.focus, cx);
                cx.notify();
            }
            return;
        }
        if self.confirm_delete.is_some() && key == "escape" {
            self.confirm_delete = None;
            cx.notify();
            return;
        }
        let Some(pane) = self.pane_mut() else {
            return;
        };
        let m = &event.keystroke.modifiers;
        if key == "space" {
            pane.space = true;
            pane.shift = m.shift;
            return;
        }
        let mods = Mods {
            ctrl: m.control || m.platform,
            shift: m.shift,
            alt: m.alt,
        };
        if let Some(command) = keys::command(key, mods) {
            self.run(command, window, cx);
            cx.stop_propagation();
        }
    }

    fn on_key_up(&mut self, event: &KeyUpEvent, _window: &mut Window, cx: &mut Context<'_, Self>) {
        if event.keystroke.key == "space"
            && let Some(pane) = self.pane_mut()
        {
            pane.space = false;
            if matches!(pane.drag, Some(Drag::Pan(_) | Drag::Rotate(_))) {
                pane.drag = None;
            }
            cx.notify();
        }
    }

    fn on_modifiers(
        &mut self,
        event: &ModifiersChangedEvent,
        _window: &mut Window,
        cx: &mut Context<'_, Self>,
    ) {
        if let Some(pane) = self.pane_mut() {
            pane.alt = event.modifiers.alt;
            pane.shift = event.modifiers.shift;
            cx.notify();
        }
    }

    /// Runs an editor command (keyboard shortcuts and buttons).
    pub fn run(&mut self, command: Command, window: &mut Window, cx: &mut Context<'_, Self>) {
        let Some(pane) = self.pane_mut() else {
            return;
        };
        let e = &mut pane.editor;
        let mut edited = false;
        match command {
            Command::Brush => e.brush_key(),
            Command::Select(b) => e.set_tool(Tool::Brush(b)),
            Command::Eyedropper => e.set_tool(Tool::Eyedropper),
            Command::Fill => e.set_tool(Tool::Fill),
            Command::History => {
                self.toggle_history(cx);
                // The panel's controls go away with it: the canvas keeps the keys.
                window.focus(&self.focus, cx);
                return;
            }
            Command::Undo => edited = e.undo(),
            Command::Redo => edited = e.redo(),
            Command::ZoomIn | Command::ZoomOut => {
                let factor = if command == Command::ZoomIn {
                    1.25
                } else {
                    0.8
                };
                let centre = (e.view.view.0 * 0.5, e.view.view.1 * 0.5);
                e.view.zoom_about(centre, factor);
            }
            Command::Fit => e.view.fit(),
            Command::ResetRotation => e.view.reset_rotation(),
            Command::Symmetry => e.toggle_symmetry(),
            Command::SizeDown => e.scale_size(1.0 / 1.2),
            Command::SizeUp => e.scale_size(1.2),
            Command::NewLayer => {
                e.add_layer();
                edited = true;
            }
            Command::Save => {
                self.autosave = None;
                self.save(cx);
            }
            Command::Escape => {
                if e.is_drawing() {
                    e.cancel_stroke();
                    pane.drag = None;
                } else if pane.export.is_some() {
                    pane.export = None;
                } else if pane.history.as_ref().is_some_and(|h| h.compare.is_some()) {
                    self.close_compare(cx);
                    return;
                } else {
                    self.leave_editor(cx);
                    window.focus(&self.focus, cx);
                }
            }
        }
        if edited {
            self.edited(cx);
        } else {
            self.changed(cx);
        }
    }

    fn drain_retired(&mut self, window: &mut Window) {
        for img in self.retired.drain(..) {
            if let Err(e) = window.drop_image(img) {
                tracing::debug!(error = %e, "ui.imagination.dropImageFailed");
            }
        }
    }
}

/// Decodes a `preview.png` into a gallery thumbnail image ([`THUMB_WIDTH`] wide, BGRA).
pub fn decode_thumbnail(bytes: &[u8]) -> Option<Arc<RenderImage>> {
    let img = image::load_from_memory_with_format(bytes, image::ImageFormat::Png).ok()?;
    let (w, h) = (img.width().max(1), img.height().max(1));
    let tw = THUMB_WIDTH.min(w);
    let th = (u64::from(h) * u64::from(tw) / u64::from(w)).max(1);
    let img = img.resize_exact(
        tw,
        u32::try_from(th).unwrap_or(1),
        image::imageops::FilterType::Triangle,
    );
    let mut rgba = img.to_rgba8();
    for px in rgba.as_chunks_mut::<4>().0 {
        px.swap(0, 2);
    }
    Some(Arc::new(RenderImage::new([image::Frame::new(rgba)])))
}

impl Focusable for ImaginationView {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for ImaginationView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<'_, Self>) -> impl IntoElement {
        self.drain_retired(window);
        let t = *theme(cx);
        let body = match self.mode {
            Mode::Gallery => self.render_gallery(window, cx).into_any_element(),
            Mode::Editor(_) => self.render_editor(window, cx).into_any_element(),
        };
        div()
            .id("imagination")
            .debug_selector(|| "imagination".to_owned())
            .key_context("Imagination")
            .track_focus(&self.focus)
            .on_key_down(cx.listener(Self::on_key_down))
            .on_key_up(cx.listener(Self::on_key_up))
            .on_modifiers_changed(cx.listener(Self::on_modifiers))
            .size_full()
            .flex()
            .flex_col()
            .min_h_0()
            .bg(t.bg)
            .text_color(t.text)
            .font_family(fonts::SANS)
            .child(body)
    }
}
