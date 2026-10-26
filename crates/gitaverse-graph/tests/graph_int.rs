//! The graph engine on real repositories: `git log` output turned into columnar batches (a
//! minimal stand-in for the git-parsers crate), stored, laid out and checked against git itself.
//! Port of `graph/graph.int.test.ts`. Every test runs real git in an `IsolatedGitEnv` and is
//! marked `#[ignore = "real-git"]`.

#![allow(
    clippy::disallowed_methods,
    clippy::disallowed_types,
    reason = "test code reads golden files, times runs and drives real git; the no-I/O rule \
              (clippy.toml) covers the library"
)]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::collections::{BTreeMap, HashMap};
use std::path::PathBuf;

use gitaverse_domain::{HeadKind, HeadState, ObjectFormat, Oid, Ref, RefName, RefObjectType};
use gitaverse_graph::{
    ColumnarBatch, CommitGraphStore, CommitGraphStoreOptions, EDGE_WORDS, Edge, EdgeKind,
    GraphFilters, GraphOrder, GraphStoreView, LaneLayout, LaneLayoutOptions, LaneRows,
    NearestBranchResolver, OwnedLaneRows, RefDecorator, RefVisibility, UNLOADED_ROW, read_edge,
    resolve_graph_query,
};
use gitaverse_kernel::CallOptions;
use gitaverse_test_support::git_env::IsolatedGitEnv;

#[allow(
    dead_code,
    reason = "shared with the unit tests; not every helper is used here"
)]
#[path = "../src/test_fixtures.rs"]
mod test_fixtures;

#[allow(
    dead_code,
    reason = "shared with the unit tests; not every helper is used here"
)]
#[path = "../src/test_invariants.rs"]
mod test_invariants;

use test_fixtures::{frozen_clock, snapshot_rows};
use test_invariants::{edge_continuity_violations, lane_uniqueness_violations};

/// A repository built step by step, remembering commit ids by label.
struct Repo {
    env: IsolatedGitEnv,
    path: PathBuf,
    labels: HashMap<String, String>,
}

impl Repo {
    fn new(sha256: bool) -> Self {
        let env = IsolatedGitEnv::new();
        let path = if sha256 {
            let path = env.root().join("repo");
            std::fs::create_dir_all(&path).unwrap();
            env.run_ok(&path, &["init", "-q", "--object-format=sha256"]);
            path
        } else {
            env.init_repo("repo")
        };
        Self {
            env,
            path,
            labels: HashMap::new(),
        }
    }

    fn git(&self, args: &[&str]) -> String {
        String::from_utf8(self.env.run_ok(&self.path, args).stdout).unwrap()
    }

    fn object_format(&self) -> ObjectFormat {
        if self.git(&["rev-parse", "--show-object-format"]).trim() == "sha256" {
            ObjectFormat::Sha256
        } else {
            ObjectFormat::Sha1
        }
    }

    fn label_head(&mut self, label: &str) {
        let oid = self.git(&["rev-parse", "HEAD"]).trim().to_owned();
        self.labels.insert(label.to_owned(), oid);
    }

    fn commit_as(
        &mut self,
        label: &str,
        files: &[(&str, &str)],
        message: Option<&str>,
        author: Option<&str>,
    ) -> &mut Self {
        for (path, content) in files {
            let target = self.path.join(path);
            std::fs::create_dir_all(target.parent().unwrap()).unwrap();
            std::fs::write(target, content).unwrap();
        }
        self.git(&["add", "-A"]);
        let mut args = vec![
            "commit",
            "-q",
            "--allow-empty",
            "-m",
            message.unwrap_or(label),
        ];
        let author_arg;
        if let Some(a) = author {
            author_arg = format!("--author={a}");
            args.push(&author_arg);
        }
        self.git(&args);
        self.label_head(label);
        self
    }

    fn commit(&mut self, label: &str, files: &[(&str, &str)]) -> &mut Self {
        self.commit_as(label, files, None, None)
    }

    fn run(&mut self, args: &[&str]) -> &mut Self {
        self.git(args);
        self
    }

    fn at(&self, label: &str) -> String {
        self.labels[label].clone()
    }

    fn oid(&self, label: &str) -> Oid {
        Oid::parse(&self.labels[label]).unwrap()
    }
}

fn hex_bytes(hex: &str) -> Vec<u8> {
    (0..hex.len() / 2)
        .map(|i| u8::from_str_radix(&hex[i * 2..i * 2 + 2], 16).unwrap())
        .collect()
}

struct LogRecord {
    oid: String,
    parents: Vec<String>,
}

const FORMAT: &str = "--format=%H%x1f%P%x1f%at%x1f%aN%x1f%aE%x1f%s";

/// `git log -z` in our graph format, as records and as one columnar batch.
fn log_batch(repo: &Repo, revs: &[&str], extra: &[&str]) -> (Vec<LogRecord>, ColumnarBatch) {
    let mut args = vec!["log", "-z", FORMAT];
    args.extend_from_slice(extra);
    args.extend_from_slice(revs);
    args.push("--");
    let out = repo.git(&args);
    let rows: Vec<Vec<&str>> = out
        .split('\0')
        .filter(|r| !r.is_empty())
        .map(|r| r.split('\x1f').collect())
        .collect();
    let format = repo.object_format();
    let mut batch = ColumnarBatch::empty(format);
    batch.parent_offsets.clear();
    let mut records = Vec::new();
    let mut parent_count = 0u32;
    for row in &rows {
        let oid = row[0];
        let parents: Vec<String> = row[1]
            .split(' ')
            .filter(|p| !p.is_empty())
            .map(str::to_owned)
            .collect();
        batch.oids.extend(hex_bytes(oid));
        batch.parent_offsets.push(parent_count);
        for p in &parents {
            batch.parent_oids.extend(hex_bytes(p));
            parent_count += 1;
        }
        batch.author_times.push(row[2].parse().unwrap());
        batch.author_names.push(row[3].to_owned());
        batch.author_emails.push(row[4].to_owned());
        batch.subjects.push(row[5].to_owned());
        batch.is_merge.push(parents.len() > 1);
        records.push(LogRecord {
            oid: oid.to_owned(),
            parents,
        });
    }
    batch.parent_offsets.push(parent_count);
    batch.count = rows.len();
    (records, batch)
}

fn refs_of(repo: &Repo) -> (Vec<Ref>, HeadState) {
    let out = repo.git(&[
        "for-each-ref",
        "--format=%(refname)%00%(objectname)%00%(objecttype)%00%(*objectname)%00%(HEAD)",
    ]);
    let refs = out
        .lines()
        .filter(|l| !l.is_empty())
        .map(|l| {
            let f: Vec<&str> = l.split('\0').collect();
            Ref {
                name: RefName::parse(f[0]).unwrap(),
                oid: Oid::parse(f[1]).unwrap(),
                object_type: match f[2] {
                    "tag" => RefObjectType::Tag,
                    "tree" => RefObjectType::Tree,
                    "blob" => RefObjectType::Blob,
                    _ => RefObjectType::Commit,
                },
                peeled: (!f[3].is_empty()).then(|| Oid::parse(f[3]).unwrap()),
                is_head: f[4] == "*",
                upstream: None,
                upstream_remote: None,
                track: None,
                worktree_path: None,
                annotation: None,
                ahead_behind_head: None,
            }
        })
        .collect();
    let head_oid = Oid::parse(repo.git(&["rev-parse", "HEAD"]).trim()).unwrap();
    let sym = repo.env.run(&repo.path, &["symbolic-ref", "-q", "HEAD"]);
    let head = if sym.code == 0 {
        HeadState {
            kind: HeadKind::Branch,
            ref_name: Some(RefName::parse(sym.stdout_text().trim()).unwrap()),
            oid: Some(head_oid),
        }
    } else {
        HeadState {
            kind: HeadKind::Detached,
            ref_name: None,
            oid: Some(head_oid),
        }
    };
    (refs, head)
}

fn new_store(format: ObjectFormat, initial_capacity: Option<usize>) -> CommitGraphStore {
    CommitGraphStore::new(CommitGraphStoreOptions {
        object_format: format,
        initial_capacity,
    })
}

fn layout(store: &CommitGraphStore, compact: bool) -> OwnedLaneRows {
    let mut l = LaneLayout::new(
        LaneLayoutOptions {
            compact,
            ..LaneLayoutOptions::default()
        },
        frozen_clock(),
    );
    smol::block_on(l.extend(store, 0, store.len(), &CallOptions::default()))
        .unwrap()
        .to_owned_rows()
}

fn history() -> Repo {
    let mut repo = Repo::new(false);
    repo.commit("a", &[("README.md", "hello\n")])
        .commit("b", &[("path with spaces/ü.txt", "x\n")])
        .run(&["checkout", "-q", "-b", "feature"])
        .commit_as(
            "f1",
            &[("f.txt", "1\n")],
            None,
            Some("Zoë Ünicode <zoe@example.com>"),
        )
        .commit_as("f2", &[("f.txt", "2\n")], Some("feat: 修正 🎉"), None)
        .run(&["checkout", "-q", "main"])
        .commit("c", &[("README.md", "hello world\n")])
        .run(&["branch", "t1"])
        .run(&["branch", "t2"])
        .run(&["checkout", "-q", "t1"])
        .commit("t1c", &[("t1.txt", "1\n")])
        .run(&["checkout", "-q", "t2"])
        .commit("t2c", &[("t2.txt", "1\n")])
        .run(&["checkout", "-q", "main"])
        .run(&["merge", "-q", "--no-ff", "-m", "m", "feature"]);
    repo.label_head("m");
    repo.run(&["merge", "-q", "-m", "octo", "t1", "t2"]);
    repo.label_head("octo");
    let (m, b, a) = (repo.at("m"), repo.at("b"), repo.at("a"));
    repo.run(&["tag", "-a", "-m", "release", "v1.0", &m])
        .run(&["tag", "light", &b])
        .run(&["checkout", "-q", "--orphan", "gh-pages"])
        .run(&["rm", "-rf", "-q", "."])
        .commit("g1", &[("index.html", "<p>\r\n")])
        .run(&["checkout", "-q", "main"])
        .run(&["branch", "old", &a]);
    repo
}

#[test]
#[ignore = "real-git"]
fn stores_git_log_rows_and_parents_exactly_as_git_reports_them() {
    let history = history();
    let (records, batch) = log_batch(&history, &["--branches", "--tags"], &["--topo-order"]);
    let mut store = new_store(ObjectFormat::Sha1, Some(4));
    store.append(&batch).unwrap();
    assert_eq!(store.len(), records.len());
    for (i, rec) in records.iter().enumerate() {
        assert_eq!(store.oid_at(i).unwrap().as_str(), rec.oid);
        let parents: Vec<String> = store
            .parents_of(i)
            .unwrap()
            .iter()
            .map(|&p| store.oid_at(p as usize).unwrap().to_string())
            .collect();
        assert_eq!(parents, rec.parents);
        assert_eq!(store.is_merge_at(i).unwrap(), rec.parents.len() > 1);
    }
    assert_eq!(store.pending_parents().len(), 0);
    let octo = store.index_of(&history.oid("octo")).unwrap();
    assert_eq!(store.parents_of(octo).unwrap().len(), 3);
    let f2 = store.index_of(&history.oid("f2")).unwrap();
    assert_eq!(store.subject_at(f2).unwrap(), "feat: 修正 🎉");
    let f1 = store.index_of(&history.oid("f1")).unwrap();
    assert_eq!(
        store
            .authors()
            .get(store.author_at(f1).unwrap())
            .unwrap()
            .name,
        "Zoë Ünicode"
    );
}

#[test]
#[ignore = "real-git"]
fn lays_out_topo_and_date_order_without_breaking_lane_invariants() {
    let history = history();
    for order in ["--topo-order", "--date-order"] {
        let (_, batch) = log_batch(&history, &["--branches", "--tags"], &[order]);
        let mut store = new_store(ObjectFormat::Sha1, None);
        store.append(&batch).unwrap();
        for compact in [false, true] {
            let rows = layout(&store, compact);
            assert_eq!(
                lane_uniqueness_violations(&rows.as_rows()),
                Vec::<String>::new()
            );
            assert_eq!(
                edge_continuity_violations(&store, &rows.as_rows()),
                Vec::<String>::new()
            );
        }
    }
}

#[test]
#[ignore = "real-git"]
fn pages_of_the_walk_n_skip_give_the_same_store_and_rows_as_one_walk() {
    let history = history();
    let revs = ["--branches", "--tags"];
    let mut whole = new_store(ObjectFormat::Sha1, None);
    whole
        .append(&log_batch(&history, &revs, &["--topo-order"]).1)
        .unwrap();
    let mut paged = new_store(ObjectFormat::Sha1, Some(2));
    let mut lay = LaneLayout::new(LaneLayoutOptions::default(), frozen_clock());
    for skip in (0..whole.len()).step_by(3) {
        let skip_arg = format!("--skip={skip}");
        let (_, page) = log_batch(&history, &revs, &["--topo-order", "-n", "3", &skip_arg]);
        paged.append(&page).unwrap();
        assert!(
            smol::block_on(lay.extend(&paged, 0, paged.len(), &CallOptions::default())).is_ok()
        );
    }
    assert_eq!(paged.len(), whole.len());
    assert_eq!(
        snapshot_rows(&lay.rows()),
        snapshot_rows(&layout(&whole, false).as_rows())
    );
}

#[test]
#[ignore = "real-git"]
fn prepends_new_commits_on_top_after_a_refresh_log_new_old() {
    let mut repo = Repo::new(false);
    repo.commit("a", &[("a.txt", "a\n")])
        .commit("b", &[("a.txt", "b\n")])
        .run(&["checkout", "-q", "-b", "side"])
        .commit("s", &[("s.txt", "s\n")])
        .run(&["checkout", "-q", "main"]);
    let old_tips: Vec<String> = repo
        .git(&["rev-parse", "main", "side"])
        .lines()
        .map(|t| format!("^{t}"))
        .collect();
    let mut store = new_store(ObjectFormat::Sha1, None);
    store
        .append(&log_batch(&repo, &["--branches"], &["--topo-order"]).1)
        .unwrap();
    let mut lay = LaneLayout::new(LaneLayoutOptions::default(), frozen_clock());
    smol::block_on(lay.extend(&store, 0, store.len(), &CallOptions::default())).unwrap();
    repo.run(&["merge", "--no-ff", "-q", "-m", "merge side", "side"])
        .run(&["commit", "--allow-empty", "-q", "-m", "after"]);
    let mut revs = vec!["--branches"];
    revs.extend(old_tips.iter().map(String::as_str));
    let (fresh_records, fresh) = log_batch(&repo, &revs, &["--topo-order"]);
    assert_eq!(fresh_records.len(), 2);
    store.prepend(&fresh).unwrap();
    let mut full = new_store(ObjectFormat::Sha1, None);
    full.append(&log_batch(&repo, &["--branches"], &["--topo-order"]).1)
        .unwrap();
    assert_eq!(store.len(), full.len());
    for r in 0..full.len() {
        assert_eq!(store.oid_at(r).unwrap(), full.oid_at(r).unwrap());
        assert_eq!(store.parents_of(r).unwrap(), full.parents_of(r).unwrap());
    }
    smol::block_on(lay.extend(&store, 0, store.len(), &CallOptions::default())).unwrap();
    assert_eq!(
        snapshot_rows(&lay.rows()),
        snapshot_rows(&layout(&full, false).as_rows())
    );
}

#[test]
#[ignore = "real-git"]
fn resolve_graph_query_tips_walk_exactly_the_commits_git_shows_for_the_same_refs() {
    let history = history();
    let (refs, head) = refs_of(&history);
    let r = |s: &str| RefName::parse(s).unwrap();
    let cases: Vec<(GraphFilters, Vec<&str>)> = vec![
        (
            GraphFilters::default(),
            vec!["HEAD", "--branches", "--tags"],
        ),
        (
            GraphFilters {
                hidden: vec![r("refs/heads/gh-pages")],
                hide_tags: true,
                ..GraphFilters::default()
            },
            vec!["HEAD", "main", "feature", "t1", "t2", "old"],
        ),
        (
            GraphFilters {
                soloed: vec![r("refs/heads/gh-pages")],
                ..GraphFilters::default()
            },
            vec!["gh-pages"],
        ),
        (
            GraphFilters {
                smart: true,
                ..GraphFilters::default()
            },
            vec!["main"],
        ),
    ];
    for (filters, revs) in cases {
        let q = resolve_graph_query(&filters, &refs, &head, GraphOrder::Topo, None);
        let include: Vec<String> = q.include.iter().map(ToString::to_string).collect();
        let mut ours_args = vec!["rev-list", "--topo-order"];
        ours_args.extend(include.iter().map(String::as_str));
        let mut ours: Vec<String> = history.git(&ours_args).lines().map(str::to_owned).collect();
        let mut theirs_args = vec!["rev-list", "--topo-order"];
        theirs_args.extend(revs);
        let mut theirs: Vec<String> = history
            .git(&theirs_args)
            .lines()
            .map(str::to_owned)
            .collect();
        ours.sort();
        theirs.sort();
        assert_eq!(ours, theirs);
    }
    // first-parent walk: merges keep their isMerge flag, side commits are left out
    let fp = resolve_graph_query(
        &GraphFilters {
            first_parent: true,
            ..GraphFilters::default()
        },
        &refs,
        &head,
        GraphOrder::Topo,
        None,
    );
    assert!(fp.first_parent);
    let (_, batch) = log_batch(&history, &["main"], &["--first-parent", "--topo-order"]);
    let mut store = new_store(ObjectFormat::Sha1, None);
    store.append(&batch).unwrap();
    assert_eq!(store.index_of(&history.oid("f1")), None);
    let m = store.index_of(&history.oid("m")).unwrap();
    assert!(store.is_merge_at(m).unwrap());
}

#[test]
#[ignore = "real-git"]
fn labels_refs_at_their_commits_annotated_tags_peeled() {
    let history = history();
    let (refs, head) = refs_of(&history);
    let labels = RefDecorator::new(Vec::new()).decorate(&refs, &head, &RefVisibility::all());
    let at = |label: &str| -> Vec<String> {
        labels
            .get(&history.oid(label))
            .map(|ls| {
                ls.iter()
                    .map(|l| {
                        if l.is_head {
                            format!("*{}", l.name)
                        } else {
                            l.name.clone()
                        }
                    })
                    .collect()
            })
            .unwrap_or_default()
    };
    assert_eq!(at("octo"), ["*main"]);
    assert_eq!(at("m"), ["v1.0"]);
    assert_eq!(at("f2"), ["feature"]);
    assert_eq!(at("a"), ["old"]);
}

#[test]
#[ignore = "real-git"]
fn the_nearest_branch_always_contains_the_commit_git_branch_contains() {
    let history = history();
    let (_, batch) = log_batch(&history, &["--branches"], &["--topo-order"]);
    let mut store = new_store(ObjectFormat::Sha1, None);
    store.append(&batch).unwrap();
    let (refs, _) = refs_of(&history);
    let mut tips: BTreeMap<usize, Vec<RefName>> = BTreeMap::new();
    for r in refs
        .iter()
        .filter(|r| r.name.as_str().starts_with("refs/heads/"))
    {
        let row = store.index_of(&r.oid).unwrap();
        tips.entry(row).or_default().push(r.name.clone());
    }
    let mut resolver =
        NearestBranchResolver::new(&store, tips.iter().map(|(row, n)| (*row, n.as_slice())));
    for row in 0..store.len() {
        let nearest = resolver.nearest(row).unwrap().cloned();
        let oid = store.oid_at(row).unwrap().to_string();
        let containing = history.git(&["branch", "--format=%(refname)", "--contains", &oid]);
        let containing: Vec<&str> = containing.lines().collect();
        assert!(
            nearest
                .as_ref()
                .is_some_and(|n| containing.contains(&n.as_str())),
            "row {row}: {nearest:?} not in {containing:?}"
        );
    }
    let mut nearest = |label: &str| {
        let row = store.index_of(&history.oid(label)).unwrap();
        resolver.nearest(row).unwrap().map(ToString::to_string)
    };
    assert_eq!(nearest("f1").as_deref(), Some("refs/heads/feature"));
    assert_eq!(nearest("t1c").as_deref(), Some("refs/heads/t1"));
    // c is on the first-parent lines of main (2 hops) and t1 (1 hop): the closer tip wins.
    assert_eq!(nearest("c").as_deref(), Some("refs/heads/t1"));
    assert_eq!(nearest("m").as_deref(), Some("refs/heads/main"));
}

#[test]
#[ignore = "real-git"]
fn works_on_a_sha256_repository() {
    let mut repo = Repo::new(true);
    repo.commit("a", &[("a.txt", "a\n")])
        .run(&["checkout", "-q", "-b", "x"])
        .commit("x1", &[("x.txt", "x\n")])
        .run(&["checkout", "-q", "main"])
        .commit("b", &[("a.txt", "b\n")])
        .run(&["merge", "-q", "--no-ff", "-m", "m", "x"]);
    repo.label_head("m");
    let (records, batch) = log_batch(&repo, &["--branches"], &["--topo-order"]);
    let mut store = new_store(ObjectFormat::Sha256, None);
    store.append(&batch).unwrap();
    assert_eq!(store.oid_at(0).unwrap().as_str().len(), 64);
    assert_eq!(store.oid_at(0).unwrap().as_str(), records[0].oid);
    assert_eq!(store.index_of(&repo.oid("m")), Some(0));
    let rows = layout(&store, false);
    assert_eq!(
        lane_uniqueness_violations(&rows.as_rows()),
        Vec::<String>::new()
    );
    assert_eq!(
        edge_continuity_violations(&store, &rows.as_rows()),
        Vec::<String>::new()
    );
}

/// Keeps the crate-root imports the shared fixture modules resolve through `crate::` in use.
#[test]
fn shared_fixture_imports_resolve() {
    let edges = [0u32; EDGE_WORDS];
    let e: Option<Edge> = read_edge(&edges, 0);
    assert_eq!(e.map(|e| e.kind), Some(EdgeKind::Parent));
    let rows = LaneRows {
        lane: &[],
        color: &[],
        edge_offsets: &[0],
        edges: &[],
    };
    assert_eq!(rows.len(), 0);
    assert_eq!(UNLOADED_ROW, u32::MAX);
}
