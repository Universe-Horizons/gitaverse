//! ASCII rendering of a laid-out graph, for golden tests and debugging. Port of
//! `graph/render-ascii.ts`.

use std::collections::BTreeMap;

use gitaverse_kernel::Result;

use crate::commit_graph_store::GraphStoreView;
use crate::lane_layout::{Edge, LaneRows, row_edges};
use crate::ref_decorator::{RowLabel, RowLabelKind, RowLabels};
use crate::synthetic_rows::{SyntheticRow, WipRow};
use crate::typed::js_trim_end;

fn put(line: &mut Vec<char>, at: usize, ch: char) {
    if line.len() <= at {
        line.resize(at + 1, ' ');
    }
    if let Some(c) = line.get_mut(at) {
        *c = ch;
    }
}

fn finish(line: &[char]) -> String {
    let s: String = line.iter().collect();
    js_trim_end(&s).to_owned()
}

/// The connector line drawn between row `r` and row `r + 1`. A move by more than one column is
/// drawn as `_` along the band with the slash entering the target column (`/__` leftwards,
/// `__\` rightwards).
fn connector(edges: &[Edge]) -> String {
    let mut line = Vec::new();
    // Horizontal runs first, then slashes, then verticals (verticals win on overlap).
    for e in edges {
        let (from, to) = (usize::from(e.from_lane), usize::from(e.to_lane));
        let run = if to < from {
            2 * to + 2..2 * from
        } else {
            2 * from + 1..(2 * to).saturating_sub(1)
        };
        for x in run {
            put(&mut line, x, '_');
        }
    }
    for e in edges {
        let (from, to) = (usize::from(e.from_lane), usize::from(e.to_lane));
        if to > from {
            put(&mut line, 2 * to - 1, '\\');
        } else if to < from {
            put(&mut line, 2 * to + 1, '/');
        }
    }
    for e in edges {
        if e.to_lane == e.from_lane {
            put(&mut line, 2 * usize::from(e.from_lane), '|');
        }
    }
    finish(&line)
}

fn label_text(label: &RowLabel) -> String {
    let base = match label.kind {
        RowLabelKind::Head => "HEAD".to_owned(),
        RowLabelKind::Tag => format!("tag: {}", label.name),
        RowLabelKind::Branch | RowLabelKind::RemoteBranch if label.is_head => {
            format!("HEAD -> {}", label.name)
        }
        RowLabelKind::Branch | RowLabelKind::RemoteBranch => label.name.clone(),
    };
    let mut parts = vec![base];
    parts.extend(label.grouped.iter().map(|g| {
        let g = g.as_str();
        g.strip_prefix("refs/remotes/").unwrap_or(g).to_owned()
    }));
    let badges: String = label
        .decorations
        .iter()
        .map(|d| match &d.text {
            Some(text) => format!("[{}:{text}]", d.kind),
            None => format!("[{}]", d.kind),
        })
        .collect();
    let mut text = parts.join(" + ");
    if !badges.is_empty() {
        text.push(' ');
        text.push_str(&badges);
    }
    text
}

fn wip_text(row: &WipRow) -> String {
    let mut parts = vec![if row.is_main {
        "WIP main worktree".to_owned()
    } else {
        format!("WIP {}", row.worktree_path)
    }];
    if let Some(branch) = &row.branch {
        let b = branch.as_str();
        parts.push(format!("on {}", b.strip_prefix("refs/heads/").unwrap_or(b)));
    }
    match &row.counts {
        None => parts.push("(status pending)".to_owned()),
        Some(c) => parts.push(format!(
            "({} staged, {} unstaged, {} untracked, {} conflicted)",
            c.staged, c.unstaged, c.untracked, c.conflicted
        )),
    }
    if let Some(op) = row.operation {
        parts.push(format!("[{}]", op.as_str()));
    }
    parts.join(" ")
}

/// Renders the laid-out graph as text, one line per commit plus a connector line per row band,
/// in the spirit of `git log --graph`; used for golden tests and debugging.
///
/// Commit lines show `*` at the commit's lane, `|` for lines passing through, the abbreviated
/// OID, the subject and the labels (`HEAD -> main + origin/main, tag: v1`). Connector lines show
/// `|` for straight segments and `\` / `/` (with `_` for multi-column moves) for diagonals. A
/// last line of `:` marks lines continuing to commits that are not loaded.
///
/// `synthetic` rows are drawn too: WIP rows (`+`) above the graph in their HEAD commit's lane
/// and stash rows (`s`) right below their base commit.
///
/// # Errors
///
/// `Internal` when the store reports a defect.
pub fn render_ascii<S: GraphStoreView + ?Sized>(
    store: &S,
    rows: &LaneRows<'_>,
    labels: Option<&RowLabels>,
    synthetic: &[SyntheticRow],
) -> Result<String> {
    let n = rows.lane.len().min(store.len());
    let lane = |r: usize| usize::from(rows.lane.get(r).copied().unwrap_or(0));
    let mut out: Vec<String> = Vec::new();
    let mut stashes_by_row: BTreeMap<usize, Vec<String>> = BTreeMap::new();
    for s in synthetic {
        match s {
            SyntheticRow::Wip(w) => {
                let parent_row = w.parent.as_ref().and_then(|p| store.index_of(p));
                let col = parent_row.filter(|&r| r < n).map_or(0, lane);
                let mut line = Vec::new();
                put(&mut line, 2 * col, '+');
                out.push(format!("{}  {}", finish(&line), wip_text(w)));
            }
            SyntheticRow::Stash(st) => {
                let text = format!("stash@{{{}}}: {}", st.index, st.message);
                match store.index_of(&st.parent).filter(|&r| r < n) {
                    Some(base) => stashes_by_row.entry(base).or_default().push(text),
                    None => out.push(format!("s  {text} (base not loaded)")),
                }
            }
        }
    }
    for r in 0..n {
        let mut line = Vec::new();
        if r > 0 {
            for e in row_edges(rows, r - 1) {
                if usize::try_from(e.to_row).ok() != Some(r) {
                    put(&mut line, 2 * usize::from(e.to_lane), '|');
                }
            }
        }
        let col = lane(r);
        put(&mut line, 2 * col, '*');
        let oid = store.oid_at(r)?;
        let names: Vec<String> = labels
            .and_then(|l| l.get(&oid))
            .map(|ls| ls.iter().map(label_text).collect())
            .unwrap_or_default();
        let suffix = if names.is_empty() {
            String::new()
        } else {
            format!(" ({})", names.join(", "))
        };
        let short = oid.as_str().get(..7).unwrap_or(oid.as_str());
        let text = format!(
            "{}  {short} {}{suffix}",
            finish(&line),
            store.subject_at(r)?
        );
        out.push(js_trim_end(&text).to_owned());
        let edges = row_edges(rows, r);
        for text in stashes_by_row.get(&r).into_iter().flatten() {
            let mut s = Vec::new();
            for e in &edges {
                put(&mut s, 2 * usize::from(e.from_lane), '|');
            }
            put(&mut s, 2 * col + 1, 's');
            out.push(format!("{}  {text}", finish(&s)));
        }
        if !edges.is_empty() {
            out.push(connector(&edges));
        }
        if r + 1 == n {
            let mut tail = Vec::new();
            for e in &edges {
                // Unloaded targets (UNLOADED_ROW) and rows past the rendered ones both continue.
                if usize::try_from(e.to_row).map_or(true, |t| t >= n) {
                    put(&mut tail, 2 * usize::from(e.to_lane), ':');
                }
            }
            if !tail.is_empty() {
                out.push(finish(&tail));
            }
        }
    }
    let mut text = out.join("\n");
    text.push('\n');
    Ok(text)
}

#[cfg(test)]
#[path = "render_ascii_tests.rs"]
mod tests;
