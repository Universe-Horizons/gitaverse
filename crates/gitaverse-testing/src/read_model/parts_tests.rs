//! Port of `read-model/read-model-parts.test.ts` (the `line diff` describe block is in
//! `internal/line_diff.rs`).

use std::collections::BTreeMap;

use futures_lite::future::block_on;
use gitaverse_domain::{
    Commit, ConfigEntry, ConfigScope, HeadKind, Identity, ObjectFormat, Oid, RefName, RepoPath,
    RepoRelativePath, Revspec, Signature, StatusCode, Worktree, WorktreeFlag,
};
use gitaverse_kernel::{CallOptions, ErrorCode};
use gitaverse_ports::{BlobReadOptions, Pathspec, PathspecMagic};

use super::commit_index::{CommitIndex, WalkOrder};
use super::from_snapshot::*;
use super::git_objects::{
    CommitObject, RawTreeEntry, TreeFile, blob_id, build_trees, commit_id, compare_tree_entries,
    format_offset, split_message, tree_id,
};
use super::pathspec::pathspec_matcher;
use super::*;

fn o() -> CallOptions {
    CallOptions::default()
}

fn rev(s: &str) -> Revspec {
    Revspec::parse(s).unwrap()
}

fn p(s: &str) -> RepoRelativePath {
    RepoRelativePath::parse(s).unwrap()
}

fn oid_of(c: char) -> Oid {
    Oid::parse(&c.to_string().repeat(40)).unwrap()
}

fn tree_files(entries: &[(&str, &str, Option<&str>)]) -> BTreeMap<String, TreeFile> {
    entries
        .iter()
        .map(|(path, content, mode)| {
            (
                (*path).to_owned(),
                TreeFile {
                    content: content.as_bytes().to_vec(),
                    mode: mode.map(str::to_owned),
                },
            )
        })
        .collect()
}

// --- git object ids ---------------------------------------------------------------------------

#[test]
fn match_well_known_git_ids() {
    assert_eq!(
        blob_id(ObjectFormat::Sha1, b"").as_str(),
        "e69de29bb2d1d6434b8b29ae775ad8c2e48c5391"
    );
    assert_eq!(
        blob_id(ObjectFormat::Sha1, b"hello\n").as_str(),
        "ce013625030ba8dba906f756967f9e9ca394464a"
    );
    assert_eq!(
        blob_id(ObjectFormat::Sha256, b"").as_str(),
        "473a0f4c3be8a93681a267e3b1e9a7dcda1185436fe141f7749120a303721813"
    );
    assert_eq!(
        tree_id(ObjectFormat::Sha1, &[]).as_str(),
        "4b825dc642cb6eb9a060e54bf8d69288fbee4904"
    );
    assert_eq!(
        tree_id(ObjectFormat::Sha256, &[]).as_str(),
        "6ef19b41225c5369f1c104d45d8d85efa9b057b53b14b4b9b939dd74decc5321"
    );
}

#[test]
fn a_tree_with_one_file_matches_git_mktree() {
    // printf 'hello\n' > hello.txt; git add hello.txt; git write-tree
    let trees = build_trees(
        ObjectFormat::Sha1,
        &tree_files(&[("hello.txt", "hello\n", None)]),
    );
    assert_eq!(
        trees[""].oid.as_str(),
        "aaa96ced2d9a1c8e72c56b253a0e2fe78393feb7"
    );
}

#[test]
fn orders_tree_entries_as_git_does_directories_compare_as_name_slash() {
    let e = |name: &str, mode: &str| RawTreeEntry {
        name: name.to_owned(),
        mode: mode.to_owned(),
        oid: Oid::parse(&"0".repeat(40)).unwrap(),
    };
    let mut sorted = [
        e("a.txt", "100644"),
        e("a", "40000"),
        e("a-b", "100644"),
        e("B", "100644"),
    ];
    sorted.sort_by(compare_tree_entries);
    let names: Vec<&str> = sorted.iter().map(|x| x.name.as_str()).collect();
    assert_eq!(names, ["B", "a-b", "a.txt", "a"]);
}

#[test]
fn builds_nested_trees_and_keeps_modes() {
    let trees = build_trees(
        ObjectFormat::Sha1,
        &tree_files(&[
            ("a/b/c.txt", "c", None),
            ("a/x.sh", "x", Some("100755")),
            ("top", "t", None),
        ]),
    );
    let keys: Vec<&str> = trees.keys().map(String::as_str).collect();
    assert_eq!(keys, ["", "a", "a/b"]);
    let a: Vec<String> = trees["a"]
        .entries
        .iter()
        .map(|x| format!("{} {}", x.mode, x.name))
        .collect();
    assert_eq!(a, ["40000 b", "100755 x.sh"]);
    let root: Vec<&str> = trees[""].entries.iter().map(|x| x.name.as_str()).collect();
    assert_eq!(root, ["a", "top"]);
}

#[test]
fn commit_ids_depend_on_every_field() {
    let sig = Signature {
        name: "A".into(),
        email: "a@x".into(),
        time: 1,
        offset_minutes: 0,
    };
    let tree = tree_id(ObjectFormat::Sha1, &[]);
    let base = |message: &str, author: &Signature, format: ObjectFormat| {
        commit_id(
            format,
            &CommitObject {
                tree: &tree,
                parents: &[],
                author,
                committer: &sig,
                message,
            },
        )
    };
    let id = base("m\n", &sig, ObjectFormat::Sha1);
    assert_eq!(id.as_str().len(), 40);
    assert_ne!(base("n\n", &sig, ObjectFormat::Sha1), id);
    let shifted = Signature {
        offset_minutes: -330,
        ..sig.clone()
    };
    assert_ne!(base("m\n", &shifted, ObjectFormat::Sha1), id);
    assert_eq!(base("m\n", &sig, ObjectFormat::Sha256).as_str().len(), 64);
}

#[test]
fn formats_offsets_and_splits_messages_like_s_b() {
    assert_eq!(format_offset(0), "+0000");
    assert_eq!(format_offset(-330), "-0530");
    assert_eq!(format_offset(60), "+0100");
    let split = |m: &str| {
        let s = split_message(m);
        (s.subject, s.body)
    };
    assert_eq!(split("subject\n"), ("subject".into(), String::new()));
    assert_eq!(
        split("\n\nfolded\nsubject\n\nbody 1\n\nbody 2\n\n"),
        ("folded subject".into(), "body 1\n\nbody 2".into())
    );
    assert_eq!(
        split("crlf\r\n\r\nbody\r\n"),
        ("crlf".into(), "body".into())
    );
    assert_eq!(split(""), (String::new(), String::new()));
}

// --- CommitIndex ------------------------------------------------------------------------------

fn c(id: char, parents: &[char], time: i64) -> Commit {
    let sig = Signature {
        name: "n".into(),
        email: "e".into(),
        time,
        offset_minutes: 0,
    };
    Commit {
        oid: oid_of(id),
        tree: oid_of('f'),
        parents: parents.iter().map(|x| oid_of(*x)).collect(),
        author: sig.clone(),
        committer: sig,
        subject: id.to_string(),
        body: String::new(),
        signature: None,
        trailers: None,
    }
}

/// a <- b <- d (merge of b and c), a <- c ; e is unrelated; parent 9 is missing (shallow).
fn sample() -> CommitIndex {
    CommitIndex::new(&[
        c('d', &['b', 'c'], 4),
        c('c', &['a'], 3),
        c('b', &['a'], 2),
        c('a', &['9'], 1),
        c('e', &[], 5),
    ])
}

fn sorted(set: std::collections::HashSet<Oid>) -> Vec<Oid> {
    let mut v: Vec<Oid> = set.into_iter().collect();
    v.sort_by(|a, b| a.as_str().cmp(b.as_str()));
    v
}

#[test]
fn ancestry_ignoring_missing_parents() {
    let index = sample();
    assert_eq!(index.len(), 5);
    let o = oid_of;
    assert_eq!(
        sorted(index.ancestors(&[o('d')], false)),
        [o('a'), o('b'), o('c'), o('d')]
    );
    assert_eq!(
        sorted(index.ancestors(&[o('d')], true)),
        [o('a'), o('b'), o('d')]
    );
    assert!(index.parents(&o('a'), false).is_empty());
    assert!(index.parents(&o('7'), false).is_empty());
    assert!(index.is_ancestor(&o('a'), &o('d')));
    assert!(!index.is_ancestor(&o('d'), &o('a')));
}

#[test]
fn merge_base_and_ahead_behind() {
    let index = sample();
    let o = oid_of;
    assert_eq!(index.merge_base(&o('b'), &o('c')), Some(o('a')));
    assert_eq!(index.merge_base(&o('d'), &o('c')), Some(o('c')));
    assert_eq!(index.merge_base(&o('d'), &o('e')), None);
    let ab = index.ahead_behind(&o('d'), &o('c'));
    assert_eq!((ab.ahead, ab.behind), (2, 0));
    let ab = index.ahead_behind(&o('b'), &o('c'));
    assert_eq!((ab.ahead, ab.behind), (1, 1));
}

#[test]
fn walks_with_children_before_parents_excluding_hidden_history() {
    let index = sample();
    let o = oid_of;
    assert_eq!(
        index.walk(&[o('d')], &[], WalkOrder::Date, false),
        [o('d'), o('c'), o('b'), o('a')]
    );
    assert_eq!(
        index.walk(&[o('d')], &[o('b')], WalkOrder::Date, false),
        [o('d'), o('c')]
    );
    assert_eq!(
        index.walk(&[o('d'), o('e')], &[], WalkOrder::Date, false)[0],
        o('e')
    );
    assert_eq!(
        index.walk(&[o('d')], &[], WalkOrder::Topo, false),
        [o('d'), o('b'), o('c'), o('a')]
    );
    assert!(
        index
            .walk(&[o('7')], &[], WalkOrder::Topo, false)
            .is_empty()
    );
    assert_eq!(index.by_prefix("ccc"), [o('c')]);
    assert_eq!(index.oids().len(), 5);
}

#[test]
fn criss_cross_merges_have_two_best_merge_bases_one_is_chosen_deterministically() {
    let cc = CommitIndex::new(&[
        c('1', &[], 1),
        c('2', &['1'], 2),
        c('3', &['1'], 3),
        c('4', &['2', '3'], 4),
        c('5', &['3', '2'], 5),
    ]);
    assert_eq!(cc.merge_base(&oid_of('4'), &oid_of('5')), Some(oid_of('3')));
}

// --- pathspecMatcher --------------------------------------------------------------------------

#[test]
fn literal_glob_exclude_icase_top_level_and_dot() {
    let lit = |s: &str| Pathspec::new(s);
    let magic = Pathspec::with_magic;
    assert!(pathspec_matcher(&[])("x"));
    let literal = pathspec_matcher(&[lit("src/*.ts")]);
    assert!(literal("src/*.ts"));
    assert!(!literal("src/a.ts"));
    let glob = pathspec_matcher(&[magic("src/*.ts", PathspecMagic::Glob)]);
    assert!(glob("src/a.ts"));
    assert!(!glob("src/deep/a.ts"));
    let deep = pathspec_matcher(&[magic("src/**/a?.ts", PathspecMagic::Glob)]);
    assert!(deep("src/x/y/ab.ts"));
    assert!(deep("src/ab.ts"));
    let dir = pathspec_matcher(&[lit("docs/")]);
    assert!(dir("docs/a.md"));
    assert!(!dir("docs2/a.md"));
    let ex = pathspec_matcher(&[magic("vendor", PathspecMagic::Exclude)]);
    assert!(!ex("vendor/x"));
    assert!(ex("src/x"));
    assert!(pathspec_matcher(&[lit(".")])("anything/at/all"));
    assert!(pathspec_matcher(&[magic("README", PathspecMagic::Icase)])(
        "readme"
    ));
    assert!(pathspec_matcher(&[magic("a b/(x)", PathspecMagic::Glob)])(
        "a b/(x)/f"
    ));
}

// --- scenarioBuilder --------------------------------------------------------------------------

#[test]
fn is_deterministic_and_computes_consistent_ids() {
    let make = || {
        ScenarioBuilder::new()
            .commit("a", files(&[("x.txt", "x\n")]))
            .commit(
                "b",
                ScenarioCommit::new().delete("x.txt").file("y/z.txt", "z\n"),
            )
    };
    let one = make();
    let two = make();
    assert_eq!(one.oid("b"), two.oid("b"));
    let data = one.build();
    let b = data.commits.iter().find(|c| c.oid == one.oid("b")).unwrap();
    assert_eq!(b.parents, [one.oid("a")]);
    assert_eq!(
        data.blobs.get(&blob_key(one.oid("b").as_str(), "y/z.txt")),
        Some(&b"z\n".to_vec())
    );
    assert_eq!(
        data.blobs.get(&blob_key(one.oid("b").as_str(), "x.txt")),
        None
    );
    let tree = build_trees(ObjectFormat::Sha1, &tree_files(&[("y/z.txt", "z\n", None)]));
    assert_eq!(b.tree, tree[""].oid);
}

#[test]
fn an_empty_builder_is_an_unborn_main_branch() {
    let data = ScenarioBuilder::new().build();
    assert_eq!(data.status.head.kind, HeadKind::Unborn);
    assert_eq!(
        data.status.head.ref_name.as_ref().map(RefName::as_str),
        Some("refs/heads/main")
    );
    assert_eq!(data.status.head.oid, None);
    assert!(data.refs.is_empty());
    assert_eq!(
        data.worktrees,
        [Worktree {
            path: RepoPath::parse("/repo").unwrap(),
            head: None,
            branch: Some(RefName::parse("refs/heads/main").unwrap()),
            is_bare: false,
            is_detached: false,
            locked: None,
            prunable: None,
            is_main: true,
        }]
    );
    assert_eq!(data.repo.git_dir.as_str(), "/repo/.git");
    assert!(!data.repo.is_bare);
    assert_eq!(data.repo.object_format, ObjectFormat::Sha1);
}

#[test]
fn honours_options_id_path_initial_branch_identity_and_start_time() {
    let b = ScenarioBuilder::with_options(ScenarioBuilderOptions {
        id: Some("my-id".into()),
        path: Some("/work/My Repo".into()),
        initial_branch: Some("trunk".into()),
        identity: Some(Identity::new("Ann", "ann@x")),
        start_time: Some(100),
        ..ScenarioBuilderOptions::default()
    })
    .commit("a", ScenarioCommit::new());
    let data = b.build();
    assert_eq!(data.repo.id.as_str(), "my-id");
    assert_eq!(data.repo.git_dir.as_str(), "/work/My Repo/.git");
    assert_eq!(data.refs[0].name.as_str(), "refs/heads/trunk");
    assert_eq!(
        data.commits[0].author,
        Signature {
            name: "Ann".into(),
            email: "ann@x".into(),
            time: 100,
            offset_minutes: 0
        }
    );
}

fn panic_text(f: impl FnOnce()) -> String {
    let err = std::panic::catch_unwind(std::panic::AssertUnwindSafe(f)).unwrap_err();
    err.downcast_ref::<String>()
        .cloned()
        .or_else(|| err.downcast_ref::<&str>().map(|s| (*s).to_owned()))
        .unwrap_or_default()
}

#[test]
fn rejects_duplicate_labels_and_unknown_revisions() {
    let b = ScenarioBuilder::new().commit("a", ScenarioCommit::new());
    assert!(
        panic_text(|| {
            let _ = b.clone().commit("a", ScenarioCommit::new());
        })
        .contains("duplicate label")
    );
    assert!(
        panic_text(|| {
            let _ = b.clone().branch("x", Some("nope"), false);
        })
        .contains("unknown revision")
    );
    assert!(
        panic_text(|| {
            b.oid("nope");
        })
        .contains("unknown label")
    );
    let empty = ScenarioBuilder::new;
    assert!(
        panic_text(|| {
            let _ = empty().branch("x", None, false);
        })
        .contains("needs a commit")
    );
    assert!(
        panic_text(|| {
            let _ = empty().tag("x", None, None);
        })
        .contains("needs a commit")
    );
    assert!(
        panic_text(|| {
            let _ = empty().merge("m", &["x"], None);
        })
        .contains("needs a commit")
    );
    assert!(
        panic_text(|| {
            let _ = empty().stash(None, Vec::new());
        })
        .contains("needs a commit")
    );
    assert!(
        panic_text(|| {
            let _ = empty().remote_branch("o", "x", None);
        })
        .contains("needs a commit")
    );
}

#[test]
fn detached_head_octopus_merges_explicit_parents_and_linked_worktrees() {
    let b = ScenarioBuilder::new()
        .commit("a", ScenarioCommit::new())
        .branch("x", None, false)
        .branch("y", None, false)
        .commit("b", ScenarioCommit::new())
        .merge("oct", &["x", "y"], Some("Octopus"))
        .commit("orphan", ScenarioCommit::new().parents(&[]))
        .checkout("a")
        .linked_worktree("/wt/one", Some("x"), None, None)
        .linked_worktree("/wt/two", None, Some("b"), Some("usb drive"))
        .linked_worktree("/wt/three", None, None, Some(""));
    let data = b.build();
    assert_eq!(data.status.head.kind, HeadKind::Detached);
    assert_eq!(data.status.head.oid, Some(b.oid("a")));
    let octopus = data
        .commits
        .iter()
        .find(|c| c.subject == "Octopus")
        .unwrap();
    assert_eq!(octopus.parents.len(), 3);
    let orphan = data.commits.iter().find(|c| c.subject == "orphan").unwrap();
    assert!(orphan.parents.is_empty());
    let summary: Vec<(String, Option<String>, bool, Option<WorktreeFlag>)> = data
        .worktrees
        .iter()
        .map(|w| {
            (
                w.path.as_str().to_owned(),
                w.branch.as_ref().map(|b| b.as_str().to_owned()),
                w.is_detached,
                w.locked.clone(),
            )
        })
        .collect();
    assert_eq!(
        summary,
        [
            ("/repo".to_owned(), None, true, None),
            (
                "/wt/one".to_owned(),
                Some("refs/heads/x".to_owned()),
                false,
                None
            ),
            (
                "/wt/two".to_owned(),
                None,
                true,
                Some(WorktreeFlag {
                    reason: Some("usb drive".into())
                })
            ),
            (
                "/wt/three".to_owned(),
                None,
                true,
                Some(WorktreeFlag::default())
            ),
        ]
    );
    let x = data
        .refs
        .iter()
        .find(|r| r.name.as_str() == "refs/heads/x")
        .unwrap();
    assert_eq!(x.worktree_path.as_deref(), Some("/wt/one"));
}

#[test]
fn upstream_tracking_ahead_behind_and_gone() {
    let data = ScenarioBuilder::new()
        .commit("a", ScenarioCommit::new())
        .remote_branch("origin", "main", None)
        .commit("b", ScenarioCommit::new())
        .upstream("main", "origin", None)
        .branch("lost", None, false)
        .upstream("lost", "origin", Some("deleted"))
        .build();
    let main = data
        .refs
        .iter()
        .find(|r| r.name.as_str() == "refs/heads/main")
        .unwrap();
    let track = main.track.unwrap();
    assert_eq!((track.ahead, track.behind, track.gone), (1, 0, None));
    assert_eq!(main.upstream_remote.as_deref(), Some("origin"));
    let up = data.status.upstream.as_ref().unwrap();
    assert_eq!(
        (up.ref_name.as_str(), up.ahead, up.behind),
        ("refs/remotes/origin/main", 1, 0)
    );
    let lost = data
        .refs
        .iter()
        .find(|r| r.name.as_str() == "refs/heads/lost")
        .unwrap();
    let track = lost.track.unwrap();
    assert_eq!((track.ahead, track.behind, track.gone), (0, 0, Some(true)));
}

#[test]
fn stashes_resolve_and_diff_through_the_read_model() {
    let b = ScenarioBuilder::new()
        .commit("a", files(&[("f.txt", "1\n")]))
        .stash(None, changes(&[("f.txt", Some("2\n"))]));
    let data = b.build();
    let m = InMemoryReadModel::new(&data);
    let s = &data.stashes[0];
    let re = regex::Regex::new("^WIP on main: [0-9a-f]{7} a$").unwrap();
    assert!(re.is_match(&s.message), "{}", s.message);
    let parse = |r: &str| block_on(m.log.rev_parse(&data.repo, &rev(r), &o()));
    assert_eq!(parse("stash@{0}^1").unwrap(), b.oid("a"));
    assert_eq!(parse("stash@{0}^2").unwrap(), s.index_oid);
    assert_eq!(parse("stash@{0}^2^").unwrap(), b.oid("a"));
    assert_eq!(
        parse("stash@{0}^4").unwrap_err().code(),
        ErrorCode::UnknownRevision
    );
    let blob = block_on(m.blob.read(
        &data.repo,
        &rev("stash@{0}"),
        &p("f.txt"),
        &BlobReadOptions::default(),
        &o(),
    ))
    .unwrap();
    assert_eq!(blob.bytes, b"2\n");
}

#[test]
fn derives_status_entries_from_index_and_worktree_overlays() {
    let data = ScenarioBuilder::new()
        .commit(
            "a",
            files(&[("keep.txt", "k\n"), ("gone.txt", "g\n"), ("mod.txt", "m\n")]),
        )
        .index(changes(&[("gone.txt", None), ("added.txt", Some("a\n"))]))
        .index(changes(&[("mod.txt", Some("m2\n"))]))
        .worktree(changes(&[("added.txt", None), ("new.txt", Some("n\n"))]))
        .build();
    let lines: Vec<String> = data
        .status
        .entries
        .iter()
        .map(|e| {
            format!(
                "{}{} {} {}",
                e.index.as_char(),
                e.worktree.as_char(),
                e.path,
                e.modes.worktree
            )
        })
        .collect();
    assert_eq!(
        lines,
        [
            "AD added.txt 000000",
            "D. gone.txt 000000",
            "M. mod.txt 100644",
            "?? new.txt 000000"
        ]
    );
    assert_eq!(
        data.index.as_ref().unwrap().get("mod.txt"),
        Some(&b"m2\n".to_vec())
    );
    assert_eq!(data.status.entries[3].index, StatusCode::Untracked);
}

// --- scenarioFromSnapshot ---------------------------------------------------------------------

fn hex(c: char) -> String {
    c.to_string().repeat(40)
}

fn person(name: &str, email: &str, time: i64) -> SnapshotPerson {
    SnapshotPerson {
        name: name.into(),
        email: email.into(),
        time,
    }
}

fn snapshot() -> FixtureSnapshot {
    FixtureSnapshot {
        object_format: ObjectFormat::Sha1,
        bare: false,
        shallow: true,
        state: SnapshotState {
            head: SnapshotHead {
                kind: "branch".into(),
                ref_name: Some("refs/heads/main".into()),
                oid: Some(hex('b')),
            },
            refs: [
                ("refs/heads/main", hex('b')),
                ("refs/heads/feature", hex('a')),
                ("refs/tags/v1", hex('c')),
                ("refs/tags/light", hex('a')),
                ("refs/stash", hex('d')),
            ]
            .into_iter()
            .map(|(k, v)| (k.to_owned(), v))
            .collect(),
        },
        commits: vec![
            SnapshotCommit {
                oid: hex('b'),
                parents: vec![hex('a')],
                tree: hex('e'),
                author: person("A", "a@x", 20),
                committer: person("C", "c@x", 21),
                message: "Second\n\nBody text\n".into(),
            },
            SnapshotCommit {
                oid: hex('a'),
                parents: vec![],
                tree: hex('e'),
                author: person("A", "a@x", 10),
                committer: person("A", "a@x", 10),
                message: "First\n".into(),
            },
        ],
        tags: vec![
            SnapshotTag {
                name: "v1".into(),
                oid: hex('c'),
                target: hex('a'),
                annotated: true,
            },
            SnapshotTag {
                name: "light".into(),
                oid: hex('a'),
                target: hex('a'),
                annotated: false,
            },
        ],
        stashes: vec![SnapshotStash {
            ref_name: "stash@{0}".into(),
            oid: hex('d'),
            message: "On main: wip".into(),
        }],
        worktrees: vec![
            SnapshotWorktree {
                path: "/tmp/repo".into(),
                head: Some(hex('b')),
                branch: Some("refs/heads/main".into()),
                detached: false,
                bare: false,
                locked: false,
            },
            SnapshotWorktree {
                path: "/tmp/wt".into(),
                head: Some(hex('a')),
                branch: None,
                detached: true,
                bare: false,
                locked: true,
            },
        ],
    }
}

fn location(path: &str, git_dir: &str) -> SnapshotLocation {
    SnapshotLocation {
        path: path.into(),
        git_dir: git_dir.into(),
        common_dir: git_dir.into(),
    }
}

#[test]
fn converts_commits_refs_annotated_tags_peeled_head_and_worktrees() {
    let data = scenario_from_snapshot(
        &snapshot(),
        &location("/tmp/repo", "/tmp/repo/.git"),
        FromSnapshotOptions::default(),
    );
    assert_eq!(data.repo.id.as_str(), "fixture:/tmp/repo/.git");
    assert_eq!(
        data.repo.worktree.as_ref().map(RepoPath::as_str),
        Some("/tmp/repo")
    );
    assert!(data.repo.is_shallow);
    assert_eq!(data.repo.object_format, ObjectFormat::Sha1);
    assert_eq!(data.commits[0].subject, "Second");
    assert_eq!(data.commits[0].body, "Body text");
    assert_eq!(
        data.commits[0].committer,
        Signature {
            name: "C".into(),
            email: "c@x".into(),
            time: 21,
            offset_minutes: 0
        }
    );
    let names: Vec<&str> = data.refs.iter().map(|r| r.name.as_str()).collect();
    assert_eq!(
        names,
        [
            "refs/heads/feature",
            "refs/heads/main",
            "refs/stash",
            "refs/tags/light",
            "refs/tags/v1"
        ]
    );
    let v1 = data
        .refs
        .iter()
        .find(|r| r.name.as_str() == "refs/tags/v1")
        .unwrap();
    assert_eq!(v1.object_type, gitaverse_domain::RefObjectType::Tag);
    assert_eq!(v1.peeled, Some(oid_of('a')));
    assert!(
        data.refs
            .iter()
            .find(|r| r.name.as_str() == "refs/heads/main")
            .unwrap()
            .is_head
    );
    assert_eq!(data.status.head.kind, HeadKind::Branch);
    assert_eq!(data.status.head.oid, Some(oid_of('b')));
    assert_eq!(data.status.stash_count, Some(1));
    assert_eq!(data.worktrees.len(), 2);
    assert!(data.worktrees[0].is_main);
    assert_eq!(
        data.worktrees[0].branch.as_ref().map(RefName::as_str),
        Some("refs/heads/main")
    );
    assert_eq!(data.worktrees[1].locked, Some(WorktreeFlag::default()));
    assert!(data.worktrees[1].is_detached && !data.worktrees[1].is_main);
    // Stash commit not in the snapshot: base and index fall back to the null oid.
    let stash = &data.stashes[0];
    assert_eq!(stash.index, 0);
    assert_eq!(stash.base_oid.as_str(), "0".repeat(40));
    assert_eq!(stash.message, "On main: wip");
}

#[test]
fn accepts_supplied_blobs_config_status_stashes_and_ref_overrides() {
    let options = FromSnapshotOptions {
        id: Some("custom".into()),
        blobs: [(blob_key(&hex('b'), "a.txt"), b"A\n".to_vec())]
            .into_iter()
            .collect(),
        config: vec![ConfigEntry {
            key: "user.name".into(),
            value: "x".into(),
            scope: ConfigScope::Local,
            origin: "file:.git/config".into(),
        }],
        status: StatusPatch {
            truncated: Some(true),
            ..StatusPatch::default()
        },
        stashes: Some(Vec::new()),
        ref_overrides: [(
            "refs/heads/main".to_owned(),
            RefPatch {
                upstream: Some(RefName::parse("refs/remotes/origin/main").unwrap()),
                ..RefPatch::default()
            },
        )]
        .into_iter()
        .collect(),
    };
    let data = scenario_from_snapshot(
        &snapshot(),
        &location("/tmp/repo", "/tmp/repo/.git"),
        options,
    );
    assert_eq!(data.repo.id.as_str(), "custom");
    assert!(data.status.truncated);
    assert_eq!(data.status.stash_count, None);
    let main = data
        .refs
        .iter()
        .find(|r| r.name.as_str() == "refs/heads/main")
        .unwrap();
    assert_eq!(
        main.upstream.as_ref().map(RefName::as_str),
        Some("refs/remotes/origin/main")
    );
    let m = InMemoryReadModel::new(&data);
    assert_eq!(
        block_on(m.config.get(&data.repo, "user.name", &o()))
            .unwrap()
            .as_deref(),
        Some("x")
    );
    let blob = block_on(m.blob.read(
        &data.repo,
        &rev("HEAD"),
        &p("a.txt"),
        &BlobReadOptions::default(),
        &o(),
    ))
    .unwrap();
    assert_eq!(blob.bytes, b"A\n");
}

#[test]
fn bare_and_unborn_snapshots() {
    let mut bare_snapshot = snapshot();
    bare_snapshot.bare = true;
    bare_snapshot.state = SnapshotState {
        head: SnapshotHead {
            kind: "unborn".into(),
            ref_name: Some("refs/heads/main".into()),
            oid: None,
        },
        refs: BTreeMap::new(),
    };
    bare_snapshot.commits.clear();
    bare_snapshot.tags.clear();
    bare_snapshot.stashes.clear();
    bare_snapshot.worktrees.clear();
    let bare = scenario_from_snapshot(
        &bare_snapshot,
        &location("C:\\srv\\r.git", "C:\\srv\\r.git"),
        FromSnapshotOptions::default(),
    );
    assert_eq!(bare.repo.worktree, None);
    assert_eq!(bare.status.head.kind, HeadKind::Unborn);
    assert_eq!(
        bare.status.head.ref_name.as_ref().map(RefName::as_str),
        Some("refs/heads/main")
    );
    let mut odd_snapshot = snapshot();
    odd_snapshot.state.head = SnapshotHead {
        kind: "weird".into(),
        ..SnapshotHead::default()
    };
    let odd = scenario_from_snapshot(
        &odd_snapshot,
        &location("/a b", "/a b/.git"),
        FromSnapshotOptions::default(),
    );
    assert_eq!(odd.status.head.kind, HeadKind::Unborn);
    assert_eq!(odd.repo.id.as_str(), "fixture:/a_b/.git");
}

#[test]
fn snapshots_deserialise_from_the_typescript_json_shape() {
    // Rust-only: the snapshot types read the camelCase JSON of git-fixtures' `snapshot()`.
    let json = serde_json::json!({
        "objectFormat": "sha1",
        "bare": false,
        "shallow": false,
        "state": { "head": { "kind": "branch", "ref": "refs/heads/main", "oid": hex('a') }, "refs": {} },
        "commits": [],
        "tags": [],
        "stashes": [{ "ref": "stash@{0}", "oid": hex('d'), "message": "m" }],
        "worktrees": []
    });
    let snap: FixtureSnapshot = serde_json::from_value(json).unwrap();
    assert_eq!(snap.state.head.ref_name.as_deref(), Some("refs/heads/main"));
    assert_eq!(snap.stashes[0].ref_name, "stash@{0}");
}

#[test]
fn blob_oid_matches_git_hash_object() {
    // Rust-only public helper.
    assert_eq!(
        blob_oid(ObjectFormat::Sha1, b"hello\n").as_str(),
        "ce013625030ba8dba906f756967f9e9ca394464a"
    );
}
