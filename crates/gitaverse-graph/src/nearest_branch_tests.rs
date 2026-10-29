//! Port of `nearest-branch.test.ts`.

use std::collections::BTreeMap;

use gitaverse_domain::RefName;
use proptest::prelude::*;

use super::*;
use crate::CommitGraphStore;
use crate::test_fixtures::{DagOptions, TestCommit, arb_commit_dag, commits_of, oid_for, store_of};
use crate::typed::NO_ROW;

fn r(s: &str) -> RefName {
    RefName::parse(s).unwrap()
}

/// Tips by row, as the TS `Map<number, RefName[]>`.
type Tips = BTreeMap<usize, Vec<RefName>>;

fn tip_iter(tips: &Tips) -> impl Iterator<Item = (usize, &[RefName])> {
    tips.iter().map(|(row, names)| (*row, names.as_slice()))
}

struct Fixture {
    store: CommitGraphStore,
    tips: Tips,
}

impl Fixture {
    fn new(commits: &[TestCommit], tips: &[(&str, &[&str])]) -> Self {
        let store = store_of(commits);
        let mut map = Tips::new();
        for (commit, names) in tips {
            let row = store.index_of(&oid_for(commit)).unwrap();
            map.insert(
                row,
                names
                    .iter()
                    .map(|n| r(&format!("refs/heads/{n}")))
                    .collect(),
            );
        }
        Self { store, tips: map }
    }

    fn resolver(&self) -> NearestBranchResolver<'_, CommitGraphStore> {
        NearestBranchResolver::new(&self.store, tip_iter(&self.tips))
    }

    fn nearest(&self, name: &str) -> Option<String> {
        let row = self.store.index_of(&oid_for(name)).unwrap();
        self.resolver()
            .nearest(row)
            .unwrap()
            .map(ToString::to_string)
    }
}

/// Reference model: from every tip, enumerate every path down the DAG (small inputs only) and
/// keep, per commit, the lexicographically smallest (merge hops, hops, name).
fn brute_force<S: GraphStoreView + ?Sized>(store: &S, tips: &Tips) -> Vec<Option<String>> {
    type Best = (u32, u32, String);
    fn less(a: &Best, b: Option<&Best>) -> bool {
        b.is_none_or(|b| {
            a.0 < b.0
                || (a.0 == b.0
                    && (a.1 < b.1
                        || (a.1 == b.1 && js_cmp(&a.2, &b.2) == std::cmp::Ordering::Less)))
        })
    }
    fn walk<S: GraphStoreView + ?Sized>(
        store: &S,
        best: &mut Vec<Option<Best>>,
        row: usize,
        merges: u32,
        hops: u32,
        name: &str,
    ) {
        let cand = (merges, hops, name.to_owned());
        if !less(&cand, best[row].as_ref()) {
            return; // a no-better path cannot improve anything below
        }
        best[row] = Some(cand);
        let parents = store.parents_of(row).unwrap().to_vec();
        for (slot, p) in parents.into_iter().enumerate() {
            let p = p as usize;
            if p != NO_ROW as usize && p < store.len() && p > row {
                walk(
                    store,
                    best,
                    p,
                    merges + u32::from(slot != 0),
                    hops + 1,
                    name,
                );
            }
        }
    }
    let mut best: Vec<Option<Best>> = vec![None; store.len()];
    for (row, names) in tips {
        for name in names {
            walk(store, &mut best, *row, 0, 0, name.as_str());
        }
    }
    best.into_iter().map(|b| b.map(|b| b.2)).collect()
}

// main: m3 - m2 - m1 - m0 ; feature f2 - f1 forked at m1 and merged into main at m3.
fn dag() -> Vec<TestCommit> {
    commits_of(
        "
        m4: m3
        f3: f2
        m3: m2 f2
        f2: f1
        m2: m1
        f1: m1
        m1: m0
        m0:
        ",
    )
}

#[test]
fn prefers_the_branch_whose_first_parent_line_holds_the_commit() {
    let f = Fixture::new(&dag(), &[("m4", &["main"]), ("f3", &["feature"])]);
    assert_eq!(f.nearest("m4"), Some("refs/heads/main".to_owned()));
    assert_eq!(f.nearest("m2"), Some("refs/heads/main".to_owned()));
    assert_eq!(f.nearest("f2"), Some("refs/heads/feature".to_owned()));
    assert_eq!(f.nearest("f1"), Some("refs/heads/feature".to_owned()));
    // m1 is on both first-parent lines: fewer hops wins (main: 3, feature: 3) -> tie -> name
    assert_eq!(f.nearest("m1"), Some("refs/heads/feature".to_owned()));
    assert_eq!(f.nearest("m0"), Some("refs/heads/feature".to_owned()));
}

#[test]
fn falls_back_to_a_merge_path_when_the_feature_branch_is_gone() {
    let f = Fixture::new(&dag(), &[("m4", &["main"])]);
    assert_eq!(f.nearest("f2"), Some("refs/heads/main".to_owned()));
    assert_eq!(f.nearest("f3"), None); // not contained in any branch
}

#[test]
fn breaks_ties_between_branches_at_the_same_tip_by_name() {
    let f = Fixture::new(&dag(), &[("m4", &["zeta", "alpha"])]);
    assert_eq!(f.nearest("m0"), Some("refs/heads/alpha".to_owned()));
}

#[test]
fn a_tip_row_resolves_to_its_own_branch_closer_tips_win() {
    let f = Fixture::new(&dag(), &[("m4", &["main"]), ("m2", &["release"])]);
    assert_eq!(f.nearest("m3"), Some("refs/heads/main".to_owned()));
    assert_eq!(f.nearest("m2"), Some("refs/heads/release".to_owned()));
    assert_eq!(f.nearest("m0"), Some("refs/heads/release".to_owned()));
}

#[test]
fn answers_out_of_range_rows_with_none_and_ignores_bad_tip_rows() {
    let store = store_of(&dag());
    let mut tips = Tips::new();
    tips.insert(99, vec![r("refs/heads/y")]);
    tips.insert(usize::MAX, vec![r("refs/heads/x")]);
    let mut res = NearestBranchResolver::new(&store, tip_iter(&tips));
    assert_eq!(res.nearest(usize::MAX).unwrap(), None);
    assert_eq!(res.nearest(8).unwrap(), None);
    assert_eq!(res.nearest(7).unwrap(), None);
    assert!(format!("{res:?}").contains("NearestBranchResolver"));
}

#[test]
fn does_not_propagate_through_unloaded_parents_or_upward_edges() {
    // b is listed above its child c; x waits for an unloaded parent.
    let f = Fixture::new(
        &commits_of("x: gone\nb:\nc: b"),
        &[("x", &["x"]), ("c", &["c"])],
    );
    assert_eq!(f.nearest("x"), Some("refs/heads/x".to_owned()));
    assert_eq!(f.nearest("b"), None);
    // Also when c has been propagated before b is asked.
    let mut resolver = f.resolver();
    let row = |name: &str| f.store.index_of(&oid_for(name)).unwrap();
    assert_eq!(
        resolver.nearest(row("c")).unwrap().map(ToString::to_string),
        Some("refs/heads/c".to_owned())
    );
    assert_eq!(resolver.nearest(row("b")).unwrap(), None);
}

#[test]
fn a_merge_hop_costs_more_than_any_number_of_first_parent_hops() {
    // b is the second parent of topic's tip (1 hop, 1 merge) and three first-parent hops below
    // main's tip (3 hops, 0 merges): main is nearer.
    let f = Fixture::new(
        &commits_of(
            "
            t: q b
            q:
            m3: m2
            m2: m1
            m1: b
            b:
            ",
        ),
        &[("t", &["topic"]), ("m3", &["main"])],
    );
    assert_eq!(f.nearest("b"), Some("refs/heads/main".to_owned()));
    assert_eq!(f.nearest("q"), Some("refs/heads/topic".to_owned()));
}

#[test]
fn counts_each_merge_hop_on_the_way_down() {
    // via x: two merge hops; via y: one merge hop but more commits.
    let f = Fixture::new(
        &commits_of(
            "
            x: x1 k
            x1:
            k: k1 c
            k1:
            y: y1
            y1: y2
            y2: y3 c
            y3:
            c:
            ",
        ),
        &[("x", &["a-two-merges"]), ("y", &["z-one-merge"])],
    );
    assert_eq!(f.nearest("c"), Some("refs/heads/z-one-merge".to_owned()));
}

#[test]
fn with_equal_merge_hops_fewer_commits_win_over_a_smaller_name() {
    let f = Fixture::new(
        &commits_of("a2: a1\na1: c\nz1: c\nc:"),
        &[("a2", &["alpha"]), ("z1", &["zeta"])],
    );
    assert_eq!(f.nearest("c"), Some("refs/heads/zeta".to_owned()));
    assert_eq!(f.nearest("a1"), Some("refs/heads/alpha".to_owned()));
}

#[test]
fn with_equal_hops_the_smaller_name_wins_whichever_tip_is_processed_last() {
    let tips: &[(&str, &[&str])] = &[("a1", &["alpha"]), ("z1", &["zeta"])];
    assert_eq!(
        Fixture::new(&commits_of("a1: c\nz1: c\nc:"), tips).nearest("c"),
        Some("refs/heads/alpha".to_owned())
    );
    assert_eq!(
        Fixture::new(&commits_of("z1: c\na1: c\nc:"), tips).nearest("c"),
        Some("refs/heads/alpha".to_owned())
    );
}

#[test]
fn a_tip_with_no_branch_names_answers_none_an_empty_store_has_no_answers() {
    let store = store_of(&commits_of("a:"));
    let no_names: [(usize, &[RefName]); 1] = [(0, &[])];
    assert_eq!(
        NearestBranchResolver::new(&store, no_names)
            .nearest(0)
            .unwrap(),
        None
    );
    let empty = store_of(&[]);
    assert_eq!(
        NearestBranchResolver::new(&empty, std::iter::empty())
            .nearest(0)
            .unwrap(),
        None
    );
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(300))]

    #[test]
    fn agrees_with_a_brute_force_search_over_random_dags(
        (commits, tip_specs) in arb_commit_dag(DagOptions {
            octopus: true,
            criss_cross: true,
            ..DagOptions::new(30)
        })
        .prop_flat_map(|commits| {
            let n = commits.len();
            let specs = prop::collection::vec(
                (0..n, prop::sample::select(vec!["a", "b", "c", "d"])),
                0..=6,
            );
            (Just(commits), specs)
        })
    ) {
        let store = store_of(&commits);
        let mut tips = Tips::new();
        for (row, n) in tip_specs {
            tips.entry(row).or_default().push(r(&format!("refs/heads/{n}")));
        }
        let mut res = NearestBranchResolver::new(&store, tip_iter(&tips));
        let expected = brute_force(&store, &tips);
        // Query in reverse order to exercise lazy propagation too.
        for row in (0..store.len()).rev() {
            prop_assert_eq!(res.nearest(row).unwrap().map(ToString::to_string), expected[row].clone());
        }
    }
}

#[test]
fn answers_in_any_query_order_lazy_propagation() {
    let f = Fixture::new(&dag(), &[("m4", &["main"]), ("f3", &["feature"])]);
    let mut res = f.resolver();
    let m0 = f.store.index_of(&oid_for("m0")).unwrap();
    let m4 = f.store.index_of(&oid_for("m4")).unwrap();
    assert_eq!(
        res.nearest(m0).unwrap().map(RefName::as_str),
        Some("refs/heads/feature")
    );
    assert_eq!(
        res.nearest(m4).unwrap().map(RefName::as_str),
        Some("refs/heads/main")
    );
}
