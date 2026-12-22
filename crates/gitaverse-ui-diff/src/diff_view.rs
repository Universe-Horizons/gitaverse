//! The diff of the selected file (TS `src/components/diff/DiffView.tsx`): the pane header with
//! the layout, whitespace, history and external-tool controls, the hunks in the unified or
//! side-by-side layout with word-level highlights, per-hunk Stage/Unstage/Discard, line
//! selection with the floating "Stage lines" bar, and the empty state.
//!
//! The rows are virtualised (GPUI Kit's `v_virtual_list`, rust-coding-standards.md §15.3): only
//! the visible hunk headers and lines are built. The unified layout scrolls sideways like the
//! prototype's `.code` (`overflow: auto`), and hunk headers stay in view while it does (TS
//! `position: sticky; left: 0`).
//!
//! Keyboard (ADR-0004 decision 9): the code region is a tab stop. While it has focus, Up and
//! Down (also Page Up, Page Down, Home and End) move a line cursor that screen readers follow
//! (`aria_active_descendant`); Space or Enter selects the line under it (as a click does) or,
//! on a hunk header, stages or unstages the hunk. Every button is a tab stop.

use std::collections::{BTreeMap, BTreeSet};
use std::rc::Rc;
use std::sync::Arc;

use gitaverse_ui_model::{
    AppState, AppStore, DiffMode, FileDiff, FileSource, LineKind, Segment, SelectedFile,
    ToastOptions,
};
use gitaverse_ui_theme::StoreHandle;
use gitaverse_ui_theme::metrics::{
    self, diff as diff_metrics, font, line_height, overlay, radius, row, space,
};
use gitaverse_ui_theme::widgets::{
    Button, ClickHandler, MeasuredWidth, Seg, SegButton, empty_state, labelled, pane_head,
    static_text,
};
use gitaverse_ui_theme::{
    Icon, IconName, StatusBadge, Theme, css_color, fonts, palette, path_label, theme,
};
use gpui::{
    AnyElement, App, AppContext as _, BoxShadow, ClickEvent, Context, Entity, FocusHandle,
    HighlightStyle, InteractiveElement, IntoElement, KeyDownEvent, ParentElement, Pixels, Render,
    Rgba, Role, ScrollStrategy, SharedString, Size, StatefulInteractiveElement, Styled, StyledText,
    Window, div, font as gfont, point, prelude::FluentBuilder as _, px, size,
};
use gpui_component::scroll::Scrollbar;
use gpui_component::{VirtualListScrollHandle, v_virtual_list};

use crate::chip::Chip;
use crate::pictures::{
    OpenHandler, Pictures, is_pictured, make_pictures, pictures_panel, side_names,
};
use crate::rows::{
    self, DiffRow, EMPTY_HINT, EMPTY_TEXT, MELD_TOAST, RowOptions, SHOW_FULL_DIFF, SplitCell,
    compare_label, diff_note, diff_rows, history_toast, hunk_buttons, hunk_is_staged, hunks_of,
    lines_selected_label, longest_line, measure_row, offers_full_diff, region_label, step_cursor,
};
use crate::sizes as head_sizes;
use gitaverse_ui_model::FileVersions;
use gitaverse_ui_model::imagination::DrawingRenderer;

/// The size of the empty state's icon (TS `<Icon name="difference" size={28} />`).
const EMPTY_ICON: Pixels = px(28.0);
/// The vertical padding of the note above the hunks (TS `padding: '18px 16px'`).
const NOTE_PADDING_Y: Pixels = px(18.0);

/// What a frame's rows depend on. Renders come far more often than these change (hover,
/// scrolling, focus, unrelated store updates), so a render with an equal key keeps the frame
/// instead of rebuilding every row of a large diff.
#[derive(Clone)]
struct FrameKey {
    /// The real repository's diff, compared by identity (`None` for the demo, or while it
    /// loads); held, so a new diff never reuses a freed one's address.
    data: Option<Arc<FileDiff>>,
    /// A real repository (hunk buttons and staged sides follow it).
    real: bool,
    /// The selected file.
    file: SelectedFile,
    /// Unified or split.
    mode: DiffMode,
    /// The selected lines.
    sel_lines: BTreeSet<String>,
    /// The demo's staged flags of the file's hunks.
    demo_staged: Option<BTreeMap<usize, bool>>,
    /// The monospace advance (the unified width).
    advance: Pixels,
}

impl FrameKey {
    fn of(s: &AppState, f: &SelectedFile, advance: Pixels) -> Self {
        Self {
            data: s.diff.as_ref().and_then(|d| d.data.clone()),
            real: s.repo.is_some(),
            file: f.clone(),
            mode: s.diff_mode,
            sel_lines: s.sel_lines.clone(),
            demo_staged: s.hunk_staged.get(&f.p).cloned(),
            advance,
        }
    }
}

impl PartialEq for FrameKey {
    fn eq(&self, o: &Self) -> bool {
        let same_data = match (&self.data, &o.data) {
            (Some(a), Some(b)) => Arc::ptr_eq(a, b),
            (None, None) => true,
            _ => false,
        };
        same_data
            && self.real == o.real
            && self.file == o.file
            && self.mode == o.mode
            && self.advance == o.advance
            && self.demo_staged == o.demo_staged
            && self.sel_lines == o.sel_lines
    }
}

/// The rows of the last render, read by the virtual list while it lays out the visible ones.
#[derive(Default)]
struct Frame {
    /// What the rows were built from; `None` for the empty frame.
    key: Option<FrameKey>,
    /// The rows.
    rows: Vec<DiffRow>,
    /// Their heights (the list's `item_sizes`).
    sizes: Rc<Vec<Size<Pixels>>>,
    /// The width of a unified line row (gutters plus the longest line), at least the viewport.
    content_width: Pixels,
    /// Hunk buttons of a working-copy file: whether Discard shows.
    discard: Option<bool>,
}

/// The diff view; build it with `cx.new(|cx| DiffView::new(store, cx))`.
pub struct DiffView {
    store: Entity<StoreHandle>,
    focus: FocusHandle,
    scroll: VirtualListScrollHandle,
    frame: Rc<Frame>,
    /// The keyboard cursor: a row index of the current file and layout.
    cursor: Option<usize>,
    /// The file and layout the cursor belongs to; another one resets it.
    cursor_for: Option<(String, DiffMode)>,
    /// How many frames were built.
    frames_built: usize,
    /// The last reveal acted on ([`gitaverse_ui_model::Reveal::seq`]).
    revealed: u64,
    /// Draws a drawing's versions as pictures (injected by the window; Rust addition).
    renderer: Option<Arc<dyn DrawingRenderer>>,
    /// The raw diff of a pictured file is shown instead of its pictures.
    show_raw: bool,
    /// The pictures of the pictured file shown: made for these versions of this path (`None`
    /// pictures while they are made).
    pictures: Option<(String, Arc<FileVersions>, Option<Pictures>)>,
    /// Makes the pictures in the background.
    picture_task: Option<gpui::Task<()>>,
    /// The header's own width, which its words follow.
    width: MeasuredWidth,
}

impl DiffView {
    /// A diff view over `store`, re-rendered on every store change.
    pub fn new(store: Entity<StoreHandle>, cx: &mut Context<'_, Self>) -> Self {
        cx.observe(&store, |_, _, cx| cx.notify()).detach();
        Self {
            store,
            // A tracked handle carries its own tab-stop flag (GPUI ignores the element's).
            focus: cx.focus_handle().tab_stop(true),
            scroll: VirtualListScrollHandle::new(),
            frame: Rc::new(Frame::default()),
            cursor: None,
            cursor_for: None,
            frames_built: 0,
            revealed: 0,
            renderer: None,
            show_raw: false,
            pictures: None,
            picture_task: None,
            width: MeasuredWidth::default(),
        }
    }

    /// Draws the versions of a changed drawing (`.imagination/**/drawing.json`) as pictures
    /// with `renderer` (Rust addition: Imagination's renderer, which `gitaverse-desktop`
    /// injects). Without one a drawing's diff shows its text.
    pub fn set_drawing_renderer(&mut self, renderer: Arc<dyn DrawingRenderer>) {
        self.renderer = Some(renderer);
    }

    /// Whether a pictured file shows its raw diff (the "Raw diff" chip).
    pub fn shows_raw(&self) -> bool {
        self.show_raw
    }

    /// The pictures of the file shown, once made (for tests and the window).
    pub fn pictures(&self) -> Option<&Pictures> {
        self.pictures.as_ref().and_then(|(_, _, p)| p.as_ref())
    }

    /// The versions of the selected file when it is shown as pictures.
    fn pictured_versions(s: &AppState, f: &SelectedFile) -> Option<Arc<FileVersions>> {
        if !is_pictured(&f.p) {
            return None;
        }
        s.diff.as_ref()?.versions.clone()
    }

    /// Starts making the pictures of `versions` of `path` unless they are made or being made.
    fn ensure_pictures(
        &mut self,
        path: &str,
        versions: &Arc<FileVersions>,
        cx: &mut Context<'_, Self>,
    ) {
        if self
            .pictures
            .as_ref()
            .is_some_and(|(p, v, _)| p == path && Arc::ptr_eq(v, versions))
        {
            return;
        }
        self.pictures = Some((path.to_owned(), Arc::clone(versions), None));
        let renderer = self.renderer.clone();
        let (path, versions) = (path.to_owned(), Arc::clone(versions));
        self.picture_task = Some(cx.spawn(async move |this, cx| {
            let made = cx
                .background_spawn({
                    let (path, versions) = (path.clone(), Arc::clone(&versions));
                    async move { make_pictures(&path, &versions, renderer.as_ref()) }
                })
                .await;
            this.update(cx, |view, cx| {
                if let Some((p, v, slot)) = view.pictures.as_mut()
                    && *p == path
                    && Arc::ptr_eq(v, &versions)
                {
                    *slot = Some(made);
                    cx.notify();
                }
            })
            .ok();
        }));
    }

    /// The focus handle of the code region (for the window's focus moves).
    pub fn focus_handle(&self) -> &FocusHandle {
        &self.focus
    }

    /// The keyboard cursor's row, if any (for tests and the window).
    pub fn cursor(&self) -> Option<usize> {
        self.cursor
    }

    /// How many times the rows were built (for tests: a render that changes nothing they
    /// depend on reuses them).
    pub fn frames_built(&self) -> usize {
        self.frames_built
    }

    fn app_store(&self, cx: &App) -> Arc<AppStore> {
        Arc::clone(self.store.read(cx).store())
    }

    /// Keys of the focused code region: the line cursor and its activation.
    fn on_key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<'_, Self>) {
        let ks = &event.keystroke;
        if ks.modifiers.modified() {
            return;
        }
        let len = self.frame.rows.len();
        let page = page_rows(self.scroll.base_handle().bounds().size.height);
        let next = match ks.key.as_str() {
            "down" => step_cursor(self.cursor, 1, len),
            "up" => step_cursor(self.cursor, -1, len),
            "pagedown" => step_cursor(self.cursor, page, len),
            "pageup" => step_cursor(self.cursor, -page, len),
            "home" => step_cursor(None, 1, len),
            "end" => step_cursor(None, -1, len),
            "enter" | "space" => {
                self.activate(cx);
                cx.stop_propagation();
                window.prevent_default();
                return;
            }
            _ => return,
        };
        cx.stop_propagation();
        window.prevent_default();
        if let Some(ix) = next {
            self.cursor = Some(ix);
            self.scroll.scroll_to_item(ix, ScrollStrategy::Top);
            cx.notify();
        }
    }

    /// Space or Enter on the cursor row: select the line, or stage the hunk.
    fn activate(&mut self, cx: &mut Context<'_, Self>) {
        let Some(row) = self.cursor.and_then(|ix| self.frame.rows.get(ix)) else {
            return;
        };
        let store = self.app_store(cx);
        match row {
            DiffRow::Line {
                hi,
                i,
                selectable: true,
                ..
            } => store.toggle_line(&rows::line_key(*hi, *i)),
            DiffRow::HunkHead { hi, .. } if self.frame.discard.is_some() => store.stage_hunk(*hi),
            _ => {}
        }
    }

    /// Keeps the frame when its key is unchanged, builds it again otherwise; the cursor
    /// follows either way.
    fn build_frame(&mut self, f: &SelectedFile, window: &Window, cx: &App) {
        let s = self.store.read(cx).state();
        let key = FrameKey::of(&s, f, mono_advance(window));
        if self.frame.key.as_ref() != Some(&key) {
            // The old rows go first, so a large diff's two frames never coexist.
            self.frame = Rc::new(Frame::default());
            self.frame = Rc::new(Self::frame_of(&s, f, key));
            self.frames_built += 1;
        }
        let cursor_key = (f.p.clone(), s.diff_mode);
        if self.cursor_for.as_ref() != Some(&cursor_key) {
            self.cursor = None;
            self.cursor_for = Some(cursor_key);
        }
        let rows = self.frame.rows.len();
        self.cursor = self.cursor.map(|c| c.min(rows.saturating_sub(1)));
        if rows == 0 {
            self.cursor = None;
        }
    }

    /// Scrolls to the lines a revealed claim names, once per reveal, when they are this file's
    /// rows (a diff still loading keeps the reveal pending).
    fn reveal(&mut self, s: &AppState, f: &SelectedFile) {
        let Some(r) = &s.analysis.reveal else {
            return;
        };
        if r.seq == self.revealed || *r.path != *f.p {
            return;
        }
        let old = r.side == gitaverse_ui_model::analysis::Side::Old;
        let hit = |n: Option<u32>| n.is_some_and(|n| n >= r.start && n <= r.end);
        let Some(ix) = self.frame.rows.iter().position(|row| match row {
            DiffRow::Line { line, .. } => hit(if old { line.old } else { line.new }),
            DiffRow::Split { left, right, .. } => {
                let cell = if old { left } else { right };
                hit(cell.as_ref().and_then(|c| c.number))
            }
            DiffRow::HunkHead { .. } => false,
        }) else {
            return;
        };
        self.revealed = r.seq;
        self.cursor = Some(ix);
        self.scroll.scroll_to_item(ix, ScrollStrategy::Center);
    }

    /// The rows of `f` with their sizes and width.
    fn frame_of(s: &AppState, f: &SelectedFile, key: FrameKey) -> Frame {
        let hunks = hunks_of(s, f);
        let is_wip = f.src == FileSource::Wip;
        let rows = diff_rows(
            &hunks,
            RowOptions {
                mode: s.diff_mode,
                is_wip,
                sel_lines: &s.sel_lines,
            },
            |hi| hunk_is_staged(s, f, hi),
        );
        let sizes = rows
            .iter()
            .map(|r| {
                size(
                    px(0.0),
                    if r.is_line() {
                        line_height::CODE
                    } else {
                        row::GROUP_HEAD
                    },
                )
            })
            .collect();
        let content_width = unified_width(longest_line(&rows), key.advance);
        Frame {
            discard: hunk_buttons(s, f, false).map(|(discard, _)| discard),
            key: Some(key),
            rows,
            sizes: Rc::new(sizes),
            content_width,
        }
    }

    fn render_rows(
        &mut self,
        range: std::ops::Range<usize>,
        window: &mut Window,
        cx: &mut Context<'_, Self>,
    ) -> Vec<AnyElement> {
        let t = *theme(cx);
        let frame = Rc::clone(&self.frame);
        let store = self.app_store(cx);
        let focused = self.focus.is_focused(window);
        let keyboard = window.last_input_was_keyboard();
        let handle = self.scroll.base_handle();
        let sticky = StickyHead {
            shift: -handle.offset().x,
            width: handle.bounds().size.width,
        };
        range
            .filter_map(|ix| {
                let r = frame.rows.get(ix)?;
                let active = focused && self.cursor == Some(ix);
                let cursor = Cursor {
                    active,
                    ring: active && keyboard,
                };
                Some(match r {
                    DiffRow::HunkHead { hi, header, staged } => hunk_head(
                        *hi,
                        header,
                        *staged,
                        frame.discard,
                        sticky,
                        cursor,
                        &store,
                        &t,
                    ),
                    DiffRow::Line {
                        hi, i, selectable, ..
                    } => {
                        let select = selectable.then(|| {
                            let key = rows::line_key(*hi, *i);
                            let select: ClickHandler =
                                Rc::new(cx.listener(move |this, _: &ClickEvent, _, cx| {
                                    this.cursor = Some(ix);
                                    this.app_store(cx).toggle_line(&key);
                                    cx.notify();
                                }));
                            select
                        });
                        unified_line(r, frame.content_width, cursor, select, &t)
                    }
                    DiffRow::Split {
                        left, right, ctx, ..
                    } => split_row(r, left.as_ref(), right.as_ref(), *ctx, cursor, &t),
                })
            })
            .collect()
    }
}

impl Render for DiffView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<'_, Self>) -> impl IntoElement {
        let s = self.store.read(cx).state();
        let t = *theme(cx);
        let Some(f) = s.sel_file.clone() else {
            self.frame = Rc::new(Frame::default());
            self.cursor = None;
            return empty(&t).into_any_element();
        };
        self.build_frame(&f, window, cx);
        self.reveal(&s, &f);
        let store = self.app_store(cx);
        let width = self.width.get();
        let narrow = width < head_sizes::DIFF_WORDS_FROM;
        let hunk_count = self.frame.rows.iter().filter(|r| !r.is_line()).count();
        let note = diff_note(&s, hunk_count);
        let line_sel = s.sel_lines.len();
        let show_full = offers_full_diff(&s).then(|| {
            let store = Arc::clone(&store);
            Button::new("diff-show-full", SHOW_FULL_DIFF)
                .small()
                .on_click(move |_, _, _| store.show_full_diff())
        });
        let mode = s.diff_mode;
        let measure = measure_row(&self.frame.rows);
        let sizes = Rc::clone(&self.frame.sizes);
        let has_rows = !self.frame.rows.is_empty();
        // A drawing or an image: its two versions as pictures unless the raw diff is asked
        // for (Rust addition).
        let pictured = Self::pictured_versions(&s, &f);
        if let Some(versions) = &pictured {
            self.ensure_pictures(&f.p, versions, cx);
        }
        let picture_mode = pictured.is_some() && !self.show_raw;

        let mode_button = |m: DiffMode| {
            let store = Arc::clone(&store);
            let (id, label) = match m {
                DiffMode::Unified => ("diff-mode-unified", "Unified"),
                DiffMode::Split => ("diff-mode-split", "Split"),
            };
            SegButton::new(id, label)
                .on(mode == m)
                .on_click(move |_, _, _| {
                    store.update(|s| {
                        let changed = s.diff_mode != m;
                        s.diff_mode = m;
                        changed
                    });
                })
        };

        let head = pane_head(&t)
            .id("diff-head")
            .relative()
            .child(self.width.probe(cx))
            .when(narrow, |d| d.gap(space::PX6))
            .child(StatusBadge::for_status(f.p.clone(), f.s))
            .child(
                labelled("diff-path", f.p.clone())
                    .min_w_0()
                    .overflow_hidden()
                    .truncate()
                    .font_family(fonts::MONO)
                    .font_weight(font::MEDIUM)
                    .text_size(font::UI)
                    .child(path_label(f.p.clone(), &t)),
            )
            .when(!narrow, |d| {
                d.child(
                    static_text("diff-compare", compare_label(&s, &f))
                        .flex_none()
                        .text_color(t.muted)
                        .text_size(font::SMALL),
                )
            })
            .child(div().flex_1())
            .child(
                Seg::new("diff-layout", "Diff layout")
                    .child(mode_button(DiffMode::Unified))
                    .child(mode_button(DiffMode::Split)),
            )
            .child({
                let store = Arc::clone(&store);
                Chip::new("diff-ws", "␣ ws")
                    .mono()
                    .pressed(s.ws)
                    .title("Ignore whitespace")
                    .on_click(move |_, _, _| {
                        store.update(|s| {
                            s.ws = !s.ws;
                            true
                        });
                    })
            })
            .when(pictured.is_some(), |d| {
                d.child(
                    Chip::new("diff-raw", "Raw diff")
                        .when(width < head_sizes::RAW_WORDS_FROM, |c| {
                            c.icon(IconName::Description).show_label(false)
                        })
                        .pressed(self.show_raw)
                        .title("Show the raw diff instead of the pictures")
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.show_raw = !this.show_raw;
                            cx.notify();
                        })),
                )
            })
            .child({
                let store = Arc::clone(&store);
                let msg = history_toast(&f.p);
                Chip::new("diff-history", "History")
                    .icon(IconName::History)
                    .show_label(!narrow)
                    .title("File history (Ctrl+Shift+H)")
                    .on_click(move |_, _, _| store.toast(msg.clone(), ToastOptions::default()))
            })
            .child({
                let store = Arc::clone(&store);
                Chip::new("diff-meld", "Meld")
                    .icon(IconName::OpenInNew)
                    .show_label(!narrow)
                    .title("Open in external diff tool")
                    .on_click(move |_, _, _| store.toast(MELD_TOAST, ToastOptions::default()))
            });

        let list = v_virtual_list(
            cx.entity(),
            "diff-lines",
            sizes,
            |this: &mut Self, range, window, cx| this.render_rows(range, window, cx),
        )
        .with_item_to_measure_index(measure)
        .track_scroll(&self.scroll)
        .size_full();

        let code = div()
            .id("diff-code")
            .debug_selector(|| "diff-code".to_owned())
            .role(Role::Region)
            .aria_label(region_label(&f.p))
            .track_focus(&self.focus)
            .on_key_down(cx.listener(Self::on_key))
            .relative()
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .overflow_hidden()
            .bg(t.code)
            .font_family(fonts::MONO)
            .text_size(font::CODE)
            .line_height(line_height::CODE)
            .when_some(note, |d, note| {
                d.child(
                    div()
                        .id("diff-note")
                        .debug_selector(|| "diff-note".to_owned())
                        .role(Role::Status)
                        .aria_label(note.clone())
                        .flex_none()
                        .py(NOTE_PADDING_Y)
                        .px(space::PX16)
                        .text_color(t.muted)
                        .font_family(fonts::SANS)
                        .text_size(font::UI)
                        .flex()
                        .items_center()
                        .gap(space::PX12)
                        .child(note)
                        .children(show_full),
                )
            })
            .when(has_rows, |d| {
                d.child(
                    div().relative().flex_1().min_h_0().child(list).child(
                        div()
                            .absolute()
                            .inset_0()
                            .child(Scrollbar::new(&self.scroll)),
                    ),
                )
            });

        let bar = (line_sel > 0).then(|| floating_bar(line_sel, &store, &t));
        let body = if picture_mode {
            let path = f.p.clone();
            let open_store = Arc::clone(&store);
            let open: OpenHandler =
                Box::new(move |_, _, _| open_store.open_imagination_drawing(&path));
            pictures_panel(
                &f.p,
                side_names(f.src),
                self.pictures.as_ref().and_then(|(_, _, p)| p.as_ref()),
                Some(open),
                &t,
            )
        } else {
            code.into_any_element()
        };

        div()
            .id("diff-view")
            .relative()
            .size_full()
            .flex()
            .flex_col()
            .min_h_0()
            .child(head)
            .child(body)
            .children(bar)
            .into_any_element()
    }
}

/// The keyboard cursor on a row.
#[derive(Clone, Copy)]
struct Cursor {
    /// The row is the active descendant of the focused code region (for screen readers).
    active: bool,
    /// The cursor ring shows (the focus came from the keyboard, like `:focus-visible`).
    ring: bool,
}

/// How a hunk header stays in view while the unified layout scrolls sideways.
#[derive(Clone, Copy)]
struct StickyHead {
    /// How far the list is scrolled to the right (the header moves back by as much).
    shift: Pixels,
    /// The viewport width (zero before the first layout).
    width: Pixels,
}

/// The empty state (TS: no file selected).
fn empty(t: &Theme) -> impl IntoElement {
    empty_state(t)
        .id("diff-empty")
        .debug_selector(|| "diff-empty".to_owned())
        .size_full()
        .child(
            Icon::new(IconName::Difference)
                .size(EMPTY_ICON)
                .color(t.faint),
        )
        .child(static_text("diff-empty-text", EMPTY_TEXT))
        .child(
            static_text("diff-empty-hint", EMPTY_HINT)
                .font_family(fonts::MONO)
                .text_size(font::LABEL)
                .text_color(t.faint),
        )
}

/// The floating "N lines selected · Clear · Stage lines" bar (`.floating-bar`).
fn floating_bar(n: usize, store: &Arc<AppStore>, t: &Theme) -> impl IntoElement {
    let clear = Arc::clone(store);
    let stage = Arc::clone(store);
    div()
        .id("diff-floating-bar")
        .debug_selector(|| "diff-floating-bar".to_owned())
        .role(Role::Toolbar)
        .aria_label(lines_selected_label(n))
        .absolute()
        .right(overlay::FLOATING_BAR_RIGHT)
        .bottom(overlay::FLOATING_BAR_BOTTOM)
        .flex()
        .items_center()
        .gap(space::PX8)
        .pl(space::PX12)
        .pr(space::PX6)
        .py(space::PX6)
        .rounded(radius::MENU)
        .bg(t.raised)
        .border_1()
        .border_color(t.line2)
        .shadow(t.shadow())
        .child(
            div()
                .text_color(t.muted)
                .text_size(font::CODE)
                .child(lines_selected_label(n)),
        )
        .child(
            Button::new("diff-clear-lines", "Clear")
                .ghost()
                .on_click(move |_, _, _| {
                    clear.update(|s| {
                        s.sel_lines.clear();
                        true
                    });
                }),
        )
        .child(
            Button::new("stage-lines", "Stage lines")
                .primary()
                .on_click(move |_, _, _| stage.stage_lines()),
        )
}

/// A hunk header (`.hunk-head`): the `@@` line and, for working-copy files, Discard hunk and
/// Stage/Unstage hunk.
#[expect(
    clippy::too_many_arguments,
    reason = "a row builder: the header, its state and the shared render context"
)]
fn hunk_head(
    hi: usize,
    header: &str,
    staged: bool,
    discard: Option<bool>,
    sticky: StickyHead,
    cursor: Cursor,
    store: &Arc<AppStore>,
    t: &Theme,
) -> AnyElement {
    let stage_label = if staged { "Unstage hunk" } else { "Stage hunk" };
    let head = div()
        .debug_selector(move || format!("hunk-head-{hi}"))
        .flex()
        .items_center()
        .gap(space::PX10)
        .h(row::GROUP_HEAD)
        .px(space::PX12)
        .bg(t.surface)
        .border_t_1()
        .border_b_1()
        .border_color(t.line)
        .font_family(fonts::SANS)
        .ml(sticky.shift.max(px(0.0)))
        .map(|d| {
            if sticky.width > px(0.0) {
                d.w(sticky.width)
            } else {
                d.w_full()
            }
        })
        .when(cursor.ring, |d| d.shadow(cursor_shadows(t)))
        .child(
            div()
                .flex_none()
                .text_color(t.muted)
                .text_size(font::SMALL)
                .whitespace_nowrap()
                .font_family(fonts::MONO)
                .child(header.to_owned()),
        )
        .child(div().flex_1())
        .when_some(discard, |d, discard| {
            let discard_store = Arc::clone(store);
            let stage_store = Arc::clone(store);
            d.when(discard, |d| {
                d.child(
                    Button::new(
                        SharedString::from(format!("discard-hunk-{hi}")),
                        "Discard hunk",
                    )
                    .small()
                    .ghost()
                    .on_click(move |_, _, _| discard_store.discard_hunk(hi)),
                )
            })
            .child(
                Button::new(SharedString::from(format!("stage-hunk-{hi}")), stage_label)
                    .small()
                    .when(!staged, Button::primary)
                    .on_click(move |_, _, _| stage_store.stage_hunk(hi)),
            )
        });
    let label = format!("Hunk {header}");
    let id = format!("hunk-{hi}");
    let debug = id.clone();
    div()
        .id(SharedString::from(id))
        .debug_selector(move || debug)
        .role(Role::Group)
        .aria_label(label)
        .when(
            cursor.active,
            StatefulInteractiveElement::aria_active_descendant,
        )
        .child(head)
        .into_any_element()
}

/// A unified line (`.dl`): old and new numbers, the sign and the coloured text.
fn unified_line(
    r: &DiffRow,
    width: Pixels,
    cursor: Cursor,
    select: Option<ClickHandler>,
    t: &Theme,
) -> AnyElement {
    let DiffRow::Line {
        line,
        segs,
        selectable,
        selected,
        ..
    } = r
    else {
        return div().into_any_element();
    };
    let (selectable, selected) = (*selectable, *selected);
    let id = r.id();
    let debug = id.clone();
    let number = |n: Option<u32>| n.map_or_else(String::new, |n| n.to_string());
    let sign = match line.kind {
        LineKind::Context => String::new(),
        kind => kind.symbol().to_string(),
    };
    div()
        .id(SharedString::from(id))
        .debug_selector(move || debug)
        .role(Role::ListItem)
        .aria_label(r.label())
        .when(selectable, |d| d.aria_selected(selected))
        .when(
            cursor.active,
            StatefulInteractiveElement::aria_active_descendant,
        )
        .flex()
        .h(line_height::CODE)
        .min_w(width)
        .w_full()
        .bg(line_bg(line.kind, t))
        .map(|d| {
            let mut shadows = Vec::new();
            if selected {
                shadows.extend(selected_shadows(t));
            }
            if cursor.ring {
                shadows.extend(cursor_shadows(t));
            }
            if shadows.is_empty() {
                d
            } else {
                d.shadow(shadows)
            }
        })
        .when_some(select, |d, select| {
            d.cursor_pointer()
                .on_click(move |event, window, cx| select(event, window, cx))
        })
        .child(gutter(number(line.old), false, t))
        .child(gutter(number(line.new), true, t))
        .child(
            div()
                .flex_none()
                .w(diff_metrics::SIGN_WIDTH)
                .text_center()
                .text_color(if line.kind == LineKind::Add {
                    t.add
                } else {
                    t.del
                })
                .child(sign),
        )
        .child(source(segs, t).pr(diff_metrics::SOURCE_PADDING))
        .into_any_element()
}

/// A side-by-side row (`.split-row`): the old side left, the new side right.
fn split_row(
    r: &DiffRow,
    left: Option<&SplitCell>,
    right: Option<&SplitCell>,
    ctx: bool,
    cursor: Cursor,
    t: &Theme,
) -> AnyElement {
    let id = r.id();
    let debug = id.clone();
    let cell = |c: Option<&SplitCell>, filled: Rgba, is_left: bool| {
        let bg = if ctx {
            palette::TRANSPARENT
        } else if c.is_some() {
            filled
        } else {
            t.surface
        };
        div()
            .flex_1()
            .min_w_0()
            .flex()
            .overflow_hidden()
            .bg(bg)
            .when(is_left, |d| d.border_r_1().border_color(t.line))
            .child(gutter(
                c.and_then(|c| c.number)
                    .map_or_else(String::new, |n| n.to_string()),
                false,
                t,
            ))
            .when_some(c, |d, c| {
                d.child(source(&c.segs, t).pl(diff_metrics::LINE_NUMBER_PADDING))
            })
    };
    div()
        .id(SharedString::from(id))
        .debug_selector(move || debug)
        .role(Role::ListItem)
        .aria_label(r.label())
        .when(
            cursor.active,
            StatefulInteractiveElement::aria_active_descendant,
        )
        .flex()
        .w_full()
        .h(line_height::CODE)
        .when(cursor.ring, |d| d.shadow(cursor_shadows(t)))
        .child(cell(left, t.del_bg, true))
        .child(cell(right, t.add_bg, false))
        .into_any_element()
}

/// A line-number cell (`.ln`, `.ln.sep`).
fn gutter(text: String, sep: bool, t: &Theme) -> gpui::Div {
    div()
        .flex_none()
        .w(diff_metrics::LINE_NUMBER_WIDTH)
        .pr(diff_metrics::LINE_NUMBER_PADDING)
        .text_right()
        .text_color(t.faint)
        .when(sep, |d| d.border_r_1().border_color(t.line))
        .child(text)
}

/// The coloured text of a line (`.src` with its `.seg-run`s): plain runs share one styled
/// text, highlighted words sit on rounded highlight backgrounds.
fn source(segs: &[Segment], t: &Theme) -> gpui::Div {
    let mut out = div().flex().flex_none().whitespace_nowrap();
    let mut text = String::new();
    let mut styles: Vec<(std::ops::Range<usize>, HighlightStyle)> = Vec::new();
    let flush = |out: gpui::Div, text: &mut String, styles: &mut Vec<_>| {
        if text.is_empty() {
            return out;
        }
        let styled = StyledText::new(std::mem::take(text)).with_highlights(std::mem::take(styles));
        out.child(styled)
    };
    for sg in segs {
        let color = css_color(sg.c, t).unwrap_or(t.text);
        // Plain runs carry `transparent`; only word highlights paint a background.
        let bg = css_color(sg.bg, t).filter(|bg| bg.a > 0.0);
        if let Some(bg) = bg {
            out = flush(out, &mut text, &mut styles);
            out = out.child(
                div()
                    .rounded(radius::RUN)
                    .bg(bg)
                    .text_color(color)
                    .child(sg.t.clone()),
            );
        } else {
            let start = text.len();
            text.push_str(&sg.t);
            styles.push((
                start..text.len(),
                HighlightStyle {
                    color: Some(color.into()),
                    ..HighlightStyle::default()
                },
            ));
        }
    }
    flush(out, &mut text, &mut styles)
}

/// The background of a unified line by kind (TS `lineBg`).
fn line_bg(kind: LineKind, t: &Theme) -> Rgba {
    match kind {
        LineKind::Add => t.add_bg,
        LineKind::Del => t.del_bg,
        LineKind::Context => palette::TRANSPARENT,
    }
}

/// `.dl.selected`: a 3 px accent bar on the left inside a 1 px accent outline.
fn selected_shadows(t: &Theme) -> Vec<BoxShadow> {
    vec![
        inset_shadow(
            t.accent,
            point(diff_metrics::SELECTED_BAR, px(0.0)),
            px(0.0),
        ),
        inset_shadow(t.accent, point(px(0.0), px(0.0)), space::PX1),
    ]
}

/// The keyboard cursor: a 2 px inset ring in the focus colour.
fn cursor_shadows(t: &Theme) -> Vec<BoxShadow> {
    vec![inset_shadow(
        t.focus,
        point(px(0.0), px(0.0)),
        metrics::focus::RING,
    )]
}

fn inset_shadow(color: Rgba, offset: gpui::Point<Pixels>, spread: Pixels) -> BoxShadow {
    BoxShadow {
        color: color.into(),
        offset,
        blur_radius: px(0.0),
        spread_radius: spread,
        inset: true,
    }
}

/// The advance of one character of the code font (`12px var(--mono)`); zero where the text
/// system cannot measure (the headless test platform).
fn mono_advance(window: &Window) -> Pixels {
    let ts = window.text_system();
    let id = ts.resolve_font(&gfont(fonts::MONO));
    ts.ch_advance(id, font::CODE).unwrap_or(px(0.0))
}

/// The width of a unified line row: both gutters, the sign, the text and its right padding.
pub(crate) fn unified_width(chars: usize, advance: Pixels) -> Pixels {
    #[expect(
        clippy::cast_precision_loss,
        reason = "line lengths are far below f32's exact integer range"
    )]
    let text = advance * chars as f32;
    diff_metrics::LINE_NUMBER_WIDTH * 2.0
        + space::PX1
        + diff_metrics::SIGN_WIDTH
        + text
        + diff_metrics::SOURCE_PADDING
}

/// How many rows Page Up and Page Down move: the lines that fit in `height`, at least one.
pub(crate) fn page_rows(height: Pixels) -> isize {
    let rows = (height / line_height::CODE).floor();
    #[expect(
        clippy::cast_possible_truncation,
        reason = "a viewport holds far fewer rows than isize::MAX"
    )]
    let rows = rows as isize;
    rows.max(1)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_unified_width_adds_the_gutters_to_the_text() {
        assert_eq!(
            unified_width(0, px(7.0)),
            px(44.0 * 2.0 + 1.0 + 22.0 + 24.0)
        );
        assert_eq!(
            unified_width(10, px(7.0)),
            px(44.0 * 2.0 + 1.0 + 22.0 + 70.0 + 24.0)
        );
    }

    #[test]
    fn a_page_is_the_rows_that_fit_and_at_least_one() {
        assert_eq!(page_rows(px(0.0)), 1);
        assert_eq!(page_rows(px(205.0)), 10);
        assert_eq!(page_rows(px(400.0)), 20);
    }

    #[test]
    fn row_heights_come_from_the_stylesheet() {
        assert_eq!(row::GROUP_HEAD, px(30.0));
        assert_eq!(line_height::CODE, px(20.0));
    }
}
