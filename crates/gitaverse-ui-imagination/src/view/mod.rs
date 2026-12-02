//! The GPUI view: the gallery of a repository's drawings and ideas, and the canvas editor.
//!
//! [`ImaginationView::new`] takes the repository root. The gallery lists `.imagination/`;
//! "New drawing" asks for the canvas size first (the new-drawing dialog); opening a drawing
//! switches to the editor (tool rail, canvas with its page bar, page spread and page overview,
//! brush and colour panel, layers and groups). Edits are saved in the background a moment after the last change, when leaving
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
mod layer_thumbs;
mod nav;
mod pages;
mod panels;
mod pen;
mod spread;

pub use history::{Version, WORKING_COPY, format_time};
pub use pages::{PAGE_FADE, PAGE_TURN, TurnKind};
pub use pen::{fit_text, last_stroke_text, pressure_hint, steps_text, top_text};

use std::collections::HashMap;
use std::future::Future;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use gpui::{
    App, AppContext as _, Context, Entity, FocusHandle, Focusable, InteractiveElement as _,
    IntoElement, KeyDownEvent, KeyUpEvent, ModifiersChangedEvent, MouseButton, ParentElement as _,
    Pixels, Point, Render, RenderImage, Styled as _, Subscription, Task, Window, div,
};
use gpui_component::input::{InputEvent, InputState};

use gitaverse_ui_theme::{fonts, theme};

use crate::editor::{Editor, SelectMode, Tool};
use crate::export::ExportOptions;
use crate::format;
use crate::keys::{self, Command, Mods};
use crate::model::{CanvasPreset, CanvasSize, CanvasSizeError, GroupId, Notebook, PageId};
use crate::navigation::PuckPlace;
use crate::prefs::Prefs;
use crate::preview;
use crate::stack::{GroupRefused, StackItem};
use crate::storage::{Catalog, DrawingRef, ImaginationFs, Library, StorageError};
use crate::viewport::Viewport;
use gitaverse_ui_model::ImaginationTabState;
use gitaverse_ui_model::imagination::{ImaginationGit, ImaginationPrefs};

/// Delay between the last edit and the automatic save.
pub const AUTOSAVE_DELAY: Duration = Duration::from_millis(1500);
/// Delay between the last change of a setting that follows the user and its save.
pub const PREFS_SAVE_DELAY: Duration = Duration::from_millis(400);
/// The width thumbnails are decoded to for the gallery.
pub const THUMB_WIDTH: u32 = 240;

/// What a rename field is renaming.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RenameTarget {
    /// A drawing.
    Drawing(DrawingRef),
    /// An idea folder.
    Idea(String),
    /// A layer of the open drawing's current page.
    Layer(usize),
    /// A page of the open drawing.
    Page(PageId),
    /// A layer group of the current page.
    Group(GroupId),
    /// The page bar's page number: typing a number and Enter goes to that page.
    PageNumber,
}

/// What waits for a delete confirmation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DeleteTarget {
    /// A drawing.
    Drawing(DrawingRef),
    /// An idea with its drawings.
    Idea(String),
    /// A page of the open drawing, with its layers.
    Page(PageId),
    /// A layer group of a page, with its layers.
    Group(PageId, GroupId),
    /// Flattening a group that has hidden layers (they are discarded).
    FlattenGroup(PageId, GroupId),
}

/// The new-drawing dialog's size fields.
pub(crate) struct NewInputs {
    pub(crate) width: Entity<InputState>,
    pub(crate) height: Entity<InputState>,
    _subscriptions: [Subscription; 2],
}

/// The new-drawing dialog: where the drawing goes and the canvas size typed so far.
pub(crate) struct NewDialog {
    /// The idea the drawing is created in (`None`: loose).
    pub(crate) idea: Option<String>,
    /// The width field's text.
    pub(crate) width: String,
    /// The height field's text.
    pub(crate) height: String,
    /// The fields, made at the next render (they need the window); dropped to show a size
    /// set by a preset or the swap button.
    pub(crate) inputs: Option<NewInputs>,
}

impl NewDialog {
    fn new(idea: Option<String>, size: CanvasSize) -> Self {
        Self {
            idea,
            width: size.width.to_string(),
            height: size.height.to_string(),
            inputs: None,
        }
    }

    /// The size the fields hold.
    ///
    /// # Errors
    ///
    /// A message for the error line: not numbers, or a side out of range.
    pub(crate) fn size(&self) -> Result<CanvasSize, String> {
        let side = |t: &str| {
            let t = t.trim();
            (!t.is_empty() && t.bytes().all(|b| b.is_ascii_digit()))
                .then(|| t.parse::<u32>().unwrap_or(u32::MAX))
        };
        match (side(&self.width), side(&self.height)) {
            (Some(w), Some(h)) => CanvasSize::new(w, h).map_err(|e: CanvasSizeError| e.to_string()),
            _ => Err("Type the width and height in pixels".to_owned()),
        }
    }

    fn set_size(&mut self, size: CanvasSize) {
        self.width = size.width.to_string();
        self.height = size.height.to_string();
        self.inputs = None;
    }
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
    /// Panning (the hand tool, the puck's centre, Space or the middle button): the last
    /// pointer position.
    Pan(Point<Pixels>),
    /// Rotating around the view centre (the rotate tool, Shift+Space): the last pointer angle
    /// around the centre and the unsnapped rotation.
    Rotate {
        /// The pointer's last angle around the view centre.
        last: f32,
        /// The rotation before snapping.
        raw: f32,
    },
    /// Scrubby zoom (the zoom tool, the upper barrel button): around `anchor` (view pixels),
    /// from the last pointer position.
    Zoom {
        /// The point zoomed around.
        anchor: (f32, f32),
        /// The last pointer position.
        last: Point<Pixels>,
    },
    /// The puck's ring, top or bottom: a vertical drag zooms around the view centre.
    PuckZoom(Point<Pixels>),
    /// The puck's ring, left or right: a twist around the puck rotates the view.
    PuckTwist {
        /// The puck's centre (view pixels).
        centre: (f32, f32),
        /// The pointer's last angle around the puck's centre.
        last: f32,
        /// The rotation before snapping.
        raw: f32,
    },
    /// The puck's grip: moving the puck over the canvas.
    PuckMove {
        /// The pointer's offset from the puck's top-left corner (view pixels).
        grab: (f32, f32),
    },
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
    /// The current brush's smoothing.
    Smoothing,
    /// The pen pressure curve: soft to firm.
    Firmness,
    /// The pen pressure curve's minimum.
    MinPressure,
    /// How long the current brush's tapered ends are, in brush sizes (from 1 to 8, in steps of
    /// half a size).
    TaperLength,
}

/// A press of the pen on the canvas with a navigation tool, to tell a tap from a drag.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Press {
    /// Where it touched down (window pixels).
    pub(crate) at: Point<Pixels>,
    /// The farthest it moved (logical pixels).
    pub(crate) reach: f32,
    /// The zoom before it (a tap of the zoom tool undoes its tiny drag).
    pub(crate) zoom: f32,
    /// Alt was held (the zoom tool zooms out).
    pub(crate) alt: bool,
}

/// A press on a navigation tool's rail button: a tap keeps the tool; pressing and dragging on
/// onto the canvas uses it only until the pen lifts (a spring-loaded tool).
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Spring {
    /// The tool pressed.
    pub(crate) tool: Tool,
    /// The tool in the hand before the press.
    pub(crate) before: Tool,
    /// The pen went on to drag on the canvas.
    pub(crate) used: bool,
}

/// The popover open over the canvas (the export popover has its own state).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Popover {
    /// Pen pressure: the curve, the minimum and a preview stroke.
    Pen,
    /// The View menu: the navigation puck.
    View,
    /// The zoom presets (Fit, 50, 100, 200 %).
    Zoom,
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
    /// The button whose drag is in progress (a drag ends when that button goes up).
    pub(crate) drag_button: Option<MouseButton>,
    /// A press with a navigation tool, while it may still be a tap.
    pub(crate) press: Option<Press>,
    /// A press on a navigation tool's rail button.
    pub(crate) spring: Option<Spring>,
    /// The popover open over the canvas.
    pub(crate) popover: Option<Popover>,
    /// The zoom tool's taps zoom out (its toggle in the side panel).
    pub(crate) zoom_out: bool,
    /// The pen pressure preview (a key of what it shows, and the image).
    pub(crate) pen_preview: Option<(u64, Arc<RenderImage>)>,
    /// The pen popover's pressure test strip: the press in progress and its peak.
    pub(crate) pen_strip: pen::PenStrip,
    /// The sparkline of the last stroke's pressures (a key of what it shows, and the image).
    pub(crate) pen_spark: Option<(u64, Arc<RenderImage>)>,
    /// The page overview's thumbnails: the page revision each was drawn at, and the image.
    pub(crate) page_thumbs: HashMap<PageId, (u64, Arc<RenderImage>)>,
    /// Draws the current page's thumbnail a moment after the last edit.
    pub(crate) page_thumb_timer: Option<Task<()>>,
    /// Draws the other pages' thumbnails in the background.
    pub(crate) page_thumb_task: Option<Task<()>>,
    /// The page spread's blurred pictures of the pages near the current one: the thumbnail
    /// revision each was made from, and the image.
    pub(crate) page_blurs: HashMap<PageId, (u64, Arc<RenderImage>)>,
    /// Blurs the spread's pictures in the background: the jobs in flight and their task.
    pub(crate) page_blur_task: Option<spread::BlurTask>,
    /// The layers panel's thumbnails of the current page.
    pub(crate) layer_thumbs: layer_thumbs::LayerThumbs,
    /// The page overview is open (Ctrl+Shift+P, the page bar's button).
    pub(crate) overview: bool,
    /// The page the editor last rendered, and its index then (a change starts a page turn).
    pub(crate) shown_page: Option<(PageId, usize)>,
    /// The next page change is a far jump (the overview, the page number): a crossfade.
    pub(crate) far_jump: bool,
    /// The page turn playing over the canvas.
    pub(crate) turn: Option<pages::PageTurn>,
    /// Ends the page turn.
    pub(crate) turn_task: Option<Task<()>>,
    /// Tells the viewport the zoom (its bits) has settled, a moment after it stopped moving,
    /// so the tiles are drawn at it (see `Viewport::settle`).
    pub(crate) settle_task: Option<(u32, Task<()>)>,
    /// Page turns so far (each turn's animation has its own element id).
    pub(crate) turns: u64,
    /// A reopened tab's zoom, rotation and pan, used instead of fitting the drawing when the
    /// canvas is first sized (Rust addition, F-020).
    pub(crate) restore_view: Option<(f32, f32, (f32, f32))>,
    /// The first page (its id and revision) whose thumbnail this tab last saved: while
    /// another page is open, `preview.png` is drawn again only when the first page changed.
    pub(crate) preview_saved: Option<(PageId, u64)>,
}

/// What the History panel's "Initialize git…" button runs in a folder without git.
pub(crate) type NoGitAction = std::rc::Rc<dyn Fn(&mut Window, &mut App)>;

pub(crate) enum Mode {
    Gallery,
    Editor(Box<EditorPane>),
}

/// The Imagination view of one repository.
pub struct ImaginationView {
    library: Library,
    /// The repository's history of the drawings, when there is one.
    git: Option<Arc<dyn ImaginationGit>>,
    /// The folder is not a git repository (Rust addition): the History panel says so and offers
    /// this "Initialize git…" action instead of the versions, and compare is hidden.
    no_git: Option<NoGitAction>,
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
    /// Where the settings that follow the user are kept (`ui.imagination`).
    prefs_store: Option<Arc<dyn ImaginationPrefs>>,
    /// Those settings: pressure curve, puck, brush presets.
    prefs: Prefs,
    /// The settings were read (or there is nothing to read), so changes may be saved.
    prefs_loaded: bool,
    /// The settings save waiting for edits to settle.
    prefs_task: Option<Task<()>>,
    /// The settings changed since they were last saved.
    prefs_pending: bool,
    /// The drawing being opened (opening another one replaces it).
    open_task: Option<Task<()>>,
    /// The new-drawing dialog, while it is open.
    pub(crate) new_dialog: Option<NewDialog>,
    /// What a reopened tab showed, while its drawing opens (F-020).
    pending_restore: Option<ImaginationTabState>,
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
            no_git: None,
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
            prefs_store: None,
            prefs: Prefs::default(),
            prefs_loaded: false,
            prefs_task: None,
            prefs_pending: false,
            open_task: None,
            new_dialog: None,
            pending_restore: None,
            // Unsaved edits are written when the view goes away (its tab closed) and when the
            // app quits; GPUI waits for the quit hook's future.
            _release: [
                cx.on_release(|this, cx| {
                    if let Some(save) = this.flush() {
                        cx.background_spawn(save).detach();
                    }
                    if let Some(save) = this.flush_prefs() {
                        cx.background_spawn(save).detach();
                    }
                }),
                // GPUI gives the quit hooks 200 ms and then drops them: the first page's
                // full-size render (up to a second) is left out, so it cannot use that time.
                cx.on_app_quit(|this, _| {
                    let save = this.flush_with(FirstPage::Leave);
                    let prefs = this.flush_prefs();
                    async move {
                        if let Some(save) = save {
                            save.await;
                        }
                        if let Some(prefs) = prefs {
                            prefs.await;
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

    /// The view of a folder that is not a git repository: drawings work and save as usual, the
    /// History panel shows
    /// [`NO_GIT_HISTORY`](gitaverse_ui_model::imagination::NO_GIT_HISTORY) with an "Initialize
    /// git…" button that runs `init`, and there is nothing to compare.
    #[must_use]
    pub fn without_git(mut self, init: impl Fn(&mut Window, &mut App) + 'static) -> Self {
        self.git = None;
        self.no_git = Some(std::rc::Rc::new(init));
        self
    }

    /// Whether the view's folder has no git repository ([`without_git`](Self::without_git)).
    pub fn is_without_git(&self) -> bool {
        self.no_git.is_some()
    }

    /// The folder became a git repository: the history of its drawings is read through `git`
    /// from now on (the gallery's badges, and the History panel if it is open).
    pub fn attach_git(&mut self, git: Arc<dyn ImaginationGit>, cx: &mut Context<'_, Self>) {
        self.git = Some(git);
        self.no_git = None;
        self.reload_history(cx);
        self.refresh(cx);
    }

    /// The view with the settings that follow the user (the pen pressure curve, the navigation
    /// puck, the brush presets), read from and saved to `store` (the app's `ui.imagination`
    /// setting). Without it they last as long as the view.
    #[must_use]
    pub fn with_prefs(
        mut self,
        store: Arc<dyn ImaginationPrefs>,
        cx: &mut Context<'_, Self>,
    ) -> Self {
        let load = store.load();
        self.prefs_store = Some(store);
        cx.spawn(async move |this, cx| {
            let json = load.await;
            this.update(cx, |view, cx| {
                if let Some(json) = json {
                    view.prefs = Prefs::from_json(&json);
                    let prefs = view.prefs;
                    if let Some(p) = view.pane_mut() {
                        p.editor.set_pressure_curve(prefs.curve);
                        p.editor.set_brush_presets(prefs.brushes);
                    }
                }
                view.prefs_loaded = true;
                view.changed(cx);
            })
            .ok();
        })
        .detach();
        self
    }

    /// The view reading the pen through `pen` instead of the window's own source (a test's
    /// scripted pen, or a host that brings its own): every stroke's pressure comes from it,
    /// and it measures the hand for "Fit to my hand".
    #[must_use]
    pub fn with_pen_input(mut self, pen: crate::pressure::PenInput) -> Self {
        self.pen = Some(pen);
        self
    }

    /// The settings that follow the user, as the view holds them now.
    pub fn prefs(&self) -> Prefs {
        self.prefs
    }

    /// Whether the navigation puck shows.
    pub fn puck_visible(&self) -> bool {
        self.prefs.puck
    }

    /// Where the navigation puck sits over the canvas.
    pub fn puck_place(&self) -> PuckPlace {
        self.prefs.puck_at
    }

    /// Puts the navigation puck back in the canvas's bottom-right corner (a double tap on its
    /// grip, or the View menu), and saves that.
    pub fn reset_puck_place(&mut self, cx: &mut Context<'_, Self>) {
        if self.prefs.puck_at != PuckPlace::CORNER {
            self.prefs.puck_at = PuckPlace::CORNER;
            self.schedule_prefs_save(cx);
        }
        cx.notify();
    }

    /// Turns the page-turn animation on or off (the View menu), and saves that.
    pub fn toggle_page_turn(&mut self, cx: &mut Context<'_, Self>) {
        self.prefs.page_turn = !self.prefs.page_turn;
        self.schedule_prefs_save(cx);
        cx.notify();
    }

    /// Shows or hides the page spread, the pages beside the current one (the View menu), and
    /// saves that. A page still at the fit of the other setting is fitted again, so turning the
    /// spread on leaves it room beside the page (and turning it off gives the room back); a
    /// view the artist zoomed, panned or rotated is kept.
    pub fn toggle_page_spread(&mut self, cx: &mut Context<'_, Self>) {
        let was = self.prefs.page_spread;
        self.prefs.page_spread = !was;
        if let Some(pane) = self.pane_mut()
            && pane.sized
        {
            let view = &mut pane.editor.view;
            let mut old_fit = *view;
            old_fit.fit_with_side_room(spread::fit_room(was, view.view.0));
            let at_old_fit = view.rotation == 0.0
                && view.pan == (0.0, 0.0)
                && (view.zoom - old_fit.zoom).abs() <= old_fit.zoom * 1e-4;
            if at_old_fit {
                view.fit_with_side_room(spread::fit_room(!was, view.view.0));
                pane.frame_dirty = true;
            }
        }
        self.schedule_prefs_save(cx);
        cx.notify();
    }

    /// Chooses a tool in the open editor (as its rail button or key does).
    pub fn choose_tool(&mut self, tool: Tool, cx: &mut Context<'_, Self>) {
        if let Some(p) = self.pane_mut() {
            p.editor.set_tool(tool);
        }
        self.changed(cx);
    }

    /// The popover open over the canvas.
    pub fn popover(&self) -> Option<Popover> {
        match &self.mode {
            Mode::Editor(p) => p.popover,
            Mode::Gallery => None,
        }
    }

    /// Opens `popover`, or closes it when it is open (one popover at a time).
    pub fn toggle_popover(&mut self, popover: Popover, cx: &mut Context<'_, Self>) {
        if let Some(p) = self.pane_mut() {
            p.popover = (p.popover != Some(popover)).then_some(popover);
            if p.popover.is_some() {
                p.export = None;
            }
        }
        self.changed(cx);
    }

    /// Takes the editor's brush presets and pressure curve into the settings, and saves them a
    /// moment later when they changed.
    fn sync_prefs(&mut self, cx: &mut Context<'_, Self>) {
        let Some(p) = self.pane_mut() else {
            return;
        };
        let next = Prefs {
            curve: p.editor.pressure_curve(),
            brushes: p.editor.brush_presets(),
            ..self.prefs
        };
        if next != self.prefs {
            self.prefs = next;
            self.schedule_prefs_save(cx);
        }
    }

    fn schedule_prefs_save(&mut self, cx: &mut Context<'_, Self>) {
        if !self.prefs_loaded || self.prefs_store.is_none() {
            return;
        }
        self.prefs_pending = true;
        self.prefs_task = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(PREFS_SAVE_DELAY).await;
            let Ok(Some(save)) = this.update(cx, |view, _| view.flush_prefs()) else {
                return;
            };
            save.await;
        }));
    }

    /// The save of settings waiting to be saved (`None` when there are none).
    fn flush_prefs(&mut self) -> Option<impl Future<Output = ()> + Send + use<>> {
        if !std::mem::take(&mut self.prefs_pending) {
            return None;
        }
        let store = self.prefs_store.clone()?;
        let save = store.save(self.prefs.to_json());
        Some(async move {
            if let Err(e) = save.await {
                tracing::warn!(error = %e, "ui.imagination.prefsSaveFailed");
            }
        })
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

    /// What the view shows, for the saved session (Rust addition, F-020): the open drawing, its
    /// page and the canvas's zoom, rotation and pan (no zoom before the canvas was first sized:
    /// it fits then). The gallery is no drawing.
    pub fn session_state(&self) -> ImaginationTabState {
        match &self.mode {
            Mode::Gallery => self.pending_restore.clone().unwrap_or_default(),
            Mode::Editor(p) => {
                let v = &p.editor.view;
                let (zoom, rotation, pan) = match (p.sized, p.restore_view) {
                    (true, _) => (Some(v.zoom), v.rotation, v.pan),
                    (false, Some((zoom, rotation, pan))) => (Some(zoom), rotation, pan),
                    (false, None) => (None, 0.0, (0.0, 0.0)),
                };
                ImaginationTabState {
                    drawing: Some(p.reference.repo_path()),
                    page: p.editor.page(),
                    zoom,
                    rotation,
                    pan,
                }
            }
        }
    }

    /// Shows what a reopened tab showed (Rust addition, F-020): its drawing at its page, with
    /// its zoom, rotation and pan instead of fitting. A drawing that is gone reports the open
    /// error and the gallery stays.
    pub fn restore_session(
        &mut self,
        st: ImaginationTabState,
        window: &mut Window,
        cx: &mut Context<'_, Self>,
    ) {
        let Some(r) = st.drawing.as_deref().and_then(DrawingRef::from_repo_path) else {
            return;
        };
        self.pending_restore = Some(st);
        self.open(&r, window, cx);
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

    /// The Pen popover's "Last stroke" line: what the last stroke's pointer events got.
    pub fn pen_last_stroke(&self) -> String {
        self.pen.as_ref().map_or_else(
            || last_stroke_text(&crate::pressure::diag::StrokeStats::default()),
            |pen| last_stroke_text(pen.stroke_stats()),
        )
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

    /// Creates a drawing of canvas `size` (in `idea`, or loose) and opens it.
    pub fn new_drawing(
        &mut self,
        idea: Option<&str>,
        size: CanvasSize,
        window: &mut Window,
        cx: &mut Context<'_, Self>,
    ) {
        let library = self.library.clone();
        let idea = idea.map(str::to_owned);
        cx.spawn_in(window, async move |this, cx| {
            let created = match library.free_name(idea.as_deref(), "Untitled sketch").await {
                Ok(name) => {
                    library
                        .create_drawing(idea.as_deref(), &name, &Notebook::with_size(size))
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

    /// Opens the new-drawing dialog (the drawing goes into `idea`, or is loose), starting at
    /// the size of the last drawing created.
    pub fn open_new_dialog(&mut self, idea: Option<String>, cx: &mut Context<'_, Self>) {
        self.new_dialog = Some(NewDialog::new(idea, self.prefs.canvas));
        cx.notify();
    }

    /// Whether the new-drawing dialog is open.
    pub fn new_dialog_open(&self) -> bool {
        self.new_dialog.is_some()
    }

    /// The size the new-drawing dialog holds (`None`: closed, or the fields are not a valid
    /// size).
    pub fn new_dialog_size(&self) -> Option<CanvasSize> {
        self.new_dialog.as_ref().and_then(|d| d.size().ok())
    }

    /// Sets the new-drawing dialog's size (a preset chosen, or the fields typed).
    pub fn set_new_dialog_size(&mut self, size: CanvasSize, cx: &mut Context<'_, Self>) {
        if let Some(d) = self.new_dialog.as_mut() {
            d.set_size(size);
        }
        cx.notify();
    }

    /// Sets the new-drawing dialog's fields to text (as typing does; it need not be valid).
    pub fn set_new_dialog_text(&mut self, width: &str, height: &str, cx: &mut Context<'_, Self>) {
        if let Some(d) = self.new_dialog.as_mut() {
            width.clone_into(&mut d.width);
            height.clone_into(&mut d.height);
            d.inputs = None;
        }
        cx.notify();
    }

    /// Swaps the new-drawing dialog's width and height.
    pub fn swap_new_dialog(&mut self, cx: &mut Context<'_, Self>) {
        if let Some(d) = self.new_dialog.as_mut() {
            std::mem::swap(&mut d.width, &mut d.height);
            d.inputs = None;
        }
        cx.notify();
    }

    /// Creates the drawing the new-drawing dialog describes and opens it (nothing while the
    /// size is not valid). The size is remembered for the next new drawing.
    pub fn confirm_new_dialog(&mut self, window: &mut Window, cx: &mut Context<'_, Self>) {
        let Some(d) = self.new_dialog.as_ref() else {
            return;
        };
        let Ok(size) = d.size() else {
            return;
        };
        let idea = d.idea.clone();
        self.new_dialog = None;
        if self.prefs.canvas != size {
            self.prefs.canvas = size;
            self.schedule_prefs_save(cx);
        }
        self.new_drawing(idea.as_deref(), size, window, cx);
        cx.notify();
    }

    /// Closes the new-drawing dialog without creating anything.
    pub fn cancel_new_dialog(&mut self, cx: &mut Context<'_, Self>) {
        self.new_dialog = None;
        cx.notify();
    }

    /// Makes the new-drawing dialog's fields (they need the window), once per shown size.
    pub(crate) fn ensure_new_inputs(&mut self, window: &mut Window, cx: &mut Context<'_, Self>) {
        let Some(d) = self.new_dialog.as_ref() else {
            return;
        };
        if d.inputs.is_some() {
            return;
        }
        let (w, h) = (d.width.clone(), d.height.clone());
        let width = cx.new(|cx| InputState::new(window, cx).default_value(w));
        let height = cx.new(|cx| InputState::new(window, cx).default_value(h));
        let watch = |this: &mut Self,
                     input: &Entity<InputState>,
                     event: &InputEvent,
                     is_width: bool,
                     window: &mut Window,
                     cx: &mut Context<'_, Self>| match event {
            InputEvent::Change => {
                let value = input.read(cx).value().to_string();
                if let Some(d) = this.new_dialog.as_mut() {
                    if is_width {
                        d.width = value;
                    } else {
                        d.height = value;
                    }
                }
                cx.notify();
            }
            InputEvent::PressEnter { .. } => this.confirm_new_dialog(window, cx),
            InputEvent::Blur | InputEvent::Focus => {}
        };
        let subscriptions = [
            cx.subscribe_in(&width, window, move |this, input, event, window, cx| {
                watch(this, input, event, true, window, cx);
            }),
            cx.subscribe_in(&height, window, move |this, input, event, window, cx| {
                watch(this, input, event, false, window, cx);
            }),
        ];
        if let Some(d) = self.new_dialog.as_mut() {
            d.inputs = Some(NewInputs {
                width,
                height,
                _subscriptions: subscriptions,
            });
        }
    }

    /// The preset the new-drawing dialog's size is, if any.
    pub(crate) fn new_dialog_preset(&self) -> Option<CanvasPreset> {
        self.new_dialog_size().and_then(CanvasPreset::of)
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
        self.new_dialog = None;
        let library = self.library.clone();
        let reference = reference.clone();
        self.open_task = Some(cx.spawn_in(window, async move |this, cx| {
            let loaded = library.load(&reference).await;
            this.update_in(cx, |view, window, cx| {
                view.open_task = None;
                match loaded {
                    Ok(notebook) => view.show_editor(reference, notebook, window, cx),
                    Err(e) => {
                        view.pending_restore = None;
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
        notebook: Notebook,
        window: &mut Window,
        cx: &mut Context<'_, Self>,
    ) {
        if self.pen.is_none() {
            // GITAVERSE_PEN_TRACE=<file.csv> records the pen pipeline (see `pen_trace`).
            crate::pen_trace::install_from_env();
            self.pen = Some(crate::pressure::PenInput::for_window(window));
        }
        let mut editor = Editor::new(notebook, (1200.0, 800.0));
        editor.set_pressure_curve(self.prefs.curve);
        editor.set_brush_presets(self.prefs.brushes);
        // A reopened tab's page and view (F-020).
        let mut restore_view = None;
        let wanted = Some(reference.repo_path());
        if let Some(st) = self
            .pending_restore
            .take()
            .filter(|st| st.drawing == wanted)
        {
            editor.set_page(st.page.min(editor.page_count().saturating_sub(1)));
            restore_view = st.zoom.map(|z| {
                (
                    z.clamp(crate::transform::MIN_ZOOM, crate::transform::MAX_ZOOM),
                    st.rotation,
                    st.pan,
                )
            });
        }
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
            drag_button: None,
            press: None,
            spring: None,
            popover: None,
            zoom_out: false,
            pen_preview: None,
            pen_strip: pen::PenStrip::default(),
            pen_spark: None,
            page_thumbs: HashMap::new(),
            page_thumb_timer: None,
            page_thumb_task: None,
            page_blurs: HashMap::new(),
            page_blur_task: None,
            layer_thumbs: layer_thumbs::LayerThumbs::default(),
            overview: false,
            shown_page: None,
            far_jump: false,
            turn: None,
            turn_task: None,
            settle_task: None,
            turns: 0,
            restore_view,
            preview_saved: None,
        }));
        self.status = None;
        window.focus(&self.focus, cx);
        self.sync_page_thumbs(cx);
    }

    /// Saves (if needed) and goes back to the gallery.
    pub fn leave_editor(&mut self, cx: &mut Context<'_, Self>) {
        if !matches!(self.mode, Mode::Editor(_)) {
            return;
        }
        self.autosave = None;
        // A stroke still being drawn is kept: it ends here, then everything is saved.
        self.finish_stroke_now("leave");
        if self.saving.is_some() {
            // A save is still running, from a snapshot taken before the last edits, and the
            // drawing is gone from the view when it ends: those edits are written after it
            // (one after the other, so the older write never lands last).
            self.save_again = false;
            let running = self.saving.take();
            if let Some(rest) = self.flush() {
                cx.spawn(async move |_, _| {
                    if let Some(running) = running {
                        running.await;
                    }
                    rest.await;
                })
                .detach();
            } else if let Some(running) = running {
                running.detach();
            }
        } else {
            self.save(cx);
        }
        if let Mode::Editor(pane) = std::mem::replace(&mut self.mode, Mode::Gallery) {
            let pane = *pane;
            // A page turn's picture, unless it is still the canvas's frame (freed just below).
            if let Some(turn) = pane.turn
                && !pane
                    .image
                    .as_ref()
                    .is_some_and(|i| Arc::ptr_eq(i, &turn.image))
            {
                self.retired.push(turn.image);
            }
            if let Some(img) = pane.image {
                self.retired.push(img);
            }
            if let Some((_, img)) = pane.wheel {
                self.retired.push(img);
            }
            if let Some((_, img)) = pane.pen_preview {
                self.retired.push(img);
            }
            if let Some((_, img)) = pane.pen_spark {
                self.retired.push(img);
            }
            self.retired
                .extend(pane.page_thumbs.into_values().map(|(_, img)| img));
            self.retired
                .extend(pane.page_blurs.into_values().map(|(_, img)| img));
            self.retired.extend(pane.layer_thumbs.into_images());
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
        // Never while a stroke is being drawn: the stroke is not in the notebook until the pen
        // lifts, and dropping it made the line vanish under the pen. Tried again later; the pen
        // lifting schedules the next save anyway.
        if pane.editor.is_drawing() {
            self.schedule_autosave(cx);
            return;
        }
        if self.saving.is_some() {
            self.save_again = true;
            return;
        }
        let Some(pane) = self.pane_mut() else {
            return;
        };
        pane.editor.ensure_cache();
        let revision = pane.editor.revision();
        let notebook = pane.editor.notebook().clone();
        let (thumb, first) = preview_to_save(pane).unzip();
        let reference = pane.reference.clone();
        let library = self.library.clone();
        self.saving = Some(cx.spawn(async move |this, cx| {
            let key = reference.key();
            let result = cx
                .background_spawn(async move {
                    let json = format::to_json(&notebook);
                    let png = thumb
                        .and_then(preview::Source::render)
                        .as_ref()
                        .and_then(preview::encode_png);
                    let wrote = png.is_some();
                    let decoded = png.as_deref().and_then(decode_thumbnail);
                    library.save(&reference, json.into_bytes(), png).await?;
                    Ok::<_, StorageError>((decoded, wrote))
                })
                .await;
            this.update(cx, |view, cx| {
                view.saving = None;
                match result {
                    Ok((thumb, wrote)) => {
                        if let Some(pane) = view.pane_mut().filter(|p| p.reference.key() == key) {
                            pane.editor.mark_saved(revision);
                            if wrote {
                                pane.preview_saved = first;
                            }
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
    /// away); `None` when everything is saved. The edits count as saved from here on; a
    /// failure is logged.
    ///
    /// `drawing.json` is written first. A thumbnail that needs the first page drawn at full
    /// size (another page is open, [`preview::Source::Page`]) is made and written after it.
    /// When the app quits the view's hook leaves that render out: GPUI waits 200 ms for the
    /// quit hooks, and the render alone may take longer.
    pub fn flush(&mut self) -> Option<impl Future<Output = ()> + Send + use<>> {
        self.flush_with(FirstPage::Render)
    }

    /// [`ImaginationView::flush`]; with [`FirstPage::Leave`] a thumbnail that needs the first
    /// page drawn is not made, and `preview.png` stays as it is (the next save of the drawing
    /// draws it).
    fn flush_with(
        &mut self,
        first_page: FirstPage,
    ) -> Option<impl Future<Output = ()> + Send + use<>> {
        let library = self.library.clone();
        // A stroke still being drawn is kept (the tab closes or the app quits mid-stroke).
        self.finish_stroke_now("flush");
        let pane = self.pane_mut()?;
        if !pane.editor.is_dirty() {
            return None;
        }
        pane.editor.ensure_cache();
        let json = format::to_json(pane.editor.notebook());
        let (pixels, page) = match preview_to_save(pane).map(|(source, _)| source) {
            Some(preview::Source::Pixels(p)) => (Some(p), None),
            Some(preview::Source::Page(d)) => (None, Some(d)),
            None => (None, None),
        };
        let page = page.filter(|_| first_page == FirstPage::Render);
        let reference = pane.reference.clone();
        let revision = pane.editor.revision();
        pane.editor.mark_saved(revision);
        Some(async move {
            let png = pixels.as_ref().and_then(preview::encode_png);
            if let Err(e) = library.save(&reference, json.into_bytes(), png).await {
                tracing::warn!(error = %e, "ui.imagination.saveOnCloseFailed");
                return;
            }
            // The drawing is written; only now the first page's full-size render.
            let Some(png) = page
                .as_ref()
                .and_then(preview::render_page)
                .as_ref()
                .and_then(preview::encode_png)
            else {
                return;
            };
            if let Err(e) = library.save_preview(&reference, png).await {
                tracing::warn!(error = %e, "ui.imagination.saveOnCloseFailed");
            }
        })
    }

    /// Ends the stroke being drawn and keeps it, as the pen lifting would, and ends the drag.
    /// `true` when there was one (the caller then calls `edited`).
    fn finish_stroke_now(&mut self, reason: &'static str) -> bool {
        let Self { mode, pen, .. } = self;
        let Mode::Editor(pane) = mode else {
            return false;
        };
        if !pane.editor.is_drawing() {
            return false;
        }
        pane.editor.end_stroke();
        pane.drag = None;
        pane.drag_button = None;
        if let Some(pen) = pen.as_mut() {
            pen.end_stroke();
        }
        tracing::info!(reason, "ui.imagination.strokeFinishedEarly");
        true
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

    /// Marks the frame for re-composition and asks for a render (and saves the brush presets
    /// and pressure curve when they changed).
    pub(crate) fn changed(&mut self, cx: &mut Context<'_, Self>) {
        if let Some(p) = self.pane_mut() {
            p.frame_dirty = true;
        }
        self.sync_prefs(cx);
        cx.notify();
    }

    /// After an edit of the drawing: new frame and an autosave.
    pub(crate) fn edited(&mut self, cx: &mut Context<'_, Self>) {
        self.changed(cx);
        self.schedule_autosave(cx);
        self.sync_page_thumbs(cx);
    }

    /// Runs `f` on the open editor; an edit (`f` returns `true`) is saved and redrawn, else
    /// the frame is redrawn.
    pub(crate) fn with_editor(
        &mut self,
        cx: &mut Context<'_, Self>,
        f: impl FnOnce(&mut Editor) -> bool,
    ) -> bool {
        let Some(p) = self.pane_mut() else {
            return false;
        };
        let edited = f(&mut p.editor);
        if edited {
            self.edited(cx);
        } else {
            self.changed(cx);
        }
        edited
    }

    // ------------------------------------------------------------ pages and layers

    /// Adds a page after the current one and shows it.
    pub fn add_page(&mut self, cx: &mut Context<'_, Self>) {
        self.with_editor(cx, |e| {
            let before = e.page_count();
            e.add_page();
            e.page_count() > before
        });
    }

    /// Shows page `index` (a neighbour turns the page; a page farther away fades in).
    pub fn set_page(&mut self, index: usize, cx: &mut Context<'_, Self>) {
        self.with_editor(cx, |e| {
            e.set_page(index);
            false
        });
        self.sync_page_thumbs(cx);
    }

    /// Goes to page `index` from the page overview or the page number: the overview closes and
    /// the page fades in (a far jump).
    pub fn jump_to_page(&mut self, index: usize, cx: &mut Context<'_, Self>) {
        if let Some(p) = self.pane_mut() {
            p.overview = false;
            p.far_jump = index != p.editor.page();
        }
        // A delete question of the overview goes with it.
        self.confirm_delete = None;
        self.set_page(index, cx);
    }

    /// Whether the page overview is open.
    pub fn page_overview_open(&self) -> bool {
        matches!(&self.mode, Mode::Editor(p) if p.overview)
    }

    /// Opens the page overview, or closes it when it is open (Ctrl+Shift+P, the page bar).
    pub fn toggle_page_overview(&mut self, cx: &mut Context<'_, Self>) {
        let mut opened = false;
        if let Some(p) = self.pane_mut() {
            p.overview = !p.overview;
            if p.overview {
                p.popover = None;
                p.export = None;
                opened = true;
            }
        }
        self.confirm_delete = None;
        if opened {
            // The current page's card shows its last edit, not the picture from before it.
            self.draw_current_thumb_if_stale(cx);
        }
        self.changed(cx);
    }

    /// Selects a layer or a group in the layers panel.
    pub fn select_layer(&mut self, item: StackItem, mode: SelectMode, cx: &mut Context<'_, Self>) {
        self.with_editor(cx, |e| {
            e.select(item, mode);
            false
        });
    }

    /// Groups the selected layers and groups (Ctrl+G); the refusal goes to the status line.
    ///
    /// # Errors
    ///
    /// The [`GroupRefused`] reason.
    pub fn group_selection(&mut self, cx: &mut Context<'_, Self>) -> Result<GroupId, GroupRefused> {
        let mut result = Err(GroupRefused::Empty);
        self.with_editor(cx, |e| {
            result = e.group_selection();
            result.is_ok()
        });
        if let Err(r) = result {
            self.set_status(r.to_string(), true);
        }
        result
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
                        // A page name or number typed with a pen is kept when the pen taps
                        // elsewhere (there is no Enter key on a pen); other renames cancel.
                        let commit = this.rename.as_ref().is_some_and(|r| match r.target {
                            RenameTarget::Page(_) => true,
                            RenameTarget::PageNumber => {
                                let value = input.read(cx).value().to_string();
                                this.editor().is_some_and(|e| {
                                    pages::parse_page_number(&value, e.page_count())
                                        .is_some_and(|i| i != e.page())
                                })
                            }
                            _ => false,
                        });
                        if commit {
                            let value = input.read(cx).value().to_string();
                            this.finish_rename(&value, window, cx);
                        } else {
                            this.rename = None;
                            window.focus(&this.focus, cx);
                            cx.notify();
                        }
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
            RenameTarget::PageNumber => {
                let count = self.editor().map_or(0, Editor::page_count);
                match pages::parse_page_number(value, count) {
                    Some(index) => self.jump_to_page(index, cx),
                    None if value.trim().is_empty() => {}
                    None => self.set_status(format!("Type a page number from 1 to {count}"), true),
                }
            }
            RenameTarget::Page(id) => {
                self.with_editor(cx, |e| {
                    e.notebook()
                        .index_of(id)
                        .is_some_and(|i| e.rename_page(i, value))
                });
            }
            RenameTarget::Group(id) => {
                if let Some(p) = self.pane_mut() {
                    p.editor.rename_group(id, value);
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
        if self.confirm_in_editor(&target, cx) {
            return;
        }
        let library = self.library.clone();
        cx.spawn(async move |this, cx| {
            let result = match &target {
                DeleteTarget::Drawing(r) => library.delete_drawing(r).await,
                DeleteTarget::Idea(name) => library.delete_idea(name).await,
                DeleteTarget::Page(_)
                | DeleteTarget::Group(..)
                | DeleteTarget::FlattenGroup(..) => Ok(()),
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

    /// Runs a confirmed change of the open drawing (a page or group deleted, a group
    /// flattened); `false` when `target` is not one.
    fn confirm_in_editor(&mut self, target: &DeleteTarget, cx: &mut Context<'_, Self>) -> bool {
        let mut status = None;
        match *target {
            DeleteTarget::Drawing(_) | DeleteTarget::Idea(_) => return false,
            DeleteTarget::Page(id) => {
                self.with_editor(cx, |e| {
                    e.notebook().index_of(id).is_some_and(|i| e.delete_page(i))
                });
                status = Some("Deleted the page (Ctrl+Z brings it back)".to_owned());
            }
            DeleteTarget::Group(page, group) => {
                self.with_editor(cx, |e| {
                    e.notebook().index_of(page) == Some(e.page()) && e.delete_group(group)
                });
            }
            DeleteTarget::FlattenGroup(page, group) => {
                self.with_editor(cx, |e| {
                    if e.notebook().index_of(page) != Some(e.page()) {
                        return false;
                    }
                    match e.flatten_group(group) {
                        Ok(()) => true,
                        Err(r) => {
                            status = Some(r.to_string());
                            false
                        }
                    }
                });
            }
        }
        if let Some(s) = status {
            self.set_status(s, false);
        }
        cx.notify();
        true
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
        if self.new_dialog.is_some() {
            match key {
                "escape" => self.cancel_new_dialog(cx),
                "enter" => self.confirm_new_dialog(window, cx),
                _ => return,
            }
            cx.stop_propagation();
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
            if matches!(pane.drag, Some(Drag::Pan(_) | Drag::Rotate { .. }))
                && pane.drag_button == Some(MouseButton::Left)
                && !pane.editor.tool().is_navigation()
            {
                pane.drag = None;
                pane.drag_button = None;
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
        // While the tip is down, a key (or a tablet button mapped to one) never takes away the
        // line under the pen: Undo and Redo wait for the pen to lift, and commands that leave
        // the page or the layer, or cover the canvas, finish the stroke first. Escape still
        // cancels it.
        if self.editor().is_some_and(Editor::is_drawing) {
            if matches!(command, Command::Undo | Command::Redo) {
                return;
            }
            if matches!(
                command,
                Command::NewLayer
                    | Command::NewPage
                    | Command::PreviousPage
                    | Command::NextPage
                    | Command::FirstPage
                    | Command::LastPage
                    | Command::Group
                    | Command::Ungroup
                    | Command::MergeDown
                    | Command::TogglePages
                    | Command::History
            ) && self.finish_stroke_now("command")
            {
                self.edited(cx);
            }
        }
        let spread_on = self.prefs.page_spread;
        let Some(pane) = self.pane_mut() else {
            return;
        };
        let e = &mut pane.editor;
        let mut edited = false;
        let mut status: Option<String> = None;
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
            Command::Hand => e.toggle_navigation(Tool::Hand),
            Command::ZoomTool => e.toggle_navigation(Tool::Zoom),
            Command::RotateTool => e.toggle_navigation(Tool::Rotate),
            Command::ActualSize | Command::ZoomTo(_) => {
                let percent = match command {
                    Command::ZoomTo(p) => f32::from(p),
                    _ => 100.0,
                };
                let centre = (e.view.view.0 * 0.5, e.view.view.1 * 0.5);
                let factor = percent / 100.0 / e.view.zoom.max(1e-3);
                e.view.zoom_about(centre, factor);
                pane.popover = None;
            }
            Command::TogglePuck => {
                self.prefs.puck = !self.prefs.puck;
                self.schedule_prefs_save(cx);
                self.changed(cx);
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
            Command::Fit => {
                e.view
                    .fit_with_side_room(spread::fit_room(spread_on, e.view.view.0));
                pane.popover = None;
            }
            Command::ResetRotation => e.view.reset_rotation(),
            Command::Symmetry => e.toggle_symmetry(),
            Command::SizeDown => e.scale_size(1.0 / 1.2),
            Command::SizeUp => e.scale_size(1.2),
            Command::NewLayer => {
                e.add_layer();
                edited = true;
            }
            Command::PreviousPage | Command::NextPage | Command::FirstPage | Command::LastPage => {
                let moved = match command {
                    Command::NextPage => e.next_page(),
                    Command::PreviousPage => e.previous_page(),
                    Command::FirstPage => e.set_page(0),
                    _ => e.set_page(e.page_count().saturating_sub(1)),
                };
                if moved {
                    // Home and End are jumps: they fade, even to the next page.
                    pane.far_jump = matches!(command, Command::FirstPage | Command::LastPage);
                    self.changed(cx);
                    self.sync_page_thumbs(cx);
                }
                return;
            }
            Command::NewPage => {
                let before = e.page_count();
                e.add_page();
                edited = e.page_count() > before;
                if !edited {
                    status = Some(format!(
                        "A drawing has at most {} pages",
                        crate::model::MAX_PAGES
                    ));
                }
            }
            Command::TogglePages => {
                self.toggle_page_overview(cx);
                return;
            }
            Command::Group => match e.group_selection() {
                Ok(_) => edited = true,
                Err(r) => status = Some(r.to_string()),
            },
            Command::Ungroup => match e.selected_group() {
                Some(g) => edited = e.ungroup(g),
                None => status = Some("Select a group to ungroup".to_owned()),
            },
            Command::MergeDown => {
                let active = e.active();
                match e.merge_down(active) {
                    Ok(()) => edited = true,
                    Err(r) => status = Some(r.to_string()),
                }
            }
            Command::Save => {
                self.autosave = None;
                self.save(cx);
            }
            Command::Escape => {
                if e.is_drawing() {
                    e.cancel_stroke();
                    pane.drag = None;
                    // The pen's stroke goes with it: a stroke that was thrown away does not
                    // measure the hand.
                    if let Some(pen) = self.pen.as_mut() {
                        pen.cancel_stroke();
                    }
                } else if pane.popover.is_some() {
                    pane.popover = None;
                } else if pane.overview {
                    pane.overview = false;
                    self.confirm_delete = None;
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
        if let Some(s) = status {
            self.set_status(s, true);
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

/// What [`ImaginationView::flush_with`] does with a thumbnail that needs the first page drawn
/// at full size.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FirstPage {
    /// Drawn, and written after `drawing.json` (the tab closes).
    Render,
    /// Not drawn: `preview.png` stays as it is (the app quits, within GPUI's time limit).
    Leave,
}

/// The gallery thumbnail (`preview.png`) to save with the open drawing ([`preview::source`]:
/// the first page, from the layer cache when it is the open page, call `ensure_cache` first),
/// with the first page's id and revision. `None` when another page is open and the first page
/// has not changed since this tab last saved its thumbnail: the file already shows it, and
/// drawing the page again at full size would cost a render for nothing.
fn preview_to_save(pane: &EditorPane) -> Option<(preview::Source, (PageId, u64))> {
    let e = &pane.editor;
    let first = (e.notebook().pages.first()?.id, e.page_revision(0));
    if e.page() != 0 && pane.preview_saved == Some(first) {
        return None;
    }
    Some((preview::source(e)?, first))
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
