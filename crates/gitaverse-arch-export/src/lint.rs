//! A lint of the Mermaid blocks of a Markdown text: the rules GitHub's renderer needs and the
//! export keeps. It reads any text and never panics.

use std::collections::BTreeSet;

use crate::LintIssue;
use crate::chart::MAX_BLOCK_CHARS;
use crate::text::{is_node_id, list_marker};

/// The first word of a diagram the lint knows.
const KEYWORDS: &[&str] = &[
    "flowchart",
    "graph",
    "sequenceDiagram",
    "erDiagram",
    "classDiagram",
    "stateDiagram",
    "stateDiagram-v2",
    "gantt",
    "pie",
    "journey",
    "gitGraph",
    "mindmap",
    "timeline",
];

/// The rule names of [`crate::LintIssue::rule`].
pub(crate) const RULE_KEYWORD: &str = "keyword";
pub(crate) const RULE_BALANCE: &str = "balance";
pub(crate) const RULE_NODE_ID: &str = "node-id";
pub(crate) const RULE_QUOTE: &str = "label-quote";
pub(crate) const RULE_LIST: &str = "label-list";
pub(crate) const RULE_CLASS: &str = "undefined-class";
pub(crate) const RULE_COLOR: &str = "color";
pub(crate) const RULE_LINK_STYLE: &str = "link-style-index";
pub(crate) const RULE_SIZE: &str = "size";

pub(crate) fn lint(document: &str) -> Vec<LintIssue> {
    let mut issues = Vec::new();
    for (index, (first_line, block)) in blocks(document).into_iter().enumerate() {
        let number = u32::try_from(index + 1).unwrap_or(u32::MAX);
        let _ = first_line;
        lint_block(number, &block, &mut issues);
    }
    issues
}

/// The Mermaid blocks of `document`: the line of the opening fence and the lines inside.
fn blocks(document: &str) -> Vec<(usize, Vec<&str>)> {
    let mut out = Vec::new();
    let mut current: Option<(usize, Vec<&str>)> = None;
    for (i, line) in document.lines().enumerate() {
        let trimmed = line.trim();
        match &mut current {
            None => {
                if trimmed.strip_prefix("```").map(str::trim) == Some("mermaid") {
                    current = Some((i, Vec::new()));
                }
            }
            Some((_, lines)) => {
                if trimmed.starts_with("```") {
                    if let Some(done) = current.take() {
                        out.push(done);
                    }
                } else {
                    lines.push(line);
                }
            }
        }
    }
    // An unclosed fence runs to the end of the text.
    if let Some(done) = current {
        out.push(done);
    }
    out
}

fn issue(block: u32, line: usize, rule: &'static str) -> LintIssue {
    LintIssue {
        block,
        line: u32::try_from(line).unwrap_or(u32::MAX),
        rule,
    }
}

fn lint_block(block: u32, lines: &[&str], issues: &mut Vec<LintIssue>) {
    let size: usize = lines.iter().map(|l| l.chars().count() + 1).sum();
    if size > MAX_BLOCK_CHARS {
        issues.push(issue(block, 1, RULE_SIZE));
    }
    let first = lines
        .iter()
        .enumerate()
        .find(|(_, l)| !l.trim().is_empty() && !l.trim().starts_with("%%"));
    let Some((first_index, first_line)) = first else {
        issues.push(issue(block, 1, RULE_KEYWORD));
        return;
    };
    let keyword = first_line.split_whitespace().next().unwrap_or("");
    if !KEYWORDS.contains(&keyword) {
        issues.push(issue(block, first_index + 1, RULE_KEYWORD));
        return;
    }
    let body: Vec<(usize, &str)> = lines
        .iter()
        .enumerate()
        .skip(first_index + 1)
        .map(|(i, l)| (i + 1, *l))
        .collect();
    match keyword {
        "flowchart" | "graph" => flowchart(block, &body, issues),
        "sequenceDiagram" => sequence(block, &body, issues),
        "erDiagram" => er(block, &body, issues),
        _ => {}
    }
}

/// Opening and closing words of a sequence diagram.
fn sequence(block: u32, body: &[(usize, &str)], issues: &mut Vec<LintIssue>) {
    let mut stack: Vec<&str> = Vec::new();
    let mut last = 1;
    for (n, line) in body {
        last = *n;
        let word = line.split_whitespace().next().unwrap_or("");
        match word {
            "alt" | "opt" | "loop" | "par" | "critical" | "break" | "rect" | "box" => {
                stack.push(word);
            }
            "else" => {
                if stack.last() != Some(&"alt") {
                    issues.push(issue(block, *n, RULE_BALANCE));
                }
            }
            "and" => {
                if stack.last() != Some(&"par") {
                    issues.push(issue(block, *n, RULE_BALANCE));
                }
            }
            "end" => {
                let opened = stack.pop();
                issues.extend(opened.is_none().then(|| issue(block, *n, RULE_BALANCE)));
            }
            _ => {}
        }
    }
    if !stack.is_empty() {
        issues.push(issue(block, last, RULE_BALANCE));
    }
}

/// An entity diagram: braces balanced, entity names and relationship labels.
fn er(block: u32, body: &[(usize, &str)], issues: &mut Vec<LintIssue>) {
    let mut open = false;
    let mut last = 1;
    for (n, line) in body {
        last = *n;
        let t = line.trim();
        if t.is_empty() || t.starts_with("%%") {
            continue;
        }
        if t == "}" {
            if open {
                open = false;
            } else {
                issues.push(issue(block, *n, RULE_BALANCE));
            }
            continue;
        }
        if open {
            continue;
        }
        if let Some(name) = t.strip_suffix('{') {
            open = true;
            if !is_node_id(name.trim()) {
                issues.push(issue(block, *n, RULE_NODE_ID));
            }
            continue;
        }
        // A relationship: `A }o--|| B : "label"`, or a lone entity name.
        let (left, label) = t.split_once(':').unwrap_or((t, ""));
        let words: Vec<&str> = left.split_whitespace().collect();
        let names: Vec<&str> = match words.as_slice() {
            [one] => vec![*one],
            [a, _, b] => vec![*a, *b],
            _ => Vec::new(),
        };
        if names.iter().any(|w| !is_node_id(w)) || names.is_empty() {
            issues.push(issue(block, *n, RULE_NODE_ID));
        }
        let label = label.trim();
        if let Some(inner) = label.strip_prefix('"').and_then(|l| l.strip_suffix('"'))
            && inner.contains('"')
        {
            issues.push(issue(block, *n, RULE_QUOTE));
        }
    }
    if open {
        issues.push(issue(block, last, RULE_BALANCE));
    }
}

/// What one flowchart statement holds.
#[derive(Default)]
struct Statement {
    ids: Vec<String>,
    links: usize,
    quote: bool,
    /// A label starts like a Markdown list item.
    list: bool,
    classes: Vec<String>,
}

fn flowchart(block: u32, body: &[(usize, &str)], issues: &mut Vec<LintIssue>) {
    let mut depth = 0usize;
    let mut last = 1;
    let mut links = 0usize;
    let mut defined: BTreeSet<String> = BTreeSet::new();
    let mut used: Vec<(usize, String)> = Vec::new();
    let mut styles: Vec<(usize, Vec<String>)> = Vec::new();
    for (n, line) in body {
        let n = *n;
        last = n;
        let t = line.trim().trim_end_matches(';').trim();
        if t.is_empty() || t.starts_with("%%") {
            continue;
        }
        let word = t.split_whitespace().next().unwrap_or("");
        match word {
            "subgraph" => {
                depth += 1;
                let rest = t.get("subgraph".len()..).unwrap_or("").trim();
                let s = statement(rest);
                if s.quote {
                    issues.push(issue(block, n, RULE_QUOTE));
                }
                if s.list {
                    issues.push(issue(block, n, RULE_LIST));
                }
                if s.ids.iter().any(|id| !is_node_id(id)) {
                    issues.push(issue(block, n, RULE_NODE_ID));
                }
            }
            "end" => {
                if depth == 0 {
                    issues.push(issue(block, n, RULE_BALANCE));
                } else {
                    depth -= 1;
                }
            }
            "direction" | "click" => {}
            "classDef" => {
                let mut parts = t.split_whitespace().skip(1);
                if let Some(name) = parts.next() {
                    for name in name.split(',') {
                        defined.insert(name.to_owned());
                    }
                }
                let attrs: String = parts.collect::<Vec<_>>().join(" ");
                if !colors_ok(&attrs) {
                    issues.push(issue(block, n, RULE_COLOR));
                }
            }
            "class" => {
                let mut parts = t.split_whitespace().skip(1);
                let ids = parts.next().unwrap_or("");
                if ids.split(',').any(|id| !is_node_id(id.trim())) {
                    issues.push(issue(block, n, RULE_NODE_ID));
                }
                for name in parts.next().unwrap_or("").split(',') {
                    if !name.is_empty() {
                        used.push((n, name.to_owned()));
                    }
                }
            }
            "style" => {
                let attrs: String = t.split_whitespace().skip(2).collect::<Vec<_>>().join(" ");
                if !colors_ok(&attrs) {
                    issues.push(issue(block, n, RULE_COLOR));
                }
            }
            "linkStyle" => {
                let mut parts = t.split_whitespace().skip(1);
                let indexes: Vec<String> = parts
                    .next()
                    .unwrap_or("")
                    .split(',')
                    .map(ToOwned::to_owned)
                    .collect();
                let attrs: String = parts.collect::<Vec<_>>().join(" ");
                if !colors_ok(&attrs) {
                    issues.push(issue(block, n, RULE_COLOR));
                }
                styles.push((n, indexes));
            }
            _ => {
                let s = statement(t);
                if s.quote {
                    issues.push(issue(block, n, RULE_QUOTE));
                }
                if s.list {
                    issues.push(issue(block, n, RULE_LIST));
                }
                if s.ids.is_empty() || s.ids.iter().any(|id| !is_node_id(id)) {
                    issues.push(issue(block, n, RULE_NODE_ID));
                }
                links += s.links;
                for c in s.classes {
                    used.push((n, c));
                }
            }
        }
    }
    if depth > 0 {
        issues.push(issue(block, last, RULE_BALANCE));
    }
    for (n, name) in used {
        if !defined.contains(&name) {
            issues.push(issue(block, n, RULE_CLASS));
        }
    }
    for (n, indexes) in styles {
        let bad = indexes
            .iter()
            .any(|i| i != "default" && i.trim().parse::<usize>().map_or(true, |i| i >= links));
        if bad {
            issues.push(issue(block, n, RULE_LINK_STYLE));
        }
    }
}

/// True when every colour of a style list is `#` and six hex digits, and the colour keys hold
/// nothing else.
fn colors_ok(attrs: &str) -> bool {
    attrs
        .trim_end_matches(';')
        .split(',')
        .filter_map(|a| a.split_once(':'))
        .all(|(key, value)| {
            let key = key.trim();
            let value = value.trim();
            let colour_key = matches!(key, "fill" | "stroke" | "color" | "background");
            if colour_key || value.contains('#') {
                hex6(value)
            } else {
                true
            }
        })
}

fn hex6(value: &str) -> bool {
    value
        .strip_prefix('#')
        .is_some_and(|h| h.len() == 6 && h.bytes().all(|b| b.is_ascii_hexdigit()))
}

/// The shapes a node can have: opening and closing delimiters, longest first.
const SHAPES: &[(&str, &str)] = &[
    ("(((", ")))"),
    ("([", "])"),
    ("[(", ")]"),
    ("[[", "]]"),
    ("((", "))"),
    ("{{", "}}"),
    ("[/", "/]"),
    ("[\\", "\\]"),
    ("[", "]"),
    ("(", ")"),
    ("{", "}"),
    (">", "]"),
];

/// Reads a node statement: ids, shapes and labels, link operators and their labels.
fn statement(text: &str) -> Statement {
    let mut s = Statement::default();
    let mut rest = text.trim();
    loop {
        // A node id.
        let end = id_end(rest);
        let (id, after) = rest.split_at(end);
        s.ids.push(id.trim().to_owned());
        rest = after;
        // Its shape and label.
        if let Some((open, close)) = SHAPES.iter().find(|(o, _)| rest.starts_with(o)) {
            let inner_start = open.len();
            let inner = rest.get(inner_start..).unwrap_or("");
            let (label, after) = shape_label(inner, close);
            s.quote |= bad_quotes(label);
            s.list |= list_label(label);
            rest = after;
        }
        // A class shorthand.
        if let Some(after) = rest.strip_prefix(":::") {
            let end = after
                .find(|c: char| c.is_whitespace() || c == '-' || c == '=' || c == '.')
                .unwrap_or(after.len());
            let (class, after) = after.split_at(end);
            s.classes.push(class.to_owned());
            rest = after;
        }
        rest = rest.trim_start();
        // `&` joins nodes of one side.
        if let Some(after) = rest.strip_prefix('&') {
            rest = after.trim_start();
            continue;
        }
        if rest.is_empty() {
            break;
        }
        // A link operator, with an optional label.
        let op_end = rest
            .find(|c: char| !matches!(c, '-' | '.' | '=' | '<' | '>' | 'o' | 'x' | '~'))
            .unwrap_or(rest.len());
        if op_end == 0 {
            // Something that is neither a link nor a shape: an invalid id.
            s.ids.push(rest.to_owned());
            break;
        }
        s.links += 1;
        rest = rest.get(op_end..).unwrap_or("").trim_start();
        if let Some(after) = rest.strip_prefix('|') {
            let close = after.find('|').unwrap_or(after.len());
            let label = after.get(..close).unwrap_or("");
            s.quote |= bad_quotes(label);
            s.list |= list_label(label);
            rest = after.get(close + 1..).unwrap_or("").trim_start();
        }
        if rest.is_empty() {
            // A link without a target.
            s.ids.push(String::new());
            break;
        }
    }
    s
}

/// Where a node id ends: at whitespace, a shape, `:::`, `&`, `;` or a link operator.
fn id_end(text: &str) -> usize {
    let bytes = text.as_bytes();
    let mut i = 0;
    while let Some(&b) = bytes.get(i) {
        let next = bytes.get(i + 1).copied();
        let link = matches!(
            (b, next),
            (b'-', Some(b'-' | b'.' | b'>')) | (b'=', Some(b'=')) | (b'<', Some(b'-' | b'='))
        );
        if b.is_ascii_whitespace()
            || matches!(b, b'[' | b'(' | b'{' | b'>' | b'&' | b';' | b'|')
            || link
            || (b == b':' && next == Some(b':'))
        {
            return i;
        }
        i += 1;
    }
    i
}

/// The label inside a shape and the text after the shape. A quoted label runs to the quote
/// that is followed by the closing delimiter.
fn shape_label<'t>(inner: &'t str, close: &str) -> (&'t str, &'t str) {
    if inner.starts_with('"') {
        let closing = format!("\"{close}");
        if let Some(at) = inner.get(1..).and_then(|r| r.find(&closing)) {
            let label = inner.get(..at + 2).unwrap_or(inner);
            let after = inner.get(at + 1 + closing.len()..).unwrap_or("");
            return (label, after);
        }
    }
    match inner.find(close) {
        Some(at) => (
            inner.get(..at).unwrap_or(""),
            inner.get(at + close.len()..).unwrap_or(""),
        ),
        None => (inner, ""),
    }
}

/// A label, quoted or not, that starts like a Markdown list item: Mermaid 11 shows it as
/// "Unsupported markdown: list".
fn list_label(label: &str) -> bool {
    let label = label.trim();
    let inner = label.strip_prefix('"').unwrap_or(label).trim_start();
    list_marker(inner).is_some()
}

/// A label with a raw double quote: one that is not exactly `"<text without quotes>"`.
fn bad_quotes(label: &str) -> bool {
    let label = label.trim();
    if !label.contains('"') {
        return false;
    }
    match label.strip_prefix('"').and_then(|l| l.strip_suffix('"')) {
        Some(inner) => inner.contains('"'),
        None => true,
    }
}

#[cfg(test)]
#[path = "lint_tests.rs"]
mod tests;
