//! Repository discovery (`git rev-parse` + `git symbolic-ref`). Port of
//! `repo/rev-parse-parser.ts`.

use std::fmt::Write as _;

use gitaverse_domain::{HeadKind, HeadState, ObjectFormat, RepoId, RepositoryInfo};
use gitaverse_kernel::Result;
use serde::Serialize;

use crate::internal::errors::{Near, parse_error, parse_fail};
use crate::internal::utf8::decode_utf8;
use crate::internal::values::{oid_value, ref_name_value, repo_path_value};

const PARSER: &str = "rev-parse";

/// Repository facts plus HEAD, as discovered by [`RevParseParser`]. Serialises as the
/// `RepositoryInfo` fields plus `head`, like the TypeScript intersection type.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize)]
pub struct DiscoveredRepository {
    /// The repository facts.
    #[serde(flatten)]
    pub info: RepositoryInfo,
    /// HEAD.
    pub head: HeadState,
}

fn parse_bool(s: &str) -> Option<bool> {
    match s {
        "true" => Some(true),
        "false" => Some(false),
        _ => None,
    }
}

fn lines(bytes: &[u8]) -> Vec<String> {
    let text = decode_utf8(bytes).replace("\r\n", "\n");
    let mut out: Vec<String> = text.split('\n').map(str::to_owned).collect();
    if out.last().is_some_and(String::is_empty) {
        out.pop();
    }
    out
}

/// `path` with the trailing `prefix` (`sub/dir/`, forward slashes) removed; native separators
/// kept.
fn strip_prefix(path: &str, prefix: &str) -> Option<String> {
    // Replacing `\` by `/` keeps every byte offset, so offsets into `norm` are offsets into
    // `path`.
    let norm = path.replace('\\', "/");
    let mut end = norm.len();
    while end > 1 && norm.as_bytes().get(end - 1) == Some(&b'/') {
        end -= 1;
    }
    let p = prefix.trim_end_matches('/');
    if p.is_empty() {
        return path.get(..end).map(str::to_owned);
    }
    let tail = format!("/{p}");
    if !norm.get(..end)?.ends_with(&tail) {
        return None;
    }
    let top = end - tail.len();
    if top == 0 {
        path.get(..1).map(str::to_owned)
    } else {
        path.get(..top).map(str::to_owned)
    }
}

/// JavaScript's `encodeURIComponent`: every UTF-8 byte except `A-Z a-z 0-9 - _ . ! ~ * ' ( )`
/// as `%XX` (upper case hex).
fn encode_uri_component(s: &str) -> String {
    let mut out = String::with_capacity(s.len() * 3);
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || b"-_.!~*'()".contains(&b) {
            out.push(char::from(b));
        } else {
            let _ = write!(out, "%{b:02X}");
        }
    }
    out
}

fn head_state(oid_text: Option<&str>, symbolic: &str) -> Result<HeadState> {
    let oid = oid_text.map(|t| oid_value(PARSER, t, None)).transpose()?;
    if symbolic.is_empty() {
        let Some(oid) = oid else {
            return parse_fail(PARSER, "HEAD is neither a branch nor a commit", None, None);
        };
        return Ok(HeadState {
            kind: HeadKind::Detached,
            ref_name: None,
            oid: Some(oid),
        });
    }
    let ref_name = ref_name_value(PARSER, symbolic, None)?;
    Ok(HeadState {
        kind: if oid.is_some() {
            HeadKind::Branch
        } else {
            HeadKind::Unborn
        },
        ref_name: Some(ref_name),
        oid,
    })
}

/// Parses repository discovery output.
///
/// `bytes` is the stdout of `git` with [`RevParseParser::ARGS`] run in `path` (exit status 1 is
/// expected for an unborn HEAD, when the last line is absent); `symbolic_ref` is the stdout of
/// `git symbolic-ref -q HEAD` (empty, exit 1, when HEAD is detached). `git rev-parse
/// --show-toplevel` is not used because it fails in bare repositories; the worktree root is
/// `path` minus `--show-prefix` instead, so `path` must be the absolute directory the command
/// ran in. `id` is the URI-encoded common git directory (stable per repository, shared by its
/// linked worktrees).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct RevParseParser;

impl RevParseParser {
    /// The `git` argv (after global options) whose stdout [`Self::parse_all`] expects.
    pub const ARGS: [&'static str; 12] = [
        "rev-parse",
        "--path-format=absolute",
        "--git-dir",
        "--git-common-dir",
        "--is-bare-repository",
        "--is-shallow-repository",
        "--show-object-format",
        "--is-inside-work-tree",
        "--show-prefix",
        "--verify",
        "-q",
        "HEAD",
    ];

    /// The `git` argv for the `symbolic_ref` input.
    pub const SYMBOLIC_REF_ARGS: [&'static str; 3] = ["symbolic-ref", "-q", "HEAD"];

    /// A parser.
    pub fn new() -> Self {
        Self
    }

    /// The repository and HEAD.
    ///
    /// # Errors
    ///
    /// `ParseError` when a line is missing or malformed, the object format is unknown, or
    /// `path` does not end with the reported prefix.
    pub fn parse_all(
        &self,
        bytes: &[u8],
        path: &str,
        symbolic_ref: &[u8],
    ) -> Result<DiscoveredRepository> {
        let l = lines(bytes);
        if l.len() < 7 || l.len() > 8 {
            return parse_fail(
                PARSER,
                "expected 7 or 8 lines",
                None,
                Some(Near::Bytes(bytes)),
            );
        }
        let get = |i: usize| l.get(i).map_or("", String::as_str);
        let (bare_text, shallow_text, format, inside_text, prefix) =
            (get(2), get(3), get(4), get(5), get(6));
        let git_dir = repo_path_value(PARSER, get(0), None)?;
        let common_dir = repo_path_value(PARSER, get(1), None)?;
        let (Some(is_bare), Some(is_shallow), Some(inside)) = (
            parse_bool(bare_text),
            parse_bool(shallow_text),
            parse_bool(inside_text),
        ) else {
            let near = format!("{bare_text} {shallow_text} {inside_text}");
            return parse_fail(
                PARSER,
                "expected true or false",
                None,
                Some(Near::Text(&near)),
            );
        };
        let object_format = match format {
            "sha1" => ObjectFormat::Sha1,
            "sha256" => ObjectFormat::Sha256,
            _ => {
                return parse_fail(
                    PARSER,
                    "unknown object format",
                    None,
                    Some(Near::Text(format)),
                );
            }
        };
        let worktree = if inside {
            let Some(top) = strip_prefix(path, prefix) else {
                return parse_fail(
                    PARSER,
                    "path does not end with the reported prefix",
                    None,
                    Some(Near::Text(prefix)),
                );
            };
            Some(repo_path_value(PARSER, &top, None)?)
        } else if !is_bare {
            return Err(parse_error(
                PARSER,
                "discovery must run inside the worktree of a non-bare repository",
                None,
                None,
            ));
        } else {
            None
        };
        let id = RepoId::parse(&encode_uri_component(common_dir.as_str()))?;
        let head = head_state(
            l.get(7).map(String::as_str),
            decode_utf8(symbolic_ref).trim(),
        )?;
        Ok(DiscoveredRepository {
            info: RepositoryInfo {
                id,
                worktree,
                git_dir,
                common_dir,
                is_bare,
                is_shallow,
                object_format,
            },
            head,
        })
    }
}

#[cfg(test)]
mod tests {
    use gitaverse_domain::RefName;

    use super::*;
    use crate::test_util::{OID_256, OID_A, expect_parse_error, oid, unwrap};

    #[derive(Default)]
    struct Out<'a> {
        git_dir: Option<&'a str>,
        common: Option<&'a str>,
        bare: Option<&'a str>,
        shallow: Option<&'a str>,
        format: Option<&'a str>,
        inside: Option<&'a str>,
        prefix: Option<&'a str>,
        head: Option<&'a str>,
        eol: Option<&'a str>,
    }

    fn out(o: &Out<'_>) -> Vec<u8> {
        let mut lines = vec![
            o.git_dir.unwrap_or("/r/.git"),
            o.common.unwrap_or("/r/.git"),
            o.bare.unwrap_or("false"),
            o.shallow.unwrap_or("false"),
            o.format.unwrap_or("sha1"),
            o.inside.unwrap_or("true"),
            o.prefix.unwrap_or(""),
        ];
        match o.head {
            Some("") => {}
            Some(h) => lines.push(h),
            None => lines.push(OID_A),
        }
        let eol = o.eol.unwrap_or("\n");
        format!("{}{eol}", lines.join(eol)).into_bytes()
    }

    fn parse(o: &Out<'_>, path: &str, sym: &str) -> Result<DiscoveredRepository> {
        RevParseParser::new().parse_all(&out(o), path, sym.as_bytes())
    }

    fn rn(s: &str) -> RefName {
        RefName::parse(s).unwrap()
    }

    #[test]
    fn exposes_the_exact_commands() {
        assert_eq!(RevParseParser::ARGS[0], "rev-parse");
        assert!(RevParseParser::ARGS.contains(&"--path-format=absolute"));
        assert_eq!(RevParseParser::ARGS[9..], ["--verify", "-q", "HEAD"]);
        assert_eq!(
            RevParseParser::SYMBOLIC_REF_ARGS,
            ["symbolic-ref", "-q", "HEAD"]
        );
    }

    #[test]
    fn parses_a_normal_repository_on_a_branch() {
        let r = unwrap(parse(&Out::default(), "/r", "refs/heads/main\n"));
        assert_eq!(
            serde_json::to_value(&r).unwrap(),
            serde_json::json!({
                "id": "%2Fr%2F.git",
                "worktree": "/r",
                "gitDir": "/r/.git",
                "commonDir": "/r/.git",
                "isBare": false,
                "isShallow": false,
                "objectFormat": "sha1",
                "head": { "kind": "branch", "ref": "refs/heads/main", "oid": OID_A },
            })
        );
    }

    #[test]
    fn derives_the_worktree_root_from_a_subdirectory_and_the_prefix() {
        let wt = |prefix: &str, path: &str| {
            unwrap(parse(
                &Out {
                    prefix: Some(prefix),
                    ..Out::default()
                },
                path,
                "refs/heads/main",
            ))
            .info
            .worktree
            .unwrap()
            .to_string()
        };
        assert_eq!(wt("src/deep/", "/r/src/deep"), "/r");
        assert_eq!(wt("src/", "/r/src/"), "/r");
        assert_eq!(wt("r/", "/r"), "/");
        assert_eq!(wt("", "/"), "/");
    }

    #[test]
    fn keeps_native_windows_separators_of_the_given_path() {
        let r = unwrap(parse(
            &Out {
                git_dir: Some("C:/r/.git"),
                common: Some("C:/r/.git"),
                prefix: Some("src/"),
                ..Out::default()
            },
            "C:\\r\\src",
            "refs/heads/main",
        ));
        assert_eq!(r.info.worktree.unwrap().as_str(), "C:\\r");
        assert_eq!(r.info.git_dir.as_str(), "C:/r/.git");
    }

    #[test]
    fn parses_crlf_output() {
        let r = unwrap(parse(
            &Out {
                eol: Some("\r\n"),
                ..Out::default()
            },
            "/r",
            "refs/heads/main\r\n",
        ));
        assert_eq!(r.head.kind, HeadKind::Branch);
    }

    #[test]
    fn parses_unborn_detached_bare_shallow_and_sha256_repositories() {
        assert_eq!(
            unwrap(parse(
                &Out {
                    head: Some(""),
                    ..Out::default()
                },
                "/r",
                "refs/heads/main"
            ))
            .head,
            HeadState {
                kind: HeadKind::Unborn,
                ref_name: Some(rn("refs/heads/main")),
                oid: None
            }
        );
        assert_eq!(
            unwrap(parse(&Out::default(), "/r", "")).head,
            HeadState {
                kind: HeadKind::Detached,
                ref_name: None,
                oid: Some(oid(OID_A))
            }
        );
        let bare = unwrap(parse(
            &Out {
                git_dir: Some("/b.git"),
                common: Some("/b.git"),
                bare: Some("true"),
                inside: Some("false"),
                ..Out::default()
            },
            "/b.git",
            "refs/heads/main",
        ));
        assert!(bare.info.is_bare);
        assert_eq!(bare.info.worktree, None);
        assert!(
            unwrap(parse(
                &Out {
                    shallow: Some("true"),
                    ..Out::default()
                },
                "/r",
                "refs/heads/main"
            ))
            .info
            .is_shallow
        );
        let s256 = unwrap(parse(
            &Out {
                format: Some("sha256"),
                head: Some(OID_256),
                ..Out::default()
            },
            "/r",
            "refs/heads/main",
        ));
        assert_eq!(s256.info.object_format, ObjectFormat::Sha256);
        assert_eq!(s256.head.oid, Some(oid(OID_256)));
    }

    #[test]
    fn uses_the_common_directory_for_the_id_of_a_linked_worktree() {
        let r = unwrap(parse(
            &Out {
                git_dir: Some("/r/.git/worktrees/wt"),
                common: Some("/r/.git"),
                ..Out::default()
            },
            "/wt",
            "refs/heads/feature",
        ));
        assert_eq!(r.info.id.as_str(), "%2Fr%2F.git");
        assert_eq!(r.info.git_dir.as_str(), "/r/.git/worktrees/wt");
    }

    #[test]
    fn rejects_malformed_discovery_output() {
        let d = Out::default;
        let nine = "x\n".repeat(9);
        let cases: [(&str, Vec<u8>, &str, &str, &str); 12] = [
            (
                "too few lines",
                b"/r/.git\n/r/.git\n".to_vec(),
                "/r",
                "refs/heads/main",
                "7 or 8 lines",
            ),
            (
                "too many lines",
                nine.into_bytes(),
                "/r",
                "refs/heads/main",
                "7 or 8 lines",
            ),
            (
                "a relative git dir",
                out(&Out {
                    git_dir: Some(".git"),
                    ..d()
                }),
                "/r",
                "refs/heads/main",
                "absolute path",
            ),
            (
                "a relative common dir",
                out(&Out {
                    common: Some(".git"),
                    ..d()
                }),
                "/r",
                "refs/heads/main",
                "absolute path",
            ),
            (
                "a non-boolean",
                out(&Out {
                    bare: Some("maybe"),
                    ..d()
                }),
                "/r",
                "refs/heads/main",
                "true or false",
            ),
            (
                "an unknown format",
                out(&Out {
                    format: Some("md5"),
                    ..d()
                }),
                "/r",
                "refs/heads/main",
                "object format",
            ),
            (
                "a prefix that does not match the path",
                out(&Out {
                    prefix: Some("other/"),
                    ..d()
                }),
                "/r/src",
                "refs/heads/main",
                "prefix",
            ),
            (
                "a relative path",
                out(&d()),
                "relative",
                "refs/heads/main",
                "absolute path",
            ),
            (
                "running outside the worktree",
                out(&Out {
                    inside: Some("false"),
                    ..d()
                }),
                "/r/.git",
                "refs/heads/main",
                "inside the worktree",
            ),
            (
                "a bad HEAD id",
                out(&Out {
                    head: Some("zz"),
                    ..d()
                }),
                "/r",
                "refs/heads/main",
                "object id",
            ),
            (
                "a bad symbolic ref",
                out(&d()),
                "/r",
                "refs/heads/a..b",
                "ref name",
            ),
            (
                "no HEAD at all",
                out(&Out {
                    head: Some(""),
                    ..d()
                }),
                "/r",
                "",
                "neither a branch nor a commit",
            ),
        ];
        for (_what, stdout, path, sym, reason) in cases {
            expect_parse_error(
                RevParseParser::new().parse_all(&stdout, path, sym.as_bytes()),
                reason,
            );
        }
    }

    #[test]
    fn encodes_like_encode_uri_component() {
        assert_eq!(
            encode_uri_component("/a b/ü-_.!~*'()?#"),
            "%2Fa%20b%2F%C3%BC-_.!~*'()%3F%23"
        );
    }
}
