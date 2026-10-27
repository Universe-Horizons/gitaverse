//! Conflicts on real repositories: branch-named sides, the parsed conflict model (merge and
//! diff3 markers, CRLF, unicode), resolving through the model, free text, a side or a deletion,
//! the leftover-marker warning, path-escape refusal, and the in-progress banner with its watch
//! (port of `conflicts.int.test.ts`).

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::disallowed_methods,
    clippy::disallowed_types,
    clippy::assert_is_empty,
    reason = "real-git tests: files and git are touched directly, failures panic, plain \
              emptiness assertions as in the TS suites"
)]

mod support;

use std::sync::{Arc, Mutex};
use std::time::Duration;

use gitaverse_app_commands::RunOptions;
use gitaverse_app_rewrite::{
    ConflictResolution, ConflictSides, MergeRequest, OperationBanner, RewriteOperation,
    RewriteStatus, SequenceStatus,
};
use gitaverse_domain::ConflictKind;
use gitaverse_git_fixtures::{
    BranchOptions, CheckoutOptions, CommitOptions, IsolatedGitEnv, RepoFixture, RepoFixtureBuilder,
};
use gitaverse_kernel::{CallOptions, CancellationToken, ErrorCode};
use gitaverse_patch::{BothOrder, ChunkSelector, ConflictStyle, Resolve};
use gitaverse_ports::ConflictSide;
use support::{RewriteStack, expect_err, expect_ok, open_rewrite_stack, poll_until, run};

fn open(
    env: &IsolatedGitEnv,
    build: impl FnOnce(RepoFixtureBuilder) -> RepoFixtureBuilder,
) -> RewriteStack {
    open_rewrite_stack(build(RepoFixture::in_env(env)))
}

fn files(pairs: &[(&str, &str)]) -> CommitOptions {
    CommitOptions::with_files(pairs.iter().map(|(p, c)| (*p, *c)))
}

const TEXT: &str = "line 1\nline 2\nline 3\nline 4\nline 5\n";

/// feature and main both change line 3 of `file.txt` (and add `ñandú ✓.txt` differently).
fn clash(b: RepoFixtureBuilder) -> RepoFixtureBuilder {
    let feature = TEXT.replace("line 3", "feature 3");
    let main = TEXT.replace("line 3", "main 3");
    b.commit("base", files(&[("file.txt", TEXT), ("gone.txt", "keep\n")]))
        .branch("feature", BranchOptions::checkout())
        .commit(
            "f",
            files(&[
                ("file.txt", &feature),
                ("ñandú ✓.txt", "feature\n"),
                ("gone.txt", "changed on feature\n"),
            ]),
        )
        .checkout("main", CheckoutOptions::default())
        .exec(["rm", "-q", "gone.txt"])
        .commit(
            "m",
            files(&[("file.txt", &main), ("ñandú ✓.txt", "main\n")]),
        )
}

fn ro() -> RunOptions {
    RunOptions::default()
}

fn none() -> CallOptions {
    CallOptions::default()
}

fn merge_feature(s: &RewriteStack) {
    let r = expect_ok(run(s.rw.merge.merge(
        s.session(),
        "feature",
        &MergeRequest::default(),
    )));
    assert_eq!(r.value.status, RewriteStatus::Stopped);
}

fn resolve(
    s: &RewriteStack,
    path: &str,
    resolution: &ConflictResolution,
) -> gitaverse_kernel::Result<
    gitaverse_app_commands::CommandResult<gitaverse_app_rewrite::ResolvedResult>,
> {
    run(s.rw.conflicts.resolve(s.session(), path, resolution, &ro()))
}

fn paths(list: &[&str]) -> Vec<String> {
    list.iter().map(|p| (*p).to_owned()).collect()
}

// --- conflict list and model ---

#[test]
#[ignore = "real-git"]
fn lists_the_conflicted_paths_with_branch_named_sides() {
    let env = IsolatedGitEnv::new();
    let s = open(&env, clash);
    merge_feature(&s);
    let list = expect_ok(run(s.rw.conflicts.list(s.session(), &none())));
    assert_eq!(
        RewriteOperation::of(&list.operation),
        RewriteOperation::Merge
    );
    assert_eq!(
        list.sides,
        ConflictSides {
            ours: "main".to_owned(),
            theirs: "feature".to_owned(),
        }
    );
    let mut entries: Vec<(String, ConflictKind)> = list
        .entries
        .iter()
        .map(|e| (e.path.as_str().to_owned(), e.kind))
        .collect();
    entries.sort();
    let mut expected = vec![
        ("file.txt".to_owned(), ConflictKind::BothModified),
        ("gone.txt".to_owned(), ConflictKind::DeletedByUs),
        ("ñandú ✓.txt".to_owned(), ConflictKind::BothAdded),
    ];
    expected.sort();
    assert_eq!(entries, expected);
    let stages = expect_ok(run(s.rw.conflicts.stages(
        s.session(),
        "file.txt",
        None,
        &none(),
    )));
    assert!(String::from_utf8_lossy(&stages.theirs.unwrap().bytes).contains("feature 3"));
    expect_err(
        run(s
            .rw
            .conflicts
            .stages(s.session(), "README.md", None, &none())),
        ErrorCode::NotFound,
    );
    s.dispose();
}

#[test]
#[ignore = "real-git"]
fn parses_the_file_resolves_it_through_the_model_and_continues_the_merge() {
    let env = IsolatedGitEnv::new();
    let s = open(&env, clash);
    merge_feature(&s);
    let view = expect_ok(run(s.rw.conflicts.parse(
        s.session(),
        &s.abs_str("file.txt"),
        &none(),
    )));
    assert_eq!(view.path, "file.txt");
    assert_eq!(view.file.chunk_count(), 1);
    let chunk = view.file.chunks().next().unwrap();
    assert_eq!(chunk.ours, "main 3\n");
    assert_eq!(chunk.theirs, "feature 3\n");
    assert_eq!(view.labels.ours.display.as_deref(), Some("main"));
    assert_eq!(view.labels.theirs.display.as_deref(), Some("feature"));
    expect_err(
        resolve(&s, "file.txt", &ConflictResolution::File(view.file.clone())),
        ErrorCode::Conflict,
    );
    let both = expect_ok(Resolve::take_both(
        &view.file,
        BothOrder::TheirsFirst,
        ChunkSelector::All,
    ));
    let r = expect_ok(resolve(&s, "file.txt", &ConflictResolution::File(both)));
    assert_eq!(r.value.remaining, 2);
    assert_eq!(
        s.read("file.txt"),
        "line 1\nline 2\nfeature 3\nmain 3\nline 4\nline 5\n"
    );
    expect_ok(run(s.rw.conflicts.take_side(
        s.session(),
        &paths(&["ñandú ✓.txt"]),
        ConflictSide::Theirs,
        &ro(),
    )));
    assert_eq!(s.read("ñandú ✓.txt"), "feature\n");
    expect_ok(resolve(&s, "gone.txt", &ConflictResolution::Delete));
    let banner = expect_ok(run(s.rw.operation_state.get(s.session(), &none())));
    assert!(banner.conflicts.is_empty());
    assert!(banner.actions.continue_operation);
    assert_eq!(
        expect_ok(run(s.rw.merge.continue_operation(s.session(), &ro())))
            .value
            .status,
        SequenceStatus::Completed
    );
    assert_eq!(s.git(&["ls-files", "gone.txt"]), "");
    s.dispose();
}

#[test]
#[ignore = "real-git"]
fn reads_diff3_markers_and_keeps_crlf_line_endings_of_a_text_resolution() {
    let env = IsolatedGitEnv::new();
    let s = open(&env, |b| clash(b).config("merge.conflictStyle", "diff3"));
    merge_feature(&s);
    let view = expect_ok(run(s.rw.conflicts.parse(s.session(), "file.txt", &none())));
    assert_eq!(view.file.style(), ConflictStyle::Diff3);
    assert_eq!(
        view.file.chunks().next().unwrap().base.as_deref(),
        Some("line 3\n")
    );
    assert!(view.labels.base.is_some());
    let crlf = "a\r\nb ✓\r\n";
    expect_ok(resolve(
        &s,
        "file.txt",
        &ConflictResolution::Text(crlf.to_owned()),
    ));
    assert_eq!(s.read("file.txt"), crlf);
    s.dispose();
}

#[test]
#[ignore = "real-git"]
fn takes_ours_for_every_path_at_once() {
    let env = IsolatedGitEnv::new();
    let s = open(&env, clash);
    merge_feature(&s);
    expect_ok(run(s.rw.conflicts.take_side(
        s.session(),
        &paths(&["file.txt", "ñandú ✓.txt"]),
        ConflictSide::Ours,
        &ro(),
    )));
    assert_eq!(s.read("file.txt"), TEXT.replace("line 3", "main 3"));
    let list = expect_ok(run(s.rw.conflicts.list(s.session(), &none())));
    assert_eq!(
        list.entries
            .iter()
            .map(|e| e.path.as_str())
            .collect::<Vec<_>>(),
        ["gone.txt"]
    );
    s.dispose();
}

#[test]
#[ignore = "real-git"]
fn warns_when_a_path_marked_resolved_still_holds_conflict_markers() {
    let env = IsolatedGitEnv::new();
    let s = open(&env, clash);
    merge_feature(&s);
    let r = expect_ok(run(s.rw.conflicts.mark_resolved(
        s.session(),
        &paths(&["file.txt"]),
        &ro(),
    )));
    assert_eq!(
        r.warnings
            .iter()
            .map(|w| w.code.as_str())
            .collect::<Vec<_>>(),
        ["conflict.markersRemain"]
    );
    expect_err(
        run(s
            .rw
            .conflicts
            .mark_resolved(s.session(), &paths(&["file.txt"]), &ro())),
        ErrorCode::NotFound,
    );
    s.dispose();
}

#[test]
#[ignore = "real-git"]
fn refuses_paths_that_are_not_conflicted_or_lead_outside() {
    let env = IsolatedGitEnv::new();
    let s = open(&env, clash);
    merge_feature(&s);
    expect_err(
        resolve(&s, "README.md", &ConflictResolution::Text("x".to_owned())),
        ErrorCode::NotFound,
    );
    expect_err(
        run(s.rw.conflicts.parse(s.session(), "README.md", &none())),
        ErrorCode::NotFound,
    );
    expect_err(
        run(s
            .rw
            .conflicts
            .parse(s.session(), "/elsewhere/file.txt", &none())),
        ErrorCode::InvalidArgument,
    );
    expect_err(
        run(s
            .rw
            .conflicts
            .take_side(s.session(), &paths(&["../x"]), ConflictSide::Ours, &ro())),
        ErrorCode::InvalidArgument,
    );
    // A modify/delete conflict leaves the surviving side in the worktree, without markers.
    let gone = expect_ok(run(s.rw.conflicts.parse(s.session(), "gone.txt", &none())));
    assert_eq!(gone.file.chunk_count(), 0);
    s.dispose();
}

#[test]
#[ignore = "real-git"]
fn refuses_to_parse_binary_and_non_utf_8_conflicts_take_a_side_instead() {
    let env = IsolatedGitEnv::new();
    let bytes = |b: &[u8]| b.to_vec();
    let s = open(&env, |b| {
        b.commit(
            "base",
            CommitOptions::with_files([
                ("bin.dat", bytes(&[1, 0, 2])),
                ("latin.txt", bytes(&[0x63, 0x61, 0x66, 0xe9, 0x0a])),
            ]),
        )
        .branch("feature", BranchOptions::checkout())
        .commit(
            "f",
            CommitOptions::with_files([
                ("bin.dat", bytes(&[1, 0, 3])),
                ("latin.txt", bytes(&[0x66, 0xe9, 0x65, 0x0a])),
            ]),
        )
        .checkout("main", CheckoutOptions::default())
        .commit(
            "m",
            CommitOptions::with_files([
                ("bin.dat", bytes(&[1, 0, 4])),
                ("latin.txt", bytes(&[0x6d, 0xe9, 0x6d, 0x0a])),
            ]),
        )
    });
    merge_feature(&s);
    expect_err(
        run(s.rw.conflicts.parse(s.session(), "bin.dat", &none())),
        ErrorCode::PreconditionFailed,
    );
    expect_err(
        run(s.rw.conflicts.parse(s.session(), "latin.txt", &none())),
        ErrorCode::PreconditionFailed,
    );
    expect_ok(resolve(&s, "bin.dat", &ConflictResolution::Theirs));
    assert_eq!(std::fs::read(s.abs("bin.dat")).unwrap(), [1, 0, 3]);
    s.dispose();
}

#[cfg(unix)]
#[test]
#[ignore = "real-git"]
fn refuses_to_write_through_a_symlinked_directory() {
    let env = IsolatedGitEnv::new();
    let s = open(&env, |b| {
        b.commit("base", files(&[("dir/file.txt", "base\n")]))
            .branch("feature", BranchOptions::checkout())
            .commit("f", files(&[("dir/file.txt", "feature\n")]))
            .checkout("main", CheckoutOptions::default())
            .commit("m", files(&[("dir/file.txt", "main\n")]))
    });
    merge_feature(&s);
    let outside = env.root().join("outside");
    std::fs::create_dir_all(&outside).unwrap();
    // Replace the directory with a link to elsewhere.
    std::fs::remove_dir_all(s.abs("dir")).unwrap();
    std::os::unix::fs::symlink(&outside, s.abs("dir")).unwrap();
    expect_err(
        resolve(
            &s,
            "dir/file.txt",
            &ConflictResolution::Text("y".to_owned()),
        ),
        ErrorCode::InvalidArgument,
    );
    assert!(std::fs::read_to_string(outside.join("file.txt")).is_err());
    s.dispose();
}

// --- banner watch ---

#[test]
#[ignore = "real-git"]
fn reports_the_banner_now_and_after_each_change_once_per_distinct_banner() {
    let env = IsolatedGitEnv::new();
    let s = open(&env, clash);
    let seen: Arc<Mutex<Vec<OperationBanner>>> = Arc::default();
    let sink = Arc::clone(&seen);
    let watch =
        s.rw.operation_state
            .watch(s.session(), move |b| sink.lock().unwrap().push(b.clone()));
    let last_kind = || seen.lock().unwrap().last().map(|b| b.kind);
    let timeout = Duration::from_secs(10);
    run(futures_lite::future::or(
        async {
            watch.run(CancellationToken::new()).await;
            panic!("the watch ended before it was released");
        },
        async {
            poll_until(timeout, || seen.lock().unwrap().len() == 1).await;
            assert_eq!(last_kind(), Some(RewriteOperation::None));
            let r = expect_ok(
                s.rw.merge
                    .merge(s.session(), "feature", &MergeRequest::default())
                    .await,
            );
            assert_eq!(r.value.status, RewriteStatus::Stopped);
            poll_until(timeout, || last_kind() == Some(RewriteOperation::Merge)).await;
            expect_ok(s.rw.merge.abort(s.session(), &ro()).await);
            poll_until(timeout, || last_kind() == Some(RewriteOperation::None)).await;
        },
    ));
    watch.release();
    watch.release();
    let count = seen.lock().unwrap().len();
    merge_feature(&s);
    run(smol::Timer::after(Duration::from_millis(50)));
    assert_eq!(seen.lock().unwrap().len(), count);
    s.dispose();
}
