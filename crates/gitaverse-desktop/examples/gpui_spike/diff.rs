//! (b) A 10,000-line file as a full-context unified diff with word highlights and no syntax
//! highlighting: our own `uniform_list` view (`diff`) and GPUI Kit's `Diff` (`kit-diff`) on the
//! same change.

use std::fmt::Write as _;
use std::ops::Range;
use std::rc::Rc;
use std::sync::Arc;

use gitaverse_ui_theme::{Theme, fonts, theme};
use gpui::{
    Context, Entity, HighlightStyle, Hsla, InteractiveElement, IntoElement, ParentElement, Render,
    Role, SharedString, StatefulInteractiveElement, Styled, StyledText, UniformListScrollHandle,
    Window, canvas, div, px, uniform_list,
};
use gpui_component::diff::{Diff, DiffState};

use crate::stats::{Probe, Rng};

/// The path of the generated file in the patch.
pub(crate) const PATH: &str = "src/universe.rs";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    Context,
    Add,
    Del,
}

struct Row {
    kind: Kind,
    old_no: u32,
    new_no: u32,
    text: SharedString,
    words: Vec<Range<usize>>,
}

/// The rows of the diff, built once.
pub(crate) struct DiffModel {
    rows: Vec<Row>,
    /// The same change as a Git patch (for GPUI Kit's parser).
    pub(crate) patch: String,
    pub(crate) old_lines: usize,
    pub(crate) new_lines: usize,
    pub(crate) changed_pairs: usize,
}

impl DiffModel {
    pub(crate) fn rows(&self) -> usize {
        self.rows.len()
    }
}

const WORDS: [&str; 24] = [
    "lane", "star", "commit", "parent", "graph", "layout", "edge", "row", "column", "author",
    "subject", "refs", "branch", "merge", "zoom", "pan", "theme", "token", "glow", "orbit",
    "nebula", "comet", "axis", "cursor",
];

fn word(rng: &mut Rng) -> &'static str {
    WORDS
        .get(rng.below(WORDS.len() as u64) as usize)
        .copied()
        .unwrap_or("lane")
}

fn line(rng: &mut Rng, n: usize) -> String {
    let indent = "    ".repeat(1 + rng.below(3) as usize);
    match rng.below(4) {
        0 => format!(
            "{indent}let {}_{n} = {}.{}({}, {});",
            word(rng),
            word(rng),
            word(rng),
            word(rng),
            rng.below(1000)
        ),
        1 => format!(
            "{indent}if {}.{} > {} {{ {}({}); }}",
            word(rng),
            word(rng),
            rng.below(100),
            word(rng),
            word(rng)
        ),
        2 => format!(
            "{indent}// {} {} {} {}",
            word(rng),
            word(rng),
            word(rng),
            word(rng)
        ),
        _ => format!(
            "{indent}self.{}.push({} * {} + {});",
            word(rng),
            word(rng),
            rng.below(64),
            word(rng)
        ),
    }
}

/// Changes one to three words of `old`.
fn edit(rng: &mut Rng, old: &str) -> String {
    let mut tokens = tokens(old);
    let idents: Vec<usize> = tokens
        .iter()
        .enumerate()
        .filter(|(_, r)| {
            old.get((*r).clone())
                .is_some_and(|t| t.chars().all(char::is_alphanumeric))
        })
        .map(|(i, _)| i)
        .collect();
    let mut out: Vec<String> = tokens
        .drain(..)
        .map(|r| old.get(r).unwrap_or("").to_owned())
        .collect();
    for _ in 0..=rng.below(3) {
        if let Some(&i) = idents.get(rng.below(idents.len() as u64) as usize)
            && let Some(slot) = out.get_mut(i)
        {
            word(rng).clone_into(slot);
        }
    }
    out.concat()
}

/// Word tokens: runs of alphanumerics, runs of spaces, single other characters.
fn tokens(s: &str) -> Vec<Range<usize>> {
    let mut out = Vec::new();
    let mut start = 0;
    let class = |c: char| {
        if c.is_alphanumeric() || c == '_' {
            0
        } else if c.is_whitespace() {
            1
        } else {
            2
        }
    };
    let mut prev: Option<u8> = None;
    for (i, c) in s.char_indices() {
        let k = class(c);
        if let Some(p) = prev
            && (p != k || k == 2)
        {
            out.push(start..i);
            start = i;
        }
        prev = Some(k);
    }
    if start < s.len() {
        out.push(start..s.len());
    }
    out
}

/// The byte ranges of `a` and of `b` outside their longest common token subsequence.
fn word_diff(a: &str, b: &str) -> (Vec<Range<usize>>, Vec<Range<usize>>) {
    let ta = tokens(a);
    let tb = tokens(b);
    let (n, m) = (ta.len(), tb.len());
    let text = |s: &str, r: &Range<usize>| s.get(r.clone()).unwrap_or("").to_owned();
    let sa: Vec<String> = ta.iter().map(|r| text(a, r)).collect();
    let sb: Vec<String> = tb.iter().map(|r| text(b, r)).collect();
    let mut lcs = vec![0u16; (n + 1) * (m + 1)];
    let at = |i: usize, j: usize| i * (m + 1) + j;
    for i in (0..n).rev() {
        for j in (0..m).rev() {
            let v = if sa.get(i) == sb.get(j) {
                lcs.get(at(i + 1, j + 1)).copied().unwrap_or(0) + 1
            } else {
                lcs.get(at(i + 1, j))
                    .copied()
                    .unwrap_or(0)
                    .max(lcs.get(at(i, j + 1)).copied().unwrap_or(0))
            };
            if let Some(slot) = lcs.get_mut(at(i, j)) {
                *slot = v;
            }
        }
    }
    let (mut i, mut j) = (0, 0);
    let (mut ka, mut kb) = (vec![false; n], vec![false; m]);
    while i < n && j < m {
        if sa.get(i) == sb.get(j) {
            if let Some(k) = ka.get_mut(i) {
                *k = true;
            }
            if let Some(k) = kb.get_mut(j) {
                *k = true;
            }
            i += 1;
            j += 1;
        } else if lcs.get(at(i + 1, j)) >= lcs.get(at(i, j + 1)) {
            i += 1;
        } else {
            j += 1;
        }
    }
    let ranges = |t: &[Range<usize>], keep: &[bool]| {
        let mut out: Vec<Range<usize>> = Vec::new();
        for (r, &k) in t.iter().zip(keep) {
            if k {
                continue;
            }
            match out.last_mut() {
                Some(last) if last.end == r.start => last.end = r.end,
                _ => out.push(r.clone()),
            }
        }
        out
    };
    (ranges(&ta, &ka), ranges(&tb, &kb))
}

/// Builds the 10,000-line change (deterministic) and its word highlights.
pub(crate) fn build(lines: usize) -> DiffModel {
    let mut rng = Rng::new(0xd1ff_0006);
    let mut rows = Vec::with_capacity(lines + lines / 4);
    let (mut old_no, mut new_no) = (0u32, 0u32);
    let mut changed_pairs = 0;
    for n in 0..lines {
        let old = line(&mut rng, n);
        let roll = rng.below(100);
        if roll < 12 {
            let new = edit(&mut rng, &old);
            let (wa, wb) = word_diff(&old, &new);
            old_no += 1;
            new_no += 1;
            changed_pairs += 1;
            rows.push(Row {
                kind: Kind::Del,
                old_no,
                new_no: 0,
                text: old.into(),
                words: wa,
            });
            rows.push(Row {
                kind: Kind::Add,
                old_no: 0,
                new_no,
                text: new.into(),
                words: wb,
            });
        } else if roll < 14 {
            old_no += 1;
            rows.push(Row {
                kind: Kind::Del,
                old_no,
                new_no: 0,
                text: old.into(),
                words: Vec::new(),
            });
        } else {
            old_no += 1;
            new_no += 1;
            rows.push(Row {
                kind: Kind::Context,
                old_no,
                new_no,
                text: old.into(),
                words: Vec::new(),
            });
            if roll < 16 {
                new_no += 1;
                rows.push(Row {
                    kind: Kind::Add,
                    old_no: 0,
                    new_no,
                    text: line(&mut rng, n + lines).into(),
                    words: Vec::new(),
                });
            }
        }
    }
    let mut patch = format!(
        "diff --git a/{PATH} b/{PATH}\n--- a/{PATH}\n+++ b/{PATH}\n@@ -1,{old_no} +1,{new_no} @@\n"
    );
    for r in &rows {
        let sign = match r.kind {
            Kind::Context => ' ',
            Kind::Add => '+',
            Kind::Del => '-',
        };
        let _ = writeln!(patch, "{sign}{}", r.text);
    }
    DiffModel {
        rows,
        patch,
        old_lines: old_no as usize,
        new_lines: new_no as usize,
        changed_pairs,
    }
}

fn row_element(model: &DiffModel, ix: usize, t: &Theme, a11y: bool) -> impl IntoElement + use<> {
    let row = model.rows.get(ix);
    let kind = row.map_or(Kind::Context, |r| r.kind);
    let (bg, hl, sign): (Hsla, Hsla, &str) = match kind {
        Kind::Context => (gpui::transparent_black(), gpui::transparent_black(), " "),
        Kind::Add => (t.add_bg.into(), t.add_hl.into(), "+"),
        Kind::Del => (t.del_bg.into(), t.del_hl.into(), "-"),
    };
    let num = |n: u32| -> SharedString {
        if n == 0 {
            SharedString::default()
        } else {
            n.to_string().into()
        }
    };
    let text = row.map(|r| r.text.clone()).unwrap_or_default();
    let words = row.map(|r| r.words.clone()).unwrap_or_default();
    let styled = StyledText::new(text.clone()).with_highlights(words.into_iter().map(|r| {
        (
            r,
            HighlightStyle {
                background_color: Some(hl),
                ..HighlightStyle::default()
            },
        )
    }));
    let el = div()
        .id(ix)
        .h(px(20.0))
        .flex()
        .items_center()
        .bg(bg)
        .child(
            div()
                .w(px(56.0))
                .text_color(t.faint)
                .child(num(row.map_or(0, |r| r.old_no))),
        )
        .child(
            div()
                .w(px(56.0))
                .text_color(t.faint)
                .child(num(row.map_or(0, |r| r.new_no))),
        )
        .child(div().w(px(16.0)).child(sign))
        .child(styled);
    if a11y {
        let what = match kind {
            Kind::Context => "unchanged",
            Kind::Add => "added",
            Kind::Del => "removed",
        };
        let no = row.map_or(0, |r| r.new_no.max(r.old_no));
        el.role(Role::Row)
            .aria_label(format!("{what} line {no}: {text}"))
    } else {
        el
    }
}

/// Our diff view: one `uniform_list` row per diff line.
pub(crate) struct DiffView {
    pub(crate) model: Arc<DiffModel>,
    pub(crate) scroll: UniformListScrollHandle,
    pub(crate) probe: Rc<Probe>,
}

impl Render for DiffView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<'_, Self>) -> impl IntoElement {
        let t = *theme(cx);
        let model = Arc::clone(&self.model);
        let list = uniform_list("diff-lines", self.model.rows(), move |range, window, cx| {
            let t = *theme(cx);
            let a11y = window.is_a11y_active();
            range
                .map(|ix| row_element(&model, ix, &t, a11y))
                .collect::<Vec<_>>()
        })
        .track_scroll(&self.scroll)
        .flex_1();
        self.probe.begin();
        let probe = Rc::clone(&self.probe);
        div()
            .id("diff-window")
            .role(Role::Document)
            .aria_label(PATH)
            .size_full()
            .flex()
            .flex_col()
            .bg(t.bg)
            .text_color(t.text)
            .font_family(fonts::MONO)
            .text_size(px(12.0))
            .child(div().p(px(6.0)).font_family(fonts::SANS).child(PATH))
            .child(list)
            .child(canvas(|_, _, _| {}, move |_, (), _, _| probe.end()).size(px(0.0)))
    }
}

/// GPUI Kit's `Diff` on the same patch (unified, word emphasis, no syntax highlighting).
pub(crate) struct KitDiffView {
    pub(crate) state: Entity<DiffState>,
    pub(crate) probe: Rc<Probe>,
}

impl Render for KitDiffView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<'_, Self>) -> impl IntoElement {
        let t = *theme(cx);
        self.probe.begin();
        let probe = Rc::clone(&self.probe);
        div()
            .id("kit-diff-window")
            .size_full()
            .flex()
            .flex_col()
            .bg(t.bg)
            .text_color(t.text)
            .child(
                Diff::new(&self.state)
                    .syntax_highlight(false)
                    .flex_1()
                    .size_full(),
            )
            .child(canvas(|_, _, _| {}, move |_, (), _, _| probe.end()).size(px(0.0)))
    }
}
