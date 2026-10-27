//! Path input of the services: native or absolute paths (Windows backslashes, drive letters,
//! paths inside the worktree) become the repository-relative forward-slash form commands take
//! (port of `local/internal/paths.ts`).

use gitaverse_domain::RepoPath;
use gitaverse_kernel::{ErrorCode, Result};

use crate::support::{is_relative_path, local_error};
use crate::types::LocalPathList;

fn is_windows_path(p: &str) -> bool {
    let b = p.as_bytes();
    (b.len() >= 3 && b[0].is_ascii_alphabetic() && b[1] == b':' && matches!(b[2], b'\\' | b'/'))
        || p.starts_with("\\\\")
}

fn is_absolute(p: &str) -> bool {
    p.starts_with('/') || is_windows_path(p)
}

fn outside(input: &str) -> gitaverse_kernel::AppError {
    local_error(
        ErrorCode::InvalidArgument,
        "local.path.outside",
        "The path is outside the worktree.",
    )
    .with_detail("path", input)
}

/// Converts `input` to a repository-relative path of the worktree `worktree`. On a Windows
/// worktree backslashes are separators and absolute paths compare case-insensitively.
///
/// # Errors
///
/// `InvalidArgument` for paths outside the worktree, the worktree itself, `..` segments, NUL or
/// empty input.
pub fn to_repo_relative(worktree: Option<&RepoPath>, input: &str) -> Result<String> {
    let windows = worktree.is_some_and(|r| is_windows_path(r.as_str()));
    let mut s = if windows {
        input.replace('\\', "/")
    } else {
        input.to_owned()
    };
    if is_absolute(&s) || (windows && is_absolute(input)) {
        let Some(root) = worktree else {
            return Err(outside(input));
        };
        let base_owned = if windows {
            root.as_str().replace('\\', "/")
        } else {
            root.as_str().to_owned()
        };
        let base = base_owned.trim_end_matches('/');
        let head: String = s.chars().take(base.chars().count()).collect();
        let same = if windows {
            head.to_lowercase() == base.to_lowercase()
        } else {
            head == base
        };
        let rest = s.get(head.len()..).unwrap_or("");
        if !same || (!rest.is_empty() && !rest.starts_with('/')) {
            return Err(outside(input));
        }
        s = rest.trim_start_matches('/').to_owned();
    }
    if let Some(stripped) = s.strip_prefix("./") {
        s = stripped.to_owned();
    }
    if !is_relative_path(&s) {
        return Err(local_error(
            ErrorCode::InvalidArgument,
            "local.path.invalid",
            "Not a path inside the worktree.",
        )
        .with_detail("path", input));
    }
    Ok(s)
}

/// [`to_repo_relative`] over a list.
///
/// # Errors
///
/// The first conversion error.
pub fn to_repo_relative_vec(worktree: Option<&RepoPath>, inputs: &[String]) -> Result<Vec<String>> {
    inputs
        .iter()
        .map(|i| to_repo_relative(worktree, i))
        .collect()
}

/// [`to_repo_relative`] over a list (`All` stays `All`).
///
/// # Errors
///
/// The first conversion error.
pub fn to_repo_relative_list(
    worktree: Option<&RepoPath>,
    inputs: &LocalPathList,
) -> Result<LocalPathList> {
    match inputs {
        LocalPathList::All => Ok(LocalPathList::All),
        LocalPathList::Paths(p) => to_repo_relative_vec(worktree, p).map(LocalPathList::Paths),
    }
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::*;

    fn root(p: &str) -> RepoPath {
        RepoPath::parse(p).unwrap()
    }

    fn ok(worktree: &RepoPath, input: &str) -> String {
        to_repo_relative(Some(worktree), input).unwrap()
    }

    fn invalid(worktree: Option<&RepoPath>, input: &str) {
        assert_eq!(
            to_repo_relative(worktree, input).unwrap_err().code(),
            ErrorCode::InvalidArgument,
            "{input}"
        );
    }

    // services.test.ts: toRepoRelative
    #[test]
    fn keeps_relative_paths_and_relativises_absolute_ones_posix() {
        let posix = root("/repo");
        assert_eq!(ok(&posix, "a/b.txt"), "a/b.txt");
        assert_eq!(ok(&posix, "./a b/ü.txt"), "a b/ü.txt");
        assert_eq!(ok(&posix, "/repo/dir/"), "dir/");
        assert_eq!(ok(&posix, "back\\slash"), "back\\slash");
        for bad in [
            "/repository/x",
            "/repo",
            "/repo/",
            "/other",
            "../x",
            "a/../../x",
            "",
        ] {
            invalid(Some(&posix), bad);
        }
        invalid(None, "/x");
    }

    #[test]
    fn understands_drive_letters_backslashes_and_case_on_windows() {
        let windows = root("C:\\Work\\Repo");
        assert_eq!(ok(&windows, "src\\main.ts"), "src/main.ts");
        assert_eq!(ok(&windows, "c:\\work\\repo\\src\\main.ts"), "src/main.ts");
        assert_eq!(ok(&windows, "C:/Work/Repo/a b.txt"), "a b.txt");
        invalid(Some(&windows), "D:\\Work\\Repo\\x");
        invalid(Some(&windows), "C:\\Work\\Repository\\x");
        assert_eq!(
            to_repo_relative_list(
                Some(&windows),
                &LocalPathList::Paths(vec!["a\\b".into(), "C:\\Work\\Repo\\c".into()])
            )
            .unwrap(),
            LocalPathList::Paths(vec!["a/b".into(), "c".into()])
        );
        assert_eq!(
            to_repo_relative_list(Some(&windows), &LocalPathList::All).unwrap(),
            LocalPathList::All
        );
        assert!(
            to_repo_relative_list(
                Some(&windows),
                &LocalPathList::Paths(vec!["ok".into(), "..\\up".into()])
            )
            .is_err()
        );
    }

    fn segment() -> impl Strategy<Value = String> {
        "[A-Za-z0-9 _ü-][A-Za-z0-9 ._ü-]{0,8}".prop_filter("a plain segment", |s| {
            s != "." && s != ".." && s.trim() == s && !s.is_empty()
        })
    }

    proptest! {
        // pure.prop.test.ts: toRepoRelative properties
        #[test]
        fn relative_and_absolute_forms_map_to_the_same_path_posix_and_windows(
            segments in proptest::collection::vec(segment(), 1..=4)
        ) {
            let p = segments.join("/");
            let posix = root("/r");
            prop_assert_eq!(to_repo_relative(Some(&posix), &p).unwrap(), p.clone());
            prop_assert_eq!(to_repo_relative(Some(&posix), &format!("/r/{p}")).unwrap(), p.clone());
            let win = root("C:\\R");
            let native = format!("c:\\r\\{}", p.replace('/', "\\"));
            prop_assert_eq!(to_repo_relative(Some(&win), &native).unwrap(), p);
        }
    }
}
