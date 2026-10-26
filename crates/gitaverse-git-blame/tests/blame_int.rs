//! Integration tests (I): blame over real git on purpose-built repositories. Port of
//! `blame/blame.int.test.ts`.

#![allow(
    clippy::assert_is_empty,
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::many_single_char_names,
    reason = "test assertions; the TS one-letter commit labels are kept"
)]

mod support;

use std::collections::HashMap;
use std::fmt::Write;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use futures_lite::StreamExt;
use futures_lite::future::poll_once;
use gitaverse_domain::{RepoRelativePath, RepositoryInfo, Revspec};
use gitaverse_git_blame::{GitCliBlame, create_git_cli_blame};
use gitaverse_git_exec::{GitCommand, GitOutput, GitRunner, GitStream, RunOptions};
use gitaverse_git_fixtures::{
    BranchOptions, CheckoutOptions, CommitOptions, MergeOptions, Repo, TagOptions,
};
use gitaverse_kernel::{BoxFuture, CallOptions, CancellationToken, ErrorCode, ResultStream};
use gitaverse_ports::{BlameHunk, BlameOptions, BlamePort, BlamePrevious};

use crate::support::{Harness, blame_deps, collect, info_of, oid, real_blame};

fn path(p: &str) -> RepoRelativePath {
    RepoRelativePath::parse(p).unwrap()
}

fn rev(r: &str) -> Revspec {
    Revspec::parse(r).unwrap()
}

fn run(s: ResultStream<BlameHunk>) -> Vec<BlameHunk> {
    let (items, done) = smol::block_on(collect(s));
    if let Err(e) = done {
        panic!("blame failed: {} {}", e.code(), e.message().fallback);
    }
    items
}

fn blame_with(h: &Harness, repo: &Repo, r: &str, p: &str, o: BlameOptions) -> Vec<BlameHunk> {
    let port = real_blame(&h.stack, None);
    run(port.blame(
        &info_of(repo),
        &rev(r),
        &path(p),
        &o,
        &CallOptions::default(),
    ))
}

fn blame(h: &Harness, repo: &Repo, r: &str, p: &str) -> Vec<BlameHunk> {
    blame_with(h, repo, r, p, BlameOptions::default())
}

fn lines(hunks: &[BlameHunk]) -> Vec<String> {
    hunks.iter().flat_map(|x| x.lines.clone()).collect()
}

fn show(repo: &Repo, spec: &str) -> String {
    let r = repo.git(&["show", spec]).unwrap();
    assert_eq!(r.code, 0, "git show {spec}: {}", r.stderr);
    String::from_utf8_lossy(&r.stdout).into_owned()
}

fn split_lines(content: &str) -> Vec<String> {
    if content.is_empty() {
        return Vec::new();
    }
    content
        .strip_suffix('\n')
        .unwrap_or(content)
        .split('\n')
        .map(str::to_owned)
        .collect()
}

/// Oracle: the lines of the hunks are the file at `rev`, and each line really exists in its
/// blamed commit at the reported original position and path.
fn verify(repo: &Repo, r: &str, p: &str, hunks: &[BlameHunk]) {
    assert_eq!(lines(hunks), split_lines(&show(repo, &format!("{r}:{p}"))));
    let mut next = 1;
    let mut cache: HashMap<String, Vec<String>> = HashMap::new();
    for x in hunks {
        assert_eq!(x.final_start, next);
        next += x.line_count;
        let key = format!("{}:{}", x.oid, x.path);
        let orig = cache
            .entry(key.clone())
            .or_insert_with(|| split_lines(&show(repo, &key)));
        let start = x.orig_start as usize - 1;
        assert_eq!(x.lines, orig[start..start + x.line_count as usize]);
    }
}

fn long(s: &str) -> String {
    format!("{s} {}", "lorem ipsum dolor sit amet ".repeat(2))
}

fn files<const N: usize>(f: [(&str, String); N]) -> CommitOptions {
    CommitOptions::with_files(f)
}

// --- blame over real git ----------------------------------------------------------------------

#[test]
#[ignore = "real-git"]
fn whitespace_only_changes_w_keeps_the_original_attribution() {
    let h = Harness::new();
    let repo = h.build("ws", |b| {
        b.commit(
            "a",
            CommitOptions::with_files([("f.txt", "function f() {\n  return 1;\n}\n")]),
        )
        .commit(
            "b",
            CommitOptions::with_files([("f.txt", "function f() {\n\t\treturn 1;\n}  \n")]),
        )
    });
    let plain = blame(&h, &repo, "HEAD", "f.txt");
    let shape: Vec<_> = plain
        .iter()
        .map(|x| (x.oid.clone(), x.final_start, x.line_count))
        .collect();
    assert_eq!(shape, [(oid(&repo, "a"), 1, 1), (oid(&repo, "b"), 2, 2)]);
    let w = blame_with(
        &h,
        &repo,
        "HEAD",
        "f.txt",
        BlameOptions {
            ignore_whitespace: true,
            ..BlameOptions::default()
        },
    );
    let shape: Vec<_> = w.iter().map(|x| (x.oid.clone(), x.line_count)).collect();
    assert_eq!(shape, [(oid(&repo, "a"), 3)]);
    assert_eq!(lines(&w), ["function f() {", "\t\treturn 1;", "}  "]);
}

#[test]
#[ignore = "real-git"]
fn moves_m_attributes_reordered_lines_to_their_original_commit() {
    let h = Harness::new();
    let block: Vec<String> = ["one", "two", "three", "four", "five"]
        .iter()
        .map(|s| long(s))
        .collect();
    let reordered: Vec<String> = block[3..].iter().chain(&block[..3]).cloned().collect();
    let repo = h.build("moves", |b| {
        b.commit("a", files([("f.txt", format!("{}\n", block.join("\n")))]))
            .commit(
                "b",
                files([("f.txt", format!("{}\n", reordered.join("\n")))]),
            )
    });
    let plain = blame(&h, &repo, "HEAD", "f.txt");
    let mut oids: Vec<_> = plain.iter().map(|x| x.oid.clone()).collect();
    oids.sort();
    oids.dedup();
    let mut expected = vec![oid(&repo, "a"), oid(&repo, "b")];
    expected.sort();
    assert_eq!(oids, expected);
    let moved = blame_with(
        &h,
        &repo,
        "HEAD",
        "f.txt",
        BlameOptions {
            moves: true,
            ..BlameOptions::default()
        },
    );
    assert!(moved.iter().all(|x| x.oid == oid(&repo, "a")));
    verify(&repo, "HEAD", "f.txt", &moved);
}

#[test]
#[ignore = "real-git"]
fn copies_c_attributes_lines_copied_from_another_file_of_the_same_commit() {
    let h = Harness::new();
    let block: Vec<String> = (0..8).map(|i| long(&format!("line {i}"))).collect();
    let rest: Vec<String> = (0..8).map(|i| long(&format!("kept {i}"))).collect();
    let both: Vec<String> = block.iter().chain(&rest).cloned().collect();
    let repo = h.build("copies", |b| {
        b.commit("a", files([("a.txt", format!("{}\n", both.join("\n")))]))
            .commit(
                "b",
                files([
                    ("a.txt", format!("{}\n", rest.join("\n"))),
                    ("b.txt", format!("{}\nnew line in b\n", block.join("\n"))),
                ]),
            )
    });
    let plain = blame(&h, &repo, "HEAD", "b.txt");
    assert!(plain.iter().all(|x| x.oid == oid(&repo, "b")));
    let copied = blame_with(
        &h,
        &repo,
        "HEAD",
        "b.txt",
        BlameOptions {
            copies: true,
            ..BlameOptions::default()
        },
    );
    assert_eq!(copied[0].oid, oid(&repo, "a"));
    assert_eq!(copied[0].path, "a.txt");
    assert_eq!(copied[0].line_count, 8);
    assert_eq!(copied[1].oid, oid(&repo, "b"));
    assert_eq!(copied[1].path, "b.txt");
    assert_eq!(copied[1].lines, ["new line in b"]);
    verify(&repo, "HEAD", "b.txt", &copied);
}

#[test]
#[ignore = "real-git"]
fn copies_from_a_commit_with_several_paths_previous_is_reported_per_path() {
    let h = Harness::new();
    let kept: Vec<String> = (0..6).map(|i| long(&format!("kept {i}"))).collect();
    let grown: Vec<String> = (0..6).map(|i| long(&format!("grown in a {i}"))).collect();
    let fresh: Vec<String> = (0..6).map(|i| long(&format!("fresh in c {i}"))).collect();
    let kept_grown: Vec<String> = kept.iter().chain(&grown).cloned().collect();
    let grown_fresh: Vec<String> = grown.iter().chain(&fresh).cloned().collect();
    let repo = h.build("copies-multi", |b| {
        b.commit("a", files([("a.txt", format!("{}\n", kept.join("\n")))]))
            .commit(
                "b",
                files([
                    ("a.txt", format!("{}\n", kept_grown.join("\n"))),
                    ("c.txt", format!("{}\n", fresh.join("\n"))),
                ]),
            )
            // -C looks for copies in files changed by the same commit, so c touches a.txt and
            // c.txt.
            .commit(
                "c",
                files([
                    ("a.txt", format!("{}\nmore a\n", kept_grown.join("\n"))),
                    ("c.txt", format!("{}\nmore c\n", fresh.join("\n"))),
                    ("f.txt", format!("{}\n", grown_fresh.join("\n"))),
                ]),
            )
    });
    let hunks = blame_with(
        &h,
        &repo,
        "HEAD",
        "f.txt",
        BlameOptions {
            copies: true,
            ..BlameOptions::default()
        },
    );
    let shape: Vec<_> = hunks
        .iter()
        .map(|x| (x.oid.clone(), x.path.to_string(), x.previous.clone()))
        .collect();
    assert_eq!(
        shape,
        [
            (
                oid(&repo, "b"),
                "a.txt".to_owned(),
                Some(BlamePrevious {
                    oid: oid(&repo, "a"),
                    path: path("a.txt")
                })
            ),
            (oid(&repo, "b"), "c.txt".to_owned(), None),
        ]
    );
    verify(&repo, "HEAD", "f.txt", &hunks);
}

#[test]
#[ignore = "real-git"]
fn merges_every_line_is_attributed_to_the_commit_that_wrote_it() {
    let h = Harness::new();
    let base: Vec<String> = (0..12).map(|i| format!("base {i}")).collect();
    let with = |at: usize, text: &str| {
        let v: Vec<String> = base
            .iter()
            .enumerate()
            .map(|(i, l)| if i == at { text.to_owned() } else { l.clone() })
            .collect();
        format!("{}\n", v.join("\n"))
    };
    let repo = h.build("merge", |b| {
        b.commit("a", files([("f.txt", format!("{}\n", base.join("\n")))]))
            .branch("topic", BranchOptions::checkout())
            .commit("t", files([("f.txt", with(9, "topic 9"))]))
            .checkout("main", CheckoutOptions::default())
            .commit("m", files([("f.txt", with(1, "main 1"))]))
            .merge(["topic"], MergeOptions::label("merge").no_ff())
    });
    let hunks = blame(&h, &repo, "HEAD", "f.txt");
    let by_line: HashMap<String, _> = hunks
        .iter()
        .flat_map(|x| x.lines.iter().map(|l| (l.clone(), x.oid.clone())))
        .collect();
    assert_eq!(by_line["main 1"], oid(&repo, "m"));
    assert_eq!(by_line["topic 9"], oid(&repo, "t"));
    assert_eq!(by_line["base 5"], oid(&repo, "a"));
    verify(&repo, "HEAD", "f.txt", &hunks);
}

#[test]
#[ignore = "real-git"]
fn follows_a_chain_of_renames_and_reports_the_name_at_each_commit() {
    let h = Harness::new();
    let body = (0..10)
        .map(|i| long(&format!("body {i}")))
        .collect::<Vec<_>>()
        .join("\n");
    let repo = h.build("chain", |b| {
        b.commit("a", files([("one.txt", format!("{body}\n"))]))
            .exec(["mv", "one.txt", "two.txt"])
            .commit("b", CommitOptions::default().message("to two"))
            .exec(["mv", "two.txt", "three.txt"])
            .commit(
                "c",
                files([("three.txt", format!("{body}\nadded\n"))]).message("to three"),
            )
    });
    let hunks = blame(&h, &repo, "HEAD", "three.txt");
    let shape: Vec<_> = hunks
        .iter()
        .map(|x| (x.oid.clone(), x.path.to_string(), x.line_count))
        .collect();
    assert_eq!(
        shape,
        [
            (oid(&repo, "a"), "one.txt".to_owned(), 10),
            (oid(&repo, "c"), "three.txt".to_owned(), 1),
        ]
    );
    assert_eq!(
        hunks[1].previous,
        Some(BlamePrevious {
            oid: oid(&repo, "b"),
            path: path("two.txt")
        })
    );
    // At the middle commit the same lines carry their then-current name.
    let mid = blame(&h, &repo, "HEAD~1", "two.txt");
    assert!(
        mid.iter()
            .all(|x| x.oid == oid(&repo, "a") && x.path == "one.txt")
    );
    verify(&repo, "HEAD", "three.txt", &hunks);
}

#[test]
#[ignore = "real-git"]
fn tags_annotated_tags_and_expressions_are_resolved_to_commits() {
    let h = Harness::new();
    let repo = h.build("tags", |b| {
        b.commit("a", CommitOptions::with_files([("f.txt", "one\n")]))
            .tag("light", TagOptions::at("a"))
            .commit("b", CommitOptions::with_files([("f.txt", "two\n")]))
            .tag("annotated", TagOptions::annotated("release"))
    });
    assert_eq!(blame(&h, &repo, "light", "f.txt")[0].oid, oid(&repo, "a"));
    assert_eq!(
        blame(&h, &repo, "annotated", "f.txt")[0].oid,
        oid(&repo, "b")
    );
    assert_eq!(
        blame(&h, &repo, "annotated~1", "f.txt")[0].oid,
        oid(&repo, "a")
    );
    assert_eq!(
        blame(&h, &repo, "HEAD^{commit}", "f.txt")[0].oid,
        oid(&repo, "b")
    );
}

#[test]
#[ignore = "real-git"]
fn file_shapes_empty_blank_lines_no_final_newline_bom_tabs_crlf() {
    let h = Harness::new();
    let repo = h.build("shapes", |b| {
        b.commit(
            "a",
            CommitOptions::with_files([
                ("empty.txt", ""),
                ("blank.txt", "\n\n\n"),
                ("nonl.txt", "first\nlast without newline"),
                ("bom.txt", "\u{feff}bom first\nsecond\n"),
                ("tabs.txt", "\tindented\t\ttabs\t\n"),
                ("crlf.txt", "a\r\nb\r\n"),
                ("lone-cr.txt", "a\rb\nc\n"),
            ]),
        )
    });
    assert!(blame(&h, &repo, "HEAD", "empty.txt").is_empty());
    assert_eq!(lines(&blame(&h, &repo, "HEAD", "blank.txt")), ["", "", ""]);
    assert_eq!(
        lines(&blame(&h, &repo, "HEAD", "nonl.txt")),
        ["first", "last without newline"]
    );
    assert_eq!(
        lines(&blame(&h, &repo, "HEAD", "bom.txt")),
        ["\u{feff}bom first", "second"]
    );
    assert_eq!(
        lines(&blame(&h, &repo, "HEAD", "tabs.txt")),
        ["\tindented\t\ttabs\t"]
    );
    assert_eq!(lines(&blame(&h, &repo, "HEAD", "crlf.txt")), ["a\r", "b\r"]);
    assert_eq!(
        lines(&blame(&h, &repo, "HEAD", "lone-cr.txt")),
        ["a\rb", "c"]
    );
}

#[test]
#[ignore = "real-git"]
fn lines_that_look_like_porcelain_headers_are_content() {
    let h = Harness::new();
    let fake = format!("{} 1 1 1", "a".repeat(40));
    let repo = h.build("lookalike", |b| {
        b.commit(
            "a",
            files([(
                "f.txt",
                format!("{fake}\nauthor Mallory\nfilename ../../etc/passwd\n\tx\n"),
            )]),
        )
    });
    let hunks = blame(&h, &repo, "HEAD", "f.txt");
    assert_eq!(
        lines(&hunks),
        [
            fake.as_str(),
            "author Mallory",
            "filename ../../etc/passwd",
            "\tx"
        ]
    );
    assert!(hunks.iter().all(|x| x.path == "f.txt"));
}

#[test]
#[ignore = "real-git"]
fn binary_and_invalid_utf_8_content_does_not_break_the_stream() {
    let h = Harness::new();
    let bytes: [u8; 9] = [0x61, 0x0a, 0xff, 0xfe, 0x00, 0x62, 0x0a, 0x80, 0x0a];
    let repo = h.build("bin", |b| {
        b.commit("a", CommitOptions::with_files([("f.bin", bytes)]))
    });
    let hunks = blame(&h, &repo, "HEAD", "f.bin");
    assert_eq!(lines(&hunks), ["a", "\u{fffd}\u{fffd}\u{0}b", "\u{fffd}"]);
}

#[test]
#[ignore = "real-git"]
fn file_names_that_git_quotes_quotes_backslashes_tabs_unicode_leading_dashes() {
    let h = Harness::new();
    let names: Vec<&str> = if cfg!(windows) {
        vec!["-dash.txt", "--help", "sp ace/é.txt", "日本語.txt"]
    } else {
        vec![
            "-dash.txt",
            "--help",
            "we\"ird.txt",
            "back\\slash.txt",
            "tab\tname.txt",
            "sp ace/é 日本.txt",
        ]
    };
    let list: Vec<(String, String)> = names
        .iter()
        .enumerate()
        .map(|(i, n)| ((*n).to_owned(), format!("content {i}\n")))
        .collect();
    let repo = h.build("names", |b| b.commit("a", CommitOptions::with_files(list)));
    for (i, n) in names.iter().enumerate() {
        let hunks = blame(&h, &repo, "HEAD", n);
        assert_eq!(hunks[0].path, *n);
        assert_eq!(hunks[0].lines, [format!("content {i}")]);
    }
}

#[test]
#[ignore = "real-git"]
fn a_renamed_file_whose_new_name_needs_quoting_reports_the_old_and_new_names() {
    if cfg!(windows) {
        return;
    }
    let h = Harness::new();
    let body = (0..10)
        .map(|i| long(&format!("q {i}")))
        .collect::<Vec<_>>()
        .join("\n");
    let repo = h.build("qrename", |b| {
        b.commit("a", files([("plain.txt", format!("{body}\n"))]))
            .exec(["mv", "plain.txt", "q\"uo\\te é.txt"])
            .commit("b", CommitOptions::default().message("rename"))
    });
    let hunks = blame(&h, &repo, "HEAD", "q\"uo\\te é.txt");
    assert_eq!(hunks[0].oid, oid(&repo, "a"));
    assert_eq!(hunks[0].path, "plain.txt");
    assert_eq!(hunks[0].line_count, 10);
}

#[test]
#[ignore = "real-git"]
fn different_authors_committers_and_time_zones_are_reported() {
    let h = Harness::new();
    let repo = h.build("people", |b| {
        b.commit(
            "a",
            CommitOptions::with_files([("f.txt", "one\n")]).author("Zoë 日本", "zoe@example.org"),
        )
        .commit(
            "b",
            CommitOptions::with_files([("f.txt", "one\ntwo\n")]).author("Bob", "bob@example.org"),
        )
    });
    let hunks = blame(&h, &repo, "HEAD", "f.txt");
    let shape: Vec<_> = hunks
        .iter()
        .map(|x| {
            (
                x.author.name.as_str(),
                x.author.email.as_str(),
                x.summary.as_str(),
            )
        })
        .collect();
    assert_eq!(
        shape,
        [
            ("Zoë 日本", "zoe@example.org", "a"),
            ("Bob", "bob@example.org", "b")
        ]
    );
    assert!(hunks[0].committer.time > 0);
    // TS `Number.isInteger(offsetMinutes)`: an `i32` always is.
    let _: i32 = hunks[0].author.offset_minutes;
}

#[test]
#[ignore = "real-git"]
fn large_file_30000_lines_alternating_between_two_commits() {
    let h = Harness::new();
    let n = 30_000;
    let a: Vec<String> = (0..n).map(|i| format!("line {i} original")).collect();
    let b2: Vec<String> = a
        .iter()
        .enumerate()
        .map(|(i, l)| {
            if i % 2 == 1 {
                format!("line {i} changed")
            } else {
                l.clone()
            }
        })
        .collect();
    let repo = h.build("large", |b| {
        b.commit("a", files([("f.txt", format!("{}\n", a.join("\n")))]))
            .commit("b", files([("f.txt", format!("{}\n", b2.join("\n")))]))
    });
    // TS also bounds the run at 30 s; gating tests make no timing assertions (ADR-0003).
    let hunks = blame(&h, &repo, "HEAD", "f.txt");
    assert_eq!(hunks.len(), n);
    assert_eq!(lines(&hunks), b2);
    assert_eq!(hunks[1].oid, oid(&repo, "b"));
}

#[test]
#[ignore = "real-git"]
fn one_very_long_line_2_mb_survives_chunking() {
    let h = Harness::new();
    let big = "x".repeat(2_000_000);
    let repo = h.build("longline", |b| {
        b.commit("a", files([("f.txt", format!("{big}\nshort\n"))]))
    });
    let hunks = blame(&h, &repo, "HEAD", "f.txt");
    assert_eq!(hunks[0].lines[0].len(), 2_000_000);
    assert_eq!(lines(&hunks)[1..], ["short"]);
}

#[test]
#[ignore = "real-git"]
fn cancelling_a_running_blame_yields_cancelled_and_does_not_hang() {
    let h = Harness::new();
    let n = 60_000;
    let text = (0..n).fold(String::new(), |mut t, i| {
        writeln!(t, "line {i} {}", "y".repeat(40)).unwrap();
        t
    });
    let repo = h.build("cancel", |b| b.commit("a", files([("f.txt", text)])));
    let port = real_blame(&h.stack, Some(0));
    let token = CancellationToken::new();
    let mut s = port.blame(
        &info_of(&repo),
        &rev("HEAD"),
        &path("f.txt"),
        &BlameOptions::default(),
        &CallOptions::with_cancel(token.clone()),
    );
    smol::block_on(async {
        let _ = poll_once(s.next()).await;
        token.cancel();
        assert_eq!(
            s.completion().await.unwrap_err().code(),
            ErrorCode::Cancelled
        );
    });
    // The executor stays usable afterwards.
    assert!(!blame(&h, &repo, "HEAD", "f.txt").is_empty());
}

#[test]
#[ignore = "real-git"]
fn a_repository_record_without_a_worktree_git_dir_access_blames_the_same() {
    let h = Harness::new();
    let repo = h.build("norepo", |b| {
        b.commit("a", CommitOptions::with_files([("f.txt", "x\n")]))
    });
    let info = RepositoryInfo {
        worktree: None,
        ..info_of(&repo)
    };
    let port = real_blame(&h.stack, Some(0));
    let s = port.blame(
        &info,
        &rev("HEAD"),
        &path("f.txt"),
        &BlameOptions::default(),
        &CallOptions::default(),
    );
    let (got, done) = smol::block_on(collect(s));
    assert!(done.is_ok());
    assert_eq!(got.len(), 1);
}

// --- blame cache over real git ----------------------------------------------------------------

/// An executor that counts the blame processes it starts.
struct Counting {
    inner: Arc<dyn GitRunner>,
    blames: Arc<AtomicUsize>,
}

impl Counting {
    fn note(&self, cmd: &GitCommand) {
        if cmd.args.iter().any(|a| a == "blame") {
            self.blames.fetch_add(1, Ordering::SeqCst);
        }
    }
}

impl GitRunner for Counting {
    fn run<'a>(
        &'a self,
        cmd: &'a GitCommand,
        limits: RunOptions,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, gitaverse_kernel::Result<GitOutput>> {
        self.note(cmd);
        self.inner.run(cmd, limits, opts)
    }

    fn stream(&self, cmd: &GitCommand, opts: &CallOptions) -> GitStream {
        self.note(cmd);
        self.inner.stream(cmd, opts)
    }
}

fn counting_blame(h: &Harness) -> (GitCliBlame, Arc<AtomicUsize>) {
    let blames = Arc::new(AtomicUsize::new(0));
    let mut deps = blame_deps(&h.stack, None);
    deps.executor = Arc::new(Counting {
        inner: deps.executor,
        blames: Arc::clone(&blames),
    });
    (create_git_cli_blame(deps), blames)
}

#[test]
#[ignore = "real-git"]
fn serves_repeats_from_the_cache_but_never_a_stale_moving_ref() {
    let h = Harness::new();
    let repo = h.build("cache", |b| {
        b.commit("a", CommitOptions::with_files([("f.txt", "one\n")]))
    });
    let (port, blames) = counting_blame(&h);
    let info = info_of(&repo);
    let call = |r: &str| {
        run(port.blame(
            &info,
            &rev(r),
            &path("f.txt"),
            &BlameOptions::default(),
            &CallOptions::default(),
        ))
    };
    let first = call("HEAD");
    let second = call("HEAD");
    assert_eq!(second, first);
    assert_eq!(blames.load(Ordering::SeqCst), 1);
    assert_eq!(port.cache().len(), 1);
    // A new commit moves HEAD: the next blame must see it.
    repo.write_file("f.txt", "one\ntwo\n").unwrap();
    repo.git(&["add", "-A"]).unwrap();
    repo.git(&["commit", "-q", "-m", "second"]).unwrap();
    let third = call("HEAD");
    assert_eq!(lines(&third), ["one", "two"]);
    assert_eq!(blames.load(Ordering::SeqCst), 2);
    // The old commit is still cached under its id.
    let old = call(repo.oid("a"));
    assert_eq!(lines(&old), ["one"]);
    assert_eq!(blames.load(Ordering::SeqCst), 2);
}

#[test]
#[ignore = "real-git"]
fn cached_and_uncached_ports_return_identical_hunks_for_a_rename_scenario() {
    let h = Harness::new();
    let body = (0..12)
        .map(|i| long(&format!("r {i}")))
        .collect::<Vec<_>>()
        .join("\n");
    let repo = h.build("cache-rename", |b| {
        b.commit("a", files([("x.txt", format!("{body}\n"))]))
            .exec(["mv", "x.txt", "y.txt"])
            .commit("b", CommitOptions::default().message("mv"))
    });
    let info = info_of(&repo);
    let cached = real_blame(&h.stack, None);
    let plain = real_blame(&h.stack, Some(0));
    let call = |p: &GitCliBlame| {
        run(p.blame(
            &info,
            &rev("HEAD"),
            &path("y.txt"),
            &BlameOptions::default(),
            &CallOptions::default(),
        ))
    };
    let a = call(&cached);
    let a2 = call(&cached);
    let p = call(&plain);
    assert_eq!(a, p);
    assert_eq!(a2, p);
}
