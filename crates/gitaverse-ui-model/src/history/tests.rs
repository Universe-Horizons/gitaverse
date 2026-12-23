use std::cmp::Reverse;
use std::collections::{HashMap, HashSet};

use proptest::prelude::*;

use super::moves::Node;
use super::place::SHARED_COLUMNS;
use super::*;
use crate::demo;
use crate::store::initial_state;
use crate::types::LaneKind;

/// An invented repository: commit `i` is made after commit `i - 1`.
#[derive(Debug, Clone)]
pub(super) struct Repo {
    pub parents: Vec<Vec<usize>>,
    /// The newest commit of each branch. The first is `main`, the second `develop`.
    pub tips: Vec<usize>,
    /// The checked-out branch.
    pub head: usize,
    /// The commits stashes were made on.
    pub stashes: Vec<usize>,
    /// Branches that are hidden.
    pub hidden: Vec<usize>,
}

/// What a window that loaded a part of a [`Repo`] has.
#[derive(Debug)]
pub(super) struct Loaded {
    pub commits: Vec<Commit>,
    pub lanes: Vec<Lane>,
    pub visible: Vec<usize>,
    pub head: usize,
    pub head_id: String,
    pub stashes: Vec<Stash>,
}

impl Loaded {
    pub(crate) fn history(&self) -> History {
        History::new(HistoryInput {
            commits: &self.commits,
            folds: &[],
            lanes: &self.lanes,
            visible: &self.visible,
            wip_lane: self.head,
            head: Some(&self.head_id),
            stashes: &self.stashes,
        })
    }
}

/// Ids of one length, so that none is the start of another.
pub(super) fn id(i: usize) -> String {
    format!("c{i:06}")
}

impl Repo {
    fn branch_name(i: usize) -> String {
        match i {
            0 => "main".to_owned(),
            1 => "develop".to_owned(),
            _ => format!("topic/{i}"),
        }
    }

    /// The newest `count` commits, with the lanes as a real repository gets them: the main lines
    /// claim their first-parent chains first, then HEAD, then the others from the most recent;
    /// what no branch claims goes to rows of merged work. The first page has `page` commits.
    pub(crate) fn load(&self, count: usize, page: usize) -> Loaded {
        let total = self.parents.len();
        let first = total.saturating_sub(count);
        let mut order: Vec<usize> = (0..self.tips.len()).collect();
        order.sort_by_key(|&b| (b.min(2), b != self.head, Reverse(self.tips[b]), b));
        let mut lane_of: HashMap<usize, usize> = HashMap::new();
        let mut lanes: Vec<Lane> = Vec::new();
        let mut visible = Vec::new();
        let mut head = 0;
        for branch in order {
            let tip = self.tips[branch];
            let owns_tip = tip >= first && !lane_of.contains_key(&tip);
            if !owns_tip && branch != self.head {
                continue;
            }
            let lane = lanes.len();
            if branch == self.head {
                head = lane;
            }
            if !self.hidden.contains(&branch) {
                visible.push(lane);
            }
            lanes.push(Lane {
                name: Self::branch_name(branch),
                kind: Some(LaneKind::Local),
                past_first_page: tip + page < total,
                ..Lane::default()
            });
            self.claim(tip, first, lane, &mut lane_of);
        }
        let merged = lanes.len();
        for tip in (first..total).rev() {
            if !lane_of.contains_key(&tip) {
                self.claim(tip, first, merged + tip % 3, &mut lane_of);
            }
        }
        for _ in 0..3 {
            visible.push(lanes.len());
            lanes.push(Lane {
                kind: Some(LaneKind::Merged),
                ..Lane::default()
            });
        }
        Loaded {
            commits: (first..total)
                .map(|i| Commit {
                    id: id(i),
                    lane: lane_of[&i],
                    parents: self.parents[i].iter().map(|&p| id(p)).collect(),
                    seq: u32::try_from(i - first).unwrap(),
                    ..Commit::default()
                })
                .collect(),
            lanes,
            visible,
            head,
            head_id: id(self.tips[self.head]),
            stashes: self
                .stashes
                .iter()
                .map(|&base| Stash {
                    base: id(base),
                    msg: "a stash".to_owned(),
                    files: Vec::new(),
                })
                .collect(),
        }
    }

    pub(crate) fn load_all(&self) -> Loaded {
        self.load(self.parents.len(), self.parents.len())
    }

    fn claim(&self, tip: usize, first: usize, lane: usize, lane_of: &mut HashMap<usize, usize>) {
        let mut next = Some(tip);
        while let Some(i) = next.filter(|i| *i >= first && !lane_of.contains_key(i)) {
            lane_of.insert(i, lane);
            next = self.parents[i].first().copied();
        }
    }
}

/// Random histories with merges, several first commits, stashes and hidden branches.
pub(super) fn arb_repo() -> impl Strategy<Value = Repo> {
    (2_usize..60).prop_flat_map(|n| {
        let picks = proptest::collection::vec(any::<(u8, u16, u16, u16)>(), n);
        let tips = proptest::collection::vec(0..n, 2..12);
        let stashes = proptest::collection::vec(0..n, 0..4);
        let hidden = proptest::collection::vec(0_usize..12, 0..3);
        (
            picks,
            tips,
            any::<proptest::sample::Index>(),
            stashes,
            hidden,
        )
            .prop_map(|(picks, tips, head, stashes, hidden)| {
                let parents = picks
                    .iter()
                    .enumerate()
                    .map(|(i, &(kind, a, b, c))| {
                        // Mostly near parents, as in a real history, and some far ones.
                        let near = |r: u16| i - 1 - usize::from(r) % i.min(8);
                        let far = |r: u16| usize::from(r) % i;
                        let mut parents = match (i, kind) {
                            (0, _) | (_, 0..=8) => Vec::new(),
                            (_, 9..=150) => vec![near(a)],
                            (_, 151..=170) => vec![far(a)],
                            (_, 171..=235) => vec![near(a), near(b)],
                            _ => vec![near(a), far(b), near(c)],
                        };
                        let mut seen = HashSet::new();
                        parents.retain(|p| seen.insert(*p));
                        parents
                    })
                    .collect();
                let head = head.index(tips.len());
                Repo {
                    parents,
                    tips,
                    head,
                    stashes,
                    hidden,
                }
            })
    })
}

/// The rows where `link` runs down a column, and that column.
fn upright(link: &Link) -> (usize, Range<usize>) {
    // A merge's own star belongs to its branch, also when its link goes straight down.
    let below = link.kind == LinkKind::Merge || link.column != link.from.column;
    let top = link.from.row + usize::from(below);
    let end = link.to.row + usize::from(link.column == link.to.column);
    (link.column, top..end)
}

fn whole(h: &History) -> Vec<Link> {
    h.links_in(0, h.rows().len()).into_iter().copied().collect()
}

/// Checks every rule of the places and the lines on one loaded history.
fn check(loaded: &Loaded) -> Result<(), TestCaseError> {
    let h = loaded.history();
    let shown = |lane: usize| loaded.visible.contains(&lane);

    // Rows: the working changes, then the shown commits, newest first, stashes above theirs.
    let mut expected = Vec::new();
    if shown(loaded.head) {
        expected.push(Row::Wip);
    }
    for (pos, c) in loaded.commits.iter().enumerate().rev() {
        if shown(c.lane) {
            let on_it = |(i, s): (usize, &Stash)| (s.base == c.id).then_some(Row::Stash(i));
            expected.extend(loaded.stashes.iter().enumerate().filter_map(on_it));
            expected.push(Row::Commit(pos));
        }
    }
    prop_assert_eq!(h.rows(), &expected[..]);
    for (row, kind) in h.rows().iter().enumerate() {
        if let Row::Commit(pos) = kind {
            prop_assert_eq!(h.place(*pos).map(|p| p.row), Some(row));
        }
    }

    // A branch has one column.
    let mut column_of: HashMap<usize, usize> = HashMap::new();
    for (pos, c) in loaded.commits.iter().enumerate() {
        prop_assert_eq!(h.place(pos).is_some(), shown(c.lane));
        if loaded.lanes[c.lane].kind == Some(LaneKind::Local)
            && let Some(p) = h.place(pos)
        {
            prop_assert_eq!(*column_of.entry(c.lane).or_insert(p.column), p.column);
        }
    }

    // Nothing else stands where a line or a star stands.
    let links = whole(&h);
    let strand = |pos: usize| h.strand_of[pos].0;
    let mut stands: HashMap<(usize, usize), usize> = HashMap::new();
    let mut stand = |column, row, who: usize| {
        let old = stands.insert((column, row), who);
        prop_assert!(
            old.is_none_or(|o| o == who),
            "column {column}, row {row}: {old:?} and {who}"
        );
        Ok(())
    };
    for pos in 0..loaded.commits.len() {
        if let Some(p) = h.place(pos) {
            stand(p.column, p.row, strand(pos))?;
        }
    }
    if let Some(p) = h.wip_place() {
        stand(p.column, p.row, h.wip_strand.unwrap())?;
    }
    for link in links.iter().filter(|l| l.kind != LinkKind::Stash) {
        prop_assert!(link.from.row < link.to.row || link.parent.is_none());
        prop_assert!((link.from.row..=link.to.row).contains(&link.joins));
        let who = match (link.kind, link.child, link.parent) {
            (LinkKind::Merge, _, Some(parent)) => strand(parent),
            (_, Some(child), _) => strand(child),
            _ => h.wip_strand.unwrap(),
        };
        let (column, rows) = upright(link);
        for row in rows {
            stand(column, row, who)?;
        }
    }
    let stash_row = |i: usize| h.rows().iter().position(|r| *r == Row::Stash(i));
    for i in 0..loaded.stashes.len() {
        if let (Some(row), Some(column)) = (stash_row(i), h.stash_column(i)) {
            stand(column, row, usize::MAX - i)?;
        }
    }

    // What is asked at a point is what stands there.
    for column in 0..h.columns() {
        prop_assert!(
            stands.keys().any(|(c, _)| *c == column),
            "column {column} is empty"
        );
        for row in 0..h.rows().len() {
            let who = stands.get(&(column, row)).filter(|w| **w < h.strands.len());
            let at = h.lane_at(column, row);
            prop_assert_eq!(at.map(|s| s.lane), who.map(|w| h.strands[*w].lane));
        }
    }
    for row in 0..h.rows().len() {
        let expected: Vec<Standing> = (0..h.columns())
            .filter_map(|c| {
                let here = h.lane_at(c, row)?;
                let above = h.lane_at(c, row.checked_sub(1)?)?;
                (stands.get(&(c, row)) == stands.get(&(c, row - 1)) && here == above)
                    .then_some(here)
            })
            .collect();
        prop_assert_eq!(h.lanes_from_above(row), expected);
    }

    // The lines on screen are those of the whole history that cross the screen.
    for (first, last) in [(0, 0), (3, 9), (0, 20), (17, 18), (40, 90)] {
        let expected: Vec<&Link> = links
            .iter()
            .filter(|l| l.from.row <= last && l.to.row >= first)
            .collect();
        prop_assert_eq!(h.links_in(first, last), expected);
    }

    // Every shown commit hangs on its first parent, and a merge on all that are drawn.
    for (pos, c) in loaded.commits.iter().enumerate() {
        let Some(at) = h.place(pos) else { continue };
        for (k, parent) in c.parents.iter().enumerate() {
            let parent = h.position(parent);
            let drawn = parent.and_then(|p| h.place(p));
            let linked = parent.is_some()
                && links
                    .iter()
                    .any(|l| l.from == at && l.child == Some(pos) && l.parent == parent);
            if k == 0 {
                let ends = |kind| {
                    links
                        .iter()
                        .any(|l| l.from == at && l.kind == kind && l.child == Some(pos))
                };
                // Without its parent the line says whether that is hidden or not loaded.
                let hidden = parent.is_some() && drawn.is_none();
                prop_assert_eq!(
                    (linked, ends(LinkKind::Hidden), ends(LinkKind::Open)),
                    (drawn.is_some(), hidden, parent.is_none())
                );
            } else {
                let same_strand = parent.is_some_and(|p| strand(p) == strand(pos));
                prop_assert_eq!(linked, drawn.is_some() && !same_strand);
            }
        }
    }
    Ok(())
}

proptest! {
    #[test]
    fn random_histories_follow_the_rules(repo in arb_repo()) {
        check(&repo.load_all())?;
    }

    #[test]
    fn a_part_of_a_random_history_follows_the_rules(repo in arb_repo(), cut in 1_usize..60) {
        check(&repo.load(cut, cut))?;
    }

    /// Loading older commits adds rows below and moves nothing that is drawn.
    #[test]
    fn loading_older_commits_moves_no_column(
        repo in arb_repo(),
        page in 1_usize..40,
        more in 0_usize..30,
    ) {
        let (before, after) = (repo.load(page, page), repo.load(page + more, page));
        let (h, later) = (before.history(), after.history());
        prop_assert_eq!(h.wip_place(), later.wip_place());
        for (pos, c) in before.commits.iter().enumerate() {
            let now = later.position(&c.id).and_then(|pos| later.place(pos));
            prop_assert_eq!(h.place(pos), now, "{}", &c.id);
        }
        for i in 0..before.stashes.len() {
            if let Some(column) = h.stash_column(i) {
                prop_assert_eq!(later.stash_column(i), Some(column));
            }
        }
        prop_assert!(later.columns() >= h.columns());
    }

    #[test]
    fn the_moves_find_their_way_back(repo in arb_repo()) {
        let loaded = repo.load_all();
        let h = loaded.history();
        let mut nodes: Vec<Node> = (0..loaded.commits.len()).map(Node::Commit).collect();
        if h.wip_place().is_some() {
            nodes.push(Node::Wip);
        }
        let column = |n: Node| match n {
            Node::Wip => h.wip_place().map(|p| p.column),
            Node::Commit(pos) => h.place(pos).map(|p| p.column),
        };
        for &from in &nodes {
            // Every node without a row still finds one.
            let shown = column(from).is_some();
            if let Some(below) = h.below(from) {
                prop_assert!(column(below).is_some());
                prop_assert!(!shown || h.above(below) == Some(from));
            }
            if let Some(above) = h.above(from) {
                prop_assert!(column(above).is_some());
                prop_assert!(!shown || h.below(above) == Some(from));
            }
            if let Some(older) = h.older(from)
                && from != Node::Wip
            {
                prop_assert_eq!(h.newer(older), Some(from));
            }
            for right in [false, true] {
                let to = h.beside(from, right);
                if let (Some(a), Some(b)) = (column(from), to.and_then(column)) {
                    prop_assert_eq!(b > a, right, "column {} from {}", b, a);
                    prop_assert_ne!(a, b);
                }
            }
        }
    }
}

fn topics(branches: usize) -> Repo {
    // `main` with a commit for each branch to start from, then two commits on every branch in
    // turn, so that they all stand side by side.
    let mut parents: Vec<Vec<usize>> = (0..branches)
        .map(|i| i.checked_sub(1).into_iter().collect())
        .collect();
    let mut tips = vec![branches - 1];
    for i in 1..branches {
        parents.push(vec![i]);
        tips.push(branches + i - 1);
    }
    for tip in &mut tips[1..] {
        parents.push(vec![*tip]);
        *tip = parents.len() - 1;
    }
    Repo {
        parents,
        tips,
        head: 3,
        stashes: vec![branches - 1],
        hidden: Vec::new(),
    }
}

#[test]
fn fifty_branches_side_by_side_have_fifty_lanes() {
    let loaded = topics(50).load_all();
    check(&loaded).unwrap();
    let h = loaded.history();
    assert_eq!(h.columns(), 50);
    // The stash on main's newest commit stands above it, where main's column is still free.
    assert_eq!(h.stash_column(0), Some(0));
    let newest_of = |lane: usize| loaded.commits.iter().rposition(|c| c.lane == lane).unwrap();
    // The main lines first, then HEAD's lane, then the most recent.
    let column = |lane: usize| h.place(newest_of(lane)).unwrap().column;
    assert_eq!((column(0), column(1), column(2)), (0, 1, 2));
    assert_eq!(loaded.head, 2);
    assert_eq!(h.wip_place(), Some(Place { row: 0, column: 2 }));
    let main_tip = h.place(newest_of(0)).unwrap().row;
    // All others pass that row, but for the one that was made there.
    assert_eq!(h.lanes_from_above(main_tip).len(), 48);
}

#[test]
fn a_column_is_free_again_below_the_commit_a_branch_left_from() {
    // main: 0 1 2 5 6; a: 3 on 2, merged into 6; b: 4 on 0. A second topic starts below.
    let repo = Repo {
        parents: vec![vec![], vec![0], vec![0], vec![1], vec![3], vec![3], vec![4]],
        tips: vec![6, 5, 2],
        head: 0,
        stashes: Vec::new(),
        hidden: Vec::new(),
    };
    let loaded = repo.load_all();
    let h = loaded.history();
    let place = |i: usize| h.place(i).unwrap();
    assert_eq!(place(5), Place { row: 2, column: 1 }, "develop");
    assert_eq!(
        place(3),
        Place { row: 4, column: 0 },
        "the commit it left from"
    );
    assert_eq!(
        place(2),
        Place { row: 5, column: 1 },
        "the topic below takes its column"
    );
    assert_eq!(h.columns(), 2);
    // Between develop's star and the row it left from, the line is develop's.
    assert_eq!(
        h.lane_at(1, 3).map(|s| (s.lane, s.newest)),
        Some((1, Some(5)))
    );
    // In that row it has bent into main's star.
    assert_eq!(h.lane_at(1, 4), None);
}

#[test]
fn a_merge_brings_its_branch_in_from_the_row_below() {
    // main: 0 1 4 5; topic: 2 3 on 1, merged by 5.
    let repo = Repo {
        parents: vec![vec![], vec![0], vec![1], vec![2], vec![1], vec![4, 3]],
        tips: vec![5, 3],
        head: 0,
        stashes: Vec::new(),
        hidden: Vec::new(),
    };
    let h = repo.load_all().history();
    let merge = *whole(&h)
        .iter()
        .find(|l| l.kind == LinkKind::Merge)
        .unwrap();
    assert_eq!((merge.child, merge.parent), (Some(5), Some(3)));
    assert_eq!(
        (merge.from, merge.to),
        (Place { row: 1, column: 0 }, Place { row: 3, column: 1 })
    );
    assert_eq!(merge.joins, 3, "nothing else draws the way to the topic");
    assert_eq!(merge.lane, 1, "in the topic's colour");
    assert_eq!(h.lane_at(1, 2).map(|s| s.lane), Some(1));
    assert_eq!(h.lane_at(1, 1), None);
}

/// The line of the working changes is only dashed: what is merged is drawn over it down to HEAD's
/// newest commit, else the merge would seem to bring in uncommitted work.
#[test]
fn a_merge_of_heads_branch_is_drawn_down_to_its_newest_commit() {
    // main: 0 2 3 4; topic, checked out: 1 on 0, merged by 3 and again by 4.
    let repo = Repo {
        parents: vec![vec![], vec![0], vec![0], vec![2, 1], vec![3, 1]],
        tips: vec![4, 1],
        head: 1,
        stashes: Vec::new(),
        hidden: Vec::new(),
    };
    let loaded = repo.load_all();
    check(&loaded).unwrap();
    let h = loaded.history();
    let tip = h.place(1).unwrap().row;
    let joins = |child: usize| {
        let links = whole(&h);
        let merge = links
            .iter()
            .find(|l| l.kind == LinkKind::Merge && l.child == Some(child));
        merge.unwrap().joins
    };
    assert_eq!((h.wip_place().unwrap().row, tip), (0, 4));
    assert_eq!(joins(4), tip);
    // The lower merge meets the line of the higher one.
    assert_eq!(joins(3), h.place(3).unwrap().row + 1);
}

#[test]
fn a_line_to_a_hidden_branch_knows_where_it_started() {
    // main: 0 1; develop: 2 on 1; topic: 3 on 2. develop is hidden.
    let repo = Repo {
        parents: vec![vec![], vec![0], vec![1], vec![2]],
        tips: vec![1, 2, 3],
        head: 0,
        stashes: Vec::new(),
        hidden: vec![1],
    };
    let h = repo.load_all().history();
    let at = h.place(3).unwrap();
    let topic = h.lane_at(at.column, at.row).unwrap();
    assert_eq!(topic.hidden_base, Some(2));
    let main = h.place(1).unwrap();
    assert_eq!(h.lane_at(main.column, main.row).unwrap().hidden_base, None);
}

#[test]
fn a_merge_of_an_older_commit_goes_past_the_newer_ones() {
    // main: 0 1 5; topic: 2 3 4 on 1. The merge brings in 3, not the topic's newest commit.
    let repo = Repo {
        parents: vec![vec![], vec![0], vec![1], vec![2], vec![3], vec![1, 3]],
        tips: vec![5, 4],
        head: 0,
        stashes: Vec::new(),
        hidden: Vec::new(),
    };
    let loaded = repo.load_all();
    check(&loaded).unwrap();
    let h = loaded.history();
    let merge = *whole(&h)
        .iter()
        .find(|l| l.kind == LinkKind::Merge)
        .unwrap();
    assert_eq!(
        (merge.from.column, merge.to.column, merge.column),
        (0, 1, 2)
    );
    assert_eq!(
        h.lane_at(2, 2).map(|s| (s.lane, s.newest)),
        Some((1, Some(4)))
    );
}

#[test]
fn a_new_branch_without_commits_hangs_on_heads_commit() {
    let mut repo = Repo {
        parents: vec![vec![], vec![0], vec![1]],
        tips: vec![2, 0, 1],
        head: 2,
        stashes: Vec::new(),
        hidden: Vec::new(),
    };
    let h = repo.load_all().history();
    assert_eq!(h.wip_place(), Some(Place { row: 0, column: 1 }));
    let links = whole(&h);
    let wip = links.iter().find(|l| l.kind == LinkKind::Wip).unwrap();
    assert_eq!((wip.parent, wip.to), (Some(1), Place { row: 2, column: 0 }));
    // Its commit is not loaded: the line runs to the end.
    repo.head = 1;
    repo.tips[1] = 0;
    let h = repo.load(2, 2).history();
    let links = whole(&h);
    let wip = links.iter().find(|l| l.kind == LinkKind::Wip).unwrap();
    assert_eq!((wip.parent, wip.to.row), (None, 2));
    // A detached HEAD is known by the start of its id.
    let mut loaded = repo.load_all();
    loaded
        .commits
        .iter_mut()
        .for_each(|c| c.id.push_str("-long"));
    for c in &mut loaded.commits {
        c.parents.iter_mut().for_each(|p| p.push_str("-long"));
    }
    let h = loaded.history();
    assert_eq!(h.older(Node::Wip), Some(Node::Commit(0)));
}

#[test]
fn a_repository_without_commits_shows_the_working_changes() {
    let lanes = [Lane {
        name: "main".to_owned(),
        ..Lane::default()
    }];
    let h = History::new(HistoryInput {
        commits: &[],
        folds: &[],
        lanes: &lanes,
        visible: &[0],
        wip_lane: 0,
        head: None,
        stashes: &[],
    });
    assert_eq!(h.rows(), [Row::Wip]);
    assert_eq!(h.wip_place(), Some(Place { row: 0, column: 0 }));
    assert_eq!(whole(&h), []);
    // The start screen has no lanes either.
    assert_eq!(History::of(&initial_state(true)).rows(), []);
}

#[test]
fn folded_work_is_passed_by_a_line_and_stood_for_by_its_merge() {
    let commit = |id: &str, lane, seq, parents: &[&str]| Commit {
        id: id.to_owned(),
        lane,
        seq,
        parents: parents.iter().map(|p| (*p).to_owned()).collect(),
        ..Commit::default()
    };
    let folds = [Fold {
        merge: "m".to_owned(),
        name: "old".to_owned(),
        named: true,
        commits: vec![commit("f2", 0, 1, &["f1"]), commit("f1", 0, 1, &["a"])],
    }];
    // One made on the folded work, and one on a commit that is not loaded.
    let stashes = ["f1", "gone"].map(|base| Stash {
        base: base.to_owned(),
        msg: "a stash".to_owned(),
        files: Vec::new(),
    });
    let named = |name: &str| Lane {
        name: name.to_owned(),
        ..Lane::default()
    };
    let h = History::new(HistoryInput {
        commits: &[
            commit("a", 0, 0, &[]),
            commit("m", 0, 1, &["a", "f2"]),
            commit("t", 1, 2, &["f2"]),
        ],
        folds: &folds,
        lanes: &[named("main"), named("topic")],
        visible: &[0, 1],
        wip_lane: 0,
        head: None,
        stashes: &stashes,
    });
    // The stash stands above the merge that holds its commit.
    assert_eq!(
        h.rows(),
        [
            Row::Wip,
            Row::Commit(2),
            Row::Stash(0),
            Row::Commit(1),
            Row::Commit(0)
        ]
    );
    assert!(h.stash_column(0).is_some() && h.stash_column(1).is_none());
    let start = *whole(&h)
        .iter()
        .find(|l| l.kind == LinkKind::Start)
        .unwrap();
    assert_eq!((start.child, start.parent), (Some(2), Some(0)));
}

#[test]
fn the_demo_has_a_row_for_every_commit_and_follows_the_rules() {
    let s = initial_state(false);
    let h = History::of(&s);
    let loaded = Loaded {
        commits: s.commits.to_vec(),
        lanes: s.lanes.to_vec(),
        visible: s.visible_lanes(),
        head: s.head,
        head_id: String::new(),
        stashes: s.stashes.clone(),
    };
    assert_eq!(h.rows(), loaded.history().rows());
    assert_eq!(h.rows().len(), 1 + s.stashes.len() + s.commits.len());
    for (pos, c) in s.commits.iter().enumerate() {
        let column = h.place(pos).unwrap().column;
        if c.lane == demo::lane::MAIN {
            assert_eq!(column, 0, "main is at the far left");
        }
    }
    // Each demo lane keeps one column, and its times only go back.
    let times: Vec<i64> = h
        .rows()
        .iter()
        .filter_map(|r| match r {
            Row::Commit(pos) => Some(s.commits[*pos].committed_at()),
            _ => None,
        })
        .collect();
    assert!(times.is_sorted_by(|a, b| a > b), "{times:?}");
}

#[test]
fn hidden_and_solo_lanes_leave_no_gap() {
    let mut s = initial_state(false);
    s.solo = Some(demo::lane::DEVELOP);
    let h = History::of(&s);
    let commits = |h: &History| {
        h.rows()
            .iter()
            .filter(|r| matches!(r, Row::Commit(_)))
            .count()
    };
    let of_lane = |lane| s.commits.iter().filter(|c| c.lane == lane).count();
    assert_eq!(commits(&h), of_lane(demo::lane::DEVELOP));
    assert_eq!(h.rows()[0], Row::Wip, "HEAD is on develop");
    s.solo = Some(demo::lane::MAIN);
    let h = History::of(&s);
    assert_eq!(commits(&h), of_lane(demo::lane::MAIN));
    assert!(
        matches!(h.rows()[0], Row::Commit(_)),
        "HEAD's lane is hidden"
    );
    assert_eq!(h.wip_place(), None);
    assert_eq!(h.columns(), 1);
}

#[test]
fn branches_past_the_limit_share_columns() {
    let mut loaded = topics(200).load_all();
    // The branches past the 72 lanes share four, as the layout of a real repository does it.
    let first_shared = 72;
    for c in &mut loaded.commits {
        if c.lane >= first_shared {
            c.lane = first_shared + c.lane % 4;
        }
    }
    for lane in &mut loaded.lanes[first_shared..] {
        lane.kind = Some(LaneKind::Overflow);
    }
    let h = loaded.history();
    assert!(h.columns() <= SHARED_COLUMNS + 5, "{}", h.columns());
    // Whatever shares a column is of one lane.
    let mut lanes_at: HashMap<(usize, usize), usize> = HashMap::new();
    for link in whole(&h).iter().filter(|l| l.kind != LinkKind::Stash) {
        let (column, rows) = upright(link);
        for row in rows {
            assert_eq!(
                *lanes_at.entry((column, row)).or_insert(link.lane),
                link.lane
            );
        }
    }
}

#[test]
fn a_long_history_answers_for_a_screen_without_all_of_it() {
    // 100,000 commits: `main` and, on every tenth of its commits, a merged topic of two.
    let n = 100_000;
    let mut parents: Vec<Vec<usize>> = vec![Vec::new()];
    let mut main = 0;
    while parents.len() < n {
        let i = parents.len();
        if i.is_multiple_of(10) {
            parents.extend([vec![main], vec![i], vec![main, i + 1]]);
            main = i + 2;
        } else {
            parents.push(vec![main]);
            main = i;
        }
    }
    let repo = Repo {
        tips: vec![main, main],
        parents,
        head: 0,
        stashes: Vec::new(),
        hidden: Vec::new(),
    };
    let loaded = repo.load_all();
    let h = loaded.history();
    assert_eq!(h.rows().len(), loaded.commits.len() + 1);
    assert_eq!(h.columns(), 2);
    let middle = h.links_in(50_000, 50_030);
    assert!((30..60).contains(&middle.len()), "{}", middle.len());
}
