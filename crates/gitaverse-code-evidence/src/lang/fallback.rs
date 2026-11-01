//! The fallback for languages this build does not parse: one [`SymbolKind::Other`] symbol per
//! hunk, named from git's hunk header (`@@ … @@ fn select_file(`), at
//! [`Confidence::Guess`](crate::model::Confidence::Guess), and the identifiers of changed lines
//! for bare token links.

/// Words that never name a symbol: declaration keywords of common languages and their types.
const KEYWORDS: &[&str] = &[
    "abstract",
    "async",
    "class",
    "const",
    "def",
    "else",
    "enum",
    "export",
    "extends",
    "final",
    "fn",
    "for",
    "fun",
    "func",
    "function",
    "if",
    "impl",
    "implements",
    "int",
    "interface",
    "let",
    "local",
    "mod",
    "module",
    "namespace",
    "new",
    "object",
    "override",
    "package",
    "private",
    "protected",
    "pub",
    "public",
    "return",
    "static",
    "struct",
    "trait",
    "type",
    "val",
    "var",
    "void",
    "while",
];

/// Keywords after which the next identifier is the declared name.
const DECLARERS: &[&str] = &[
    "class",
    "def",
    "enum",
    "fn",
    "fun",
    "func",
    "function",
    "impl",
    "interface",
    "mod",
    "module",
    "namespace",
    "object",
    "struct",
    "trait",
    "type",
];

/// Common short names a bare token link never uses (they match everywhere).
pub(crate) const STOPLIST: &[&str] = &[
    "new", "get", "set", "run", "len", "default", "from", "into", "build", "clone", "fmt", "drop",
    "next", "call", "apply", "parse",
];

/// Whether a bare (unqualified) match on `needle` may be reported: not on the stoplist and at
/// least four characters.
pub(crate) fn bare_allowed(needle: &str) -> bool {
    needle.chars().count() >= 4 && !STOPLIST.contains(&needle)
}

/// The identifiers of `text` with their byte offsets.
fn idents(text: &str) -> Vec<(usize, &str)> {
    let mut out = Vec::new();
    let bytes = text.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if super::lexer::is_ident_start(bytes[i]) {
            let start = i;
            while i < bytes.len() && super::lexer::is_ident_continue(bytes[i]) {
                i += 1;
            }
            if let Some(word) = text.get(start..i) {
                out.push((start, word));
            }
        } else if bytes[i].is_ascii_digit() {
            while i < bytes.len() && super::lexer::is_ident_continue(bytes[i]) {
                i += 1;
            }
        } else {
            i += 1;
        }
    }
    out
}

/// The name a hunk header gives: the first identifier called (`name(`), else the identifier
/// after a declaring keyword, else the last identifier that is not a keyword.
pub(crate) fn section_name(section: &str) -> Option<String> {
    let words = idents(section);
    let is_kw = |w: &str| KEYWORDS.contains(&w);
    for &(at, w) in &words {
        let after = section.get(at + w.len()..).unwrap_or_default().trim_start();
        if after.starts_with('(') && !is_kw(w) {
            return Some(w.to_owned());
        }
    }
    for pair in words.windows(2) {
        if DECLARERS.contains(&pair[0].1) && !is_kw(pair[1].1) {
            return Some(pair[1].1.to_owned());
        }
    }
    words
        .iter()
        .rev()
        .find(|(_, w)| !is_kw(w))
        .map(|(_, w)| (*w).to_owned())
}

/// The identifiers of a changed line that a bare token link may use (see [`bare_allowed`]).
pub(crate) fn line_tokens(line: &str) -> impl Iterator<Item = &str> {
    idents(line)
        .into_iter()
        .map(|(_, w)| w)
        .filter(|w| bare_allowed(w) && !KEYWORDS.contains(w))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hunk_headers_name_their_symbol() {
        for (section, name) in [
            (
                "fn select_file(&self, path: &str) -> bool {",
                Some("select_file"),
            ),
            ("pub async fn load_details(", Some("load_details")),
            ("export function renderTree(rows) {", Some("renderTree")),
            ("def compute_total(items):", Some("compute_total")),
            (
                "func (s *Server) Serve(ctx context.Context) error {",
                Some("Serve"),
            ),
            ("class Widget extends Base {", Some("Widget")),
            ("local function setup()", Some("setup")),
            ("impl Default for Theme {", Some("Default")),
            ("fun main() {", Some("main")),
            ("struct Point {", Some("Point")),
            ("   ", None),
            ("{", None),
        ] {
            assert_eq!(section_name(section).as_deref(), name, "{section}");
        }
    }

    #[test]
    fn bare_tokens_skip_short_common_and_keyword_names() {
        let words: Vec<&str> =
            line_tokens("let parse = new_widget(count, x) + build(run_all) function").collect();
        assert_eq!(words, ["new_widget", "count", "run_all"]);
        assert!(bare_allowed("load_details"));
        assert!(!bare_allowed("new"));
        assert!(!bare_allowed("abc"));
    }
}
