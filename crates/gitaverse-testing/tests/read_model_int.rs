//! Port of `read-model/in-memory-read-model.int.test.ts`: the in-memory read model against
//! real git (isolated fixture environment).
//!
//! - the smoke read contract bound to `InMemoryReadModel` built from a fixture snapshot;
//! - object ids computed by `ScenarioBuilder` equal real git's for the same recipe;
//! - ls-tree/blob ids, commit diffs (numstat) and walk orders agree with git on fixture
//!   scenarios.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;

use std::collections::HashMap;

use common::{Fixture, text};
use futures_lite::StreamExt;
use futures_lite::future::block_on;
use gitaverse_domain::{DiffOptions, ObjectFormat, Oid, Revspec};
use gitaverse_git_fixtures::{
    CommitOptions, SCENARIO_NAMES, ScenarioName, StashOptions, TagOptions, WorktreeOptions,
};
use gitaverse_graph::GraphOrder;
use gitaverse_kernel::CallOptions;
use gitaverse_ports::{CommitQuery, CommitRefs, DiffSpec, GraphQuery, RefListOptions};
use gitaverse_testing::contract::{ContractScenarioName, ContractSubject};
use gitaverse_testing::read_model::{
    InMemoryReadModel, ScenarioBuilder, ScenarioBuilderOptions, ScenarioCommit, blob_oid, files,
};

fn o() -> CallOptions {
    CallOptions::default()
}

fn rev(s: &str) -> Revspec {
    Revspec::parse(s).unwrap()
}

gitaverse_testing::read_engine_smoke_contract!(
    #[ignore = "real-git"]
    in_memory_repo_fixture_snapshot,
    |scenario: ContractScenarioName| async move {
        let name = SCENARIO_NAMES
            .into_iter()
            .find(|n| n.as_str() == scenario.as_str())
            .unwrap();
        let fixture = Fixture::scenario(name);
        let data = fixture.scenario_data();
        let model = InMemoryReadModel::new(&data);
        ContractSubject::new(model.engine(), data.repo.clone(), ()).with_dispose(move || {
            drop(fixture);
            std::future::ready(())
        })
    }
);

#[test]
#[ignore = "real-git"]
fn for_the_basic_history_commits_trees_nested_directories() {
    let repo = Fixture::scenario(ScenarioName::Basic);
    let b = ScenarioBuilder::new()
        .commit(
            "a",
            files(&[("README.md", "hello\n"), ("src/index.ts", "export {};\n")]),
        )
        .commit("b", files(&[("README.md", "hello world\n")]))
        .commit("c", files(&[("docs/guide.md", "# Guide\n")]));
    for label in ["a", "b", "c"] {
        assert_eq!(b.oid(label).as_str(), repo.oid(label), "{label}");
    }
    for c in b.build().commits {
        let tree = text(&repo.git(&["rev-parse", &format!("{}^{{tree}}", c.oid)]));
        assert_eq!(c.tree.as_str(), tree.trim());
    }
}

#[test]
#[ignore = "real-git"]
fn for_unicode_spaces_deletions_and_multi_paragraph_messages() {
    let entries: [(&str, &[u8]); 6] = [
        ("café.txt", b"accent\n"),
        ("日本語/ファイル.md", b"japanese\n"),
        ("with space/file name.txt", b"spaces\r\nand crlf\r\n"),
        ("emoji-😀.txt", b"emoji\n"),
        ("no-eol.txt", b"no final newline"),
        ("empty.txt", b""),
    ];
    let message = "Subject line\n\nBody paragraph one.\n\nBody two.";
    let repo = Fixture::build(|b| {
        b.commit("one", CommitOptions::with_files(entries).message(message))
            .commit(
                "two",
                CommitOptions::with_files([("café.txt", "changed\n")]).remove("empty.txt"),
            )
    });
    let b = ScenarioBuilder::new()
        .commit("one", files(&entries).message(message))
        .commit(
            "two",
            ScenarioCommit::new()
                .file("café.txt", "changed\n")
                .delete("empty.txt"),
        );
    assert_eq!(b.oid("one").as_str(), repo.oid("one"));
    assert_eq!(b.oid("two").as_str(), repo.oid("two"));
}

#[test]
#[ignore = "real-git"]
fn for_sha256_repositories() {
    let repo = Fixture::scenario(ScenarioName::Sha256);
    let b = ScenarioBuilder::with_options(ScenarioBuilderOptions {
        object_format: Some(ObjectFormat::Sha256),
        ..ScenarioBuilderOptions::default()
    })
    .commit("a", files(&[("README.md", "hello\n")]))
    .commit("b", files(&[("README.md", "hello world\n")]));
    assert_eq!(b.oid("b").as_str(), repo.oid("b"));
    assert_eq!(b.oid("b").as_str().len(), 64);
}

#[test]
#[ignore = "real-git"]
fn blob_ids_and_ls_tree_of_every_commit_unicode_paths() {
    let repo = Fixture::scenario(ScenarioName::UnicodePaths);
    let data = repo.scenario_data();
    let m = InMemoryReadModel::new(&data);
    for c in &data.commits {
        let listing = repo.git(&["ls-tree", "-z", c.oid.as_str()]);
        let real: Vec<String> = listing
            .split(|b| *b == 0)
            .filter(|r| !r.is_empty())
            .map(|rec| {
                let rec = String::from_utf8(rec.to_vec()).unwrap();
                let (meta, path) = rec.split_once('\t').unwrap();
                format!("{meta} {path}")
            })
            .collect();
        let fake: Vec<String> =
            block_on(m.blob.ls_tree(&data.repo, &rev(c.oid.as_str()), None, &o()))
                .unwrap()
                .into_iter()
                .map(|e| {
                    let kind = serde_json::to_value(e.entry_type).unwrap();
                    format!("{} {} {} {}", e.mode, kind.as_str().unwrap(), e.oid, e.path)
                })
                .collect();
        assert_eq!(fake, real);
        // The commit's tree id is the root tree id the fake computes.
        let tree = text(&repo.git(&["rev-parse", &format!("{}^{{tree}}", c.oid)]));
        assert_eq!(c.tree.as_str(), tree.trim());
    }
    for (key, bytes) in &data.blobs {
        let (oid, path) = key.split_once(':').unwrap();
        let real = text(&repo.git(&["rev-parse", &format!("{oid}:{path}")]));
        assert_eq!(
            blob_oid(data.repo.object_format, bytes).as_str(),
            real.trim()
        );
    }
}

#[test]
#[ignore = "real-git"]
fn commit_numstat_matches_git_diff_tree_numstat_renames_binary_unicode() {
    for name in [
        ScenarioName::Renames,
        ScenarioName::Binary,
        ScenarioName::UnicodePaths,
        ScenarioName::Basic,
        ScenarioName::Crlf,
    ] {
        let repo = Fixture::scenario(name);
        let data = repo.scenario_data();
        let m = InMemoryReadModel::new(&data);
        for c in &data.commits {
            let out = repo.git(&[
                "-c",
                "core.quotepath=off",
                "diff-tree",
                "--root",
                "-r",
                "-M100%",
                "--no-commit-id",
                "--numstat",
                "-z",
                c.oid.as_str(),
            ]);
            // -z numstat: "<add>\t<del>\t<path>\0" or "<add>\t<del>\t\0<old>\0<new>\0".
            let stdout = String::from_utf8(out).unwrap();
            let parts: Vec<&str> = stdout.split('\0').collect();
            let mut real = Vec::new();
            let mut i = 0;
            while i < parts.len() {
                let rec = parts[i];
                i += 1;
                if rec.is_empty() {
                    continue;
                }
                let fields: Vec<&str> = rec.splitn(3, '\t').collect();
                let (add, del, path) = (fields[0], fields[1], fields.get(2).copied().unwrap_or(""));
                if path.is_empty() {
                    let (from, to) = (parts[i], parts[i + 1]);
                    i += 2;
                    real.push(format!("{add} {del} {to} <- {from}"));
                } else {
                    real.push(format!("{add} {del} {path}"));
                }
            }
            let spec = DiffSpec::Commit {
                oid: c.oid.clone(),
                parent: None,
            };
            let summary =
                block_on(
                    m.diff
                        .summary(&data.repo, &spec, &DiffOptions::default(), &o()),
                )
                .unwrap();
            let mut fake: Vec<String> = summary
                .files
                .iter()
                .map(|f| {
                    let count = |n: Option<u32>| {
                        if f.binary {
                            "-".to_owned()
                        } else {
                            n.unwrap().to_string()
                        }
                    };
                    let orig = f
                        .orig_path
                        .as_ref()
                        .map(|o| format!(" <- {o}"))
                        .unwrap_or_default();
                    format!(
                        "{} {} {}{orig}",
                        count(f.additions),
                        count(f.deletions),
                        f.path
                    )
                })
                .collect();
            fake.sort();
            real.sort();
            assert_eq!(fake, real, "{} {}", name.as_str(), c.oid);
        }
    }
}

#[test]
#[ignore = "real-git"]
fn walk_orders_date_order_equals_git_topo_order_keeps_children_first_octopus() {
    let repo = Fixture::scenario(ScenarioName::Octopus);
    let data = repo.scenario_data();
    let m = InMemoryReadModel::new(&data);
    let q = CommitQuery {
        refs: Some(CommitRefs::All),
        ..CommitQuery::default()
    };
    let fake_date: Vec<String> = block_on(m.log.search(&data.repo, &q, &o()).collect::<Vec<_>>())
        .into_iter()
        .map(|c| c.oid.as_str().to_owned())
        .collect();
    let real_date: Vec<String> = text(&repo.git(&["rev-list", "--date-order", "--branches"]))
        .lines()
        .map(str::to_owned)
        .collect();
    // Fixture dates are distinct and increasing, so --date-order is fully determined.
    assert_eq!(fake_date, real_date);
    let gq = GraphQuery {
        include: vec![rev("HEAD")],
        order: GraphOrder::Topo,
        ..GraphQuery::default()
    };
    let mut fake_topo: Vec<Oid> = Vec::new();
    for batch in block_on(m.graph.stream(&data.repo, &gq, &o()).collect::<Vec<_>>()) {
        let len = batch.oid_len();
        for i in 0..batch.count {
            fake_topo.push(Oid::from_bytes(&batch.oids[i * len..(i + 1) * len]).unwrap());
        }
    }
    assert_eq!(fake_topo.len(), data.commits.len());
    let position: HashMap<&Oid, usize> =
        fake_topo.iter().enumerate().map(|(i, o)| (o, i)).collect();
    for c in &data.commits {
        for p in &c.parents {
            if let Some(pp) = position.get(p) {
                assert!(*pp > position[&c.oid]);
            }
        }
    }
    let merge = data.commits.iter().find(|c| c.parents.len() == 4);
    assert!(merge.is_some());
    let head = block_on(m.log.rev_parse(&data.repo, &rev("HEAD"), &o())).unwrap();
    assert_eq!(head.as_str(), repo.oid("octopus"));
    assert_eq!(head, merge.unwrap().oid);
    let fourth = block_on(m.log.rev_parse(&data.repo, &rev("HEAD^4"), &o())).unwrap();
    assert_eq!(fourth.as_str(), repo.oid("b3"));
}

#[test]
#[ignore = "real-git"]
fn annotated_tags_stashes_and_worktrees_come_through_the_snapshot() {
    let repo = Fixture::build(|b| {
        b.commit("a", CommitOptions::with_files([("f.txt", "1\n")]))
            .tag("v1", TagOptions::annotated("release one"))
            .tag("light", TagOptions::default())
            .stash(StashOptions::with_files([("f.txt", "2\n")]).message("wip"))
            .worktree(
                "wt-1",
                WorktreeOptions {
                    detach: true,
                    ..WorktreeOptions::default()
                },
            )
    });
    let data = repo.scenario_data();
    let m = InMemoryReadModel::new(&data);
    let refs = block_on(m.refs.list(&data.repo, &RefListOptions::default(), &o())).unwrap();
    let v1 = refs
        .iter()
        .find(|r| r.name.as_str() == "refs/tags/v1")
        .unwrap();
    assert_eq!(v1.object_type, gitaverse_domain::RefObjectType::Tag);
    assert_eq!(v1.peeled.as_ref().map(Oid::as_str), Some(repo.oid("a")));
    assert_eq!(
        v1.oid.as_str(),
        text(&repo.git(&["rev-parse", "refs/tags/v1"])).trim()
    );
    assert_eq!(
        block_on(m.log.rev_parse(&data.repo, &rev("v1"), &o()))
            .unwrap()
            .as_str(),
        repo.oid("a")
    );
    let stashes = block_on(m.refs.stashes(&data.repo, &o())).unwrap();
    assert_eq!(stashes.len(), 1);
    assert_eq!(
        stashes[0].oid.as_str(),
        text(&repo.git(&["rev-parse", "refs/stash"])).trim()
    );
    assert_eq!(data.worktrees.len(), 2);
    assert!(data.worktrees[1].is_detached);
}

#[test]
#[ignore = "real-git"]
// TS skips this case on win32: the executable bit does not exist on Windows.
#[cfg(not(windows))]
fn an_executable_file_keeps_its_mode() {
    let repo = Fixture::build(|b| {
        b.commit(
            "a",
            CommitOptions::with_files([("run.sh", "#!/bin/sh\necho hi\n")]),
        )
        .exec(["update-index", "--chmod=+x", "--", "run.sh"])
        .commit(
            "b",
            CommitOptions::default()
                .message("make executable")
                .allow_empty(),
        )
    });
    let b = repo.oid("b").to_owned();
    let data = repo.scenario_data();
    let m = InMemoryReadModel::new(&data);
    let root = block_on(m.blob.ls_tree(&data.repo, &rev("HEAD"), None, &o())).unwrap();
    assert_eq!(root[0].mode, "100755");
    let spec = DiffSpec::Commit {
        oid: Oid::parse(&b).unwrap(),
        parent: None,
    };
    let d = block_on(
        m.diff
            .summary(&data.repo, &spec, &DiffOptions::default(), &o()),
    )
    .unwrap();
    let f = &d.files[0];
    assert_eq!(f.path.as_str(), "run.sh");
    assert_eq!(f.status, gitaverse_domain::DiffStatus::Modified);
    assert_eq!(f.mode_old.as_deref(), Some("100644"));
    assert_eq!(f.mode_new.as_deref(), Some("100755"));
}
