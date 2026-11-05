//! `git config --list -z --show-scope --show-origin`. Port of `repo/config-list-parser.ts`.

use gitaverse_domain::{ConfigEntry, ConfigScope};
use gitaverse_kernel::Result;

use crate::internal::bytes::{LF, NUL, split_bytes};
use crate::internal::errors::{Near, parse_fail};
use crate::internal::utf8::decode_owned;

const PARSER: &str = "config list";

/// One `key LF value` (or bare `key`) token of `git config -z`.
pub(crate) fn split_config_token(token: &[u8]) -> (String, String) {
    match memchr::memchr(LF, token) {
        None => (decode_owned(token), String::new()),
        Some(lf) => (
            decode_owned(token.get(..lf).unwrap_or(&[])),
            decode_owned(token.get(lf + 1..).unwrap_or(&[])),
        ),
    }
}

fn scope_of(s: &str) -> Option<ConfigScope> {
    Some(match s {
        "system" => ConfigScope::System,
        "global" => ConfigScope::Global,
        "local" => ConfigScope::Local,
        "worktree" => ConfigScope::Worktree,
        "command" => ConfigScope::Command,
        _ => return None,
    })
}

/// The scope of a git distribution's built-in config file. Apple Git (Xcode and the
/// command-line tools) reads `<prefix>/share/git-core/gitconfig` before the system file and
/// lists it as scope `unknown` with a `file:` origin, even with `GIT_CONFIG_NOSYSTEM`; it sits
/// below the system scope, so it is reported as [`ConfigScope::System`] (the origin keeps its
/// path). `unknown` for blob or stdin config stays an error.
fn distribution_scope(scope: &str, origin: &str) -> Option<ConfigScope> {
    (scope == "unknown" && origin.starts_with("file:")).then_some(ConfigScope::System)
}

/// Parses `git config --list -z --show-scope --show-origin` (in that form: each entry is `scope
/// NUL origin NUL key LF value NUL`). A key without a value (`[core] bare`, boolean true) has an
/// empty `value`. Values may contain LF.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ConfigListParser;

impl ConfigListParser {
    /// A parser.
    pub fn new() -> Self {
        Self
    }

    /// Entries in git's order (later entries override earlier ones).
    ///
    /// # Errors
    ///
    /// `ParseError` for an unknown scope (git's `unknown` for blob or stdin config is not
    /// supported; `unknown` for a file is a distribution's built-in config, read as the system
    /// scope), an empty key, or an incomplete entry.
    pub fn parse_all(&self, bytes: &[u8]) -> Result<Vec<ConfigEntry>> {
        let tokens = split_bytes(bytes, NUL);
        if bytes.last().is_some_and(|&b| b != NUL) {
            return parse_fail(PARSER, "output does not end with NUL", None, None);
        }
        if !tokens.len().is_multiple_of(3) {
            return parse_fail(
                PARSER,
                "incomplete entry (field count mismatch)",
                None,
                None,
            );
        }
        let mut out = Vec::with_capacity(tokens.len() / 3);
        for (record, entry) in tokens.as_chunks::<3>().0.iter().enumerate() {
            let [scope, origin, kv] = entry;
            let scope_text = decode_owned(scope);
            let origin = decode_owned(origin);
            let (key, value) = split_config_token(kv);
            let Some(scope) =
                scope_of(&scope_text).or_else(|| distribution_scope(&scope_text, &origin))
            else {
                return parse_fail(
                    PARSER,
                    "unknown config scope",
                    Some(record),
                    Some(Near::Text(&scope_text)),
                );
            };
            if key.is_empty() {
                return parse_fail(PARSER, "empty config key", Some(record), None);
            }
            out.push(ConfigEntry {
                key,
                value,
                scope,
                origin,
            });
        }
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_util::assert_empty;
    use crate::test_util::{expect_parse_error, nul_join, unwrap};

    fn entry(key: &str, value: &str, scope: ConfigScope, origin: &str) -> ConfigEntry {
        ConfigEntry {
            key: key.into(),
            value: value.into(),
            scope,
            origin: origin.into(),
        }
    }

    #[test]
    fn parses_entries_with_scope_origin_multi_line_values_and_value_less_keys() {
        let input = nul_join(&[
            "global",
            "file:/home/u/.gitconfig",
            "user.name\nZoë",
            "local",
            "file:.git/config",
            "core.bare\nfalse",
            "local",
            "file:.git/config",
            "alias.multi\nline one\nline two",
            "command",
            "command line:",
            "section.flag",
            "worktree",
            "file:.git/config.worktree",
            "a.b\n",
            "system",
            "file:/etc/gitconfig",
            "x.y\nz",
        ]);
        assert_eq!(
            unwrap(ConfigListParser::new().parse_all(&input)),
            [
                entry(
                    "user.name",
                    "Zoë",
                    ConfigScope::Global,
                    "file:/home/u/.gitconfig"
                ),
                entry("core.bare", "false", ConfigScope::Local, "file:.git/config"),
                entry(
                    "alias.multi",
                    "line one\nline two",
                    ConfigScope::Local,
                    "file:.git/config"
                ),
                entry("section.flag", "", ConfigScope::Command, "command line:"),
                entry(
                    "a.b",
                    "",
                    ConfigScope::Worktree,
                    "file:.git/config.worktree"
                ),
                entry("x.y", "z", ConfigScope::System, "file:/etc/gitconfig"),
            ]
        );
    }

    #[test]
    fn reads_apple_gits_built_in_config_file_as_system_scope() {
        let origin = "file:/Applications/Xcode.app/Contents/Developer/usr/share/git-core/gitconfig";
        let input = nul_join(&["unknown", origin, "credential.helper\nosxkeychain"]);
        assert_eq!(
            unwrap(ConfigListParser::new().parse_all(&input)),
            [entry(
                "credential.helper",
                "osxkeychain",
                ConfigScope::System,
                origin
            )]
        );
    }

    #[test]
    fn returns_nothing_for_empty_output() {
        assert_empty(&unwrap(ConfigListParser::new().parse_all(b"")));
    }

    #[test]
    fn rejects_malformed_output() {
        let cases: [(&str, Vec<u8>, &str); 4] = [
            (
                "a missing final NUL",
                b"local\0file:x\0a.b\nc".to_vec(),
                "end with NUL",
            ),
            (
                "an incomplete entry",
                nul_join(&["local", "file:x"]),
                "incomplete",
            ),
            (
                "an unknown scope",
                nul_join(&["unknown", "blob:abc", "a.b\nc"]),
                "scope",
            ),
            (
                "an empty key",
                nul_join(&["local", "file:x", "\nvalue"]),
                "empty config key",
            ),
        ];
        for (_what, input, reason) in cases {
            expect_parse_error(ConfigListParser::new().parse_all(&input), reason);
        }
    }
}
