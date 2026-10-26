//! The scenario catalogue (port of `scenarios.ts`): named recipes that contract suites bind to
//! real git and to fakes.

use std::fmt;
use std::str::FromStr;

use gitaverse_domain::ObjectFormat;
use gitaverse_kernel::Result;

use crate::builder::{
    BranchOptions, CheckoutOptions, CommitOptions, ConflictSpec, InitOptions, MergeOptions,
    RepoFixture, RepoFixtureBuilder, RepoFixtureOptions, SubmoduleOptions, TagOptions,
};
use crate::env::FixtureEnv;
use crate::error::invalid;
use crate::repo::Repo;

/// Every scenario of the catalogue.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum ScenarioName {
    /// Three commits on `main` and a branch `feature` at `b`.
    Basic,
    /// `main` tracks `origin/main` and is one commit ahead.
    TrackedBranch,
    /// `HEAD` detached at `b`.
    Detached,
    /// A bare repository with a branch and an annotated tag.
    Bare,
    /// Five commits, shallow at depth two.
    Shallow,
    /// A branch worktree and a detached one.
    Worktrees,
    /// An initialised submodule at `vendor/lib`.
    Submodules,
    /// A SHA-256 repository.
    Sha256,
    /// Unusual (but Windows-valid) file names.
    UnicodePaths,
    /// CRLF, LF and mixed line endings stored byte for byte.
    Crlf,
    /// A merge in progress with an unmerged file.
    Conflict,
    /// An octopus merge of three branches.
    Octopus,
    /// A second root commit on an unrelated branch.
    Orphan,
    /// 120 tags, half annotated.
    LargeTags,
    /// `pre-commit`, `commit-msg` and `pre-push` hooks that reject.
    HooksReject,
    /// `index.lock` held.
    IndexLocked,
    /// Staged, unstaged, untracked, deleted and ignored files.
    DirtyTree,
    /// A binary file changed between two commits.
    Binary,
    /// A file rename and a directory rename.
    Renames,
    /// An unborn repository.
    Empty,
}

/// Every scenario, in catalogue order.
pub const SCENARIO_NAMES: [ScenarioName; 20] = [
    ScenarioName::Basic,
    ScenarioName::TrackedBranch,
    ScenarioName::Detached,
    ScenarioName::Bare,
    ScenarioName::Shallow,
    ScenarioName::Worktrees,
    ScenarioName::Submodules,
    ScenarioName::Sha256,
    ScenarioName::UnicodePaths,
    ScenarioName::Crlf,
    ScenarioName::Conflict,
    ScenarioName::Octopus,
    ScenarioName::Orphan,
    ScenarioName::LargeTags,
    ScenarioName::HooksReject,
    ScenarioName::IndexLocked,
    ScenarioName::DirtyTree,
    ScenarioName::Binary,
    ScenarioName::Renames,
    ScenarioName::Empty,
];

/// Every scenario of the catalogue (TypeScript `scenarioNames`).
pub fn scenario_names() -> &'static [ScenarioName] {
    &SCENARIO_NAMES
}

/// A scenario recipe: takes a fresh builder and returns it with the scenario's steps added.
pub type Recipe = fn(RepoFixtureBuilder) -> RepoFixtureBuilder;

impl ScenarioName {
    /// The kebab-case name, as in TypeScript (`tracked-branch`).
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Basic => "basic",
            Self::TrackedBranch => "tracked-branch",
            Self::Detached => "detached",
            Self::Bare => "bare",
            Self::Shallow => "shallow",
            Self::Worktrees => "worktrees",
            Self::Submodules => "submodules",
            Self::Sha256 => "sha256",
            Self::UnicodePaths => "unicode-paths",
            Self::Crlf => "crlf",
            Self::Conflict => "conflict",
            Self::Octopus => "octopus",
            Self::Orphan => "orphan",
            Self::LargeTags => "large-tags",
            Self::HooksReject => "hooks-reject",
            Self::IndexLocked => "index-locked",
            Self::DirtyTree => "dirty-tree",
            Self::Binary => "binary",
            Self::Renames => "renames",
            Self::Empty => "empty",
        }
    }

    /// The scenario's recipe (TypeScript `scenarios[name]`).
    pub fn recipe(self) -> Recipe {
        match self {
            Self::Basic => basic,
            Self::TrackedBranch => tracked_branch,
            Self::Detached => detached,
            Self::Bare => bare,
            Self::Shallow => shallow,
            Self::Worktrees => worktrees,
            Self::Submodules => submodules,
            Self::Sha256 => sha256,
            Self::UnicodePaths => unicode_paths,
            Self::Crlf => crlf,
            Self::Conflict => conflict,
            Self::Octopus => octopus,
            Self::Orphan => orphan,
            Self::LargeTags => large_tags,
            Self::HooksReject => hooks_reject,
            Self::IndexLocked => index_locked,
            Self::DirtyTree => dirty_tree,
            Self::Binary => binary,
            Self::Renames => renames,
            Self::Empty => empty,
        }
    }

    /// Adds the scenario's steps to `builder`.
    pub fn apply(self, builder: RepoFixtureBuilder) -> RepoFixtureBuilder {
        (self.recipe())(builder)
    }

    /// Builds the scenario in `env` with default repository options.
    ///
    /// # Errors
    ///
    /// As [`RepoFixtureBuilder::build`].
    pub fn build(self, env: impl Into<FixtureEnv>) -> Result<Repo> {
        self.apply(RepoFixture::in_env(env)).build()
    }

    /// Whether the scenario builds an object format other than SHA-1.
    pub fn object_format(self) -> ObjectFormat {
        if self == Self::Sha256 {
            ObjectFormat::Sha256
        } else {
            ObjectFormat::Sha1
        }
    }
}

impl fmt::Display for ScenarioName {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for ScenarioName {
    type Err = gitaverse_kernel::AppError;

    fn from_str(s: &str) -> Result<Self> {
        SCENARIO_NAMES
            .iter()
            .copied()
            .find(|n| n.as_str() == s)
            .ok_or_else(|| invalid(format!("unknown scenario {s:?}")))
    }
}

fn history(b: RepoFixtureBuilder) -> RepoFixtureBuilder {
    b.commit(
        "a",
        CommitOptions::with_files([("README.md", "hello\n"), ("src/index.ts", "export {};\n")]),
    )
    .commit(
        "b",
        CommitOptions::with_files([("README.md", "hello world\n")]),
    )
    .commit(
        "c",
        CommitOptions::with_files([("docs/guide.md", "# Guide\n")]),
    )
}

const PNG_LIKE: [u8; 14] = [
    0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a, 0, 0, 0, 13, 0xff, 0xfe,
];

fn basic(b: RepoFixtureBuilder) -> RepoFixtureBuilder {
    history(b).branch("feature", BranchOptions::at("b"))
}

fn tracked_branch(b: RepoFixtureBuilder) -> RepoFixtureBuilder {
    b.commit("a", CommitOptions::with_files([("README.md", "hello\n")]))
        .commit(
            "b",
            CommitOptions::with_files([("README.md", "hello world\n")]),
        )
        .remote("origin", crate::builder::RemoteOptions::default())
        .commit(
            "c",
            CommitOptions::with_files([("local.txt", "only local\n")]),
        )
        .branch("feature", BranchOptions::at("b"))
}

fn detached(b: RepoFixtureBuilder) -> RepoFixtureBuilder {
    history(b).detach_at("b")
}

fn bare(b: RepoFixtureBuilder) -> RepoFixtureBuilder {
    history(b.init(InitOptions {
        bare: Some(true),
        object_format: None,
    }))
    .branch("feature", BranchOptions::at("b"))
    .tag("v1.0.0", TagOptions::at("b").message("release"))
}

fn shallow(b: RepoFixtureBuilder) -> RepoFixtureBuilder {
    (1..=5)
        .fold(b, |x, i| {
            x.commit(
                format!("s{i}"),
                CommitOptions::with_files([("f.txt", format!("rev {i}\n"))]),
            )
        })
        .shallow(2)
}

fn worktrees(b: RepoFixtureBuilder) -> RepoFixtureBuilder {
    history(b)
        .branch("feature", BranchOptions::at("b"))
        .worktree(
            "wt-1",
            crate::builder::WorktreeOptions {
                branch: Some("feature".into()),
                detach: false,
            },
        )
        .worktree(
            "wt-detached",
            crate::builder::WorktreeOptions {
                branch: None,
                detach: true,
            },
        )
}

fn submodules(b: RepoFixtureBuilder) -> RepoFixtureBuilder {
    let lib = b.sibling(RepoFixtureOptions::default()).commit(
        "lib-a",
        CommitOptions::with_files([("lib.txt", "library\n")]),
    );
    b.commit("a", CommitOptions::with_files([("README.md", "super\n")]))
        .submodule(
            "lib",
            SubmoduleOptions::from_builder(lib).path("vendor/lib"),
        )
}

fn sha256(b: RepoFixtureBuilder) -> RepoFixtureBuilder {
    b.init(InitOptions {
        bare: None,
        object_format: Some(ObjectFormat::Sha256),
    })
    .commit("a", CommitOptions::with_files([("README.md", "hello\n")]))
    .commit(
        "b",
        CommitOptions::with_files([("README.md", "hello world\n")]),
    )
}

// Every name is valid on Windows too (no `"`, `*`, `?`, `:`, `<`, `>`, `|` or control
// characters), so the catalogue builds on the whole OS matrix; non-ASCII names already force
// git's C-quoting, and `[`/`]` exercise literal pathspecs.
fn unicode_paths(b: RepoFixtureBuilder) -> RepoFixtureBuilder {
    b.commit(
        "a",
        CommitOptions::with_files([
            ("café.txt", "accent\n"),
            ("日本語/ファイル.md", "japanese\n"),
            ("with space/file name.txt", "spaces\n"),
            ("emoji-😀.txt", "emoji\n"),
            ("apostrophe'and#hash.txt", "punctuation\n"),
            ("[glob]{set}.txt", "glob characters\n"),
        ]),
    )
    .commit(
        "b",
        CommitOptions::with_files([("café.txt", "accent changed\n")]),
    )
}

fn crlf(b: RepoFixtureBuilder) -> RepoFixtureBuilder {
    b.crlf("windows.txt", "one\ntwo\nthree\n")
        .files([
            ("unix.txt", "one\ntwo\nthree\n"),
            ("mixed.txt", "one\r\ntwo\nthree\r\n"),
        ])
        .exec(["add", "--", "windows.txt", "unix.txt", "mixed.txt"])
        .commit("a", CommitOptions::default())
}

fn conflict(b: RepoFixtureBuilder) -> RepoFixtureBuilder {
    b.commit("a", CommitOptions::with_files([("README.md", "hello\n")]))
        .conflict(ConflictSpec::default())
}

fn octopus(b: RepoFixtureBuilder) -> RepoFixtureBuilder {
    let side = |b: RepoFixtureBuilder, name: &str, file: &str, content: &str| {
        b.branch(name, BranchOptions::checkout())
            .commit(name, CommitOptions::with_files([(file, content)]))
            .checkout("main", CheckoutOptions::default())
    };
    let b = b.commit("a", CommitOptions::with_files([("README.md", "hello\n")]));
    let b = side(b, "b1", "one.txt", "1\n");
    let b = side(b, "b2", "two.txt", "2\n");
    let b = side(b, "b3", "three.txt", "3\n");
    b.commit("m", CommitOptions::with_files([("main.txt", "m\n")]))
        .merge(["b1", "b2", "b3"], MergeOptions::label("octopus"))
}

fn orphan(b: RepoFixtureBuilder) -> RepoFixtureBuilder {
    b.commit("a", CommitOptions::with_files([("README.md", "hello\n")]))
        .orphan("orphan-branch")
        .commit(
            "o1",
            CommitOptions::with_files([("ORPHAN.md", "no parent\n")]),
        )
}

fn large_tags(b: RepoFixtureBuilder) -> RepoFixtureBuilder {
    (0..120).fold(history(b), |x, i| {
        let name = format!("v0.{i}.0");
        if i % 2 == 0 {
            x.tag(name, TagOptions::default())
        } else {
            let message = format!("release {name}");
            x.tag(name, TagOptions::annotated(message))
        }
    })
}

fn hooks_reject(b: RepoFixtureBuilder) -> RepoFixtureBuilder {
    b.commit("a", CommitOptions::with_files([("README.md", "hello\n")]))
        .hook("pre-commit", "echo \"rejected by hook\" >&2", 1)
        .hook("commit-msg", "echo \"message rejected\" >&2", 1)
        .hook("pre-push", "echo \"push rejected\" >&2", 1)
}

fn index_locked(b: RepoFixtureBuilder) -> RepoFixtureBuilder {
    b.commit("a", CommitOptions::with_files([("README.md", "hello\n")]))
        .lock()
}

fn dirty_tree(b: RepoFixtureBuilder) -> RepoFixtureBuilder {
    b.commit(
        "a",
        CommitOptions::with_files([
            ("tracked.txt", "one\n"),
            ("staged.txt", "one\n"),
            ("deleted.txt", "one\n"),
            ("gone.txt", "one\n"),
        ]),
    )
    .files([
        ("tracked.txt", "one\nunstaged change\n"),
        ("staged.txt", "one\nstaged change\n"),
    ])
    .exec(["add", "--", "staged.txt"])
    .files([("added.txt", "new and staged\n")])
    .exec(["add", "--", "added.txt"])
    .files([("untracked.txt", "untracked\n")])
    .exec(["rm", "-q", "--", "gone.txt"])
    .files([("ignored.log", "ignored\n"), (".gitignore", "*.log\n")])
    .delete_files(["deleted.txt"])
}

fn binary(b: RepoFixtureBuilder) -> RepoFixtureBuilder {
    let mut changed = PNG_LIKE.to_vec();
    changed.extend_from_slice(&[0, 1, 2, 3]);
    b.commit(
        "a",
        CommitOptions::default()
            .file("image.png", PNG_LIKE)
            .file("text.txt", "text\n"),
    )
    .commit("b", CommitOptions::default().file("image.png", changed))
}

fn renames(b: RepoFixtureBuilder) -> RepoFixtureBuilder {
    b.commit(
        "a",
        CommitOptions::with_files([
            (
                "old-name.txt",
                "a fairly long line of text that makes similarity detection reliable\n".repeat(10),
            ),
            (
                "dir/one.txt",
                "first file of a directory that is going to be renamed as a whole\n".repeat(10),
            ),
            (
                "dir/two.txt",
                "second file of a directory that is going to be renamed as a whole\n".repeat(10),
            ),
        ]),
    )
    .exec(["mv", "old-name.txt", "new-name.txt"])
    .commit("b", CommitOptions::default().message("rename file"))
    .exec(["mv", "dir", "renamed-dir"])
    .commit("c", CommitOptions::default().message("rename directory"))
}

fn empty(b: RepoFixtureBuilder) -> RepoFixtureBuilder {
    b
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeSet;

    #[test]
    fn names_are_unique() {
        let set: BTreeSet<&str> = SCENARIO_NAMES.iter().map(|n| n.as_str()).collect();
        assert_eq!(set.len(), SCENARIO_NAMES.len());
    }

    #[test]
    fn every_name_is_registered_and_every_registered_scenario_is_named() {
        for name in scenario_names() {
            assert_eq!(name.as_str().parse::<ScenarioName>().unwrap(), *name);
            assert_eq!(name.to_string(), name.as_str());
            // Every name has a recipe (the match in `recipe` is exhaustive).
            let _recipe: Recipe = name.recipe();
        }
        assert!("nope".parse::<ScenarioName>().is_err());
    }

    #[test]
    fn contains_the_twenty_scenarios_of_the_spec() {
        let mut names: Vec<&str> = SCENARIO_NAMES.iter().map(|n| n.as_str()).collect();
        names.sort_unstable();
        let mut expected = vec![
            "basic",
            "tracked-branch",
            "detached",
            "bare",
            "shallow",
            "worktrees",
            "submodules",
            "sha256",
            "unicode-paths",
            "crlf",
            "conflict",
            "octopus",
            "orphan",
            "large-tags",
            "hooks-reject",
            "index-locked",
            "dirty-tree",
            "binary",
            "renames",
            "empty",
        ];
        expected.sort_unstable();
        assert_eq!(names, expected);
    }

    #[test]
    fn names_are_kebab_case() {
        for name in SCENARIO_NAMES {
            let s = name.as_str();
            let ok = s.split('-').all(|part| {
                !part.is_empty()
                    && part
                        .bytes()
                        .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit())
            });
            assert!(ok, "{s}");
        }
    }

    #[test]
    fn only_sha256_changes_the_object_format() {
        for name in SCENARIO_NAMES {
            let expected = if name == ScenarioName::Sha256 {
                ObjectFormat::Sha256
            } else {
                ObjectFormat::Sha1
            };
            assert_eq!(name.object_format(), expected);
        }
    }
}
