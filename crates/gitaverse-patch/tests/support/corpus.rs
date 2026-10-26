//! Conflicted files produced by real git (port of `conflicts/__fixtures__/corpus.ts`; test code
//! only): every case builds a repository in an isolated git environment, stops an operation on a
//! conflict and captures the file as git wrote it, plus two oracles computed by git itself from
//! the index stages: `git merge-file -p --ours` and `--theirs` (the merge result with every
//! conflict resolved to one side, non-conflicting changes merged), with the same marker size.
//!
//! Used by the golden test (case metadata; the recorded bytes are read from the TypeScript
//! corpus) and by the real-git oracle test (live capture against the git under test).

#![allow(
    clippy::disallowed_methods,
    clippy::disallowed_types,
    reason = "test code reads golden files, times runs and drives real git; the no-I/O rule \
              (clippy.toml) covers the library"
)]
use std::fs;
use std::path::Path;

use gitaverse_patch::ConflictStyle;
use gitaverse_test_support::git_env::IsolatedGitEnv;

/// One step of a repository recipe (the subset of the TS `RepoFixtureBuilder` the corpus uses).
#[derive(Debug, Clone)]
pub(crate) enum Step {
    /// `git config <key> <value>`.
    Config(&'static str, String),
    /// Writes `files`, deletes `remove`, stages exactly those paths and commits with `label` as
    /// the message.
    Commit {
        label: &'static str,
        files: Vec<(String, String)>,
        remove: Vec<&'static str>,
    },
    /// `git branch <name>`, optionally checked out.
    Branch { name: &'static str, checkout: bool },
    /// `git checkout -q <target>`.
    Checkout(&'static str),
    /// Any git command.
    Exec(Vec<&'static str>),
    /// Writes files into the worktree without staging them.
    Files(Vec<(String, String)>),
}

/// One corpus case.
#[derive(Debug, Clone)]
pub(crate) struct CorpusCase {
    pub(crate) name: String,
    /// Style configured in git (`merge.conflictStyle`) and given to the parser.
    pub(crate) style: ConflictStyle,
    /// Path of the conflicted file.
    pub(crate) path: &'static str,
    pub(crate) marker_size: Option<usize>,
    /// Paths to give `side_labels` (rename cases).
    pub(crate) paths: Option<Vec<String>>,
    pub(crate) recipe: Vec<Step>,
    /// The conflicting git command (must leave `path` conflicted).
    pub(crate) trigger: Vec<&'static str>,
}

/// The captured conflicted file and git's own one-sided resolutions.
#[derive(Debug, Clone)]
pub(crate) struct CapturedCase {
    pub(crate) conflicted: Vec<u8>,
    pub(crate) favor_ours: Vec<u8>,
    pub(crate) favor_theirs: Vec<u8>,
}

fn lines(xs: &[&str]) -> String {
    xs.iter().flat_map(|x| [*x, "\n"]).collect()
}

fn range(from: usize, to: usize) -> Vec<String> {
    (from..=to).map(|i| format!("line {i}")).collect()
}

fn owned_lines(parts: &[Vec<String>]) -> String {
    parts
        .iter()
        .flatten()
        .flat_map(|x| [x.as_str(), "\n"])
        .collect()
}

fn one(s: &str) -> Vec<String> {
    vec![s.to_owned()]
}

fn files(xs: &[(&str, &str)]) -> Vec<(String, String)> {
    xs.iter()
        .map(|(p, c)| ((*p).to_owned(), (*c).to_owned()))
        .collect()
}

fn commit(label: &'static str, fs: Vec<(String, String)>) -> Step {
    Step::Commit {
        label,
        files: fs,
        remove: Vec::new(),
    }
}

/// Two branches editing the same file; `main` holds ours, `theirs` holds theirs.
fn two_sided(
    path: &str,
    base: &str,
    ours: &str,
    theirs: &str,
    extra: &[(&str, &str)],
) -> Vec<Step> {
    let mut base_files = files(extra);
    base_files.push((path.to_owned(), base.to_owned()));
    vec![
        commit("c-base", base_files),
        Step::Branch {
            name: "theirs",
            checkout: true,
        },
        commit("c-theirs", files(&[(path, theirs)])),
        Step::Checkout("main"),
        commit("c-ours", files(&[(path, ours)])),
    ]
}

fn style_config(style: ConflictStyle) -> Step {
    Step::Config("merge.conflictStyle", style.as_str().to_owned())
}

fn with_style(style: ConflictStyle, mut steps: Vec<Step>) -> Vec<Step> {
    steps.insert(0, style_config(style));
    steps
}

const MERGE_THEIRS: [&str; 3] = ["merge", "--no-edit", "theirs"];

/// Every corpus case, in the TypeScript order.
pub(crate) fn corpus() -> Vec<CorpusCase> {
    let base10 = owned_lines(&[range(1, 10)]);
    let many = owned_lines(&[range(1, 40)]);
    let many_ours = owned_lines(&[
        range(1, 4),
        one("ours 5"),
        range(6, 14),
        one("ours 15"),
        one("ours 15b"),
        range(16, 30),
        range(32, 40),
    ]);
    let many_theirs = owned_lines(&[
        one("theirs 1"),
        range(2, 4),
        one("theirs 5"),
        range(6, 14),
        range(16, 29),
        one("theirs 30"),
        one("line 31"),
        range(32, 39),
        one("theirs 40"),
    ]);
    let ten_ours = owned_lines(&[
        range(1, 4),
        one("X"),
        one("ours a"),
        one("ours b"),
        range(8, 10),
    ]);
    let ten_theirs = owned_lines(&[range(1, 4), one("X"), one("theirs a"), range(8, 10)]);

    let case = |name: String,
                style: ConflictStyle,
                path: &'static str,
                recipe: Vec<Step>,
                trigger: &[&'static str]| CorpusCase {
        name,
        style,
        path,
        marker_size: None,
        paths: None,
        recipe,
        trigger: trigger.to_vec(),
    };

    let mut out: Vec<CorpusCase> = Vec::new();
    for style in [
        ConflictStyle::Merge,
        ConflictStyle::Diff3,
        ConflictStyle::Zdiff3,
    ] {
        let s = style.as_str();
        out.push(case(
            format!("{s}-basic"),
            style,
            "file.txt",
            with_style(
                style,
                two_sided("file.txt", &base10, &ten_ours, &ten_theirs, &[]),
            ),
            &MERGE_THEIRS,
        ));
        out.push(case(
            format!("{s}-multi"),
            style,
            "notes.md",
            with_style(
                style,
                two_sided("notes.md", &many, &many_ours, &many_theirs, &[]),
            ),
            &MERGE_THEIRS,
        ));
        out.push(case(
            format!("{s}-crlf"),
            style,
            "win.txt",
            with_style(
                style,
                two_sided(
                    "win.txt",
                    "a\r\nb\r\nc\r\nd\r\n",
                    "a\r\nB ours\r\nc\r\nd\r\n",
                    "a\r\nB theirs\r\nC theirs\r\nd\r\n",
                    &[],
                ),
            ),
            &MERGE_THEIRS,
        ));
        out.push(case(
            format!("{s}-no-final-newline"),
            style,
            "tail.txt",
            with_style(
                style,
                two_sided(
                    "tail.txt",
                    "a\nb\nend",
                    "a\nb\nend ours",
                    "a\nb\nend theirs",
                    &[],
                ),
            ),
            &MERGE_THEIRS,
        ));
    }

    let diff3 = ConflictStyle::Diff3;
    let merge = ConflictStyle::Merge;
    out.push(case(
        "diff3-unicode".into(),
        diff3,
        "ünï/日本.txt",
        vec![
            style_config(diff3),
            commit(
                "c-base",
                files(&[("ünï/日本.txt", &lines(&["α", "β 🙂", "γ"]))]),
            ),
            Step::Branch {
                name: "feature/ünï",
                checkout: true,
            },
            commit(
                "c-theirs",
                files(&[("ünï/日本.txt", &lines(&["α", "β 🎉 theirs", "γ"]))]),
            ),
            Step::Checkout("main"),
            commit(
                "c-ours",
                files(&[("ünï/日本.txt", &lines(&["α", "β 🙂 ours", "γ"]))]),
            ),
        ],
        &["merge", "--no-edit", "feature/ünï"],
    ));
    out.push(case(
        "diff3-delete-vs-modify-lines".into(),
        diff3,
        "file.txt",
        with_style(
            diff3,
            two_sided(
                "file.txt",
                &base10,
                &owned_lines(&[one("line 1"), one("line 2"), range(7, 10)]),
                &ten_theirs,
                &[],
            ),
        ),
        &MERGE_THEIRS,
    ));
    out.push(CorpusCase {
        marker_size: Some(11),
        ..case(
            "merge-marker-size-11".into(),
            merge,
            "big.txt",
            two_sided(
                "big.txt",
                &base10,
                &ten_ours,
                &ten_theirs,
                &[(".gitattributes", "big.txt conflict-marker-size=11\n")],
            ),
            &MERGE_THEIRS,
        )
    });
    // Content that looks like markers: other lengths, other trailing characters, stray `=`.
    out.push(case(
        "merge-marker-lookalikes".into(),
        merge,
        "doc.rst",
        two_sided(
            "doc.rst",
            &lines(&["Title", "=======", "", "<<<<<<<<< nine", "body", ">>>>>>>x"]),
            &lines(&[
                "Title",
                "=======",
                "",
                "<<<<<<<<< nine",
                "body ours",
                "|||||||",
                ">>>>>>>x",
            ]),
            &lines(&[
                "Title",
                "=======",
                "",
                "<<<<<<<<< nine",
                "body theirs",
                "======== eight",
                ">>>>>>>x",
            ]),
            &[],
        ),
        &MERGE_THEIRS,
    ));
    // Criss-cross history: the virtual merge base is itself conflicted, so the diff3 base
    // section holds nested markers of size 9.
    out.push(case(
        "diff3-criss-cross".into(),
        diff3,
        "f.txt",
        vec![
            style_config(diff3),
            commit("c-base", files(&[("f.txt", &lines(&["1", "2", "3"]))])),
            Step::Branch {
                name: "side-b",
                checkout: false,
            },
            commit("c-a", files(&[("f.txt", &lines(&["1", "A", "3"]))])),
            Step::Branch {
                name: "tip-a0",
                checkout: false,
            },
            Step::Checkout("side-b"),
            commit("c-b", files(&[("f.txt", &lines(&["1", "B", "3"]))])),
            Step::Branch {
                name: "side-b1",
                checkout: false,
            },
            Step::Checkout("main"),
            Step::Exec(vec!["merge", "-q", "-s", "ours", "--no-edit", "side-b"]),
            commit("c-m1", files(&[("f.txt", &lines(&["1", "AB", "3"]))])),
            Step::Checkout("side-b1"),
            Step::Exec(vec!["merge", "-q", "-s", "ours", "--no-edit", "tip-a0"]),
            commit("c-m2", files(&[("f.txt", &lines(&["1", "BA", "3"]))])),
        ],
        &["merge", "--no-edit", "main"],
    ));
    // Rename on one side: labels carry `:<path>` suffixes.
    let a20 = owned_lines(&[range(1, 20)]);
    let theirs10 = owned_lines(&[range(1, 9), one("theirs 10"), range(11, 20)]);
    let ours10 = owned_lines(&[range(1, 9), one("ours 10"), range(11, 20)]);
    out.push(CorpusCase {
        paths: Some(vec!["a.txt".into(), "b.txt".into()]),
        ..case(
            "diff3-rename-labels".into(),
            diff3,
            "b.txt",
            vec![
                style_config(diff3),
                commit("c-base", files(&[("a.txt", &a20)])),
                Step::Branch {
                    name: "theirs",
                    checkout: true,
                },
                Step::Commit {
                    label: "c-theirs",
                    files: files(&[("b.txt", &theirs10)]),
                    remove: vec!["a.txt"],
                },
                Step::Checkout("main"),
                commit("c-ours", files(&[("a.txt", &ours10)])),
            ],
            &MERGE_THEIRS,
        )
    });
    // Rebase: theirs is `<abbrev> (<subject>)`, the base is `parent of ...`.
    let mut rebase = with_style(
        diff3,
        two_sided("file.txt", &base10, &ten_ours, &ten_theirs, &[]),
    );
    rebase.push(Step::Checkout("theirs"));
    out.push(case(
        "diff3-rebase-labels".into(),
        diff3,
        "file.txt",
        rebase,
        &["rebase", "main"],
    ));
    out.push(case(
        "merge-cherry-pick-labels".into(),
        merge,
        "file.txt",
        two_sided("file.txt", &base10, &ten_ours, &ten_theirs, &[]),
        &["cherry-pick", "theirs"],
    ));
    out.push(case(
        "merge-stash-labels".into(),
        merge,
        "file.txt",
        vec![
            commit("c-base", files(&[("file.txt", &base10)])),
            Step::Files(files(&[("file.txt", &ten_theirs)])),
            Step::Exec(vec!["stash", "push", "-q"]),
            commit("c-ours", files(&[("file.txt", &ten_ours)])),
        ],
        &["stash", "apply"],
    ));
    // Both sides add the same path: no stage 1, the base is empty.
    out.push(case(
        "diff3-add-add".into(),
        diff3,
        "new.txt",
        vec![
            style_config(diff3),
            commit("c-base", files(&[("keep.txt", "k\n")])),
            Step::Branch {
                name: "theirs",
                checkout: true,
            },
            commit(
                "c-theirs",
                files(&[("new.txt", &lines(&["shared", "theirs"]))]),
            ),
            Step::Checkout("main"),
            commit("c-ours", files(&[("new.txt", &lines(&["shared", "ours"]))])),
        ],
        &MERGE_THEIRS,
    ));
    out
}

/// The corpus case `name`.
pub(crate) fn corpus_case(name: &str) -> CorpusCase {
    corpus()
        .into_iter()
        .find(|c| c.name == name)
        .unwrap_or_else(|| panic!("no corpus case {name}"))
}

fn write_file(repo: &Path, path: &str, content: &[u8]) {
    let target = repo.join(path);
    if let Some(parent) = target.parent() {
        fs::create_dir_all(parent).unwrap();
    }
    fs::write(target, content).unwrap();
}

fn run_steps(env: &IsolatedGitEnv, repo: &Path, steps: &[Step]) {
    for step in steps {
        match step {
            Step::Config(key, value) => {
                env.run_ok(repo, &["config", key, value]);
            }
            Step::Commit {
                label,
                files,
                remove,
            } => {
                let mut touched: Vec<&str> = Vec::new();
                for (p, content) in files {
                    write_file(repo, p, content.as_bytes());
                    touched.push(p);
                }
                for p in remove {
                    fs::remove_file(repo.join(p)).unwrap();
                    touched.push(p);
                }
                if !touched.is_empty() {
                    let mut args = vec!["add", "-A", "--"];
                    args.extend(touched);
                    env.run_ok(repo, &args);
                }
                env.run_ok(repo, &["commit", "-q", "-m", label]);
            }
            Step::Branch { name, checkout } => {
                env.run_ok(repo, &["branch", name]);
                if *checkout {
                    env.run_ok(repo, &["checkout", "-q", name]);
                }
            }
            Step::Checkout(target) => {
                env.run_ok(repo, &["checkout", "-q", target]);
            }
            Step::Exec(args) => {
                env.run_ok(repo, args);
            }
            Step::Files(files) => {
                for (p, content) in files {
                    write_file(repo, p, content.as_bytes());
                }
            }
        }
    }
}

fn stage_blob(env: &IsolatedGitEnv, repo: &Path, stage: u8, path: &str) -> Vec<u8> {
    let spec = format!(":{stage}:{path}");
    let r = env.run(repo, &["cat-file", "blob", &spec]);
    if r.code == 0 { r.stdout } else { Vec::new() }
}

/// Builds the case in `env`, runs its trigger and captures the conflicted file and oracles.
pub(crate) fn capture_case(env: &IsolatedGitEnv, c: &CorpusCase) -> CapturedCase {
    let repo = env.init_repo(&c.name);
    run_steps(env, &repo, &c.recipe);
    let r = env.run(&repo, &c.trigger);
    assert_ne!(
        r.code,
        0,
        "expected a conflict from git {}",
        c.trigger.join(" ")
    );
    let conflicted = fs::read(repo.join(c.path)).unwrap();
    let stages = env.root().join(format!("{}-stages", c.name));
    fs::create_dir_all(&stages).unwrap();
    for (stage, name) in [(1, "base"), (2, "ours"), (3, "theirs")] {
        fs::write(stages.join(name), stage_blob(env, &repo, stage, c.path)).unwrap();
    }
    let size = format!("--marker-size={}", c.marker_size.unwrap_or(7));
    let file = |name: &str| stages.join(name).to_string_lossy().into_owned();
    let (ours, base, theirs) = (file("ours"), file("base"), file("theirs"));
    let favor = |side: &str| {
        let r = env.run(
            &repo,
            &["merge-file", "-p", side, &size, &ours, &base, &theirs],
        );
        assert!(
            (0..128).contains(&r.code),
            "git merge-file failed: {}",
            r.stderr
        );
        r.stdout
    };
    CapturedCase {
        conflicted,
        favor_ours: favor("--ours"),
        favor_theirs: favor("--theirs"),
    }
}
