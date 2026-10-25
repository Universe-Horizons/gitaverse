//! `git worktree list --porcelain -z`. Port of `repo/worktree-list-parser.ts`.

use gitaverse_domain::{Worktree, WorktreeFlag};
use gitaverse_kernel::Result;

use crate::internal::bytes::{NUL, split_bytes};
use crate::internal::errors::{Near, parse_fail};
use crate::internal::utf8::decode_utf8;
use crate::internal::values::{oid_value, ref_name_value, repo_path_value};

const PARSER: &str = "worktree list";

/// Parses `git worktree list --porcelain -z` (git 2.36+): attribute tokens per worktree, each
/// worktree ended by an empty token. Paths and lock/prune reasons may contain LF. The first
/// entry is the main worktree. An unborn HEAD (all-zero id) has no `head`. Unknown attributes
/// are ignored (forward compatible).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct WorktreeListParser;

impl WorktreeListParser {
    /// A parser.
    pub fn new() -> Self {
        Self
    }

    /// The worktrees in git's order.
    ///
    /// # Errors
    ///
    /// `ParseError` for an entry that does not start with `worktree`, an invalid path, id or
    /// branch, or a missing final terminator.
    pub fn parse_all(&self, bytes: &[u8]) -> Result<Vec<Worktree>> {
        if bytes.is_empty() {
            return Ok(Vec::new());
        }
        if !bytes.ends_with(&[NUL, NUL]) {
            return parse_fail(
                PARSER,
                "output does not end with an empty record terminator",
                None,
                None,
            );
        }
        let mut out = Vec::new();
        let mut current: Option<Worktree> = None;
        for token in split_bytes(bytes, NUL) {
            let record = out.len();
            if token.is_empty() {
                let Some(w) = current.take() else {
                    return parse_fail(PARSER, "empty worktree entry", Some(record), None);
                };
                out.push(w);
                continue;
            }
            let text = decode_utf8(token);
            let (key, value) = match text.split_once(' ') {
                Some((k, v)) => (k, Some(v)),
                None => (&*text, None),
            };
            let Some(w) = current.as_mut() else {
                let (true, Some(value)) = (key == "worktree", value) else {
                    return parse_fail(
                        PARSER,
                        "entry does not start with \"worktree\"",
                        Some(record),
                        Some(Near::Text(&text)),
                    );
                };
                current = Some(Worktree {
                    path: repo_path_value(PARSER, value, Some(record))?,
                    head: None,
                    branch: None,
                    is_bare: false,
                    is_detached: false,
                    locked: None,
                    prunable: None,
                    is_main: record == 0,
                });
                continue;
            };
            let flag = || WorktreeFlag {
                reason: value.map(str::to_owned),
            };
            match key {
                "HEAD" => {
                    let oid = oid_value(PARSER, value.unwrap_or(""), Some(record))?;
                    if !oid.is_null() {
                        w.head = Some(oid);
                    }
                }
                "branch" => {
                    w.branch = Some(ref_name_value(PARSER, value.unwrap_or(""), Some(record))?);
                }
                "bare" => w.is_bare = true,
                "detached" => w.is_detached = true,
                "locked" => w.locked = Some(flag()),
                "prunable" => w.prunable = Some(flag()),
                _ => {}
            }
        }
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use gitaverse_domain::{RefName, RepoPath};

    use super::*;
    use crate::test_util::assert_empty;
    use crate::test_util::{OID_A, ZERO_OID, bytes, expect_parse_error, nul_join, oid, unwrap};

    fn entry(attrs: &[&str]) -> Vec<u8> {
        bytes!(nul_join(attrs), [0])
    }

    fn wt(path: &str) -> Worktree {
        Worktree {
            path: RepoPath::parse(path).unwrap(),
            head: None,
            branch: None,
            is_bare: false,
            is_detached: false,
            locked: None,
            prunable: None,
            is_main: false,
        }
    }

    fn rn(s: &str) -> RefName {
        RefName::parse(s).unwrap()
    }

    fn reason(s: &str) -> WorktreeFlag {
        WorktreeFlag {
            reason: Some(s.into()),
        }
    }

    #[test]
    fn returns_nothing_for_empty_output() {
        assert_empty(&unwrap(WorktreeListParser::new().parse_all(b"")));
    }

    #[test]
    fn parses_main_linked_detached_locked_prunable_and_bare_worktrees() {
        let head = format!("HEAD {OID_A}");
        let zero = format!("HEAD {ZERO_OID}");
        let input = bytes!(
            entry(&["worktree /repo", &head, "branch refs/heads/main"]),
            entry(&[
                "worktree /wt/feature",
                &head,
                "branch refs/heads/feature",
                "locked"
            ]),
            entry(&[
                "worktree /wt/with\nnewline",
                &head,
                "detached",
                "locked on usb\nstick",
                "prunable gitdir file points to non-existent location",
            ]),
            entry(&[
                "worktree /wt/unborn",
                &zero,
                "branch refs/heads/new",
                "prunable",
                "future-attribute x",
            ]),
        );
        assert_eq!(
            unwrap(WorktreeListParser::new().parse_all(&input)),
            [
                Worktree {
                    is_main: true,
                    head: Some(oid(OID_A)),
                    branch: Some(rn("refs/heads/main")),
                    ..wt("/repo")
                },
                Worktree {
                    head: Some(oid(OID_A)),
                    branch: Some(rn("refs/heads/feature")),
                    locked: Some(WorktreeFlag::default()),
                    ..wt("/wt/feature")
                },
                Worktree {
                    is_detached: true,
                    head: Some(oid(OID_A)),
                    locked: Some(reason("on usb\nstick")),
                    prunable: Some(reason("gitdir file points to non-existent location")),
                    ..wt("/wt/with\nnewline")
                },
                Worktree {
                    branch: Some(rn("refs/heads/new")),
                    prunable: Some(WorktreeFlag::default()),
                    ..wt("/wt/unborn")
                },
            ]
        );
        assert_eq!(
            unwrap(
                WorktreeListParser::new().parse_all(&entry(&["worktree /srv/repo.git", "bare"]))
            ),
            [Worktree {
                is_bare: true,
                is_main: true,
                ..wt("/srv/repo.git")
            }]
        );
    }

    #[test]
    fn accepts_windows_paths() {
        let head = format!("HEAD {OID_A}");
        let r = unwrap(WorktreeListParser::new().parse_all(&entry(&[
            "worktree C:/Users/me/repo",
            &head,
            "detached",
        ])));
        assert_eq!(r[0].path.as_str(), "C:/Users/me/repo");
    }

    #[test]
    fn rejects_malformed_output() {
        let cases: [(&str, Vec<u8>, &str); 8] = [
            (
                "a missing terminator",
                nul_join(&["worktree /repo"]),
                "empty record terminator",
            ),
            ("a single byte", b"\0".to_vec(), "empty record terminator"),
            ("an empty entry", b"\0\0".to_vec(), "empty worktree entry"),
            (
                "an entry without worktree",
                entry(&["HEAD x"]),
                "start with \"worktree\"",
            ),
            (
                "a worktree line without path",
                entry(&["worktree"]),
                "start with \"worktree\"",
            ),
            (
                "a relative path",
                entry(&["worktree repo"]),
                "absolute path",
            ),
            (
                "a bad HEAD",
                entry(&["worktree /r", "HEAD zz"]),
                "object id",
            ),
            (
                "a bad branch",
                entry(&["worktree /r", "branch a..b"]),
                "ref name",
            ),
        ];
        for (_what, input, reason) in cases {
            expect_parse_error(WorktreeListParser::new().parse_all(&input), reason);
        }
    }
}
