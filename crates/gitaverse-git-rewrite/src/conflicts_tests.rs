//! Port of `rewrite/conflicts.test.ts`. Inputs the Rust types cannot hold (a path list that is
//! not an array, invalid or non-string paths, an unknown side, a negative or fractional byte
//! cap) are compile-time guarantees here; see `PARITY.md`.

use gitaverse_domain::{ConflictKind, ObjectFormat, RepoRelativePath, RepositoryInfo};
use gitaverse_kernel::{AppError, ErrorCode, Message, MessageParam};
use gitaverse_ports::{ConflictEntryType, ConflictSide, StageContent, StageInfo, StageReadOptions};

use crate::conflicts::{check_paths, index_info_records};
use crate::test_util::{
    FakeStack, StackOptions, code, err, o, oid_a, oid_b, oid_c, ok, run, unmerged_record,
};

fn p(s: &str) -> RepoRelativePath {
    RepoRelativePath::parse(s).unwrap()
}

fn sha(c: char) -> gitaverse_domain::Oid {
    gitaverse_git_write::test_support::sha(c)
}

fn content() -> String {
    unmerged_record("100644", &oid_a(), 1, "f.txt")
        + &unmerged_record("100644", &oid_b(), 2, "f.txt")
        + &unmerged_record("100644", &oid_c(), 3, "f.txt")
}

fn bare() -> FakeStack {
    FakeStack::with(StackOptions {
        bare: true,
        ..StackOptions::default()
    })
}

// ConflictCli.list

#[test]
fn runs_ls_files_u_z_read_only_and_groups_stages() {
    let s = FakeStack::new();
    s.spawner.on(["ls-files"]).stdout(
        content()
            + &unmerged_record("160000", &sha('d'), 2, "sub")
            + &unmerged_record("120000", &sha('e'), 3, "link"),
    );
    let r = ok(run(s.engine.conflicts.list(&s.repo, &o())));
    assert_eq!(
        s.argvs()[0],
        ["--literal-pathspecs", "ls-files", "-u", "-z"]
    );
    assert_eq!(s.env_of(0)["GIT_OPTIONAL_LOCKS"], "0");
    let got: Vec<(&str, ConflictKind, ConflictEntryType)> = r
        .iter()
        .map(|e| (e.path.as_str(), e.kind, e.entry_type))
        .collect();
    assert_eq!(
        got,
        [
            ("f.txt", ConflictKind::BothModified, ConflictEntryType::File),
            ("sub", ConflictKind::AddedByUs, ConflictEntryType::Submodule),
            (
                "link",
                ConflictKind::AddedByThem,
                ConflictEntryType::Symlink
            ),
        ]
    );
}

#[test]
fn reports_a_parse_error() {
    let s = FakeStack::new();
    s.spawner.on(["ls-files"]).stdout("garbage");
    let r = run(s.engine.conflicts.list(&s.repo, &o()));
    assert_eq!(code(&r), "ParseError");
}

// ConflictCli.stages

fn content_of(
    mode: &str,
    oid: &gitaverse_domain::Oid,
    size: u64,
    bytes: &[u8],
    truncated: bool,
) -> StageContent {
    StageContent {
        mode: mode.to_owned(),
        oid: oid.clone(),
        size,
        bytes: bytes.to_vec(),
        truncated,
    }
}

#[test]
fn reads_each_stage_by_object_id_through_the_pool_capping_at_max_bytes() {
    let s = FakeStack::new();
    s.spawner.on(["ls-files", "-u", "-z"]).stdout(content());
    s.add_blob(&oid_a(), b"base\n");
    s.add_blob(&oid_b(), b"ours ours\n");
    s.add_blob(&oid_c(), b"t\n");
    let read = StageReadOptions { max_bytes: Some(4) };
    let r = ok(run(s.engine.conflicts.stages(
        &s.repo,
        &p("f.txt"),
        &read,
        &o(),
    )));
    assert_eq!(
        s.argvs()[0],
        ["--literal-pathspecs", "ls-files", "-u", "-z", "--", "f.txt"]
    );
    assert_eq!(
        s.pool.requests(),
        [
            format!("read {} 4", oid_a()),
            format!("read {} 4", oid_b()),
            format!("read {} 4", oid_c()),
        ]
    );
    assert_eq!(r.path.as_str(), "f.txt");
    assert_eq!(r.kind, ConflictKind::BothModified);
    assert_eq!(r.entry_type, ConflictEntryType::File);
    assert_eq!(
        r.base,
        Some(content_of("100644", &oid_a(), 5, b"base", true))
    );
    assert_eq!(
        r.ours,
        Some(content_of("100644", &oid_b(), 10, b"ours", true))
    );
    assert_eq!(
        r.theirs,
        Some(content_of("100644", &oid_c(), 2, b"t\n", false))
    );
    assert_eq!(s.pools_created(), 1);
    run(s.engine.dispose());
    assert_eq!(s.pool.disposed(), 1);
}

#[test]
fn gives_submodule_stages_without_reading_and_omits_missing_stages() {
    let s = FakeStack::new();
    s.spawner.on(["ls-files"]).stdout(
        unmerged_record("160000", &oid_a(), 1, "sub")
            + &unmerged_record("160000", &oid_b(), 3, "sub"),
    );
    let r = ok(run(s.engine.conflicts.stages(
        &s.repo,
        &p("sub"),
        &StageReadOptions::default(),
        &o(),
    )));
    assert_eq!(r.kind, ConflictKind::DeletedByUs);
    assert_eq!(r.entry_type, ConflictEntryType::Submodule);
    assert_eq!(r.base, Some(content_of("160000", &oid_a(), 0, b"", false)));
    assert_eq!(r.ours, None);
    assert_eq!(
        r.theirs,
        Some(content_of("160000", &oid_b(), 0, b"", false))
    );
    assert!(s.pool.requests().is_empty());
}

#[test]
fn not_found_for_a_path_without_conflict_also_when_only_a_sub_path_conflicts() {
    let s = FakeStack::new();
    s.spawner
        .on(["ls-files"])
        .stdout(unmerged_record("100644", &oid_a(), 2, "dir/f"))
        .persist();
    let e = err(run(s.engine.conflicts.stages(
        &s.repo,
        &p("dir"),
        &StageReadOptions::default(),
        &o(),
    )));
    assert_eq!(e.code(), ErrorCode::NotFound);
    assert_eq!(
        e.message().params,
        [("path", MessageParam::Text("dir".to_owned()))]
    );
}

#[test]
fn propagates_pool_errors_per_stage_and_refuses_bad_input() {
    for missing in [oid_a(), oid_b(), oid_c()] {
        let s = FakeStack::new();
        s.spawner.on(["ls-files"]).stdout(content());
        for oid in [oid_a(), oid_b(), oid_c()] {
            if oid != missing {
                s.add_blob(&oid, b"x");
            }
        }
        let r = run(s.engine.conflicts.stages(
            &s.repo,
            &p("f.txt"),
            &StageReadOptions::default(),
            &o(),
        ));
        assert_eq!(code(&r), "NotFound");
    }
    let io = FakeStack::new();
    io.spawner.on(["ls-files"]).stdout(content());
    io.pool
        .fail_next(AppError::new(ErrorCode::Io, Message::new("k", "f")));
    let failed =
        run(io
            .engine
            .conflicts
            .stages(&io.repo, &p("f.txt"), &StageReadOptions::default(), &o()));
    assert_eq!(code(&failed), "Io");
}

#[test]
fn propagates_a_listing_failure() {
    let s = FakeStack::new();
    s.spawner
        .on(["ls-files"])
        .stderr("fatal: index file corrupt\n")
        .exit(128);
    let r =
        run(s
            .engine
            .conflicts
            .stages(&s.repo, &p("f.txt"), &StageReadOptions::default(), &o()));
    assert_eq!(code(&r), "Io");
}

// ConflictCli.takeSide

#[test]
fn writes_index_info_records_on_stdin_checks_out_kept_files_removes_deleted_ones() {
    let s = FakeStack::new();
    s.spawner.on(["ls-files"]).stdout(
        content()
            + &unmerged_record("100644", &oid_a(), 1, "gone.txt")
            + &unmerged_record("100644", &oid_c(), 3, "gone.txt")
            + &unmerged_record("160000", &oid_a(), 2, "sub")
            + &unmerged_record("160000", &oid_b(), 3, "sub"),
    );
    s.spawner.on(["update-index"]);
    s.spawner.on(["checkout"]);
    s.fs.seed_file("/work/my repo/gone.txt", "x");
    let paths = [p("f.txt"), p("gone.txt"), p("sub"), p("f.txt")];
    ok(run(s.engine.conflicts.take_side(
        &s.repo,
        &paths,
        ConflictSide::Ours,
        &o(),
    )));
    assert_eq!(
        s.argvs()[1],
        ["--literal-pathspecs", "update-index", "-z", "--index-info"]
    );
    let nul = "0".repeat(40);
    assert_eq!(
        s.stdin_of(1),
        format!(
            "0 {nul}\tf.txt\x00100644 {} 0\tf.txt\0\
             0 {nul}\tgone.txt\0\
             0 {nul}\tsub\x00160000 {} 0\tsub\0",
            oid_b(),
            oid_a()
        )
    );
    assert_eq!(
        s.argvs()[2],
        ["--literal-pathspecs", "checkout", "--", "f.txt"]
    );
    assert_eq!(s.fs.peek("/work/my repo/gone.txt"), None);
}

#[test]
fn theirs_side_sha256_null_ids_a_directory_in_the_way_is_left_alone() {
    let s = FakeStack::new();
    let repo = RepositoryInfo {
        object_format: ObjectFormat::Sha256,
        ..s.repo.clone()
    };
    s.spawner
        .on(["ls-files"])
        .stdout(unmerged_record("100644", &oid_a(), 2, "d"));
    s.spawner.on(["update-index"]);
    s.fs.seed_dir("/work/my repo/d");
    ok(run(s.engine.conflicts.take_side(
        &repo,
        &[p("d")],
        ConflictSide::Theirs,
        &o(),
    )));
    assert_eq!(s.stdin_of(1), format!("0 {}\td\0", "0".repeat(64)));
    assert_eq!(s.argvs().len(), 2);
}

#[test]
fn nothing_changes_when_one_path_is_not_conflicted() {
    let s = FakeStack::new();
    s.spawner.on(["ls-files"]).stdout(content());
    let r = run(s.engine.conflicts.take_side(
        &s.repo,
        &[p("f.txt"), p("README")],
        ConflictSide::Theirs,
        &o(),
    ));
    assert_eq!(code(&r), "NotFound");
    assert_eq!(s.argvs().len(), 1);
}

#[test]
fn lists_everything_when_given_many_paths() {
    let s = FakeStack::new();
    let names: Vec<String> = (0..70).map(|i| format!("f{i}")).collect();
    s.spawner.on(["ls-files"]).stdout(
        names
            .iter()
            .map(|x| unmerged_record("100644", &oid_b(), 2, x))
            .collect::<String>(),
    );
    s.spawner.on(["update-index"]);
    s.spawner.on(["checkout"]);
    let paths: Vec<RepoRelativePath> = names.iter().map(|n| p(n)).collect();
    ok(run(s.engine.conflicts.take_side(
        &s.repo,
        &paths,
        ConflictSide::Ours,
        &o(),
    )));
    assert_eq!(
        s.argvs()[0],
        ["--literal-pathspecs", "ls-files", "-u", "-z"]
    );
}

#[test]
fn refuses_bad_input_bare_repositories_and_reports_failing_steps() {
    let s = FakeStack::new();
    let r = run(s
        .engine
        .conflicts
        .take_side(&s.repo, &[], ConflictSide::Ours, &o()));
    assert_eq!(code(&r), "InvalidArgument");
    let b = bare();
    let r = run(b
        .engine
        .conflicts
        .take_side(&b.repo, &[p("f")], ConflictSide::Ours, &o()));
    assert_eq!(code(&r), "PreconditionFailed");

    let u = FakeStack::new();
    u.spawner.on(["ls-files"]).stdout(content()).persist();
    u.spawner
        .on(["update-index"])
        .stderr("fatal: Unable to create index.lock: File exists\n")
        .exit(128);
    let one = [p("f.txt")];
    assert!(
        run(u
            .engine
            .conflicts
            .take_side(&u.repo, &one, ConflictSide::Ours, &o()))
        .is_err()
    );
    u.spawner.on(["update-index"]);
    u.spawner.on(["checkout"]).stderr("error: boom\n").exit(1);
    assert!(
        run(u
            .engine
            .conflicts
            .take_side(&u.repo, &one, ConflictSide::Ours, &o()))
        .is_err()
    );

    let l = FakeStack::new();
    l.spawner.on(["ls-files"]).stderr("fatal: x\n").exit(128);
    assert!(
        run(l
            .engine
            .conflicts
            .take_side(&l.repo, &one, ConflictSide::Ours, &o()))
        .is_err()
    );

    let rm = FakeStack::new();
    rm.spawner
        .on(["ls-files"])
        .stdout(unmerged_record("100644", &oid_a(), 3, "g"));
    rm.spawner.on(["update-index"]);
    rm.fs.seed_file("/work/my repo/g", "x");
    rm.fs
        .fail_next(gitaverse_testing::FileSystemOp::Remove, ErrorCode::Io);
    let r = run(rm
        .engine
        .conflicts
        .take_side(&rm.repo, &[p("g")], ConflictSide::Ours, &o()));
    assert_eq!(code(&r), "Io");
}

// ConflictCli.markResolved

#[test]
fn git_add_a_paths() {
    let s = FakeStack::new();
    s.spawner.on(["add"]);
    ok(run(s.engine.conflicts.mark_resolved(
        &s.repo,
        &[p("a b"), p("-dash")],
        &o(),
    )));
    assert_eq!(
        s.argvs()[0],
        ["--literal-pathspecs", "add", "-A", "--", "a b", "-dash"]
    );
}

#[test]
fn mark_resolved_refuses_bad_input_and_bare_repositories_reports_git_failures() {
    let s = FakeStack::new();
    assert!(run(s.engine.conflicts.mark_resolved(&s.repo, &[], &o())).is_err());
    let b = bare();
    let r = run(b.engine.conflicts.mark_resolved(&b.repo, &[p("x")], &o()));
    assert_eq!(code(&r), "PreconditionFailed");
    s.spawner
        .on(["add"])
        .stderr("fatal: pathspec 'x' did not match any files\n")
        .exit(128);
    let r = run(s.engine.conflicts.mark_resolved(&s.repo, &[p("x")], &o()));
    assert_eq!(code(&r), "NotFound");
}

// helpers

#[test]
fn check_paths_deduplicates_and_keeps_order() {
    assert_eq!(
        check_paths(&[p("b"), p("a"), p("b")]).unwrap(),
        [p("b"), p("a")]
    );
}

#[test]
fn index_info_records_removes_then_sets_stage_0() {
    assert_eq!(index_info_records("x", None, "0"), "0 0\tx\0");
    let stage = StageInfo {
        mode: "100755".to_owned(),
        oid: oid_a(),
    };
    assert_eq!(
        index_info_records("x", Some(&stage), "0"),
        format!("0 0\tx\x00100755 {} 0\tx\0", oid_a())
    );
}
