//! Maps a changed path reported by the file watcher to the area it invalidates
//! (architecture.md §9.4). Port of `session/path-classifier.ts`.

use gitaverse_domain::{ChangeArea, RefName, RepositoryInfo};
use serde::{Deserialize, Serialize};

use crate::paths::{normalise_path, path_key, relative_to};

/// Result of [`PathClassifier::classify`]; `ref_name` (TS `ref`) names the loose ref that
/// changed.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PathClassification {
    /// The area the change invalidates.
    pub area: ChangeArea,
    /// The loose ref that changed, when the path names one.
    #[serde(rename = "ref", default, skip_serializing_if = "Option::is_none")]
    pub ref_name: Option<RefName>,
}

impl PathClassification {
    /// A change of `area` that names no ref.
    pub const fn area(area: ChangeArea) -> Self {
        Self {
            area,
            ref_name: None,
        }
    }
}

/// Files directly in a git dir that mark an in-progress operation.
const OP_STATE_FILES: [&str; 8] = [
    "MERGE_HEAD",
    "CHERRY_PICK_HEAD",
    "REVERT_HEAD",
    "REBASE_HEAD",
    "BISECT_LOG",
    "BISECT_START",
    "BISECT_TERMS",
    "BISECT_EXPECTED_REV",
];

/// Directories of a git dir whose content marks an in-progress operation.
const OP_STATE_DIRS: [&str; 3] = ["rebase-merge", "rebase-apply", "sequencer"];

/// Files of `worktrees/<name>` that `git worktree list` shows.
const WORKTREE_LIST_FILES: [&str; 3] = ["HEAD", "gitdir", "locked"];

/// Classifies watcher paths for one session (one worktree of a repository).
///
/// Paths are native absolute paths; both separators are accepted and Windows paths (drive or
/// UNC) compare case-insensitively. The worktree's own git dir is checked before the common
/// dir, because a linked worktree's git dir (`<common>/worktrees/<name>`) lies inside it.
///
/// | Path (relative to) | Area |
/// |---|---|
/// | `HEAD` (git dir) | `head` |
/// | `index` (git dir) | `index` |
/// | `MERGE_HEAD`, `CHERRY_PICK_HEAD`, `REVERT_HEAD`, `REBASE_HEAD`, `BISECT_*`, `rebase-merge/**`, `rebase-apply/**`, `sequencer/**` (git dir) | `opState` |
/// | `config`, `config.worktree` | `config` |
/// | `refs/stash` (common dir) | `stash` (ref `refs/stash`) |
/// | `refs/**` (common dir; `refs/bisect`, `refs/worktree` in the git dir) | `refs` with the ref name |
/// | `packed-refs`, `reftable/**` | `refs` |
/// | `worktrees`, `worktrees/<name>` and its `HEAD`, `gitdir`, `locked`, and the main worktree's `HEAD` seen from a linked one (common dir) | `refs` (which worktrees there are, with which branch) |
/// | `info/exclude`, `info/sparse-checkout` | `worktree` |
/// | `shallow` | `objects` |
/// | anything in the worktree outside its `.git` | `worktree` |
/// | `objects/**`, `logs/**`, `*.lock`, `hooks/**`, `modules/**`, other files | ignored (`None`) |
/// | `refs/gitaverse/**` (the undo chain, which no read model shows) | ignored (`None`) |
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PathClassifier {
    git_dir: String,
    common_dir: String,
    worktree: Option<String>,
    linked: bool,
}

/// What [`PathClassifier::own_git_dir_file`] found (TS `PathClassification | null | undefined`).
enum Own {
    /// A file of this worktree's git dir (possibly ignored).
    Classified(Option<PathClassification>),
    /// Not one of the private files.
    NotOwn,
}

impl PathClassifier {
    /// A classifier for the session of `info`.
    pub fn new(info: &RepositoryInfo) -> Self {
        let git_dir = path_key(info.git_dir.as_str());
        let common_dir = path_key(info.common_dir.as_str());
        let linked = git_dir != common_dir;
        Self {
            git_dir,
            common_dir,
            worktree: info.worktree.as_ref().map(|w| path_key(w.as_str())),
            linked,
        }
    }

    /// The area `changed_path` invalidates, or `None` when the change is irrelevant (objects,
    /// reflogs, lock files, other worktrees' private state, paths outside the repository).
    pub fn classify(&self, changed_path: &str) -> Option<PathClassification> {
        let path = normalise_path(changed_path);
        if let Some(in_git_dir) = relative_to(&self.git_dir, &path) {
            if let Own::Classified(own) = Self::own_git_dir_file(&in_git_dir, self.linked) {
                return own;
            }
            // In the main worktree the git dir is the common dir: fall through to shared files.
            if !self.linked {
                return Self::common_file(&in_git_dir);
            }
            return None;
        }
        if let Some(in_common) = relative_to(&self.common_dir, &path) {
            return Self::common_file(&in_common);
        }
        if let Some(worktree) = &self.worktree
            && let Some(in_worktree) = relative_to(worktree, &path)
        {
            // The worktree's `.git` (directory or gitfile) is never worktree content.
            if in_worktree.split('/').next() == Some(".git") {
                return None;
            }
            return Some(PathClassification::area(ChangeArea::Worktree));
        }
        None
    }

    /// Files private to this worktree's git dir.
    fn own_git_dir_file(rel: &str, linked: bool) -> Own {
        // A linked worktree's own entry in the list: it is removed, moved or locked.
        if linked && matches!(rel, "" | "gitdir" | "locked") {
            return Own::Classified(Some(PathClassification::area(ChangeArea::Refs)));
        }
        if rel.is_empty() || is_lock_file(rel) {
            return Own::Classified(None);
        }
        let segments: Vec<&str> = rel.split('/').collect();
        let first = segments.first().copied().unwrap_or_default();
        if segments.len() == 1 {
            let area = match rel {
                "HEAD" => Some(ChangeArea::Head),
                "index" => Some(ChangeArea::Index),
                "config.worktree" => Some(ChangeArea::Config),
                _ if OP_STATE_FILES.contains(&rel) || OP_STATE_DIRS.contains(&rel) => {
                    Some(ChangeArea::OpState)
                }
                _ => None,
            };
            if let Some(area) = area {
                return Own::Classified(Some(PathClassification::area(area)));
            }
        }
        if OP_STATE_DIRS.contains(&first) {
            return Own::Classified(Some(PathClassification::area(ChangeArea::OpState)));
        }
        if first == "logs" {
            return Own::Classified(None);
        }
        // Per-worktree refs live in the worktree's own git dir.
        if first == "refs" && matches!(segments.get(1), Some(&("bisect" | "worktree"))) {
            return Own::Classified(Some(ref_change(rel, ChangeArea::Refs)));
        }
        Own::NotOwn
    }

    /// Files of the common dir (shared by all worktrees).
    fn common_file(rel: &str) -> Option<PathClassification> {
        if rel.is_empty() || is_lock_file(rel) {
            return None;
        }
        let segments: Vec<&str> = rel.split('/').collect();
        let single = segments.len() == 1;
        let area = |a| Some(PathClassification::area(a));
        match segments.first().copied().unwrap_or_default() {
            "refs" => {
                // Gitaverse's own refs: every command moves the undo chain inside its write,
                // and every read model leaves them out (Rust addition: a refresh of them only
                // made the window load its snapshot twice per operation).
                if segments.get(1) == Some(&"gitaverse") {
                    return None;
                }
                if rel == "refs/stash" {
                    return Some(ref_change(rel, ChangeArea::Stash));
                }
                // `refs` and `refs/<kind>` are directory events: something below changed.
                if segments.len() < 3 {
                    return area(ChangeArea::Refs);
                }
                Some(ref_change(rel, ChangeArea::Refs))
            }
            // `HEAD` is only reached from a linked worktree (the main one classified its own
            // HEAD above): which branch the main worktree has checked out.
            "packed-refs" | "HEAD" if single => area(ChangeArea::Refs),
            "reftable" => area(ChangeArea::Refs),
            "config" if single => area(ChangeArea::Config),
            "shallow" if single => area(ChangeArea::Objects),
            "info" if rel == "info/exclude" || rel == "info/sparse-checkout" => {
                area(ChangeArea::Worktree)
            }
            // The list of worktrees: a folder that appears or goes, where it is, its lock, and
            // its HEAD (which branches are checked out elsewhere).
            "worktrees"
                if match segments.as_slice() {
                    [_] | [_, _] => true,
                    [_, _, file] => WORKTREE_LIST_FILES.contains(file),
                    _ => false,
                } =>
            {
                area(ChangeArea::Refs)
            }
            _ => None,
        }
    }
}

/// Git's lock files (`*.lock`, case-sensitive as git writes them).
#[expect(
    clippy::case_sensitive_file_extension_comparisons,
    reason = "git names lock files `<name>.lock` exactly"
)]
fn is_lock_file(rel: &str) -> bool {
    rel.ends_with(".lock")
}

fn ref_change(rel: &str, area: ChangeArea) -> PathClassification {
    PathClassification {
        area,
        ref_name: RefName::parse(rel).ok(),
    }
}

#[cfg(test)]
mod tests {
    //! Port of `session/path-classifier.test.ts`.

    use gitaverse_domain::{ObjectFormat, RepoId, RepoPath};

    use super::*;
    use crate::test_harness::{InfoOptions, make_info};

    fn main_classifier() -> PathClassifier {
        PathClassifier::new(&make_info(&InfoOptions::default()))
    }

    fn linked_classifier() -> PathClassifier {
        PathClassifier::new(&make_info(&InfoOptions {
            root: Some("/wt/a"),
            git_dir: Some("/repo/.git/worktrees/a"),
            common_dir: Some("/repo/.git"),
            ..InfoOptions::default()
        }))
    }

    #[expect(
        clippy::unnecessary_wraps,
        reason = "compared with `classify`'s Option"
    )]
    fn c(area: ChangeArea) -> Option<PathClassification> {
        Some(PathClassification::area(area))
    }

    #[expect(
        clippy::unnecessary_wraps,
        reason = "compared with `classify`'s Option"
    )]
    fn r(area: ChangeArea, name: &str) -> Option<PathClassification> {
        Some(PathClassification {
            area,
            ref_name: Some(RefName::parse(name).unwrap()),
        })
    }

    #[test]
    fn main_worktree_paths() {
        use ChangeArea::{Config, Head, Index, Objects, OpState, Refs, Stash, Worktree};
        let main = main_classifier();
        let cases: Vec<(&str, Option<PathClassification>)> = vec![
            ("/repo/.git/HEAD", c(Head)),
            ("/repo/.git/index", c(Index)),
            ("/repo/.git/refs/heads/x", r(Refs, "refs/heads/x")),
            (
                "/repo/.git/refs/heads/feature/deep/name",
                r(Refs, "refs/heads/feature/deep/name"),
            ),
            (
                "/repo/.git/refs/remotes/origin/main",
                r(Refs, "refs/remotes/origin/main"),
            ),
            ("/repo/.git/refs/tags/v1.0.0", r(Refs, "refs/tags/v1.0.0")),
            ("/repo/.git/refs/stash", r(Stash, "refs/stash")),
            ("/repo/.git/refs", c(Refs)),
            ("/repo/.git/refs/heads", c(Refs)),
            ("/repo/.git/packed-refs", c(Refs)),
            ("/repo/.git/reftable/tables.list", c(Refs)),
            (
                "/repo/.git/reftable/0x000000000001-0x000000000002-abcd.ref",
                c(Refs),
            ),
            ("/repo/.git/reftable", c(Refs)),
            ("/repo/.git/MERGE_HEAD", c(OpState)),
            ("/repo/.git/CHERRY_PICK_HEAD", c(OpState)),
            ("/repo/.git/REVERT_HEAD", c(OpState)),
            ("/repo/.git/REBASE_HEAD", c(OpState)),
            ("/repo/.git/BISECT_LOG", c(OpState)),
            ("/repo/.git/rebase-merge", c(OpState)),
            ("/repo/.git/rebase-merge/done", c(OpState)),
            ("/repo/.git/rebase-apply/next", c(OpState)),
            ("/repo/.git/sequencer/todo", c(OpState)),
            ("/repo/.git/config", c(Config)),
            ("/repo/.git/config.worktree", c(Config)),
            ("/repo/.git/shallow", c(Objects)),
            ("/repo/.git/info/exclude", c(Worktree)),
            ("/repo/.git/info/sparse-checkout", c(Worktree)),
            ("/repo/.git/worktrees/a/HEAD", c(Refs)),
            ("/repo/.git/worktrees/a/gitdir", c(Refs)),
            ("/repo/.git/worktrees/a/locked", c(Refs)),
            ("/repo/.git/worktrees/a", c(Refs)),
            ("/repo/.git/worktrees", c(Refs)),
            ("/repo/src/a.ts", c(Worktree)),
            ("/repo/dir with spaces/ünïcödé ✓.txt", c(Worktree)),
            ("/repo/.gitignore", c(Worktree)),
            ("/repo", c(Worktree)),
            ("/repo//src///b.ts", c(Worktree)),
            ("/repo/.git/refs/bisect/bad", r(Refs, "refs/bisect/bad")),
        ];
        for (path, expected) in cases {
            assert_eq!(main.classify(path), expected, "{path}");
        }
    }

    #[test]
    fn main_worktree_ignored_paths() {
        let main = main_classifier();
        for path in [
            "/repo/.git/objects/ab/cdef0123",
            "/repo/.git/objects/pack/pack-1.pack",
            "/repo/.git/objects",
            "/repo/.git/logs/HEAD",
            "/repo/.git/logs/refs/heads/main",
            "/repo/.git/index.lock",
            "/repo/.git/HEAD.lock",
            "/repo/.git/refs/heads/main.lock",
            "/repo/.git/packed-refs.lock",
            "/repo/.git/config.lock",
            "/repo/.git/ORIG_HEAD",
            "/repo/.git/FETCH_HEAD",
            "/repo/.git/COMMIT_EDITMSG",
            "/repo/.git/hooks/pre-commit",
            "/repo/.git/modules/sub/HEAD",
            "/repo/.git/gitaverse/journal",
            "/repo/.git/refs/gitaverse/undo",
            "/repo/.git/refs/gitaverse",
            "/repo/.git/worktrees/a/index",
            "/repo/.git/worktrees/a/index.lock",
            "/repo/.git/worktrees/a/ORIG_HEAD",
            "/repo/.git/worktrees/a/logs/HEAD",
            "/repo/.git/info/attributes",
            "/repo/.git/config/odd",
            "/repo/.git/packed-refs/odd",
            "/repo/.git/shallow/odd",
            "/repo/.git",
            "/repo/.git/",
            "/elsewhere/file",
            "/repo2/file",
            "/rep",
        ] {
            assert_eq!(main.classify(path), None, "{path} is ignored");
        }
    }

    #[test]
    fn reports_a_refs_change_without_a_name_for_an_invalid_ref_file_name() {
        assert_eq!(
            main_classifier().classify("/repo/.git/refs/heads/bad..name"),
            c(ChangeArea::Refs)
        );
    }

    #[test]
    fn linked_worktree_paths() {
        use ChangeArea::{Config, Head, Index, OpState, Refs, Worktree};
        let linked = linked_classifier();
        let cases: Vec<(&str, Option<PathClassification>)> = vec![
            ("/repo/.git/worktrees/a/HEAD", c(Head)),
            ("/repo/.git/worktrees/a/index", c(Index)),
            ("/repo/.git/worktrees/a/MERGE_HEAD", c(OpState)),
            ("/repo/.git/worktrees/a/rebase-merge/msgnum", c(OpState)),
            ("/repo/.git/worktrees/a/config.worktree", c(Config)),
            (
                "/repo/.git/worktrees/a/refs/bisect/good-1",
                r(Refs, "refs/bisect/good-1"),
            ),
            ("/repo/.git/worktrees/b/HEAD", c(Refs)),
            ("/repo/.git/worktrees/b", c(Refs)),
            ("/repo/.git/worktrees/b/locked", c(Refs)),
            ("/repo/.git/worktrees/a/gitdir", c(Refs)),
            ("/repo/.git/worktrees/a/locked", c(Refs)),
            ("/repo/.git/worktrees/a", c(Refs)),
            // The main worktree's HEAD: which branch is checked out there.
            ("/repo/.git/HEAD", c(Refs)),
            ("/repo/.git/refs/heads/a", r(Refs, "refs/heads/a")),
            ("/repo/.git/packed-refs", c(Refs)),
            ("/repo/.git/config", c(Config)),
            ("/wt/a/file.txt", c(Worktree)),
        ];
        for (path, expected) in cases {
            assert_eq!(linked.classify(path), expected, "{path}");
        }
    }

    #[test]
    fn linked_worktree_ignored_paths() {
        let linked = linked_classifier();
        for path in [
            // The main worktree's private files are not ours.
            "/repo/.git/HEAD.lock",
            "/repo/.git/index",
            "/repo/.git/MERGE_HEAD",
            "/repo/.git/worktrees/a/logs/HEAD",
            "/repo/.git/worktrees/a/index.lock",
            "/repo/.git/worktrees/b/index",
            "/wt/a/.git",
            "/repo/src/a.ts",
        ] {
            assert_eq!(linked.classify(path), None, "{path} is ignored");
        }
    }

    fn windows_info(root: &str, id: &str) -> RepositoryInfo {
        let sep = if root.contains('\\') { "\\" } else { "/" };
        let git = format!("{root}{sep}.git");
        RepositoryInfo {
            id: RepoId::parse(id).unwrap(),
            worktree: Some(RepoPath::parse(root).unwrap()),
            git_dir: RepoPath::parse(&git).unwrap(),
            common_dir: RepoPath::parse(&git).unwrap(),
            is_bare: false,
            is_shallow: false,
            object_format: ObjectFormat::Sha1,
        }
    }

    #[test]
    fn handles_windows_paths_with_either_separator_and_any_case() {
        let classifier = PathClassifier::new(&windows_info("C:\\Users\\Me\\My Repo", "w"));
        assert_eq!(
            classifier.classify("C:\\Users\\Me\\My Repo\\.git\\HEAD"),
            c(ChangeArea::Head)
        );
        assert_eq!(
            classifier.classify("c:/users/me/my repo/.git/refs/heads/Feature"),
            r(ChangeArea::Refs, "refs/heads/Feature")
        );
        assert_eq!(
            classifier.classify("C:\\Users\\Me\\My Repo\\src\\x.ts"),
            c(ChangeArea::Worktree)
        );
        assert_eq!(
            classifier.classify("C:\\Users\\Me\\My Repo\\.git\\objects\\ab\\cd"),
            None
        );
        assert_eq!(classifier.classify("D:\\Users\\Me\\My Repo\\x"), None);
    }

    #[test]
    fn handles_unc_paths() {
        let classifier = PathClassifier::new(&windows_info("\\\\server\\share\\repo", "u"));
        assert_eq!(
            classifier.classify("\\\\server\\share\\repo\\.git\\index"),
            c(ChangeArea::Index)
        );
        assert_eq!(
            classifier.classify("\\\\server\\share\\repo\\a.txt"),
            c(ChangeArea::Worktree)
        );
    }

    #[test]
    fn a_bare_repository_has_no_worktree_area() {
        let classifier = PathClassifier::new(&make_info(&InfoOptions {
            root: Some("/srv/r.git"),
            common_dir: Some("/srv/r.git"),
            bare: true,
            ..InfoOptions::default()
        }));
        assert_eq!(classifier.classify("/srv/r.git/HEAD"), c(ChangeArea::Head));
        assert_eq!(
            classifier.classify("/srv/r.git/refs/heads/main"),
            r(ChangeArea::Refs, "refs/heads/main")
        );
        assert_eq!(classifier.classify("/srv/other"), None);
    }

    #[test]
    fn a_git_dir_outside_the_worktree_separate_git_dir_is_still_classified() {
        let classifier = PathClassifier::new(&make_info(&InfoOptions {
            root: Some("/work"),
            common_dir: Some("/store/repo.git"),
            ..InfoOptions::default()
        }));
        assert_eq!(
            classifier.classify("/store/repo.git/index"),
            c(ChangeArea::Index)
        );
        assert_eq!(classifier.classify("/work/a"), c(ChangeArea::Worktree));
        assert_eq!(classifier.classify("/work/.git"), None);
    }

    #[test]
    fn a_posix_backslash_is_a_file_name_character() {
        assert_eq!(
            main_classifier().classify("/repo/a\\b.txt"),
            c(ChangeArea::Worktree)
        );
    }

    #[test]
    fn classifications_serialise_with_the_typescript_keys() {
        let v = serde_json::to_value(r(ChangeArea::Stash, "refs/stash")).unwrap();
        assert_eq!(
            v,
            serde_json::json!({ "area": "stash", "ref": "refs/stash" })
        );
        let v = serde_json::to_value(c(ChangeArea::OpState)).unwrap();
        assert_eq!(v, serde_json::json!({ "area": "opState" }));
    }
}
