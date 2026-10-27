//! Port of `model-state.test.ts`: `observable_state_of_scenario`.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::assert_is_empty,
    reason = "tests fail loudly; plain emptiness assertions as in TS"
)]

use std::collections::BTreeMap;

use gitaverse_application_testing::observable_state_of_scenario;
use gitaverse_git_fixtures::{HeadKind, HeadState, ObservableState};
use gitaverse_testing::read_model::{ScenarioBuilder, ScenarioBuilderOptions, ScenarioData, files};
/// The SHA-1 blob id of `text` (`blob <len>\0<text>`), from the read model's implementation
/// (independent of the git-fixtures one the code under test uses).
fn sha1_blob(text: &str) -> String {
    gitaverse_testing::read_model::blob_oid(gitaverse_domain::ObjectFormat::Sha1, text.as_bytes())
        .as_str()
        .to_owned()
}

fn data() -> ScenarioData {
    ScenarioBuilder::with_options(ScenarioBuilderOptions {
        path: Some("/r".to_owned()),
        ..ScenarioBuilderOptions::default()
    })
    .commit("a", files(&[("a.txt", "one\n")]))
    .commit("b", files(&[("dir/ü space.txt", "two\r\n")]))
    .build()
}

fn bytes(text: &str) -> Vec<u8> {
    text.as_bytes().to_vec()
}

#[test]
fn reports_head_refs_index_and_tracked_hashes_like_a_repository() {
    let s = observable_state_of_scenario(&data());
    assert_eq!(s.head.kind, HeadKind::Branch);
    assert_eq!(s.head.oid.as_ref(), s.refs.values().next());
    assert_eq!(
        s.index,
        [
            format!("100644 {} 0\ta.txt", sha1_blob("one\n")),
            format!("100644 {} 0\tdir/ü space.txt", sha1_blob("two\r\n")),
        ]
    );
    assert_eq!(
        s.tracked_hashes,
        BTreeMap::from([
            ("a.txt".to_owned(), sha1_blob("one\n")),
            ("dir/ü space.txt".to_owned(), sha1_blob("two\r\n")),
        ])
    );
}

#[test]
fn uses_the_index_and_worktree_overrides_and_file_modes() {
    let mut d = data();
    d.index = Some(BTreeMap::from([("a.txt".to_owned(), bytes("staged\n"))]));
    d.worktree_files = Some(BTreeMap::from([("a.txt".to_owned(), bytes("dirty\n"))]));
    d.modes = BTreeMap::from([("a.txt".to_owned(), "100755".to_owned())]);
    let s = observable_state_of_scenario(&d);
    assert_eq!(
        s.index,
        [format!("100755 {} 0\ta.txt", sha1_blob("staged\n"))]
    );
    assert_eq!(
        s.tracked_hashes,
        BTreeMap::from([("a.txt".to_owned(), sha1_blob("dirty\n"))])
    );
}

#[test]
fn takes_the_mode_of_a_head_file_from_its_commit_path_key_when_the_index_is_head() {
    let base = data();
    let head = base
        .refs
        .iter()
        .find(|r| r.is_head)
        .map(|r| r.oid.as_str().to_owned())
        .unwrap();
    let mut d = base.clone();
    d.modes = BTreeMap::from([(format!("{head}:a.txt"), "100755".to_owned())]);
    let s = observable_state_of_scenario(&d);
    assert_eq!(
        s.index[0],
        format!("100755 {} 0\ta.txt", sha1_blob("one\n"))
    );
    // A bare key still wins (an index override of the mode).
    let mut t = base;
    t.modes = BTreeMap::from([
        (format!("{head}:a.txt"), "100755".to_owned()),
        ("a.txt".to_owned(), "120000".to_owned()),
    ]);
    let s = observable_state_of_scenario(&t);
    assert_eq!(
        s.index[0],
        format!("120000 {} 0\ta.txt", sha1_blob("one\n"))
    );
}

#[test]
fn omits_tracked_files_deleted_from_the_worktree() {
    let mut d = data();
    d.index = Some(BTreeMap::from([("a.txt".to_owned(), bytes("x"))]));
    d.worktree_files = Some(BTreeMap::new());
    let s = observable_state_of_scenario(&d);
    assert_eq!(s.index.len(), 1);
    assert!(s.tracked_hashes.is_empty());
}

#[test]
fn is_unborn_without_a_current_branch_and_empty_without_files() {
    let mut d = data();
    d.refs.clear();
    d.commits.clear();
    d.blobs.clear();
    assert_eq!(
        observable_state_of_scenario(&d),
        ObservableState {
            head: HeadState {
                kind: HeadKind::Unborn,
                ref_name: None,
                oid: None,
            },
            refs: BTreeMap::new(),
            index: Vec::new(),
            tracked_hashes: BTreeMap::new(),
        }
    );
}

#[test]
fn is_deterministic_and_does_not_mutate_its_input() {
    let d = data();
    let before = d.clone();
    assert_eq!(
        observable_state_of_scenario(&d),
        observable_state_of_scenario(&d)
    );
    assert_eq!(d, before);
}
