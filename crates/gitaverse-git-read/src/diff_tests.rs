//! Port of `read/diff.test.ts`. TS rows with ill-typed values (negative or fractional counts,
//! unknown algorithm or whitespace names, a negative stash index, unparsable object ids or
//! revisions) have no Rust input: `DiffOptions` and `DiffSpec` are typed. The `it.each` table of
//! summary forms runs as one test over its 8 rows.

use futures_lite::StreamExt;
use gitaverse_domain::{
    DiffAlgorithm, DiffOptions, FileDiff, IgnoreWhitespace, ObjectFormat, Oid, RepoRelativePath,
    Revspec,
};
use gitaverse_kernel::{CallOptions, CancellationToken, ErrorCode};
use gitaverse_ports::{DiffParent, DiffSpec};
use gitaverse_testing::process::ArgvToken;
use serde_json::json;

use crate::test_support::{FakeRepoOptions, collect, err_code, fake_repo, repo, unwrap};
use crate::test_util::{UnitEngine, unit};

fn oid(c: char) -> Oid {
    Oid::parse(&c.to_string().repeat(40)).unwrap()
}

fn path(s: &str) -> RepoRelativePath {
    RepoRelativePath::parse(s).unwrap()
}

fn rev(s: &str) -> Revspec {
    Revspec::parse(s).unwrap()
}

const Z: &str = "0000000";

/// `paths`, each NUL-terminated.
fn nul_terminated(paths: &[&str]) -> String {
    paths.iter().fold(String::new(), |mut out, p| {
        out.push_str(p);
        out.push('\0');
        out
    })
}

fn raw(status: &str, paths: &[&str]) -> String {
    let tail = nul_terminated(paths);
    format!(":100644 100644 1111111 2222222 {status}\0{tail}")
}

fn numstat(add: u32, del: u32, paths: &[&str]) -> String {
    if let [one] = paths {
        format!("{add}\t{del}\t{one}\0")
    } else {
        let tail = nul_terminated(paths);
        format!("{add}\t{del}\t\0{tail}")
    }
}

fn patch_with(p: &str, lines: &[&str]) -> String {
    let mut all = vec![
        format!("diff --git a/{p} b/{p}"),
        format!("index {Z}..1111111 100644"),
        format!("--- a/{p}"),
        format!("+++ b/{p}"),
        "@@ -1 +1 @@".to_owned(),
    ];
    all.extend(lines.iter().map(|l| (*l).to_owned()));
    all.push(String::new());
    all.join("\n")
}

fn patch(p: &str) -> String {
    patch_with(p, &["-hello", "+hello world"])
}

fn summary_flags() -> Vec<String> {
    [
        "--no-color",
        "--no-ext-diff",
        "--no-textconv",
        "--find-renames",
        "--raw",
        "-z",
        "--numstat",
    ]
    .iter()
    .map(|s| (*s).to_owned())
    .collect()
}

fn argv(parts: &[&[&str]]) -> Vec<String> {
    parts
        .iter()
        .flat_map(|p| p.iter().map(|s| (*s).to_owned()))
        .collect()
}

fn o() -> CallOptions {
    CallOptions::default()
}

fn none() -> DiffOptions {
    DiffOptions::default()
}

fn json<T: serde::Serialize>(x: &T) -> serde_json::Value {
    serde_json::to_value(x).unwrap()
}

fn commit(c: char) -> DiffSpec {
    DiffSpec::Commit {
        oid: oid(c),
        parent: None,
    }
}

fn line_texts(f: &FileDiff) -> Vec<String> {
    f.hunks
        .iter()
        .flat_map(|h| {
            h.lines.iter().map(|l| {
                let kind = json(&l.kind);
                format!("{}:{}", kind.as_str().unwrap(), l.text)
            })
        })
        .collect()
}

fn tokens(xs: &[&str]) -> Vec<ArgvToken> {
    xs.iter().map(|s| ArgvToken::from(*s)).collect()
}

/// A full commit record of `oid` with `parents` (for `log --no-walk`).
fn commit_record(oid: &Oid, tree: &str, parents: &str, subject: &str) -> String {
    let date = "2023-11-14T22:13:20+00:00";
    format!(
        "\x1e{}\0",
        [
            oid.as_str(),
            tree,
            parents,
            "Ann",
            "a@x",
            "1",
            date,
            "Ann",
            "a@x",
            "1",
            date,
            subject,
            ""
        ]
        .join("\0")
    )
}

fn file(
    u: &UnitEngine,
    spec: &DiffSpec,
    p: &str,
    d: &DiffOptions,
) -> gitaverse_kernel::Result<FileDiff> {
    smol::block_on(u.engine.diff.file(&repo(), spec, &path(p), d, &o()))
}

// --- summary forms ----------------------------------------------------------------------------

#[test]
fn summary_forms() {
    let (a, b, c) = (oid('a'), oid('b'), oid('c'));
    let diff_tree_root: &[&str] = &[
        "diff-tree",
        "-r",
        "--no-commit-id",
        "--root",
        "--diff-merges=first-parent",
    ];
    let flags = summary_flags();
    let flags: Vec<&str> = flags.iter().map(String::as_str).collect();
    let cases: Vec<(&str, DiffSpec, Vec<String>)> = vec![
        (
            "worktree",
            DiffSpec::Worktree,
            argv(&[&["diff", "-2"], &flags, &["--"]]),
        ),
        (
            "index",
            DiffSpec::Index,
            argv(&[&["diff", "--cached"], &flags, &["--"]]),
        ),
        (
            "commit (first parent)",
            commit('c'),
            argv(&[
                diff_tree_root,
                &flags,
                &["--end-of-options", c.as_str(), "--"],
            ]),
        ),
        (
            "commit (first, explicit)",
            DiffSpec::Commit {
                oid: c.clone(),
                parent: Some(DiffParent::First),
            },
            argv(&[
                diff_tree_root,
                &flags,
                &["--end-of-options", c.as_str(), "--"],
            ]),
        ),
        (
            "commit vs a parent",
            DiffSpec::Commit {
                oid: c.clone(),
                parent: Some(DiffParent::Oid(a.clone())),
            },
            argv(&[
                &["diff-tree", "-r", "--no-commit-id"],
                &flags,
                &["--end-of-options", a.as_str(), c.as_str(), "--"],
            ]),
        ),
        (
            "range",
            DiffSpec::Range {
                from: rev("v1"),
                to: rev("main"),
            },
            argv(&[
                &["diff-tree", "-r", "--no-commit-id"],
                &flags,
                &["--end-of-options", "v1", "main", "--"],
            ]),
        ),
        (
            "stash",
            DiffSpec::Stash { index: 2 },
            argv(&[
                &["diff-tree", "-r", "--no-commit-id"],
                &flags,
                &[
                    "--end-of-options",
                    "refs/stash@{2}^1",
                    "refs/stash@{2}",
                    "--",
                ],
            ]),
        ),
        (
            "commit vs worktree",
            DiffSpec::CommitVsWorktree { oid: b.clone() },
            argv(&[&["diff"], &flags, &["--end-of-options", b.as_str(), "--"]]),
        ),
    ];
    for (name, spec, expected) in cases {
        let u = unit();
        u.spawner.on(["--raw"]).stdout(format!(
            "{}{}",
            raw("M", &["a.txt"]),
            numstat(2, 1, &["a.txt"])
        ));
        let d = unwrap(smol::block_on(u.engine.diff.summary(
            &repo(),
            &spec,
            &none(),
            &o(),
        )));
        assert_eq!(u.args(0), expected, "{name}");
        assert_eq!(
            json(&d),
            json!({
                "files": [{
                    "path": "a.txt",
                    "status": "M",
                    "additions": 2,
                    "deletions": 1,
                    "binary": false,
                    "modeOld": "100644",
                    "modeNew": "100644",
                }],
                "truncated": false,
            }),
            "{name}"
        );
    }
}

#[test]
fn head_diff_head_when_born_the_empty_tree_when_unborn() {
    let a = oid('a');
    let u = unit();
    u.spawner.on(["rev-parse"]).stdout(format!("{a}\n"));
    u.spawner.on(["--raw"]).stdout("").times(2);
    u.spawner.on(["rev-parse"]).exit(1);
    let flags = summary_flags();
    let flags: Vec<&str> = flags.iter().map(String::as_str).collect();
    unwrap(smol::block_on(u.engine.diff.summary(
        &repo(),
        &DiffSpec::Head,
        &none(),
        &o(),
    )));
    assert_eq!(
        u.args(1),
        argv(&[&["diff"], &flags, &["--end-of-options", "HEAD", "--"]])
    );
    unwrap(smol::block_on(u.engine.diff.summary(
        &repo(),
        &DiffSpec::Head,
        &none(),
        &o(),
    )));
    assert_eq!(
        u.args(3),
        argv(&[
            &["diff"],
            &flags,
            &[
                "--end-of-options",
                "4b825dc642cb6eb9a060e54bf8d69288fbee4904",
                "--"
            ]
        ])
    );
    u.spawner.on(["rev-parse"]).exit(1);
    u.spawner.on(["--raw"]).stdout("");
    let sha256 = fake_repo(FakeRepoOptions {
        object_format: ObjectFormat::Sha256,
        ..FakeRepoOptions::default()
    });
    unwrap(smol::block_on(u.engine.diff.summary(
        &sha256,
        &DiffSpec::Head,
        &none(),
        &o(),
    )));
    let args = u.args(5);
    assert_eq!(
        args[args.len() - 2],
        "6ef19b41225c5369f1c104d45d8d85efa9b057b53b14b4b9b939dd74decc5321"
    );
}

#[test]
fn options_no_renames_copies_rename_limit_whitespace_and_algorithm_only_for_patches() {
    let u = unit();
    u.spawner.on(["--raw"]).stdout("");
    let d = DiffOptions {
        renames: Some(false),
        copies: Some(true),
        rename_limit: Some(500),
        ignore_whitespace: Some(IgnoreWhitespace::All),
        algorithm: Some(DiffAlgorithm::Histogram),
        context: Some(7),
        max_bytes: None,
    };
    unwrap(smol::block_on(u.engine.diff.summary(
        &repo(),
        &DiffSpec::Index,
        &d,
        &o(),
    )));
    assert_eq!(
        u.args(0),
        [
            "diff",
            "--cached",
            "--no-color",
            "--no-ext-diff",
            "--no-textconv",
            "--no-renames",
            "--find-copies",
            "-l500",
            "--raw",
            "-z",
            "--numstat",
            "--",
        ]
    );
}

#[test]
fn index_and_worktree_diffs_of_a_bare_repository_are_unsupported_without_spawning() {
    let u = unit();
    let bare = fake_repo(FakeRepoOptions {
        bare: true,
        ..FakeRepoOptions::default()
    });
    let specs = [
        DiffSpec::Worktree,
        DiffSpec::Index,
        DiffSpec::Head,
        DiffSpec::CommitVsWorktree { oid: oid('a') },
    ];
    for spec in &specs {
        assert_eq!(
            err_code(smol::block_on(u.engine.diff.summary(
                &bare,
                spec,
                &none(),
                &o()
            ))),
            ErrorCode::Unsupported
        );
        assert_eq!(
            err_code(smol::block_on(u.engine.diff.file(
                &bare,
                spec,
                &path("a.txt"),
                &none(),
                &o()
            ))),
            ErrorCode::Unsupported
        );
        let s = u.engine.diff.patch(&bare, spec, &[], &none(), &o());
        assert_eq!(
            err_code(smol::block_on(collect(s)).1),
            ErrorCode::Unsupported
        );
    }
    assert!(u.calls().is_empty());
    u.spawner.on(["--raw"]).stdout("");
    unwrap(smol::block_on(u.engine.diff.summary(
        &bare,
        &commit('a'),
        &none(),
        &o(),
    )));
    assert_eq!(u.calls().len(), 1);
}

#[test]
fn classifies_git_failures_and_reports_malformed_output() {
    let u = unit();
    u.spawner
        .on(["--raw"])
        .stderr(
            "fatal: ambiguous argument 'refs/stash@{0}^1': unknown revision or path not in the working tree.\n",
        )
        .exit(128);
    assert_eq!(
        err_code(smol::block_on(u.engine.diff.summary(
            &repo(),
            &DiffSpec::Stash { index: 0 },
            &none(),
            &o()
        ))),
        ErrorCode::UnknownRevision
    );
    u.spawner.on(["--raw"]).stdout(":bogus\0");
    assert_eq!(
        err_code(smol::block_on(u.engine.diff.summary(
            &repo(),
            &DiffSpec::Index,
            &none(),
            &o()
        ))),
        ErrorCode::ParseError
    );
}

// --- merges and combined summaries ------------------------------------------------------------

#[test]
fn parent_all_one_diff_per_parent_files_that_differ_from_every_parent() {
    let (a, b, c) = (oid('a'), oid('b'), oid('c'));
    let u = unit();
    let d = "d".repeat(40);
    u.spawner
        .on(["log", "--no-walk=unsorted"])
        .stdout(commit_record(&c, &d, &format!("{a} {b}"), "merge"));
    u.spawner
        .on(tokens(&[
            "diff-tree",
            "-r",
            "--no-commit-id",
            "--no-color",
            "--no-ext-diff",
            "--no-textconv",
            "--find-renames",
            "--raw",
            "-z",
            "--numstat",
            "--end-of-options",
            a.as_str(),
            c.as_str(),
        ]))
        .stdout(format!(
            "{}{}{}{}",
            raw("M", &["both.txt"]),
            raw("M", &["ours.txt"]),
            numstat(1, 1, &["both.txt"]),
            numstat(1, 1, &["ours.txt"])
        ));
    u.spawner
        .on(tokens(&["--end-of-options", b.as_str(), c.as_str()]))
        .stdout(format!(
            "{}{}{}{}",
            raw("M", &["both.txt"]),
            raw("M", &["theirs.txt"]),
            numstat(1, 1, &["both.txt"]),
            numstat(1, 1, &["theirs.txt"])
        ));
    let spec = DiffSpec::Commit {
        oid: c,
        parent: Some(DiffParent::All),
    };
    let d = unwrap(smol::block_on(u.engine.diff.summary(
        &repo(),
        &spec,
        &none(),
        &o(),
    )));
    let paths: Vec<&str> = d.files.iter().map(|f| f.path.as_str()).collect();
    assert_eq!(paths, ["both.txt"]);
    u.spawner.verify_all_consumed();
}

#[test]
fn parent_all_of_a_non_merge_is_the_first_parent_diff_of_a_missing_commit_unknown_revision() {
    let (a, b, c) = (oid('a'), oid('b'), oid('c'));
    let u = unit();
    u.spawner
        .on(["log", "--no-walk=unsorted"])
        .stdout(commit_record(&c, a.as_str(), b.as_str(), "c"));
    u.spawner.on(["--diff-merges=first-parent"]).stdout("");
    let spec = DiffSpec::Commit {
        oid: c,
        parent: Some(DiffParent::All),
    };
    unwrap(smol::block_on(u.engine.diff.summary(
        &repo(),
        &spec,
        &none(),
        &o(),
    )));
    assert!(u.args(1).iter().any(|x| x == "--diff-merges=first-parent"));
}

#[test]
fn combined_summary_union_of_first_parent_changes_first_occurrence_wins_sorted() {
    let (a, b) = (oid('a'), oid('b'));
    let u = unit();
    u.spawner
        .on(tokens(&["--end-of-options", a.as_str()]))
        .stdout(format!(
            "{}{}{}{}",
            raw("M", &["z.txt"]),
            raw("A", &["shared.txt"]),
            numstat(1, 0, &["z.txt"]),
            numstat(3, 0, &["shared.txt"])
        ));
    u.spawner
        .on(tokens(&["--end-of-options", b.as_str()]))
        .stdout(format!(
            "{}{}{}{}",
            raw("D", &["shared.txt"]),
            raw("M", &["a.txt"]),
            numstat(0, 3, &["shared.txt"]),
            numstat(1, 1, &["a.txt"])
        ));
    let d = unwrap(smol::block_on(u.engine.diff.combined_summary(
        &repo(),
        &[a, b],
        &none(),
        &o(),
    )));
    let rows: Vec<serde_json::Value> = d
        .files
        .iter()
        .map(|f| json!([f.path.as_str(), json(&f.status)]))
        .collect();
    assert_eq!(
        rows,
        [
            json!(["a.txt", "M"]),
            json!(["shared.txt", "A"]),
            json!(["z.txt", "M"])
        ]
    );
    let empty = unwrap(smol::block_on(u.engine.diff.combined_summary(
        &repo(),
        &[],
        &none(),
        &o(),
    )));
    assert_eq!(json(&empty), json!({ "files": [], "truncated": false }));
}

// --- file and patch ---------------------------------------------------------------------------

#[test]
fn file_summary_first_then_the_patch_of_that_path_with_the_patch_options() {
    let b = oid('b');
    let u = unit();
    u.spawner.on(["--raw"]).stdout(format!(
        "{}{}",
        raw("M", &["README.md"]),
        numstat(1, 1, &["README.md"])
    ));
    u.spawner.on(["-p"]).stdout(patch("README.md"));
    let f = unwrap(file(
        &u,
        &commit('b'),
        "README.md",
        &DiffOptions {
            context: Some(0),
            ignore_whitespace: Some(IgnoreWhitespace::Eol),
            algorithm: Some(DiffAlgorithm::Patience),
            ..DiffOptions::default()
        },
    ));
    assert_eq!(line_texts(&f), ["del:hello", "add:hello world"]);
    assert_eq!(
        u.args(1),
        [
            "diff-tree",
            "-r",
            "--no-commit-id",
            "--root",
            "--diff-merges=first-parent",
            "--no-color",
            "--no-ext-diff",
            "--no-textconv",
            "--find-renames",
            "--ignore-space-at-eol",
            "--diff-algorithm=patience",
            "-p",
            "--src-prefix=a/",
            "--dst-prefix=b/",
            "--submodule=short",
            "-U0",
            "--end-of-options",
            b.as_str(),
            "--",
            "README.md",
        ]
    );
}

#[test]
fn file_of_a_rename_diffs_both_paths_a_path_outside_the_diff_is_not_found() {
    let u = unit();
    u.spawner
        .on(["--raw"])
        .stdout(format!(
            ":100644 100644 1111111 1111111 R100\0old.txt\0new.txt\0{}",
            numstat(0, 0, &["old.txt", "new.txt"])
        ))
        .times(2);
    u.spawner.on(["-p"]).stdout(
        "diff --git a/old.txt b/new.txt\nsimilarity index 100%\nrename from old.txt\nrename to new.txt\n",
    );
    let f = unwrap(file(&u, &DiffSpec::Index, "new.txt", &none()));
    assert_eq!(json(&f.summary.status), json!("R"));
    assert_eq!(f.summary.path.as_str(), "new.txt");
    assert_eq!(
        f.summary.orig_path.as_ref().map(RepoRelativePath::as_str),
        Some("old.txt")
    );
    assert!(f.hunks.is_empty());
    let args = u.args(1);
    assert_eq!(args[args.len() - 3..], ["--", "new.txt", "old.txt"]);
    assert_eq!(
        err_code(file(&u, &DiffSpec::Index, "other.txt", &none())),
        ErrorCode::NotFound
    );
    assert_eq!(u.calls().len(), 3);
}

#[test]
fn a_listed_file_without_a_patch_ignored_whitespace_has_no_hunks() {
    let u = unit();
    u.spawner.on(["--raw"]).stdout(raw("M", &["w.txt"]));
    u.spawner.on(["-p"]).stdout("");
    let f = unwrap(file(
        &u,
        &DiffSpec::Index,
        "w.txt",
        &DiffOptions {
            ignore_whitespace: Some(IgnoreWhitespace::All),
            ..DiffOptions::default()
        },
    ));
    assert_eq!(f.summary.path.as_str(), "w.txt");
    assert_eq!(json(&f.summary.status), json!("M"));
    assert!(f.hunks.is_empty());
    assert!(!f.truncated);
    assert_eq!(json(&f.eol), json!("lf"));
    assert!(u.args(1).iter().any(|a| a == "--ignore-all-space"));
}

#[test]
fn max_bytes_caps_hunk_bytes_per_file() {
    let u = unit();
    u.spawner.on(["--raw"]).stdout(format!(
        "{}{}",
        raw("M", &["big.txt"]),
        numstat(4, 0, &["big.txt"])
    ));
    u.spawner.on(["-p"]).stdout(
        [
            "diff --git a/big.txt b/big.txt",
            "index 1111111..2222222 100644",
            "--- a/big.txt",
            "+++ b/big.txt",
            "@@ -0,0 +1,2 @@",
            "+aaaaaaaaaa",
            "+bbbbbbbbbb",
            "@@ -10,0 +12,2 @@",
            "+cccccccccc",
            "+dddddddddd",
            "",
        ]
        .join("\n"),
    );
    let f = unwrap(file(
        &u,
        &DiffSpec::Index,
        "big.txt",
        &DiffOptions {
            max_bytes: Some(25),
            ..DiffOptions::default()
        },
    ));
    assert!(f.truncated);
    assert_eq!(f.hunks.len(), 1);
}

#[test]
fn patch_streams_every_file_with_no_paths_no_summary_needed_and_nothing_for_unknown_paths() {
    let u = unit();
    u.spawner
        .on(["-p"])
        .stdout(format!("{}{}", patch("a.txt"), patch("b.txt")));
    let (all, _) = smol::block_on(collect(u.engine.diff.patch(
        &repo(),
        &DiffSpec::Index,
        &[],
        &none(),
        &o(),
    )));
    let paths: Vec<&str> = all.iter().map(|f| f.summary.path.as_str()).collect();
    assert_eq!(paths, ["a.txt", "b.txt"]);
    assert_eq!(u.calls().len(), 1);
    u.spawner.on(["--raw"]).stdout(format!(
        "{}{}",
        raw("M", &["a.txt"]),
        numstat(1, 1, &["a.txt"])
    ));
    let (items, done) = smol::block_on(collect(u.engine.diff.patch(
        &repo(),
        &DiffSpec::Index,
        &[path("zzz")],
        &none(),
        &o(),
    )));
    assert!(items.is_empty());
    let s = unwrap(done);
    assert_eq!((s.count, s.partial), (0, false));
}

#[test]
fn patch_without_rename_detection_passes_the_paths_through_unchanged() {
    let u = unit();
    u.spawner.on(["-p"]).stdout(patch("a.txt"));
    let (files, _) = smol::block_on(collect(u.engine.diff.patch(
        &repo(),
        &DiffSpec::Index,
        &[path("a.txt")],
        &DiffOptions {
            renames: Some(false),
            ..DiffOptions::default()
        },
        &o(),
    )));
    let paths: Vec<&str> = files.iter().map(|f| f.summary.path.as_str()).collect();
    assert_eq!(paths, ["a.txt"]);
    let args = u.args(0);
    assert_eq!(args[args.len() - 2..], ["--", "a.txt"]);
}

#[test]
fn patch_of_a_combined_plan_is_restricted_to_files_that_differ_from_every_parent() {
    let (a, b, c) = (oid('a'), oid('b'), oid('c'));
    let u = unit();
    u.spawner
        .on(["log", "--no-walk=unsorted"])
        .stdout(commit_record(
            &c,
            &"d".repeat(40),
            &format!("{a} {b}"),
            "merge",
        ));
    u.spawner
        .on(tokens(&[
            "--raw",
            "-z",
            "--numstat",
            "--end-of-options",
            a.as_str(),
            c.as_str(),
        ]))
        .stdout(format!("{}{}", raw("M", &["x.txt"]), raw("M", &["y.txt"])));
    u.spawner
        .on(tokens(&[
            "--raw",
            "-z",
            "--numstat",
            "--end-of-options",
            b.as_str(),
            c.as_str(),
        ]))
        .stdout(raw("M", &["x.txt"]));
    u.spawner.on(["-p"]).stdout(patch("x.txt"));
    let spec = DiffSpec::Commit {
        oid: c.clone(),
        parent: Some(DiffParent::All),
    };
    let (files, _) = smol::block_on(collect(u.engine.diff.patch(
        &repo(),
        &spec,
        &[],
        &none(),
        &o(),
    )));
    let paths: Vec<&str> = files.iter().map(|f| f.summary.path.as_str()).collect();
    assert_eq!(paths, ["x.txt"]);
    let args = u.args(3);
    assert_eq!(
        args[args.len() - 4..],
        [a.as_str(), c.as_str(), "--", "x.txt"]
    );
}

#[test]
fn patch_errors_invalid_options_settle_at_once_git_and_parse_failures_complete_the_stream() {
    let u = unit();
    u.spawner.on(["-p"]).stdout("garbage outside a file\n");
    let broken = u
        .engine
        .diff
        .patch(&repo(), &DiffSpec::Index, &[], &none(), &o());
    assert_eq!(
        err_code(smol::block_on(collect(broken)).1),
        ErrorCode::ParseError
    );
    u.spawner
        .on(["-p"])
        .stderr("fatal: bad revision 'x'\n")
        .exit(128);
    let range = DiffSpec::Range {
        from: rev("x"),
        to: rev("y"),
    };
    let failing = u.engine.diff.patch(&repo(), &range, &[], &none(), &o());
    assert_eq!(
        err_code(smol::block_on(collect(failing)).1),
        ErrorCode::UnknownRevision
    );
    u.spawner
        .on(["rev-parse"])
        .stderr("fatal: not a git repository\n")
        .exit(128);
    let plan_fail = u
        .engine
        .diff
        .patch(&repo(), &DiffSpec::Head, &[], &none(), &o());
    assert_eq!(
        err_code(smol::block_on(collect(plan_fail)).1),
        ErrorCode::NotARepository
    );
}

#[test]
fn cancellation_aborted_signals_and_cancel_mid_stream() {
    let u = unit();
    let token = CancellationToken::new();
    token.cancel();
    let c = CallOptions::with_cancel(token);
    let diff = &u.engine.diff;
    assert_eq!(
        err_code(smol::block_on(diff.summary(
            &repo(),
            &DiffSpec::Index,
            &none(),
            &c
        ))),
        ErrorCode::Cancelled
    );
    assert_eq!(
        err_code(smol::block_on(diff.file(
            &repo(),
            &DiffSpec::Index,
            &path("a"),
            &none(),
            &c
        ))),
        ErrorCode::Cancelled
    );
    assert_eq!(
        err_code(smol::block_on(diff.combined_summary(
            &repo(),
            &[oid('a')],
            &none(),
            &c
        ))),
        ErrorCode::Cancelled
    );
    let aborted = diff.patch(&repo(), &DiffSpec::Index, &[], &none(), &c);
    assert_eq!(
        err_code(smol::block_on(collect(aborted)).1),
        ErrorCode::Cancelled
    );
    assert!(u.calls().is_empty());

    u.spawner
        .on(["-p"])
        .stdout(format!(
            "{}{}{}",
            patch("a.txt"),
            patch("b.txt"),
            patch("c.txt")
        ))
        .hang();
    let mut s = diff.patch(&repo(), &DiffSpec::Index, &[], &none(), &o());
    smol::block_on(async {
        let first = s.next().await.unwrap();
        assert_eq!(first.summary.path.as_str(), "a.txt");
        s.cancel();
        assert_eq!(err_code(s.completion().await), ErrorCode::Cancelled);
    });
}
