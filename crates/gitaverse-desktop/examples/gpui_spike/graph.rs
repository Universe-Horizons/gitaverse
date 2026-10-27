//! (a) The 100,000-commit "Universe": the core's lane layout (`gitaverse-graph` behind
//! `graph.open`/`graph.rows`) painted as stars and lanes, time left to right as in the
//! prototype's `Universe.tsx`, with one accessible row per visible commit.

use std::collections::HashMap;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use gitaverse_api::methods::{GraphClose, GraphOpen, GraphRows, ReposOpen};
use gitaverse_api::{
    ApiCallOptions, ApiClient, GRAPH_EDGE_WORDS, GraphCloseParams, GraphOpenParams,
    GraphRowsParams, ReposOpenParams,
};
use gitaverse_ui_theme::{fonts, theme};
use gpui::{
    App, Bounds, Context, Element, ElementId, FocusHandle, GlobalElementId, Hsla,
    InspectorElementId, InteractiveElement, IntoElement, KeyDownEvent, LayoutId, ParentElement,
    PathBuilder, Pixels, Point, Render, Role, ScrollWheelEvent, SharedString,
    StatefulInteractiveElement, Style, Styled, TextRun, Window, canvas, div, fill, font, point, px,
    rgb, size,
};

use crate::stats::{Probe, ms};

/// Lane colours of the prototype (`electron/repo/layout.ts` `LANE_COLORS`).
const LANE_COLORS: [u32; 12] = [
    0x0056_B4E9,
    0x002B_B589,
    0x00E8_743B,
    0x00CC_79A7,
    0x007F_A7FF,
    0x00E6_9F00,
    0x00B9_A6FF,
    0x006F_D3C1,
    0x00F2_9CB5,
    0x00F6_B48C,
    0x008F_B8FF,
    0x00C9_D86B,
];
const UNLOADED: u32 = 0x7fff_ffff;
const WINDOW_ROWS: u64 = 1000;
const WINDOW_WIDTH: f32 = 1280.0;

/// The geometry of a zoom level.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Geometry {
    /// Column width (one commit per column).
    pub(crate) cw: f32,
    /// Lane height.
    pub(crate) lh: f32,
    /// Star diameter.
    pub(crate) star: f32,
    /// Draw short ids under stars and ref labels.
    pub(crate) text: bool,
}

impl Geometry {
    /// `universe` (the prototype at 100 %: `geometry(1)`), `overview` (`geometry(0.5)`) or
    /// `dense` (a stress level: 8 px columns, every lane on screen, no text).
    pub(crate) fn preset(name: &str) -> Option<Self> {
        match name {
            "universe" => Some(Self {
                cw: 96.0,
                lh: 128.0,
                star: 14.0,
                text: true,
            }),
            "overview" => Some(Self {
                cw: 48.0,
                lh: 102.0,
                star: 10.0,
                text: true,
            }),
            "dense" => Some(Self {
                cw: 8.0,
                lh: 20.0,
                star: 5.0,
                text: false,
            }),
            _ => None,
        }
    }
}

/// The loaded graph, columnar as the core sends it.
pub(crate) struct GraphData {
    pub(crate) total: usize,
    lanes: Vec<u16>,
    colors: Vec<u8>,
    merge: Vec<bool>,
    times: Vec<i64>,
    authors: Vec<u32>,
    author_names: Vec<SharedString>,
    subjects: Vec<SharedString>,
    short_ids: Vec<SharedString>,
    edge_offsets: Vec<u32>,
    /// `from_lane, to_lane, to_row` per edge.
    edges: Vec<(u16, u16, u32)>,
    labels: HashMap<usize, SharedString>,
    pub(crate) max_lane: u16,
}

/// Timings of the load through the core.
#[derive(Debug, Default)]
pub(crate) struct LoadTimes {
    pub(crate) repos_open: Duration,
    pub(crate) first_500: Duration,
    pub(crate) graph_open_all: Duration,
    pub(crate) rows_all: Duration,
}

/// Opens `path` and loads the whole graph through the in-process API.
pub(crate) async fn load(
    client: ApiClient,
    path: PathBuf,
) -> Result<(GraphData, LoadTimes), String> {
    let opts = ApiCallOptions::default();
    let err = |what: &str, e: &gitaverse_api::ErrorDto| format!("{what}: {e:?}");
    let mut times = LoadTimes::default();

    let t = Instant::now();
    let repo = client
        .call::<ReposOpen>(
            ReposOpenParams {
                path: path.to_string_lossy().into_owned(),
                visibility: None,
            },
            &opts,
        )
        .await
        .map_err(|e| err("repos.open", &e))?;
    times.repos_open = t.elapsed();

    // The first screen: 500 commits laid out and fetched (the budget of the ADR-0001 spike).
    let t = Instant::now();
    let first = client
        .call::<GraphOpen>(open_params(&repo.repo_id, 500), &opts)
        .await
        .map_err(|e| err("graph.open 500", &e))?;
    client
        .call::<GraphRows>(
            GraphRowsParams {
                handle: first.id.clone(),
                from: 0,
                to: first.total.min(500),
            },
            &opts,
        )
        .await
        .map_err(|e| err("graph.rows 500", &e))?;
    times.first_500 = t.elapsed();
    let _ = client
        .call::<GraphClose>(GraphCloseParams { handle: first.id }, &opts)
        .await;

    // The whole history.
    let t = Instant::now();
    let handle = client
        .call::<GraphOpen>(open_params(&repo.repo_id, 10_000_000), &opts)
        .await
        .map_err(|e| err("graph.open all", &e))?;
    times.graph_open_all = t.elapsed();
    let t = Instant::now();
    let total = usize::try_from(handle.total).unwrap_or(0);
    let mut data = GraphData {
        total,
        lanes: Vec::with_capacity(total),
        colors: Vec::with_capacity(total),
        merge: Vec::with_capacity(total),
        times: Vec::with_capacity(total),
        authors: Vec::with_capacity(total),
        author_names: Vec::new(),
        subjects: Vec::with_capacity(total),
        short_ids: Vec::with_capacity(total),
        edge_offsets: Vec::with_capacity(total + 1),
        edges: Vec::with_capacity(total * 3),
        labels: HashMap::new(),
        max_lane: 0,
    };
    let mut author_index: HashMap<i64, u32> = HashMap::new();
    data.edge_offsets.push(0);
    let mut from = 0;
    while from < handle.total {
        let to = handle.total.min(from + WINDOW_ROWS);
        let w = client
            .call::<GraphRows>(
                GraphRowsParams {
                    handle: handle.id.clone(),
                    from,
                    to,
                },
                &opts,
            )
            .await
            .map_err(|e| err("graph.rows", &e))?;
        let base = data.lanes.len();
        let window_authors: HashMap<i64, &str> =
            w.authors.iter().map(|a| (a.id, a.name.as_str())).collect();
        for i in 0..usize::try_from(w.count).unwrap_or(0) {
            let lane = u16::try_from(w.lanes.get(i).copied().unwrap_or(0)).unwrap_or(u16::MAX);
            data.max_lane = data.max_lane.max(lane);
            data.lanes.push(lane);
            data.colors
                .push((w.colors.get(i).copied().unwrap_or(0) % 12) as u8);
            data.merge
                .push(w.flags.get(i).copied().unwrap_or(0) & 1 == 1);
            data.times
                .push(w.times.get(i).copied().unwrap_or(0.0) as i64);
            let author = i64::from(w.author_ids.get(i).copied().unwrap_or(-1));
            let next = u32::try_from(author_index.len()).unwrap_or(u32::MAX);
            let id = *author_index.entry(author).or_insert_with(|| {
                let name = window_authors.get(&author).copied().unwrap_or("unknown");
                data.author_names.push(SharedString::from(name.to_owned()));
                next
            });
            data.authors.push(id);
            data.subjects.push(SharedString::from(
                w.subjects.get(i).cloned().unwrap_or_default(),
            ));
            let oid = w.oids.get(i).map_or("", String::as_str);
            data.short_ids
                .push(SharedString::from(oid.get(..7).unwrap_or(oid).to_owned()));
            let a = w.edge_offsets.get(i).copied().unwrap_or(0) as usize;
            let b = w.edge_offsets.get(i + 1).copied().unwrap_or(0) as usize;
            for e in a..b {
                let word = |k: usize| w.edges.get(e * GRAPH_EDGE_WORDS + k).copied().unwrap_or(0);
                data.edges.push((
                    u16::try_from(word(0)).unwrap_or(0),
                    u16::try_from(word(1)).unwrap_or(0),
                    word(2) & 0x7fff_ffff,
                ));
            }
            data.edge_offsets
                .push(u32::try_from(data.edges.len()).unwrap_or(u32::MAX));
        }
        for l in &w.labels {
            let names: Vec<&str> = l.labels.iter().map(|x| x.name.as_str()).collect();
            data.labels.insert(
                base + usize::try_from(l.row).unwrap_or(0),
                SharedString::from(names.join(", ")),
            );
        }
        from = to;
    }
    times.rows_all = t.elapsed();
    let _ = client
        .call::<GraphClose>(GraphCloseParams { handle: handle.id }, &opts)
        .await;
    data.edges.shrink_to_fit();
    Ok((data, times))
}

fn open_params(repo_id: &str, limit: u32) -> GraphOpenParams {
    GraphOpenParams {
        repo_id: repo_id.to_owned(),
        initial_limit: Some(limit),
        filters: None,
        order: None,
        layout: None,
    }
}

impl GraphData {
    fn x(&self, row: usize, g: &Geometry, pan_x: f32) -> f32 {
        let col = self.total.saturating_sub(row + 1);
        48.0 + col as f32 * g.cw - pan_x
    }

    /// Rows whose star is in `[left, right]`, newest first.
    fn visible_rows(&self, g: &Geometry, pan_x: f32, width: f32) -> std::ops::Range<usize> {
        let first_col = ((pan_x - 48.0) / g.cw - 1.0).floor().max(0.0) as usize;
        let last_col = (((pan_x + width - 48.0) / g.cw) + 1.0).ceil().max(0.0) as usize;
        let last_col = last_col.min(self.total.saturating_sub(1));
        let hi = self.total.saturating_sub(first_col);
        let lo = self.total.saturating_sub(last_col + 1);
        lo..hi
    }

    /// The width of the whole Universe at `g`.
    pub(crate) fn width(&self, g: &Geometry) -> f32 {
        96.0 + self.total as f32 * g.cw
    }

    fn accessible_name(&self, row: usize) -> String {
        let subject = self.subjects.get(row).map_or("", SharedString::as_ref);
        let author = self
            .authors
            .get(row)
            .and_then(|&a| self.author_names.get(a as usize))
            .map_or("", SharedString::as_ref);
        let days = (self.times.get(row).copied().unwrap_or(0) / 86_400) - 18_000;
        let refs = self
            .labels
            .get(&row)
            .map(|l| format!(", refs {l}"))
            .unwrap_or_default();
        let lane = self.lanes.get(row).copied().unwrap_or(0);
        let merge = if self.merge.get(row).copied().unwrap_or(false) {
            ", merge"
        } else {
            ""
        };
        format!("{subject}, {author}, day {days}{refs}, lane {lane}{merge}")
    }
}

fn lane_color(i: u8) -> Hsla {
    rgb(LANE_COLORS
        .get(usize::from(i))
        .copied()
        .unwrap_or(0x0056_B4E9))
    .into()
}

/// The Universe as one custom element: paints the visible stars and lanes and exposes one
/// accessible row per visible commit (synthetic children), with the `TreeGrid` role.
pub(crate) struct Universe {
    pub(crate) data: Arc<GraphData>,
    pub(crate) geometry: Geometry,
    pub(crate) pan: Point<f32>,
}

impl IntoElement for Universe {
    type Element = Self;
    fn into_element(self) -> Self {
        self
    }
}

pub(crate) struct UniversePrepaint {
    rows: std::ops::Range<usize>,
    bounds: Bounds<Pixels>,
}

impl Element for Universe {
    type RequestLayoutState = ();
    type PrepaintState = UniversePrepaint;

    fn id(&self) -> Option<ElementId> {
        Some("universe".into())
    }

    fn source_location(&self) -> Option<&'static core::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, ()) {
        let mut style = Style::default();
        style.size.width = gpui::relative(1.).into();
        style.size.height = gpui::relative(1.).into();
        (window.request_layout(style, [], cx), ())
    }

    fn prepaint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _request_layout: &mut (),
        _window: &mut Window,
        _cx: &mut App,
    ) -> UniversePrepaint {
        let rows = self
            .data
            .visible_rows(&self.geometry, self.pan.x, f32::from(bounds.size.width));
        UniversePrepaint { rows, bounds }
    }

    fn a11y_role(&self) -> Option<Role> {
        Some(Role::TreeGrid)
    }

    fn write_a11y_info(&self, node: &mut gpui::accesskit::Node) {
        node.set_label(format!("Commit graph, {} commits", self.data.total));
        node.set_row_count(self.data.total);
    }

    fn a11y_synthetic_children(
        &mut self,
        prepaint: &mut UniversePrepaint,
        builder: &mut gpui::A11ySubtreeBuilder<'_>,
    ) {
        let g = self.geometry;
        let origin = prepaint.bounds.origin;
        for row in prepaint.rows.clone() {
            let mut node = gpui::accesskit::Node::new(Role::Row);
            node.set_label(self.data.accessible_name(row));
            node.set_row_index(row);
            let x = f64::from(f32::from(origin.x) + self.data.x(row, &g, self.pan.x) - g.cw / 2.0);
            node.set_bounds(gpui::accesskit::Rect {
                x0: x,
                y0: f64::from(f32::from(origin.y)),
                x1: x + f64::from(g.cw),
                y1: f64::from(f32::from(origin.y + prepaint.bounds.size.height)),
            });
            let id = builder.synthetic_node_id(row);
            builder.push_child(id, node);
        }
    }

    fn paint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _request_layout: &mut (),
        prepaint: &mut UniversePrepaint,
        window: &mut Window,
        cx: &mut App,
    ) {
        let g = self.geometry;
        let d = &self.data;
        let ox = f32::from(bounds.origin.x);
        let oy = f32::from(bounds.origin.y) + 40.0 - self.pan.y;
        let top = f32::from(bounds.origin.y);
        let bottom = top + f32::from(bounds.size.height);
        let lane_y = |lane: u16| oy + f32::from(lane) * g.lh + g.lh / 2.0;
        let tokens = *theme(cx);
        window.with_content_mask(Some(gpui::ContentMask { bounds }), |window| {
            // Lanes: one segment per edge of every visible band (row r to row r + 1).
            for row in prepaint.rows.clone() {
                let x0 = ox + d.x(row, &g, self.pan.x);
                let x1 = x0 - g.cw;
                let a = d.edge_offsets.get(row).copied().unwrap_or(0) as usize;
                let b = d.edge_offsets.get(row + 1).copied().unwrap_or(0) as usize;
                for &(from, to, to_row) in d.edges.get(a..b).unwrap_or(&[]) {
                    let (y0, y1) = (lane_y(from), lane_y(to));
                    if (y0 < top && y1 < top) || (y0 > bottom && y1 > bottom) {
                        continue;
                    }
                    let color_ix = if to_row == UNLOADED {
                        d.colors.get(row)
                    } else {
                        d.colors.get(to_row as usize)
                    };
                    let mut color = lane_color(color_ix.copied().unwrap_or(0));
                    color.a = 0.55;
                    if from == to {
                        window.paint_quad(fill(
                            Bounds::new(point(px(x1), px(y0 - 1.0)), size(px(g.cw), px(2.0))),
                            color,
                        ));
                    } else {
                        let mut path = PathBuilder::stroke(px(2.0));
                        path.move_to(point(px(x0), px(y0)));
                        let mid = f32::midpoint(x0, x1);
                        path.cubic_bezier_to(
                            point(px(x1), px(y1)),
                            point(px(mid), px(y0)),
                            point(px(mid), px(y1)),
                        );
                        if let Ok(p) = path.build() {
                            window.paint_path(p, color);
                        }
                    }
                }
            }
            // Stars: a glow and a core per commit, smaller for merges.
            let mono = font(fonts::MONO);
            for row in prepaint.rows.clone() {
                let x = ox + d.x(row, &g, self.pan.x);
                let y = lane_y(d.lanes.get(row).copied().unwrap_or(0));
                if y < top - g.lh || y > bottom + g.lh {
                    continue;
                }
                let merge = d.merge.get(row).copied().unwrap_or(false);
                let r = if merge { g.star * 0.35 } else { g.star / 2.0 };
                let color = lane_color(d.colors.get(row).copied().unwrap_or(0));
                let mut glow = color;
                glow.a = 0.18;
                let gr = r * 2.2;
                window.paint_quad(
                    fill(
                        Bounds::new(
                            point(px(x - gr), px(y - gr)),
                            size(px(gr * 2.0), px(gr * 2.0)),
                        ),
                        glow,
                    )
                    .corner_radii(px(gr)),
                );
                window.paint_quad(
                    fill(
                        Bounds::new(point(px(x - r), px(y - r)), size(px(r * 2.0), px(r * 2.0))),
                        color,
                    )
                    .corner_radii(px(r)),
                );
                if g.text {
                    let id = d.short_ids.get(row).cloned().unwrap_or_default();
                    let line = window.text_system().shape_line(
                        id.clone(),
                        px(11.0),
                        &[TextRun {
                            len: id.len(),
                            font: mono.clone(),
                            color: tokens.muted.into(),
                            background_color: None,
                            underline: None,
                            strikethrough: None,
                        }],
                        None,
                    );
                    let w = f32::from(line.width);
                    let _ = line.paint(
                        point(px(x - w / 2.0), px(y + gr + 2.0)),
                        px(14.0),
                        gpui::TextAlign::Left,
                        None,
                        window,
                        cx,
                    );
                    if let Some(label) = d.labels.get(&row) {
                        let line = window.text_system().shape_line(
                            label.clone(),
                            px(12.0),
                            &[TextRun {
                                len: label.len(),
                                font: font(fonts::SANS),
                                color: tokens.text.into(),
                                background_color: None,
                                underline: None,
                                strikethrough: None,
                            }],
                            None,
                        );
                        let w = f32::from(line.width);
                        window.paint_quad(
                            fill(
                                Bounds::new(
                                    point(px(x - w / 2.0 - 6.0), px(y - gr - 22.0)),
                                    size(px(w + 12.0), px(18.0)),
                                ),
                                tokens.raised,
                            )
                            .corner_radii(px(9.0)),
                        );
                        let _ = line.paint(
                            point(px(x - w / 2.0), px(y - gr - 21.0)),
                            px(16.0),
                            gpui::TextAlign::Left,
                            None,
                            window,
                            cx,
                        );
                    }
                }
            }
        });
    }
}

/// The window of the graph benchmark: a toolbar, the Universe and a status line.
pub(crate) struct GraphView {
    pub(crate) data: Option<Arc<GraphData>>,
    pub(crate) geometry: Geometry,
    pub(crate) pan: Point<f32>,
    pub(crate) status: SharedString,
    pub(crate) probe: Rc<Probe>,
    /// The selected commit (keyboard: left and right arrows, Home, End).
    pub(crate) selected: Option<usize>,
    pub(crate) focus: FocusHandle,
}

impl GraphView {
    /// Selects `row` and pans so its star is in the middle of the viewport.
    pub(crate) fn select(&mut self, row: usize) {
        let Some(d) = &self.data else { return };
        let row = row.min(d.total.saturating_sub(1));
        self.selected = Some(row);
        let x = d.x(row, &self.geometry, 0.0);
        self.pan.x = (x - WINDOW_WIDTH / 2.0).max(0.0);
        let lane = f32::from(d.lanes.get(row).copied().unwrap_or(0));
        let y = 40.0 + lane * self.geometry.lh;
        if y < self.pan.y || y + self.geometry.lh > self.pan.y + 600.0 {
            self.pan.y = (y - 200.0).max(0.0);
        }
    }

    fn on_key(&mut self, e: &KeyDownEvent, cx: &mut Context<'_, Self>) {
        let Some(d) = &self.data else { return };
        let row = self.selected.unwrap_or(0);
        let next = match e.keystroke.key.as_str() {
            // Time runs left to right, rows newest first: left is older.
            "left" => row + 1,
            "right" => row.saturating_sub(1),
            "home" => d.total.saturating_sub(1),
            "end" => 0,
            _ => return,
        };
        self.select(next);
        cx.notify();
    }

    /// Pans by a wheel delta, clamped to the history.
    fn pan_by(&mut self, dx: f32, dy: f32) {
        let width = self.data.as_ref().map_or(0.0, |d| d.width(&self.geometry));
        self.pan.x = (self.pan.x - dx).clamp(0.0, width.max(0.0));
        let height = self
            .data
            .as_ref()
            .map_or(0.0, |d| f32::from(d.max_lane + 1) * self.geometry.lh);
        self.pan.y = (self.pan.y - dy).clamp(0.0, height.max(0.0));
    }

    /// Jumps to `x` (a scrollbar drag across the history).
    pub(crate) fn jump_to(&mut self, x: f32) {
        self.pan.x = x;
    }
}

impl Render for GraphView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<'_, Self>) -> impl IntoElement {
        self.probe.begin();
        let tokens = *theme(cx);
        let toolbar = div()
            .id("toolbar")
            .role(Role::Toolbar)
            .aria_label("Graph tools")
            .flex()
            .gap(px(8.0))
            .p(px(8.0))
            .children(["Fetch", "Pull", "Push", "Branch", "Stash"].map(|name| {
                div()
                    .id(SharedString::from(format!("tool-{name}")))
                    .role(Role::Button)
                    .aria_label(name)
                    .px(px(10.0))
                    .py(px(4.0))
                    .rounded(px(6.0))
                    .bg(tokens.surface)
                    .text_color(tokens.text)
                    .child(name)
            }))
            .child(gpui_component::button::Button::new("kit-button").label("Kit button"));
        let body = div()
            .id("universe-wrap")
            .role(Role::Group)
            .aria_label("Commit graph viewport")
            .track_focus(&self.focus)
            .on_key_down(cx.listener(|this, e: &KeyDownEvent, _, cx| this.on_key(e, cx)))
            .relative()
            .flex_1()
            .overflow_hidden()
            .on_scroll_wheel(cx.listener(|this, e: &ScrollWheelEvent, _, cx| {
                let d = e.delta.pixel_delta(px(20.0));
                this.pan_by(f32::from(d.x), f32::from(d.y));
                cx.notify();
            }));
        let body = match &self.data {
            Some(data) => {
                let g = self.geometry;
                // The selected commit is a real element over its star: a focus ring for the
                // eye and, for assistive technology, the active descendant of the focused
                // viewport (GPUI's public API cannot point focus at a synthetic node).
                let selected = self.selected.map(|row| {
                    let x = data.x(row, &g, self.pan.x) - g.cw / 2.0;
                    let lane = f32::from(data.lanes.get(row).copied().unwrap_or(0));
                    let y = 40.0 + lane * g.lh - self.pan.y;
                    div()
                        .id(("selected-commit", row))
                        .role(Role::Row)
                        .aria_label(data.accessible_name(row))
                        .aria_selected(true)
                        .aria_active_descendant()
                        .absolute()
                        .left(px(x))
                        .top(px(y))
                        .w(px(g.cw))
                        .h(px(g.lh))
                        .border_2()
                        .border_color(tokens.focus)
                        .rounded(px(8.0))
                });
                body.child(Universe {
                    data: Arc::clone(data),
                    geometry: g,
                    pan: self.pan,
                })
                .children(selected)
            }
            None => body.child(
                div()
                    .size_full()
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_color(tokens.muted)
                    .child(self.status.clone()),
            ),
        };
        let probe = Rc::clone(&self.probe);
        div()
            .id("graph-window")
            .role(Role::Application)
            .aria_label("Gitaverse GPUI spike")
            .size_full()
            .flex()
            .flex_col()
            .bg(tokens.bg)
            .text_color(tokens.text)
            .font_family(fonts::SANS)
            .child(toolbar)
            .child(body)
            .child(
                div()
                    .id("status")
                    .role(Role::Status)
                    .aria_label(self.status.clone())
                    .p(px(6.0))
                    .text_color(tokens.muted)
                    .child(self.status.clone()),
            )
            // The frame probe: painted last, it records when the paint pass ended.
            .child(
                canvas(|_, _, _| {}, move |_, (), _, _| probe.end())
                    .size(px(0.0)),
            )
    }
}

/// Formats the load timings.
pub(crate) fn load_line(t: &LoadTimes, data: &GraphData) -> String {
    format!(
        "load commits={} lanes={} edges={} repos_open_ms={:.1} first_500_ms={:.1} graph_open_all_ms={:.1} rows_all_ms={:.1} total_ms={:.1}",
        data.total,
        u32::from(data.max_lane) + 1,
        data.edges.len(),
        ms(t.repos_open),
        ms(t.first_500),
        ms(t.graph_open_all),
        ms(t.rows_all),
        ms(t.graph_open_all + t.rows_all)
    )
}
