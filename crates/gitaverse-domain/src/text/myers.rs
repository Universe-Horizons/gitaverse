//! Myers O(ND) shortest edit script over integer token ids. Common prefix and suffix are trimmed
//! first; if the edit distance of the remainder exceeds `max_edits` the whole remainder is
//! reported as one replacement (coarse but always valid) to bound memory (O(D^2) trace). Port of
//! `text/myers.ts`.

/// Kind of an [`EditRun`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum EditOp {
    Equal,
    Del,
    Add,
}

/// A run of one edit kind.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct EditRun {
    pub(crate) op: EditOp,
    /// Start in the first sequence; for an `Add` run, the position in `a` where the insertion
    /// happens.
    pub(crate) a_start: usize,
    /// Start in the second sequence; for a `Del` run, the position in `b` where the deletion
    /// happens.
    pub(crate) b_start: usize,
    pub(crate) length: usize,
}

/// Default bound on the edit distance explored before falling back to one replacement.
pub(crate) const DEFAULT_MAX_EDITS: usize = 2000;

/// Whether a run of `op` starting at (`a_start`, `b_start`) directly continues `last` on the
/// side(s) `op` consumes.
fn continues(last: &EditRun, op: EditOp, a_start: usize, b_start: usize) -> bool {
    let a_next = last.a_start + last.length == a_start;
    let b_next = last.b_start + last.length == b_start;
    match op {
        EditOp::Equal => a_next && b_next,
        EditOp::Del => a_next,
        EditOp::Add => b_next,
    }
}

fn push_run(runs: &mut Vec<EditRun>, op: EditOp, a_start: usize, b_start: usize, length: usize) {
    if length == 0 {
        return;
    }
    if let Some(last) = runs.last_mut()
        && last.op == op
        && continues(last, op, a_start, b_start)
    {
        last.length += length;
        return;
    }
    runs.push(EditRun {
        op,
        a_start,
        b_start,
        length,
    });
}

/// Returns merged runs covering both sequences; dels precede adds inside a changed region.
pub(crate) fn myers_diff(a: &[u32], b: &[u32], max_edits: usize) -> Vec<EditRun> {
    let n = a.len();
    let m = b.len();
    let prefix = a.iter().zip(b).take_while(|(x, y)| x == y).count();
    let suffix = a
        .get(prefix..)
        .unwrap_or_default()
        .iter()
        .rev()
        .zip(b.get(prefix..).unwrap_or_default().iter().rev())
        .take_while(|(x, y)| x == y)
        .count();

    let mut runs = Vec::new();
    push_run(&mut runs, EditOp::Equal, 0, 0, prefix);
    let a_end = n - suffix;
    let b_end = m - suffix;
    let middle = middle_diff(
        a.get(prefix..a_end).unwrap_or_default(),
        b.get(prefix..b_end).unwrap_or_default(),
        prefix,
        prefix,
        max_edits,
    );
    for r in middle {
        push_run(&mut runs, r.op, r.a_start, r.b_start, r.length);
    }
    push_run(&mut runs, EditOp::Equal, a_end, b_end, suffix);
    runs
}

/// `isize` view of a slice length (slices never exceed `isize::MAX` elements).
fn signed(n: usize) -> isize {
    isize::try_from(n).unwrap_or(isize::MAX)
}

/// `usize` view of a non-negative position.
fn unsigned(n: isize) -> usize {
    usize::try_from(n).unwrap_or(0)
}

/// The frontier value for diagonal `k` in a vector indexed from diagonal `-base`.
fn frontier(v: &[isize], base: isize, k: isize) -> isize {
    usize::try_from(base + k)
        .ok()
        .and_then(|i| v.get(i))
        .copied()
        .unwrap_or(0)
}

/// Diffs the windows `a` and `b`, which start at `a_lo` and `b_lo` in the full sequences.
#[expect(
    clippy::many_single_char_names,
    reason = "the names follow Myers' paper: a, b, n, m, d, k, v, x, y"
)]
fn middle_diff(a: &[u32], b: &[u32], a_lo: usize, b_lo: usize, max_edits: usize) -> Vec<EditRun> {
    let n = a.len();
    let m = b.len();
    let run = |op, a_start, b_start, length| EditRun {
        op,
        a_start,
        b_start,
        length,
    };
    if n == 0 && m == 0 {
        return Vec::new();
    }
    if n == 0 {
        return vec![run(EditOp::Add, a_lo, b_lo, m)];
    }
    if m == 0 {
        return vec![run(EditOp::Del, a_lo, b_lo, n)];
    }

    let (sn, sm) = (signed(n), signed(m));
    let max = signed((n + m).min(max_edits));
    let offset = max + 1;
    let mut v: Vec<isize> = vec![0; unsigned(2 * max + 3)];
    // trace[d] holds v as it was before round d, indexed from diagonal -d - 1.
    let mut trace: Vec<Vec<isize>> = Vec::new();
    let mut found: Option<isize> = None;
    let mut d = 0;
    while d <= max && found.is_none() {
        let from = unsigned(offset - d - 1);
        let to = unsigned(offset + d + 2);
        trace.push(v.get(from..to).unwrap_or_default().to_vec());
        let mut k = -d;
        while k <= d {
            let mut x = if k == -d
                || (k != d && frontier(&v, offset, k - 1) < frontier(&v, offset, k + 1))
            {
                frontier(&v, offset, k + 1)
            } else {
                frontier(&v, offset, k - 1) + 1
            };
            let mut y = x - k;
            while x < sn && y < sm && a.get(unsigned(x)) == b.get(unsigned(y)) {
                x += 1;
                y += 1;
            }
            if let Some(slot) = v.get_mut(unsigned(offset + k)) {
                *slot = x;
            }
            if x >= sn && y >= sm {
                found = Some(d);
                break;
            }
            k += 2;
        }
        d += 1;
    }
    let Some(found) = found else {
        return vec![
            run(EditOp::Del, a_lo, b_lo, n),
            run(EditOp::Add, a_lo + n, b_lo, m),
        ];
    };

    // Backtrack through the saved frontiers.
    let mut reversed: Vec<EditRun> = Vec::new();
    let mut emit = |op, a_start: isize, b_start: isize, length: isize| {
        if length > 0 {
            reversed.push(run(
                op,
                a_lo + unsigned(a_start),
                b_lo + unsigned(b_start),
                unsigned(length),
            ));
        }
    };
    let (mut x, mut y) = (sn, sm);
    let mut d = found;
    while d >= 0 {
        let k = x - y;
        if d == 0 {
            emit(EditOp::Equal, 0, 0, x);
            break;
        }
        let Some(prev) = trace.get(unsigned(d)) else {
            break;
        };
        let at = |kk: isize| frontier(prev, d + 1, kk);
        let down = k == -d || (k != d && at(k - 1) < at(k + 1));
        let prev_k = if down { k + 1 } else { k - 1 };
        let prev_x = at(prev_k);
        let prev_y = prev_x - prev_k;
        let mid_x = if down { prev_x } else { prev_x + 1 };
        let mid_y = mid_x - k;
        // Snake from (mid_x, mid_y) to (x, y).
        emit(EditOp::Equal, mid_x, mid_y, x - mid_x);
        if down {
            emit(EditOp::Add, prev_x, prev_y, 1);
        } else {
            emit(EditOp::Del, prev_x, prev_y, 1);
        }
        x = prev_x;
        y = prev_y;
        d -= 1;
    }
    reverse_runs(&reversed)
}

/// Runs were pushed backwards, each with its own start offsets; reorders and re-merges them in
/// forward order, with dels before adds inside a changed region (the backtrack can interleave
/// them).
fn reverse_runs(reversed: &[EditRun]) -> Vec<EditRun> {
    let mut out = Vec::new();
    let mut forward = reversed.iter().rev().peekable();
    while let Some(r) = forward.next() {
        if r.op == EditOp::Equal {
            push_run(&mut out, EditOp::Equal, r.a_start, r.b_start, r.length);
            continue;
        }
        let mut dels = Vec::new();
        let mut adds = Vec::new();
        let mut current = Some(r);
        while let Some(c) = current {
            if c.op == EditOp::Del {
                dels.push(c);
            } else {
                adds.push(c);
            }
            current = forward.next_if(|n| n.op != EditOp::Equal);
        }
        for d in dels {
            push_run(&mut out, EditOp::Del, d.a_start, d.b_start, d.length);
        }
        for a in adds {
            push_run(&mut out, EditOp::Add, a.a_start, a.b_start, a.length);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ids(s: &str) -> Vec<u32> {
        s.chars().map(u32::from).collect()
    }

    /// Applies the script to `a` and checks it yields `b`.
    fn check(a: &[u32], b: &[u32], runs: &[EditRun]) {
        let mut out = Vec::new();
        let (mut ai, mut bi) = (0, 0);
        for r in runs {
            match r.op {
                EditOp::Equal => {
                    assert_eq!((r.a_start, r.b_start), (ai, bi));
                    assert_eq!(a[ai..ai + r.length], b[bi..bi + r.length]);
                    out.extend_from_slice(&a[ai..ai + r.length]);
                    ai += r.length;
                    bi += r.length;
                }
                EditOp::Del => {
                    assert_eq!(r.a_start, ai);
                    ai += r.length;
                }
                EditOp::Add => {
                    assert_eq!(r.b_start, bi);
                    out.extend_from_slice(&b[bi..bi + r.length]);
                    bi += r.length;
                }
            }
        }
        assert_eq!((ai, bi), (a.len(), b.len()));
        assert_eq!(out, b);
    }

    #[test]
    fn covers_both_sequences_and_is_minimal_for_the_classic_example() {
        let (a, b) = (ids("abcabba"), ids("cbabac"));
        let runs = myers_diff(&a, &b, DEFAULT_MAX_EDITS);
        check(&a, &b, &runs);
        let edits: usize = runs
            .iter()
            .filter(|r| r.op != EditOp::Equal)
            .map(|r| r.length)
            .sum();
        assert_eq!(edits, 5);
    }

    #[test]
    fn falls_back_to_one_replacement_beyond_the_bound() {
        let (a, b) = (ids("xabcx"), ids("xdefx"));
        let runs = myers_diff(&a, &b, 2);
        check(&a, &b, &runs);
        let ops: Vec<_> = runs.iter().map(|r| r.op).collect();
        assert_eq!(
            ops,
            [EditOp::Equal, EditOp::Del, EditOp::Add, EditOp::Equal]
        );
    }

    #[test]
    fn handles_empty_sides() {
        assert_eq!(myers_diff(&[], &[], DEFAULT_MAX_EDITS).len(), 0);
        let runs = myers_diff(&[], &[1, 2], DEFAULT_MAX_EDITS);
        assert_eq!(
            runs,
            [EditRun {
                op: EditOp::Add,
                a_start: 0,
                b_start: 0,
                length: 2
            }]
        );
        check(&[1, 2], &[], &myers_diff(&[1, 2], &[], DEFAULT_MAX_EDITS));
    }
}
