//! Commit message helpers: co-author trailers (F-053) and commit templates with comment lines
//! stripped (F-048). Port of `local/trailers.ts`.

use std::collections::HashSet;

use gitaverse_domain::{Identity, parse_trailers};

use crate::support::{js_trim, js_trim_end};

/// The trailer token GitHub, GitLab and others read co-authors from (TS `coAuthorToken`).
pub const CO_AUTHOR_TOKEN: &str = "Co-authored-by";

fn email_of(formatted: &str) -> String {
    let inner = match formatted.rfind('<') {
        None => formatted,
        Some(open) => formatted
            .get(open + 1..formatted.len().saturating_sub(1))
            .unwrap_or(""),
    };
    js_trim(inner).to_lowercase()
}

/// `message` with a `Co-authored-by: Name <email>` trailer per co-author, appended to the
/// message's trailer block (or as a new block after a blank line). Co-authors already present
/// (same e-mail, case-insensitive) and duplicates are skipped; identities without an e-mail are
/// ignored. Trailing whitespace of the message is trimmed; the result has no final newline.
pub fn preview_trailers(message: &str, co_authors: &[Identity]) -> String {
    let text = js_trim_end(message);
    let body = text.find('\n').map_or("", |nl| &text[nl + 1..]);
    let trailers = parse_trailers(body).trailers;
    let mut seen: HashSet<String> = trailers
        .iter()
        .filter(|t| t.token.to_lowercase() == CO_AUTHOR_TOKEN.to_lowercase())
        .map(|t| email_of(&t.value))
        .collect();
    let mut lines = Vec::new();
    for who in co_authors {
        let formatted = who.to_string();
        let email = email_of(&formatted);
        if email.is_empty() || seen.contains(&email) {
            continue;
        }
        seen.insert(email);
        lines.push(format!("{CO_AUTHOR_TOKEN}: {formatted}"));
    }
    if lines.is_empty() {
        return text.to_owned();
    }
    let separator = if trailers.is_empty() { "\n\n" } else { "\n" };
    format!("{text}{separator}{}", lines.join("\n"))
}

/// The template text without comment lines (lines starting with `comment_char`, as git strips
/// them from the final message) and without trailing blank lines. CRLF line ends become LF. An
/// empty `comment_char` keeps every line (TS default `#`).
pub fn strip_template_comments(template: &str, comment_char: &str) -> String {
    let normalized = template.replace("\r\n", "\n");
    let mut kept: Vec<&str> = normalized
        .split('\n')
        .filter(|l| comment_char.is_empty() || !l.starts_with(comment_char))
        .collect();
    while kept.last().is_some_and(|l| js_trim(l).is_empty()) {
        kept.pop();
    }
    kept.join("\n")
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::*;

    fn id(name: &str, email: &str) -> Identity {
        Identity::new(name, email)
    }

    // pure.test.ts: previewTrailers
    #[test]
    fn adds_a_trailer_block_after_a_blank_line() {
        let ada = id("Ada Lovelace", "ada@example.com");
        let grace = id("Grace Hopper", "grace@example.com");
        assert_eq!(
            preview_trailers("Subject", std::slice::from_ref(&ada)),
            "Subject\n\nCo-authored-by: Ada Lovelace <ada@example.com>"
        );
        assert_eq!(
            preview_trailers("Subject\n\nBody\n\n\n", &[ada, grace]),
            "Subject\n\nBody\n\nCo-authored-by: Ada Lovelace <ada@example.com>\nCo-authored-by: Grace Hopper <grace@example.com>"
        );
    }

    #[test]
    fn appends_to_an_existing_trailer_block_and_skips_co_authors_already_there_case_insensitive() {
        let ada = id("Ada Lovelace", "ada@example.com");
        let grace = id("Grace Hopper", "grace@example.com");
        let msg =
            "Subject\n\nBody\n\nSigned-off-by: Me <me@x>\nCo-authored-by: Ada <ADA@example.com>";
        assert_eq!(
            preview_trailers(msg, &[ada.clone(), grace]),
            format!("{msg}\nCo-authored-by: Grace Hopper <grace@example.com>")
        );
        assert_eq!(preview_trailers(msg, &[ada]), msg);
    }

    #[test]
    fn ignores_identities_without_an_e_mail_and_strips_characters_that_break_the_header() {
        assert_eq!(preview_trailers("S", &[id("Nobody", "")]), "S");
        assert_eq!(
            preview_trailers("S", &[id("Evil <x>\nName", "e@x")]),
            "S\n\nCo-authored-by: Evil xName <e@x>"
        );
        assert_eq!(preview_trailers("S\r\n", &[]), "S");
    }

    #[test]
    fn produces_trailers_git_parses() {
        let out = preview_trailers(
            "Subject\n\nBody",
            &[
                id("Ada Lovelace", "ada@example.com"),
                id("Grace Hopper", "grace@example.com"),
            ],
        );
        let parsed = parse_trailers(&out[out.find('\n').unwrap() + 1..]);
        assert_eq!(
            parsed
                .trailers
                .iter()
                .filter(|t| t.token == CO_AUTHOR_TOKEN)
                .count(),
            2
        );
    }

    // pure.test.ts: stripTemplateComments
    #[test]
    fn drops_comment_lines_and_trailing_blank_lines_normalising_crlf() {
        assert_eq!(
            strip_template_comments("# a\r\nTitle\r\n\r\n# b\r\nBody\r\n\r\n", "#"),
            "Title\n\nBody"
        );
        assert_eq!(strip_template_comments(";x\n#y\n", ";"), "#y");
        assert_eq!(strip_template_comments("#only\n#comments\n", "#"), "");
        assert_eq!(
            strip_template_comments("keep #inline\n", ""),
            "keep #inline"
        );
    }

    fn word() -> impl Strategy<Value = String> {
        "[A-Za-z][A-Za-z0-9 ._-]{0,12}"
    }

    fn email() -> impl Strategy<Value = String> {
        (
            "[a-z0-9]{1,8}",
            prop_oneof![Just("example.com"), Just("Example.ORG")],
        )
            .prop_map(|(u, d)| format!("{u}@{d}"))
    }

    fn message() -> impl Strategy<Value = String> {
        (
            word(),
            proptest::option::of(proptest::collection::vec(word(), 0..=3)),
        )
            .prop_map(|(s, body)| match body {
                None => s,
                Some(b) => format!("{s}\n\n{}", b.join("\n")),
            })
    }

    proptest! {
        // pure.prop.test.ts: previewTrailers properties
        #[test]
        fn is_idempotent_and_lists_each_co_author_e_mail_exactly_once(
            msg in message(),
            people in proptest::collection::vec((word(), email()), 0..=6),
        ) {
            let people: Vec<Identity> = people.into_iter().map(|(n, e)| Identity::new(n, e)).collect();
            let once = preview_trailers(&msg, &people);
            prop_assert_eq!(preview_trailers(&once, &people), once.clone());
            let trailers = once
                .find('\n')
                .map(|nl| parse_trailers(&once[nl + 1..]).trailers)
                .unwrap_or_default();
            let emails: Vec<String> = trailers
                .iter()
                .filter(|t| t.token == CO_AUTHOR_TOKEN)
                .filter_map(|t| {
                    let v = &t.value;
                    let open = v.rfind('<')?;
                    v.ends_with('>').then(|| v[open + 1..v.len() - 1].to_lowercase())
                })
                .collect();
            let unique: HashSet<&String> = emails.iter().collect();
            prop_assert_eq!(unique.len(), emails.len());
            let wanted: HashSet<String> = people.iter().map(|p| p.email.to_lowercase()).collect();
            let got: HashSet<String> = emails.into_iter().collect();
            prop_assert_eq!(got, wanted);
            prop_assert!(once.starts_with(js_trim_end(&msg)));
        }
    }
}
