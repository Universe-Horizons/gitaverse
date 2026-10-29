//! `git submodule status` joined with `.gitmodules`. Port of
//! `repo/submodule-status-parser.ts`.

use std::collections::BTreeSet;

use gitaverse_domain::{RepoRelativePath, Submodule, SubmoduleState};
use gitaverse_kernel::Result;

use crate::internal::bytes::{CR, DQUOTE, LF, NUL, split_bytes};
use crate::internal::errors::{Near, parse_fail};
use crate::internal::utf8::decode_utf8;
use crate::internal::values::{oid_value, rel_path_value};
use crate::text::{quoted_length, unquote_c_path};

use super::config_list_parser::split_config_token;

const PARSER: &str = "submodule status";

#[derive(Debug)]
struct Declared {
    name: String,
    path: Option<String>,
    url: Option<String>,
}

/// Compare in normalised form (`lib/` and `lib` are the same submodule path).
fn normalized(path: &str) -> String {
    RepoRelativePath::parse(path).map_or_else(|_| path.to_owned(), RepoRelativePath::into_string)
}

/// The submodules declared in `git config -z --file .gitmodules --list` output, in order of
/// first appearance.
fn declared_submodules(config: &[u8]) -> Vec<Declared> {
    let mut out: Vec<Declared> = Vec::new();
    for token in split_bytes(config, NUL) {
        let (key, value) = split_config_token(token);
        // submodule.<name>.<var>; <name> may itself contain dots.
        let Some(rest) = key.strip_prefix("submodule.") else {
            continue;
        };
        let Some((name, variable)) = rest.rsplit_once('.') else {
            continue;
        };
        if name.is_empty() {
            continue;
        }
        let index = if let Some(i) = out.iter().position(|d| d.name == name) {
            i
        } else {
            out.push(Declared {
                name: name.to_owned(),
                path: None,
                url: None,
            });
            out.len() - 1
        };
        let Some(d) = out.get_mut(index) else {
            continue;
        };
        match variable {
            "path" => d.path = Some(normalized(&value)),
            "url" => d.url = Some(value),
            _ => {}
        }
    }
    out
}

/// The path of a status line remainder `path` or `path (describe)`, preferring declared paths.
fn status_path<'a>(rest: &'a str, known: &[&'a str]) -> &'a str {
    let best = known
        .iter()
        .copied()
        .filter(|p| {
            rest == *p
                || rest
                    .strip_prefix(*p)
                    .is_some_and(|after| after.starts_with(" ("))
        })
        .fold(None::<&str>, |best, p| match best {
            Some(b) if b.len() >= p.len() => Some(b),
            _ => Some(p),
        });
    if let Some(best) = best {
        return best;
    }
    // ` \([^()]*\)$`: a trailing `(describe)` without nested parentheses.
    if let Some(inner_end) = rest.strip_suffix(')')
        && let Some(open) = inner_end.rfind('(')
    {
        let inner = inner_end.get(open + 1..).unwrap_or("");
        if !inner.contains(')') && open > 0 && inner_end.as_bytes().get(open - 1) == Some(&b' ') {
            return rest.get(..open - 1).unwrap_or(rest);
        }
    }
    rest
}

/// `^([ +\-U])([0-9a-f]{40}|[0-9a-f]{64}) (.+)$`: state character, id and remainder.
fn status_line(text: &str) -> Option<(char, &str, &str)> {
    let mut chars = text.chars();
    let flag = chars
        .next()
        .filter(|c| matches!(c, ' ' | '+' | '-' | 'U'))?;
    let after = chars.as_str();
    let hex_run = after
        .bytes()
        .take_while(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
        .count();
    for len in [40, 64] {
        if hex_run >= len && after.as_bytes().get(len) == Some(&b' ') {
            let rest = after.get(len + 1..)?;
            if rest.is_empty() {
                return None;
            }
            return Some((flag, after.get(..len)?, rest));
        }
    }
    None
}

/// Parses `git submodule status` (one line per submodule: a state character, the commit, the
/// path and an optional `(describe)`) together with `git config -z --file .gitmodules --list`,
/// which supplies names and URLs and disambiguates paths containing spaces or parentheses.
///
/// States: `-` uninitialized, `+` checked-out commit differs from the index (modified), `U`
/// merge conflict, space initialized; a submodule declared in `.gitmodules` without a status
/// line is `missing`. `head` is the commit of the status line (omitted when all zeros, as for
/// conflicts).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct SubmoduleStatusParser;

impl SubmoduleStatusParser {
    /// A parser.
    pub fn new() -> Self {
        Self
    }

    /// Status entries in git's order followed by missing ones.
    ///
    /// # Errors
    ///
    /// `ParseError` for a malformed status line or an invalid path.
    pub fn parse_all(
        &self,
        status_bytes: &[u8],
        gitmodules_config_bytes: &[u8],
    ) -> Result<Vec<Submodule>> {
        let declared = declared_submodules(gitmodules_config_bytes);
        let known: Vec<&str> = declared.iter().filter_map(|d| d.path.as_deref()).collect();
        let mut out = Vec::new();
        let mut seen = BTreeSet::new();
        let mut record = 0;
        for raw in split_bytes(status_bytes, LF) {
            let line = raw.strip_suffix(&[CR]).unwrap_or(raw);
            if line.is_empty() {
                continue;
            }
            let text = decode_utf8(line);
            let Some((flag, oid_text, rest)) = status_line(&text) else {
                return parse_fail(
                    PARSER,
                    "malformed status line",
                    Some(record),
                    Some(Near::Text(&text)),
                );
            };
            // The state character and the hex id before the path are ASCII.
            let rest_bytes = line.get(2 + oid_text.len()..).unwrap_or(&[]);
            let quoted = if rest_bytes.first() == Some(&DQUOTE) {
                quoted_length(rest_bytes)
            } else {
                None
            };
            let path_text = match quoted {
                Some(n) => unquote_c_path(rest_bytes.get(..n).unwrap_or(&[])).path,
                None => status_path(rest, &known).to_owned(),
            };
            let path = rel_path_value(PARSER, &path_text, Some(record))?;
            let oid = oid_value(PARSER, oid_text, Some(record))?;
            let d = declared
                .iter()
                .find(|x| x.path.as_deref() == Some(path.as_str()));
            seen.insert(path.as_str().to_owned());
            out.push(Submodule {
                name: d.map_or_else(|| path.as_str().to_owned(), |d| d.name.clone()),
                url: d.and_then(|d| d.url.clone()),
                head: (!oid.is_null()).then_some(oid),
                state: match flag {
                    '-' => SubmoduleState::Uninitialized,
                    '+' => SubmoduleState::Modified,
                    'U' => SubmoduleState::Conflict,
                    _ => SubmoduleState::Initialized,
                },
                path,
            });
            record += 1;
        }
        for d in &declared {
            let Some(p) = &d.path else {
                continue;
            };
            if seen.contains(p) {
                continue;
            }
            out.push(Submodule {
                name: d.name.clone(),
                path: rel_path_value(PARSER, p, None)?,
                url: d.url.clone(),
                head: None,
                state: SubmoduleState::Missing,
            });
        }
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_util::assert_empty;
    use crate::test_util::{
        OID_256, OID_A, ZERO_OID, expect_parse_error, nul_join, nul_terminated, oid, unwrap,
    };

    fn modules(entries: &[(&str, &str, Option<&str>)]) -> Vec<u8> {
        let mut tokens = Vec::new();
        for (name, path, url) in entries {
            tokens.push(format!("submodule.{name}.path\n{path}"));
            if let Some(url) = url {
                tokens.push(format!("submodule.{name}.url\n{url}"));
            }
        }
        nul_join(&tokens)
    }

    fn sm(
        name: &str,
        path: &str,
        url: Option<&str>,
        head: Option<&str>,
        state: SubmoduleState,
    ) -> Submodule {
        Submodule {
            name: name.into(),
            path: RepoRelativePath::parse(path).unwrap(),
            url: url.map(str::to_owned),
            head: head.map(oid),
            state,
        }
    }

    fn parse(status: &[u8], config: &[u8]) -> Result<Vec<Submodule>> {
        SubmoduleStatusParser::new().parse_all(status, config)
    }

    #[test]
    fn parses_every_state_and_joins_names_and_urls_from_gitmodules() {
        let status = format!(
            " {OID_A} vendor/lib (v1.0-3-gabcdef)\n+{OID_A} with space (heads/main)\n-{OID_A} uninit\nU{ZERO_OID} conflicted\n"
        );
        let config = modules(&[
            ("lib", "vendor/lib", Some("https://example.com/lib.git")),
            ("space", "with space", None),
            ("un.dotted.name", "uninit", Some("u")),
            ("c", "conflicted", None),
            ("gone", "missing/dir", Some("g")),
        ]);
        assert_eq!(
            unwrap(parse(status.as_bytes(), &config)),
            [
                sm(
                    "lib",
                    "vendor/lib",
                    Some("https://example.com/lib.git"),
                    Some(OID_A),
                    SubmoduleState::Initialized
                ),
                sm(
                    "space",
                    "with space",
                    None,
                    Some(OID_A),
                    SubmoduleState::Modified
                ),
                sm(
                    "un.dotted.name",
                    "uninit",
                    Some("u"),
                    Some(OID_A),
                    SubmoduleState::Uninitialized
                ),
                sm("c", "conflicted", None, None, SubmoduleState::Conflict),
                sm(
                    "gone",
                    "missing/dir",
                    Some("g"),
                    None,
                    SubmoduleState::Missing
                ),
            ]
        );
    }

    #[test]
    fn disambiguates_paths_with_parentheses_using_the_declared_paths() {
        let status = format!(" {OID_A} odd (name) (heads/main)\n-{OID_A} plain\n");
        let r = unwrap(parse(
            status.as_bytes(),
            &modules(&[("odd", "odd (name)", None), ("plain", "plain", None)]),
        ));
        let paths: Vec<_> = r.iter().map(|s| s.path.to_string()).collect();
        assert_eq!(paths, ["odd (name)", "plain"]);
    }

    #[test]
    fn prefers_the_longest_declared_path_and_an_exact_match() {
        let status = format!(" {OID_A} lib (x) (v1.0)\n");
        for declared in [
            [("a", "lib", None), ("b", "lib (x)", None)],
            [("b", "lib (x)", None), ("a", "lib", None)],
        ] {
            let r = unwrap(parse(status.as_bytes(), &modules(&declared)));
            assert_eq!(r[0].path.to_string(), "lib (x)");
        }
        let exact = format!(" {OID_A} a (b)\n");
        let r = unwrap(parse(exact.as_bytes(), &modules(&[("m", "a (b)", None)])));
        assert_eq!(r[0].path.to_string(), "a (b)");
    }

    #[test]
    fn strips_only_a_space_separated_describe_without_nested_parentheses() {
        let status = format!(" {OID_A} (x)\n {OID_A} p (a) b)\n {OID_A} q(x)\n");
        let r = unwrap(parse(status.as_bytes(), b""));
        let paths: Vec<_> = r.iter().map(|s| s.path.to_string()).collect();
        assert_eq!(paths, ["(x)", "p (a) b)", "q(x)"]);
    }

    #[test]
    fn falls_back_to_stripping_a_trailing_describe_and_to_the_path_as_name() {
        let status = format!(" {OID_A} undeclared (heads/main)\r\n {OID_A} bare-path\n");
        assert_eq!(
            unwrap(parse(status.as_bytes(), b"")),
            [
                sm(
                    "undeclared",
                    "undeclared",
                    None,
                    Some(OID_A),
                    SubmoduleState::Initialized
                ),
                sm(
                    "bare-path",
                    "bare-path",
                    None,
                    Some(OID_A),
                    SubmoduleState::Initialized
                ),
            ]
        );
    }

    #[test]
    fn decodes_c_quoted_paths_and_sha256_ids() {
        let status = format!(" {OID_256} \"tab\\there\" (x)\n");
        assert_eq!(
            unwrap(parse(
                status.as_bytes(),
                &modules(&[("t", "tab\there", None)])
            )),
            [sm(
                "t",
                "tab\there",
                None,
                Some(OID_256),
                SubmoduleState::Initialized
            )]
        );
    }

    #[test]
    fn ignores_unrelated_gitmodules_keys_and_incomplete_declarations() {
        let config = nul_terminated!(
            "core.x\ny",
            "submodule.noperiod",
            "submodule.a.update\nnone",
            "submodule.b.url\nu",
        );
        assert_empty(&unwrap(parse(b"", &config)));
    }

    #[test]
    fn does_not_report_a_declared_path_twice_when_it_was_normalised() {
        let status = format!(" {OID_A} lib\n");
        assert_eq!(
            unwrap(parse(
                status.as_bytes(),
                &modules(&[("library", "lib/", Some("u"))])
            )),
            [sm(
                "library",
                "lib",
                Some("u"),
                Some(OID_A),
                SubmoduleState::Initialized
            )]
        );
    }

    #[test]
    fn rejects_malformed_input() {
        let short = format!(" {} x\n", "a".repeat(39));
        let bad_path = format!(" {OID_A} ../x\n");
        let cases: [(&str, &str, &[u8], &str); 4] = [
            (
                "a malformed status line",
                "garbage\n",
                b"",
                "malformed status line",
            ),
            ("a short id", &short, b"", "malformed status line"),
            ("an invalid path", &bad_path, b"", "path"),
            (
                "an invalid declared path",
                "",
                b"submodule.x.path\n/abs\0",
                "path",
            ),
        ];
        for (_what, status, config, reason) in cases {
            expect_parse_error(parse(status.as_bytes(), config), reason);
        }
        let third = format!(" {OID_A} a\n {OID_A} b\n {OID_A} ../c\n");
        let d = expect_parse_error(parse(third.as_bytes(), b""), "path");
        assert_eq!(crate::test_util::record_of(&d), Some(2));
    }
}
