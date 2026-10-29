//! The generated repositories of the new `measure-memory` scenarios: the huge diff of `diff`
//! and the small repositories of `tabs-<n>`. Like the `100k` history they are `git fast-import`
//! streams from a seeded generator, written once under `target/memory` and reused while their
//! `.memory-ready` stamp matches.

use std::fmt::Write as _;
use std::io::Write;
use std::path::Path;

use gitaverse_kernel::Result;

use super::{Rng, git, index};
use crate::io_error;

/// Version of the generated `diff` and `tabs-<n>` repositories; a new version regenerates them.
const VERSION: u32 = 1;

/// Lines of the `diff` scenario's generated file, and the share of them changed (one in 20).
pub const DIFF_LINES: u32 = 500_000;
/// Lines of the `diff` scenario's lockfile, every one rewritten in the working copy.
pub const LOCK_LINES: u32 = 300_000;
/// The working-copy files the `diff` scenario selects, in order: the 500k-line file, the
/// lockfile, and a small file to see what the big diffs give back.
pub const DIFF_FILES: [&str; 3] = ["generated.txt", "yarn.lock", "README.md"];

/// The shape of a `tabs-<n>` repository.
pub const SMALL_COMMITS: u32 = 2_000;
/// Files of a `tabs-<n>` repository.
pub const SMALL_FILES: u32 = 500;
/// Branches of a `tabs-<n>` repository (besides `main`).
pub const SMALL_BRANCHES: u32 = 50;
/// Tags of a `tabs-<n>` repository.
pub const SMALL_TAGS: u32 = 200;

/// `true` when `dir` holds the repository `stamp` describes; otherwise it is emptied and made
/// an empty repository on `main`.
fn fresh(dir: &Path, stamp: &str, what: &str, out: &mut dyn Write) -> Result<bool> {
    let ready = dir.join(".git/.memory-ready");
    if std::fs::read_to_string(&ready).is_ok_and(|s| s.trim() == stamp) {
        return Ok(false);
    }
    let _ = writeln!(out, "generating {what} in {}", dir.display());
    if dir.exists() {
        std::fs::remove_dir_all(dir)
            .map_err(|e| io_error(&e, &format!("remove {}", dir.display())))?;
    }
    std::fs::create_dir_all(dir).map_err(|e| io_error(&e, &format!("create {}", dir.display())))?;
    git(dir, &["init", "-q", "-b", "main", "."], None)?;
    Ok(true)
}

/// Records that `dir` holds the repository `stamp` describes (inside `.git`, so the stamp is no
/// working-copy change).
fn stamp(dir: &Path, stamp: &str) -> Result<()> {
    let ready = dir.join(".git/.memory-ready");
    std::fs::write(&ready, stamp).map_err(|e| io_error(&e, &format!("write {}", ready.display())))
}

fn blob(out: &mut String, path: &str, text: &str) {
    let _ = write!(out, "M 100644 inline {path}\ndata {}\n{text}\n", text.len());
}

fn commit_header(out: &mut String, mark: u32, time: u32, subject: &str) {
    let _ = write!(
        out,
        "commit refs/heads/main\nmark :{mark}\n\
         author Developer <dev@example.com> {time} +0000\n\
         committer Developer <dev@example.com> {time} +0000\n\
         data {}\n{subject}\n",
        subject.len() + 1
    );
}

/// Line `i` of the `diff` scenario's generated file; `edit` gives a changed line.
pub fn generated_line(i: u32, edit: u32) -> String {
    let word = super::NOUNS
        .get(index(u64::from(i % 8)))
        .copied()
        .unwrap_or("graph");
    format!(
        "{i:07} {word} value {:08x}",
        i.wrapping_mul(2_654_435_761) ^ edit
    )
}

/// Line `i` of the `diff` scenario's lockfile at `version` (every line differs between
/// versions 1 and 2).
pub fn lock_line(i: u32, version: u32) -> String {
    format!(
        "pkg-{i:06}@^{version}.{}.{} resolved sha512-{:016x}",
        i % 17,
        i % 5,
        u64::from(i).wrapping_mul(0x9e37_79b9_7f4a_7c15) ^ u64::from(version)
    )
}

fn lines(n: u32, mut line: impl FnMut(u32) -> String) -> String {
    let mut text = String::with_capacity(n as usize * 40);
    for i in 0..n {
        text.push_str(&line(i));
        text.push('\n');
    }
    text
}

/// The working copy of the `diff` scenario's generated file: one line in 20 (chosen by a seeded
/// generator, so about 5%) changed.
pub fn edited_generated(n: u32) -> String {
    let mut rng = Rng::new(0x00d1_ff05);
    lines(n, |i| {
        if rng.below(20) == 0 {
            generated_line(i, 0xffff)
        } else {
            generated_line(i, 0)
        }
    })
}

/// Makes sure `dir` holds the `diff` scenario's repository: one commit with a `lines`-line
/// generated file, a `lock`-line lockfile and a README, and a working copy where 5% of the
/// generated lines, every lockfile line and one README line are changed.
///
/// # Errors
///
/// `Io` when the directory cannot be written, `GitFailed` when git fails.
pub fn ensure_diff_repo(dir: &Path, lines_n: u32, lock: u32, out: &mut dyn Write) -> Result<()> {
    let id = format!("diff {VERSION} {lines_n} {lock}");
    if !fresh(
        dir,
        &id,
        &format!("the {lines_n}-line diff repository"),
        out,
    )? {
        return Ok(());
    }
    let [generated, lockfile, readme] = DIFF_FILES;
    let mut stream = String::new();
    commit_header(&mut stream, 1, 1_600_000_000, "Add the generated files");
    blob(
        &mut stream,
        generated,
        &lines(lines_n, |i| generated_line(i, 0)),
    );
    blob(&mut stream, lockfile, &lines(lock, |i| lock_line(i, 1)));
    blob(
        &mut stream,
        readme,
        "# Diff fixture\n\nA generated file and a lockfile.",
    );
    stream.push('\n');
    git(dir, &["fast-import", "--quiet"], Some(stream.as_bytes()))?;
    drop(stream);
    git(dir, &["reset", "--hard", "-q"], None)?;
    let write = |name: &str, text: &str| {
        let path = dir.join(name);
        std::fs::write(&path, text).map_err(|e| io_error(&e, &format!("write {}", path.display())))
    };
    write(generated, &edited_generated(lines_n))?;
    write(lockfile, &lines(lock, |i| lock_line(i, 2)))?;
    write(
        readme,
        "# Diff fixture\n\nA generated file, a lockfile and a change.\n",
    )?;
    stamp(dir, &id)
}

/// The `git fast-import` stream of a `tabs-<n>` repository: `files` files added by the first
/// commit, `commits` commits on `main` that each change one or two of them, `branches`
/// branches and `tags` lightweight tags at random commits; deterministic for a `seed`.
pub fn small_repo_stream(seed: u64, commits: u32, files: u32, branches: u32, tags: u32) -> String {
    let mut rng = Rng::new(seed);
    let mut out = String::with_capacity(commits as usize * 260 + files as usize * 80);
    let mut time = 1_600_000_000_u32;
    commit_header(&mut out, 1, time, "Initial commit");
    for f in 0..files {
        blob(
            &mut out,
            &format!("src/module{}/file{f:03}.txt", f % 20),
            &format!("file {f} of seed {seed:x}"),
        );
    }
    out.push('\n');
    for mark in 2..=commits {
        time += 60 + u32::try_from(rng.below(600)).unwrap_or(0);
        let verb = super::VERBS
            .get(index(rng.below(8)))
            .copied()
            .unwrap_or("Fix");
        commit_header(&mut out, mark, time, &format!("{verb} file (#{mark})"));
        let _ = writeln!(out, "from :{}", mark - 1);
        for _ in 0..=rng.below(2) {
            let f = rng.below(u64::from(files.max(1)));
            blob(
                &mut out,
                &format!("src/module{}/file{f:03}.txt", f % 20),
                &format!("file {f} changed by commit {mark}"),
            );
        }
        out.push('\n');
    }
    for (kind, count) in [("heads/branch", branches), ("tags/v", tags)] {
        for i in 0..count {
            let at = 1 + rng.below(u64::from(commits.max(1)));
            let _ = write!(out, "reset refs/{kind}{i}\nfrom :{at}\n\n");
        }
    }
    out
}

/// Makes sure `dir` holds the `tabs-<n>` repository of `seed`, checked out.
///
/// # Errors
///
/// `Io` when the directory cannot be written, `GitFailed` when git fails.
pub fn ensure_small_repo(dir: &Path, seed: u64, out: &mut dyn Write) -> Result<()> {
    let id = format!("small {VERSION} {seed} {SMALL_COMMITS} {SMALL_FILES}");
    if !fresh(dir, &id, "a small repository", out)? {
        return Ok(());
    }
    let stream = small_repo_stream(seed, SMALL_COMMITS, SMALL_FILES, SMALL_BRANCHES, SMALL_TAGS);
    git(dir, &["fast-import", "--quiet"], Some(stream.as_bytes()))?;
    git(dir, &["reset", "--hard", "-q"], None)?;
    git(dir, &["commit-graph", "write", "--reachable"], None)?;
    stamp(dir, &id)
}
