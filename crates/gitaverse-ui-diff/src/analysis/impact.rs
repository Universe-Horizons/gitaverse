//! Board B, "Impact": the changed files in columns by layer with their changed symbols, the
//! links between them drawn on a canvas (solid when parsed, thin and dashed with an `≈` marker
//! when approximate), dashed "candidate" nodes for unchanged code a text match found, the chains
//! of effect beside it, and the same content as a virtualised list ("Impact list"), because
//! canvas lines are invisible to assistive technology.
//!
//! The layout is computed once per result and layer map, and the edge paths once per layout
//! and highlighted chain; hovering a node changes only its own outline. The map is one tab stop:
//! Up and Down move within a column, Left and Right across columns, Enter reveals the node (a
//! candidate opens its popover). The active node is the active descendant screen readers
//! follow, and only drawn nodes can be active.

use std::rc::Rc;
use std::sync::Arc;

use gitaverse_ui_model::analysis::{
    Analysis, Entry, ImpactLayout, ImpactLimits, ImpactNode, Move, chain_nodes, impact_layout,
    impact_move,
};
use gitaverse_ui_model::{AppState, AppStore, LayerMap};
use gitaverse_ui_theme::metrics::{font, radius, space};
use gitaverse_ui_theme::widgets::{
    Button, FocusRing as _, card, focus_ring_shadows, heading, labelled,
};
use gitaverse_ui_theme::{IconName, StoreHandle, Theme, fonts, theme};
use gpui::{
    AnyElement, App, Bounds, Context, Entity, FocusHandle, Hsla, InteractiveElement, IntoElement,
    KeyDownEvent, ParentElement, PathBuilder, Pixels, Point, Render, Role, SharedString,
    StatefulInteractiveElement, Styled, Toggled, Window, canvas, div, point,
    prelude::FluentBuilder as _, px, size,
};
use gpui_component::{VirtualListScrollHandle, v_virtual_list};

/// The note shown while edges are approximate (the legend).
pub const EDGE_PATHS_NOTE: &str = "Solid: parsed link. Dashed with ≈: approximate. Dashed node: unchanged code found by a text match.";

/// A column's width.
const COL_W: f32 = 200.0;
/// A node's width.
const NODE_W: f32 = 172.0;
/// A node's height.
const NODE_H: f32 = 46.0;
/// The gap between rows.
const ROW_GAP: f32 = 12.0;
/// The column header's height.
const HEAD_H: f32 = 28.0;
/// The map's padding.
const PAD: f32 = 12.0;
/// The side column's width.
const SIDE_W: Pixels = px(300.0);
/// An impact list row's height.
const LIST_ROW: Pixels = px(28.0);
/// The impact list's height (the side column scrolls around it).
const LIST_HEIGHT: Pixels = px(224.0);

/// One edge, in map coordinates (from the map's top left).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct EdgePath {
    /// Start, two controls, end.
    pub points: [(f32, f32); 4],
    /// Drawn dashed and thin.
    pub approximate: bool,
    /// On the highlighted chain.
    pub highlighted: bool,
}

fn node_origin(n: &ImpactNode) -> (f32, f32) {
    #[expect(
        clippy::cast_precision_loss,
        reason = "at most 80 nodes in a few columns"
    )]
    let (col, row) = (n.col as f32, n.row as f32);
    (PAD + col * COL_W, HEAD_H + row * (NODE_H + ROW_GAP))
}

/// The edge paths of `layout`, highlighting the edges whose two ends are both on `chain`.
pub fn edge_paths(
    layout: &ImpactLayout,
    chain: Option<&std::collections::BTreeSet<Arc<str>>>,
) -> Vec<EdgePath> {
    layout
        .edges
        .iter()
        .filter_map(|e| {
            let (f, t) = (layout.nodes.get(e.from)?, layout.nodes.get(e.to)?);
            let (fx, fy) = node_origin(f);
            let (tx, ty) = node_origin(t);
            let (fy, ty) = (fy + NODE_H / 2.0, ty + NODE_H / 2.0);
            let points = match t.col.cmp(&f.col) {
                std::cmp::Ordering::Greater => {
                    let (x0, x3) = (fx + NODE_W, tx);
                    let mid = (x3 - x0) / 2.0;
                    [(x0, fy), (x0 + mid, fy), (x3 - mid, ty), (x3, ty)]
                }
                std::cmp::Ordering::Less => {
                    let (x0, x3) = (fx, tx + NODE_W);
                    let mid = (x0 - x3) / 2.0;
                    [(x0, fy), (x0 - mid, fy), (x3 + mid, ty), (x3, ty)]
                }
                std::cmp::Ordering::Equal => {
                    let x = fx + NODE_W;
                    [(x, fy), (x + 36.0, fy), (x + 36.0, ty), (x, ty)]
                }
            };
            let highlighted = chain.is_some_and(|c| c.contains(&f.id) && c.contains(&t.id));
            Some(EdgePath {
                points,
                approximate: e.approximate,
                highlighted,
            })
        })
        .collect()
}

/// The size of the drawn map.
fn map_size(layout: &ImpactLayout) -> (f32, f32) {
    let rows = layout
        .columns
        .iter()
        .map(|c| c.nodes.len())
        .max()
        .unwrap_or(0);
    #[expect(clippy::cast_precision_loss, reason = "a few columns and rows")]
    let (cols, rows) = (layout.columns.len() as f32, rows as f32);
    (
        PAD * 2.0 + cols * COL_W,
        HEAD_H + rows * (NODE_H + ROW_GAP) + PAD,
    )
}

type Memo = (Arc<Analysis>, Arc<LayerMap>, Rc<ImpactLayout>);
type PathMemo = (Rc<ImpactLayout>, Option<usize>, Rc<Vec<EdgePath>>);

/// Board B over the store.
pub struct ImpactBoard {
    store: Entity<StoreHandle>,
    focus: FocusHandle,
    memo: Option<Memo>,
    paths: Option<PathMemo>,
    /// The keyboard's node (an index of the drawn nodes).
    active: Option<usize>,
    list_scroll: VirtualListScrollHandle,
    layouts_built: usize,
    edge_paths_built: usize,
}

impl ImpactBoard {
    /// The board over `store`.
    pub fn new(store: Entity<StoreHandle>, cx: &mut Context<'_, Self>) -> Self {
        cx.observe(&store, |_, _, cx| cx.notify()).detach();
        Self {
            store,
            focus: cx.focus_handle().tab_stop(true),
            memo: None,
            paths: None,
            active: None,
            list_scroll: VirtualListScrollHandle::new(),
            layouts_built: 0,
            edge_paths_built: 0,
        }
    }

    /// How many layouts were computed (tests: a hover storm computes none).
    pub fn layouts_built(&self) -> usize {
        self.layouts_built
    }

    /// How many times the edge paths were built.
    pub fn edge_paths_built(&self) -> usize {
        self.edge_paths_built
    }

    /// The drawn layout of the last render.
    pub fn layout(&self) -> Option<Rc<ImpactLayout>> {
        self.memo.as_ref().map(|m| Rc::clone(&m.2))
    }

    /// Moves the keyboard focus to the map.
    pub fn focus_map(&self, window: &mut Window, cx: &mut App) {
        window.focus(&self.focus, cx);
    }

    /// The keyboard's node.
    pub fn active(&self) -> Option<usize> {
        self.active
    }

    fn app_store(&self, cx: &App) -> Arc<AppStore> {
        Arc::clone(self.store.read(cx).store())
    }

    fn layout_of(&mut self, a: &Arc<Analysis>, map: &Arc<LayerMap>) -> Rc<ImpactLayout> {
        if let Some((pa, pm, l)) = &self.memo
            && Arc::ptr_eq(pa, a)
            && Arc::ptr_eq(pm, map)
        {
            return Rc::clone(l);
        }
        let l = Rc::new(impact_layout(a, map, ImpactLimits::default()));
        self.memo = Some((Arc::clone(a), Arc::clone(map), Rc::clone(&l)));
        self.layouts_built += 1;
        self.active = self.active.filter(|&i| i < l.nodes.len());
        l
    }

    fn paths_of(
        &mut self,
        a: &Analysis,
        layout: &Rc<ImpactLayout>,
        chain: Option<usize>,
    ) -> Rc<Vec<EdgePath>> {
        if let Some((pl, pc, p)) = &self.paths
            && Rc::ptr_eq(pl, layout)
            && *pc == chain
        {
            return Rc::clone(p);
        }
        let on = chain
            .and_then(|i| a.impact.chains.get(i))
            .map(|c| chain_nodes(a, c));
        let p = Rc::new(edge_paths(layout, on.as_ref()));
        self.paths = Some((Rc::clone(layout), chain, Rc::clone(&p)));
        self.edge_paths_built += 1;
        p
    }

    fn on_key(&mut self, e: &KeyDownEvent, _window: &mut Window, cx: &mut Context<'_, Self>) {
        if e.keystroke.modifiers.modified() {
            return;
        }
        let Some(layout) = self.layout() else {
            return;
        };
        if layout.nodes.is_empty() {
            return;
        }
        let dir = match e.keystroke.key.as_str() {
            "up" => Some(Move::Up),
            "down" => Some(Move::Down),
            "left" => Some(Move::Left),
            "right" => Some(Move::Right),
            "enter" | "space" => None,
            _ => return,
        };
        cx.stop_propagation();
        match (dir, self.active) {
            (Some(d), Some(from)) => {
                if let Some(to) = impact_move(&layout, from, d) {
                    self.active = Some(to);
                }
            }
            (Some(_), None) => {
                self.active = layout
                    .columns
                    .first()
                    .and_then(|c| c.nodes.first())
                    .copied();
            }
            (None, Some(i)) => {
                if let Some(n) = layout.nodes.get(i) {
                    self.app_store(cx).reveal_claim(&n.id);
                }
            }
            (None, None) => {}
        }
        cx.notify();
    }

    #[expect(
        clippy::many_single_char_names,
        reason = "the views' names: s state, t theme, a analysis, n node"
    )]
    fn node(
        &self,
        i: usize,
        n: &ImpactNode,
        on_chain: bool,
        store: &Arc<AppStore>,
        focused: bool,
        t: &Theme,
    ) -> AnyElement {
        let (x, y) = node_origin(n);
        let active = self.active == Some(i);
        let candidate = n.candidate.is_some();
        let store = Arc::clone(store);
        let id = Arc::clone(&n.id);
        let debug = format!("impact-node-{}", n.id);
        div()
            .id(SharedString::from(format!("impact-node-{}", n.id)))
            .debug_selector(move || debug)
            .role(Role::Button)
            .aria_label(n.name())
            .when(
                active && focused,
                StatefulInteractiveElement::aria_active_descendant,
            )
            .absolute()
            .left(px(x))
            .top(px(y))
            .w(px(NODE_W))
            .h(px(NODE_H))
            .flex()
            .flex_col()
            .justify_center()
            .gap(space::PX2)
            .px(space::PX8)
            .rounded(radius::FIELD)
            .border_1()
            .when(candidate, Styled::border_dashed)
            .border_color(if on_chain { t.accent } else { t.line2 })
            .bg(if candidate { t.code } else { t.surface })
            .cursor_pointer()
            .hover(|s| s.border_color(t.accent))
            .when(active && focused, |d| d.shadow(focus_ring_shadows(t)))
            .on_click(move |_, _, _| store.reveal_claim(&id))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(space::PX4)
                    .text_size(font::SMALL)
                    .font_weight(font::MEDIUM)
                    .child(div().min_w_0().truncate().child(n.label.to_string()))
                    .when(candidate, |d| {
                        d.child(
                            div()
                                .flex_none()
                                .text_size(font::CAPTION)
                                .text_color(t.warn)
                                .child("candidate"),
                        )
                    })
                    .when(n.approximate && !candidate, |d| {
                        d.child(
                            div()
                                .flex_none()
                                .text_size(font::CAPTION)
                                .text_color(t.warn)
                                .child("≈"),
                        )
                    }),
            )
            .child(
                div()
                    .min_w_0()
                    .truncate()
                    .font_family(fonts::MONO)
                    .text_size(font::CAPTION)
                    .text_color(t.muted)
                    .child(match &n.candidate {
                        Some(c) => c.label.to_string(),
                        None => n.symbols.join(", "),
                    }),
            )
            .into_any_element()
    }

    fn render_list(
        &mut self,
        range: std::ops::Range<usize>,
        _window: &mut Window,
        cx: &mut Context<'_, Self>,
    ) -> Vec<AnyElement> {
        let t = *theme(cx);
        let store = self.app_store(cx);
        let Some(layout) = self.layout() else {
            return Vec::new();
        };
        let total = layout.nodes.len() + layout.hidden.len();
        range
            .filter_map(|ix| {
                let (n, hidden) = match layout.nodes.get(ix) {
                    Some(n) => (n, false),
                    None => (layout.hidden.get(ix - layout.nodes.len())?, true),
                };
                let name = if hidden {
                    format!("{} (not drawn)", n.name())
                } else {
                    n.name()
                };
                let store = Arc::clone(&store);
                let id = Arc::clone(&n.id);
                Some(
                    div()
                        .id(SharedString::from(format!("impact-item-{}", n.id)))
                        .role(Role::ListItem)
                        .aria_label(name.clone())
                        .aria_position_in_set(ix)
                        .aria_size_of_set(total)
                        .h(LIST_ROW)
                        .flex()
                        .items_center()
                        .px(space::PX10)
                        .text_size(font::SMALL)
                        .cursor_pointer()
                        .hover(|s| s.bg(t.surface))
                        .on_click(move |_, _, _| store.reveal_claim(&id))
                        .child(div().min_w_0().truncate().child(name))
                        .into_any_element(),
                )
            })
            .collect()
    }
}

fn chains(a: &Analysis, s: &AppState, store: &Arc<AppStore>, t: &Theme) -> impl IntoElement {
    let highlighted = s.analysis.chain;
    div()
        .flex()
        .flex_col()
        .gap(space::PX6)
        .p(space::PX10)
        .child(
            heading("chains-head", "Chains of effect", 3)
                .text_size(font::UI)
                .font_weight(font::SEMIBOLD)
                .child("Chains of effect"),
        )
        .when(a.impact.chains.is_empty(), |d| {
            d.child(
                labelled("chains-empty", "No chains of effect were found.")
                    .text_size(font::SMALL)
                    .text_color(t.muted)
                    .child("No chains of effect were found."),
            )
        })
        .children(a.impact.chains.iter().enumerate().map(|(ci, c)| {
            let on = highlighted == Some(ci);
            let pick = Arc::clone(store);
            div()
                .flex()
                .flex_col()
                .gap(space::PX2)
                .child(
                    div()
                        .id(SharedString::from(format!("chain-{ci}")))
                        .role(Role::Button)
                        .aria_label(format!("Chain {}: {}", ci + 1, c.title))
                        .aria_toggled(if on { Toggled::True } else { Toggled::False })
                        .tab_index(0)
                        .focus_ring(t)
                        .cursor_pointer()
                        .px(space::PX6)
                        .py(space::PX2)
                        .rounded(radius::ROW)
                        .text_size(font::SMALL)
                        .font_weight(font::MEDIUM)
                        .when(on, |d| d.bg(t.accent_soft))
                        .on_click(move |_, _, _| {
                            pick.highlight_chain(if on { None } else { Some(ci) });
                        })
                        .child(format!("{}. {}", ci + 1, c.title)),
                )
                .children(c.steps.iter().enumerate().map(|(si, step)| {
                    let store = Arc::clone(store);
                    let first = step.evidence.first().cloned();
                    div()
                        .id(SharedString::from(format!("chain-{ci}-step-{si}")))
                        .role(Role::Button)
                        .aria_label(format!("Step {}: {}", si + 1, step.text))
                        .tab_index(0)
                        .focus_ring(t)
                        .cursor_pointer()
                        .ml(space::PX12)
                        .px(space::PX6)
                        .py(space::PX2)
                        .rounded(radius::ROW)
                        .text_size(font::SMALL)
                        .text_color(t.muted)
                        .hover(|s| s.bg(t.surface))
                        .on_click(move |_, _, _| {
                            if let Some(id) = &first {
                                store.reveal_claim(id);
                            }
                        })
                        .child(format!("{}. {}", si + 1, step.text))
                }))
        }))
}

/// The candidate popover: unchanged code, its line, what matched, and "candidate: text match".
fn candidate_popover(
    a: &Analysis,
    id: &str,
    store: &Arc<AppStore>,
    t: &Theme,
) -> Option<impl IntoElement> {
    let Some(Entry::Dependent {
        path,
        line,
        label,
        strength,
        ..
    }) = a.catalogue.get(id)
    else {
        return None;
    };
    let why = a
        .impact
        .dependents
        .iter()
        .find(|d| &*d.id == id)
        .map(|d| d.why.to_string());
    let at = format!("{path}:{line}");
    let copy = {
        let store = Arc::clone(store);
        let at = at.clone();
        Button::new("candidate-copy", "Copy path:line")
            .small()
            .icon(IconName::ContentCopy)
            .on_click(move |_, _, _| store.copy_text(&at, "path:line"))
    };
    let close = {
        let store = Arc::clone(store);
        Button::new("candidate-close", "Close")
            .small()
            .on_click(move |_, _, _| store.close_candidate())
    };
    Some(
        card(t)
            .id("candidate-popover")
            .debug_selector(|| "candidate-popover".to_owned())
            .role(Role::Dialog)
            .aria_label(format!("Candidate {at}"))
            .m(space::PX10)
            .child(
                labelled("candidate-at", at.clone())
                    .font_family(fonts::MONO)
                    .text_size(font::SMALL)
                    .child(at),
            )
            .child(
                labelled("candidate-label", label.to_string())
                    .text_size(font::UI)
                    .child(label.to_string()),
            )
            .child(
                labelled(
                    "candidate-kind",
                    format!("candidate: text match ({strength})"),
                )
                .text_size(font::SMALL)
                .text_color(t.warn)
                .child(format!("candidate: text match ({strength})")),
            )
            .children(why.map(|w| {
                labelled("candidate-why", w.clone())
                    .text_size(font::SMALL)
                    .child(w)
            }))
            .child(div().flex().gap(space::PX6).child(copy).child(close)),
    )
}

impl Render for ImpactBoard {
    #[expect(
        clippy::many_single_char_names,
        reason = "the views' names: s state, t theme, a analysis, n node"
    )]
    fn render(&mut self, window: &mut Window, cx: &mut Context<'_, Self>) -> impl IntoElement {
        let s = self.store.read(cx).state();
        let t = *theme(cx);
        let store = self.app_store(cx);
        let Some(a) = s.analysis.shown().cloned() else {
            return div().into_any_element();
        };
        let layout = self.layout_of(&a, &s.layer_map);
        let paths = self.paths_of(&a, &layout, s.analysis.chain);
        let on_chain = s
            .analysis
            .chain
            .and_then(|i| a.impact.chains.get(i))
            .map(|c| chain_nodes(&a, c))
            .unwrap_or_default();
        let focused = self.focus.is_focused(window);
        let (w, h) = map_size(&layout);
        let (line, accent, warn) = (t.line2, t.accent, t.warn);
        let edges = canvas(
            |_, _, _| {},
            move |bounds: Bounds<Pixels>, (), window, _| {
                for e in paths.iter() {
                    let at = |(x, y): (f32, f32)| -> Point<Pixels> {
                        point(bounds.origin.x + px(x), bounds.origin.y + px(y))
                    };
                    let width = if e.approximate { px(1.0) } else { px(1.6) };
                    let mut b = PathBuilder::stroke(width);
                    if e.approximate {
                        b = b.dash_array(&[px(4.0), px(3.0)]);
                    }
                    b.move_to(at(e.points[0]));
                    b.cubic_bezier_to(at(e.points[3]), at(e.points[1]), at(e.points[2]));
                    let color: Hsla = if e.highlighted {
                        accent.into()
                    } else if e.approximate {
                        warn.into()
                    } else {
                        line.into()
                    };
                    if let Ok(path) = b.build() {
                        window.paint_path(path, color);
                    }
                }
            },
        )
        .absolute()
        .top_0()
        .left_0()
        .size_full();
        let markers = self
            .paths
            .as_ref()
            .map(|p| Rc::clone(&p.2))
            .into_iter()
            .flat_map(|p| p.iter().copied().collect::<Vec<_>>())
            .filter(|e| e.approximate)
            .map(|e| {
                let mx = f32::midpoint(e.points[0].0, e.points[3].0);
                let my = f32::midpoint(e.points[0].1, e.points[3].1);
                div()
                    .absolute()
                    .left(px(mx - 5.0))
                    .top(px(my - 8.0))
                    .text_size(font::CAPTION)
                    .text_color(t.warn)
                    .child("≈")
            });
        let headers = layout.columns.iter().enumerate().map(|(ci, c)| {
            #[expect(clippy::cast_precision_loss, reason = "a few columns")]
            let x = PAD + ci as f32 * COL_W;
            labelled(
                SharedString::from(format!("impact-col-{ci}")),
                format!("Layer {}", c.layer),
            )
            .absolute()
            .left(px(x))
            .top(px(4.0))
            .text_size(font::CAPTION)
            .font_weight(font::SEMIBOLD)
            .text_color(t.muted)
            .child(c.layer.to_string())
        });
        let nodes: Vec<AnyElement> = layout
            .nodes
            .iter()
            .enumerate()
            .map(|(i, n)| self.node(i, n, on_chain.contains(&n.id), &store, focused, &t))
            .collect();
        let map = div()
            .id("impact-map")
            .debug_selector(|| "impact-map".to_owned())
            .role(Role::Group)
            .aria_label(format!(
                "Impact map: {} files, {} links",
                layout.nodes.len(),
                layout.edges.len()
            ))
            .track_focus(&self.focus)
            .focus_ring(&t)
            .on_key_down(cx.listener(Self::on_key))
            .relative()
            .w(px(w))
            .h(px(h))
            .child(edges)
            .children(markers)
            .children(headers)
            .children(nodes);
        let total = layout.nodes.len() + layout.hidden.len();
        let sizes = Rc::new(vec![size(SIDE_W, LIST_ROW); total]);
        let list = div()
            .id("impact-list")
            .role(Role::List)
            .aria_label("Impact list")
            .aria_size_of_set(total)
            .flex_none()
            .h(LIST_HEIGHT)
            .child(
                v_virtual_list(
                    cx.entity(),
                    "impact-list-rows",
                    sizes,
                    |this: &mut Self, range, window, cx| this.render_list(range, window, cx),
                )
                .track_scroll(&self.list_scroll)
                .size_full(),
            );
        let popover = s
            .analysis
            .candidate
            .as_deref()
            .and_then(|id| candidate_popover(&a, id, &store, &t));
        let overflow = layout.overflow_text();
        div()
            .id("impact")
            .flex()
            .flex_1()
            .min_h_0()
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_w_0()
                    .child(
                        labelled("impact-legend", EDGE_PATHS_NOTE)
                            .px(space::PX12)
                            .py(space::PX4)
                            .text_size(font::CAPTION)
                            .text_color(t.muted)
                            .child(EDGE_PATHS_NOTE),
                    )
                    .when_some(overflow, |d, o| {
                        d.child(
                            labelled("impact-overflow", o.clone())
                                .debug_selector(|| "impact-overflow".to_owned())
                                .px(space::PX12)
                                .text_size(font::SMALL)
                                .text_color(t.warn)
                                .child(o),
                        )
                    })
                    .child(
                        div()
                            .id("impact-scroll")
                            .flex_1()
                            .min_h_0()
                            .overflow_scroll()
                            .child(map),
                    ),
            )
            .child(
                div()
                    .id("impact-side")
                    .flex()
                    .flex_col()
                    .flex_none()
                    .w(SIDE_W)
                    .min_h_0()
                    .overflow_y_scroll()
                    .border_l_1()
                    .border_color(t.line)
                    .bg(t.panel)
                    .children(popover)
                    .child(chains(&a, &s, &store, &t))
                    .child(
                        heading("impact-list-head", "Impact list", 3)
                            .px(space::PX10)
                            .pt(space::PX6)
                            .text_size(font::UI)
                            .font_weight(font::SEMIBOLD)
                            .child("Impact list"),
                    )
                    .child(list),
            )
            .into_any_element()
    }
}
