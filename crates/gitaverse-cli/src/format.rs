//! Output of the developer CLI: redacted error text and the plain-text renderings of each view
//! (port of `cli/format.ts`). The `--json` output is the API's own DTO, written as
//! `JSON.stringify` writes it ([`to_js_json`]).

use std::collections::BTreeMap;

use gitaverse_api::dto::GraphRowDto;
use gitaverse_api::{
    CommitDetailsDto, DiffDto, DoctorCheck, ErrorDto, FileDiffDto, FileHistoryEntryDto, MessageDto,
    RefsViewDto, StatusDto, SyntheticRowDto,
};
use gitaverse_kernel::{DetailValue, REDACTED, redact, redact_value};
use serde::Serialize;
use serde_json::{Map, Number, Value};

/// Containers nested deeper than this are replaced (as the kernel's redaction does).
const MAX_DEPTH: usize = 16;

/// Whether `c` is JavaScript white space (`String.prototype.trim`: `WhiteSpace` and
/// `LineTerminator`).
fn is_js_space(c: char) -> bool {
    matches!(
        c,
        '\t' | '\n' | '\u{b}' | '\u{c}' | '\r' | ' ' | '\u{a0}' | '\u{1680}' | '\u{2000}'
            ..='\u{200a}'
                | '\u{2028}'
                | '\u{2029}'
                | '\u{202f}'
                | '\u{205f}'
                | '\u{3000}'
                | '\u{feff}'
    )
}

/// JavaScript `trim()`.
fn js_trim(text: &str) -> &str {
    text.trim_matches(is_js_space)
}

/// JavaScript `trimEnd()`.
fn js_trim_end(text: &str) -> &str {
    text.trim_end_matches(is_js_space)
}

/// `text.split(/\r?\n/)`.
fn split_lines(text: &str) -> Vec<&str> {
    text.split('\n')
        .map(|l| l.strip_suffix('\r').unwrap_or(l))
        .collect()
}

/// `text.replace(/\r?\n/g, ' ').trim()`.
fn one_line(text: &str) -> String {
    js_trim(&split_lines(text).join(" ")).to_owned()
}

/// The first eight characters of an object id (empty when absent).
fn short_oid(oid: Option<&str>) -> String {
    oid.map(|o| o.chars().take(8).collect()).unwrap_or_default()
}

/// The wire string of a serde enum (`"M"`, `"branch"`, ...).
fn wire_name<T: Serialize>(value: &T) -> String {
    match serde_json::to_value(value) {
        Ok(Value::String(s)) => s,
        Ok(other) => other.to_string(),
        Err(_) => String::new(),
    }
}

/// A JSON number as JavaScript's `String(n)` writes it.
fn js_number(n: &Number) -> String {
    let text = n.to_string();
    if n.is_f64() {
        normalize_number(&text)
    } else {
        text
    }
}

/// A message parameter as JavaScript's `String(v)` writes it.
fn js_string(value: &Value) -> String {
    match value {
        Value::String(s) => s.clone(),
        Value::Number(n) => js_number(n),
        other => other.to_string(),
    }
}

/// `fallback` with its `{name}` placeholders filled from `params`; unknown names stay (TS
/// `renderMessage`; a name is `\w+`).
pub fn render_message(message: &MessageDto) -> String {
    let Some(params) = &message.params else {
        return message.fallback.clone();
    };
    let text = &message.fallback;
    let mut out = String::with_capacity(text.len());
    let mut rest = text.as_str();
    while let Some(open) = rest.find('{') {
        out.push_str(&rest[..open]);
        let after = &rest[open + 1..];
        let name_len = after
            .bytes()
            .take_while(|b| b.is_ascii_alphanumeric() || *b == b'_')
            .count();
        if name_len > 0 && after.as_bytes().get(name_len) == Some(&b'}') {
            let name = &after[..name_len];
            if let Some(v) = params.get(name) {
                out.push_str(&js_string(v));
            } else {
                out.push('{');
                out.push_str(name);
                out.push('}');
            }
            rest = &after[name_len + 1..];
        } else {
            out.push('{');
            rest = after;
        }
    }
    out.push_str(rest);
    out
}

/// One line `error: <Code>: <message>`, plus the last five lines of the stderr tail of a failed
/// git command, indented; redacted, so credentials in URLs and registered secrets never reach
/// the terminal (TS `formatError`).
pub fn format_error(error: &ErrorDto) -> String {
    let mut lines = vec![format!(
        "error: {}: {}",
        error.code.as_str(),
        one_line(&render_message(&error.message))
    )];
    if let Some(Value::String(tail)) = error.details.get("stderrTail")
        && !js_trim(tail).is_empty()
    {
        let all = split_lines(js_trim_end(tail));
        let keep = all.len().saturating_sub(5);
        lines.extend(all[keep..].iter().map(|l| format!("  {l}")));
    }
    redact(&lines.join("\n")).into_owned()
}

/// Whether the kernel's redaction blanks values stored under `key` (`password`, `token`, ...).
/// Asked of the kernel, so the list of credential keys has one home.
fn is_credential_key(key: &str) -> bool {
    let probe = DetailValue::Map(BTreeMap::from([(
        key.to_owned(),
        DetailValue::Text("x".to_owned()),
    )]));
    match redact_value(&probe) {
        DetailValue::Map(m) => m.get(key).and_then(DetailValue::as_str) == Some(REDACTED),
        _ => false,
    }
}

/// `value` with credentials removed, as the kernel's `redact_value` does for details: strings
/// redacted, values under credential-like keys blanked (unless null or empty), deep containers
/// truncated.
fn redact_json(value: &Value, depth: usize) -> Value {
    match value {
        Value::String(s) => Value::String(redact(s).into_owned()),
        Value::Array(_) | Value::Object(_) if depth >= MAX_DEPTH => {
            Value::String("[Truncated]".to_owned())
        }
        Value::Array(items) => Value::Array(
            items
                .iter()
                .map(|item| redact_json(item, depth + 1))
                .collect(),
        ),
        Value::Object(entries) => Value::Object(
            entries
                .iter()
                .map(|(k, v)| {
                    let blank = !v.is_null() && v.as_str() != Some("");
                    let redacted = if blank && is_credential_key(k) {
                        Value::String(REDACTED.to_owned())
                    } else {
                        redact_json(v, depth + 1)
                    };
                    (k.clone(), redacted)
                })
                .collect::<Map<_, _>>(),
        ),
        other => other.clone(),
    }
}

/// `error` as one JSON line, redacted: `{"error":{"code","message","details"}}` (`--json` mode
/// keeps stderr machine-readable too; TS `formatErrorJson`).
pub fn format_error_json(error: &ErrorDto) -> String {
    let message = MessageDto {
        key: redact(&error.message.key).into_owned(),
        fallback: redact(&error.message.fallback).into_owned(),
        params: error.message.params.as_ref().map(|p| {
            p.iter()
                .map(|(k, v)| (k.clone(), redact_json(v, 1)))
                .collect()
        }),
    };
    let details = redact_json(&Value::Object(error.details.clone()), 0);
    format!(
        "{{\"error\":{{\"code\":{},\"message\":{},\"details\":{}}}}}",
        to_js_json(&error.code.as_str()),
        to_js_json(&message),
        to_js_json(&details)
    )
}

/// `doctor` as text: one line per check, `ok` or `FAIL` (TS `renderDoctor`).
pub fn render_doctor(version: &str, protocol: u32, checks: &[DoctorCheck]) -> String {
    let mut lines = vec![format!("gitaverse-core {version} (protocol {protocol})")];
    for c in checks {
        lines.push(format!(
            "{} {:<10} {}",
            if c.ok { "ok  " } else { "FAIL" },
            c.id,
            one_line(&render_message(&c.message))
        ));
    }
    format!("{}\n", lines.join("\n"))
}

/// The kind of a synthetic row (`wip`, `stash`).
fn synthetic_kind(s: &SyntheticRowDto) -> &'static str {
    match s {
        SyntheticRowDto::Wip { .. } => "wip",
        SyntheticRowDto::Stash { .. } => "stash",
    }
}

/// The graph rows: `<oid8> <lane> <subject> (labels)`; synthetic rows are marked (TS
/// `renderGraph`).
pub fn render_graph(rows: &[GraphRowDto]) -> String {
    let mut text = rows
        .iter()
        .map(|r| {
            let labels = r
                .labels
                .iter()
                .map(|l| l.name.as_str())
                .collect::<Vec<_>>()
                .join(", ");
            let subject = match &r.synthetic {
                Some(s) => format!("[{}] {}", synthetic_kind(s), r.subject),
                None => r.subject.clone(),
            };
            let labels = if labels.is_empty() {
                String::new()
            } else {
                format!(" ({labels})")
            };
            format!(
                "{} {:>2} {}{labels}",
                short_oid(Some(&r.oid)),
                r.lane,
                one_line(&subject)
            )
        })
        .collect::<Vec<_>>()
        .join("\n");
    if !rows.is_empty() {
        text.push('\n');
    }
    text
}

/// Branches, remotes, tags and stashes, one per line (TS `renderRefs`).
pub fn render_refs(v: &RefsViewDto) -> String {
    let kind = wire_name(&v.head.kind);
    let head = if kind == "branch" {
        format!("on {}", v.head.ref_name.as_deref().unwrap_or("?"))
    } else {
        kind
    };
    let mut lines =
        vec![js_trim_end(&format!("HEAD {head} {}", short_oid(v.head.oid.as_deref()))).to_owned()];
    for r in &v.local {
        lines.push(format!(
            "{} {} {}",
            if r.is_head { "*" } else { " " },
            r.name,
            short_oid(Some(&r.oid))
        ));
    }
    for g in &v.remotes {
        for r in &g.refs {
            lines.push(format!("  {} {}", r.name, short_oid(Some(&r.oid))));
        }
    }
    for t in &v.tags {
        lines.push(format!("  tag {} {}", t.name, short_oid(Some(&t.oid))));
    }
    for s in &v.stashes {
        lines.push(format!("  stash@{{{}}} {}", s.index, one_line(&s.message)));
    }
    format!("{}\n", lines.join("\n"))
}

/// Porcelain-like status (TS `renderStatus`).
pub fn render_status(s: &StatusDto) -> String {
    let head = match wire_name(&s.head.kind).as_str() {
        "branch" => format!("## {}", s.head.ref_name.as_deref().unwrap_or("?")),
        "detached" => format!("## HEAD (detached at {})", short_oid(s.head.oid.as_deref())),
        _ => "## (no commits yet)".to_owned(),
    };
    let code = |c: String| if c == "." { " ".to_owned() } else { c };
    let mut lines = vec![head];
    for e in &s.entries {
        let from = e
            .orig_path
            .as_ref()
            .map(|o| format!("{o} -> "))
            .unwrap_or_default();
        lines.push(format!(
            "{}{} {from}{}",
            code(wire_name(&e.index)),
            code(wire_name(&e.worktree)),
            e.path
        ));
    }
    if s.truncated {
        lines.push("(list truncated)".to_owned());
    }
    format!("{}\n", lines.join("\n"))
}

/// A diff summary: `<status> <path> +a -d` (TS `renderDiff`).
pub fn render_diff(d: &DiffDto) -> String {
    let mut lines: Vec<String> = d
        .files
        .iter()
        .map(|f| {
            let from = f
                .orig_path
                .as_ref()
                .map(|o| format!("{o} -> "))
                .unwrap_or_default();
            let stat = if f.binary {
                "binary".to_owned()
            } else {
                format!(
                    "+{} -{}",
                    f.additions.unwrap_or(0),
                    f.deletions.unwrap_or(0)
                )
            };
            format!("{} {from}{} {stat}", wire_name(&f.status), f.path)
        })
        .collect();
    if d.truncated {
        lines.push("(list truncated)".to_owned());
    }
    if lines.is_empty() {
        "(no changes)\n".to_owned()
    } else {
        format!("{}\n", lines.join("\n"))
    }
}

/// File history entries: `<oid8> <status> <path> <subject>` (TS `renderHistory`).
pub fn render_history(items: &[FileHistoryEntryDto]) -> String {
    if items.is_empty() {
        return "(no history)\n".to_owned();
    }
    let lines: Vec<String> = items
        .iter()
        .map(|h| {
            format!(
                "{} {} {} {}",
                short_oid(Some(&h.commit.oid)),
                wire_name(&h.status),
                h.path,
                one_line(&h.commit.subject)
            )
        })
        .collect();
    format!("{}\n", lines.join("\n"))
}

/// Commit details: header, message and changed files (TS `renderDetails`).
pub fn render_details(d: &CommitDetailsDto) -> String {
    let c = &d.commit;
    let mut lines = vec![
        format!("commit {}", c.oid),
        format!("Author: {} <{}>", c.author.name, c.author.email),
    ];
    if !d.parents.is_empty() {
        let parents: Vec<String> = d.parents.iter().map(|p| short_oid(Some(&p.oid))).collect();
        lines.push(format!("Parents: {}", parents.join(" ")));
    }
    if !d.refs.is_empty() {
        let refs: Vec<&str> = d.refs.iter().map(|r| r.name.as_str()).collect();
        lines.push(format!("Refs: {}", refs.join(", ")));
    }
    lines.push(String::new());
    lines.push(format!("    {}", c.subject));
    if !js_trim(&c.body).is_empty() {
        lines.push(String::new());
        lines.extend(
            split_lines(js_trim_end(&c.body))
                .into_iter()
                .map(|l| format!("    {l}")),
        );
    }
    lines.push(String::new());
    lines.push(js_trim_end(&render_diff(&d.files)).to_owned());
    format!("{}\n", lines.join("\n"))
}

/// One file's hunks as unified diff text (TS `renderFileDiff` of `run.ts`).
pub fn render_file_diff(d: &FileDiffDto) -> String {
    let mut lines = Vec::new();
    for h in &d.hunks {
        let section = h
            .header
            .section
            .as_ref()
            .map(|s| format!(" {s}"))
            .unwrap_or_default();
        lines.push(format!(
            "@@ -{},{} +{},{} @@{section}",
            h.header.old_start, h.header.old_lines, h.header.new_start, h.header.new_lines
        ));
        for l in &h.lines {
            let sign = match wire_name(&l.kind).as_str() {
                "add" => '+',
                "del" => '-',
                _ => ' ',
            };
            lines.push(format!("{sign}{}", l.text));
        }
    }
    if lines.is_empty() {
        "(no textual changes)\n".to_owned()
    } else {
        format!("{}\n", lines.join("\n"))
    }
}

/// A number token of `serde_json` as JavaScript writes the same value: integral values without
/// a fraction (`1700000000.0` is `1700000000`, `-0.0` is `0`, `1e16` is `10000000000000000`) and
/// positive exponents with a sign (`1e21` is `1e+21`).
fn normalize_number(token: &str) -> String {
    let Ok(n) = token.parse::<f64>() else {
        return token.to_owned();
    };
    if n.is_finite() && n.fract() == 0.0 && n.abs() < 1e21 {
        return if n == 0.0 {
            "0".to_owned()
        } else {
            format!("{n:.0}")
        };
    }
    match token.find(['e', 'E']) {
        Some(at) if !matches!(token.as_bytes().get(at + 1), Some(b'-' | b'+')) => {
            format!("{}e+{}", &token[..at], &token[at + 1..])
        }
        _ => token.to_owned(),
    }
}

/// Rewrites the number tokens of JSON text with [`normalize_number`]; strings are left alone.
fn normalize_numbers(json: &str) -> String {
    let mut out = String::with_capacity(json.len());
    let mut chars = json.char_indices().peekable();
    while let Some((at, c)) = chars.next() {
        match c {
            '"' => {
                out.push('"');
                let mut escaped = false;
                for (_, s) in chars.by_ref() {
                    out.push(s);
                    if escaped {
                        escaped = false;
                    } else if s == '\\' {
                        escaped = true;
                    } else if s == '"' {
                        break;
                    }
                }
            }
            '-' | '0'..='9' => {
                let mut end = at + c.len_utf8();
                while let Some(&(i, n)) = chars.peek() {
                    if n.is_ascii_digit() || matches!(n, '.' | 'e' | 'E' | '+' | '-') {
                        end = i + n.len_utf8();
                        chars.next();
                    } else {
                        break;
                    }
                }
                let token = &json[at..end];
                if token.contains(['.', 'e', 'E']) {
                    out.push_str(&normalize_number(token));
                } else {
                    out.push_str(token);
                }
            }
            other => out.push(other),
        }
    }
    out
}

/// `value` as `JSON.stringify` writes it: compact, fields in declaration order, integral
/// numbers without a fraction. A value that cannot be written (never expected for the API's
/// DTOs) is `null`.
pub fn to_js_json<T: Serialize + ?Sized>(value: &T) -> String {
    match serde_json::to_string(value) {
        Ok(text) => normalize_numbers(&text),
        Err(_) => "null".to_owned(),
    }
}

#[cfg(test)]
mod tests {
    //! Port of `cli/format.test.ts`, plus the JSON number rules (Rust additions).

    use gitaverse_kernel::{ErrorCode, Secret};
    use serde_json::json;

    use super::*;

    fn message(fallback: &str, params: &Value) -> MessageDto {
        serde_json::from_value(json!({ "key": "k", "fallback": fallback, "params": params }))
            .unwrap()
    }

    fn plain(fallback: &str) -> MessageDto {
        MessageDto {
            key: "k".to_owned(),
            fallback: fallback.to_owned(),
            params: None,
        }
    }

    fn error(code: ErrorCode, message: MessageDto, details: Value) -> ErrorDto {
        let Value::Object(details) = details else {
            panic!("details must be an object")
        };
        ErrorDto {
            code,
            message,
            retryable: false,
            details,
        }
    }

    // --- renderMessage ---------------------------------------------------------------------------

    #[test]
    fn fills_placeholders_leaves_unknown_ones_and_handles_numbers() {
        assert_eq!(
            render_message(&message("{a} of {b} and {c}", &json!({ "a": 1, "b": "x" }))),
            "1 of x and {c}"
        );
        assert_eq!(render_message(&plain("plain {text}")), "plain {text}");
        assert_eq!(render_message(&message("{n}{n}", &json!({ "n": 0 }))), "00");
    }

    // --- formatError -----------------------------------------------------------------------------

    #[test]
    fn prints_one_line_code_and_message() {
        assert_eq!(
            format_error(&error(
                ErrorCode::NotARepository,
                message("{path} is not a repository", &json!({ "path": "/x y" })),
                json!({})
            )),
            "error: NotARepository: /x y is not a repository"
        );
    }

    #[test]
    fn collapses_newlines_of_the_message_into_one_line() {
        let text = format_error(&error(
            ErrorCode::GitFailed,
            plain("line one\r\nline two\n"),
            json!({}),
        ));
        assert_eq!(text, "error: GitFailed: line one line two");
    }

    #[test]
    fn redacts_url_credentials_in_the_message_and_in_the_stderr_tail() {
        let text = format_error(&error(
            ErrorCode::GitFailed,
            plain("cannot reach https://user:hunter2@example.com/r.git"),
            json!({ "stderrTail": "fatal: unable to access https://user:hunter2@example.com/r.git\n" }),
        ));
        assert!(!text.contains("hunter2"));
        assert!(text.contains("example.com"));
        assert!(
            text.split('\n')
                .nth(1)
                .unwrap()
                .starts_with("  fatal: unable to access")
        );
    }

    #[test]
    fn redacts_registered_secrets() {
        let token = Secret::new("tok-4f9a7c11-very-secret");
        let text = format_error(&error(
            ErrorCode::AuthFailed,
            message("bad token {t}", &json!({ "t": token.expose() })),
            json!({}),
        ));
        assert!(!text.contains("very-secret"));
    }

    #[test]
    fn keeps_only_the_last_five_lines_of_the_stderr_tail_indented() {
        let tail = (0..9)
            .map(|i| format!("l{i}"))
            .collect::<Vec<_>>()
            .join("\n");
        let text = format_error(&error(
            ErrorCode::GitFailed,
            plain("m"),
            json!({ "stderrTail": tail }),
        ));
        assert_eq!(
            text.split('\n').collect::<Vec<_>>(),
            [
                "error: GitFailed: m",
                "  l4",
                "  l5",
                "  l6",
                "  l7",
                "  l8"
            ]
        );
    }

    #[test]
    fn ignores_an_empty_or_non_string_stderr_tail() {
        for details in [
            json!({ "stderrTail": "" }),
            json!({ "stderrTail": "  \n" }),
            json!({ "stderrTail": 42 }),
            json!({}),
        ] {
            assert_eq!(
                format_error(&error(ErrorCode::Io, plain("m"), details)),
                "error: Io: m"
            );
        }
    }

    #[test]
    fn the_json_form_is_one_line_and_redacted_too() {
        let text = format_error_json(&error(
            ErrorCode::GitFailed,
            plain("https://u:pw123@h.example/x"),
            json!({ "command": ["git", "clone", "https://u:pw123@h.example/x"] }),
        ));
        assert!(!text.contains('\n'));
        assert!(!text.contains("pw123"));
        let parsed: Value = serde_json::from_str(&text).unwrap();
        assert_eq!(parsed["error"]["code"], "GitFailed");
        assert_eq!(parsed["error"]["message"]["key"], "k");
    }

    #[test]
    fn the_json_form_keeps_the_ts_field_order_and_blanks_credential_keys() {
        // Rust addition: `{code, message, details}` without `retryable`, as TS copies them.
        let text = format_error_json(&error(
            ErrorCode::AuthFailed,
            message("no {n}", &json!({ "n": 1 })),
            json!({ "token": "abc", "empty": "", "nested": { "password": "pw" } }),
        ));
        assert_eq!(
            text,
            r#"{"error":{"code":"AuthFailed","message":{"key":"k","fallback":"no {n}","params":{"n":1}},"details":{"empty":"","nested":{"password":"[REDACTED]"},"token":"[REDACTED]"}}}"#
        );
    }

    // --- renderers -------------------------------------------------------------------------------

    fn commit() -> Value {
        json!({
            "oid": "a".repeat(40),
            "tree": "b".repeat(40),
            "parents": [],
            "author": { "name": "Zoë", "email": "z@example.com", "time": 1, "offsetMinutes": 0 },
            "committer": { "name": "Zoë", "email": "z@example.com", "time": 1, "offsetMinutes": 0 },
            "subject": "Subject ünï",
            "body": "Body line 1\r\nBody line 2\n",
        })
    }

    #[test]
    fn doctor_ok_and_fail_lines() {
        let checks: Vec<DoctorCheck> = serde_json::from_value(json!([
            { "id": "git", "ok": true, "message": { "key": "a", "fallback": "git {v}", "params": { "v": "2.43" } } },
            { "id": "watcher", "ok": false, "message": { "key": "b", "fallback": "none" } },
        ]))
        .unwrap();
        assert_eq!(
            render_doctor("1.2.3", 7, &checks),
            "gitaverse-core 1.2.3 (protocol 7)\nok   git        git 2.43\nFAIL watcher    none\n"
        );
    }

    fn row(over: &Value) -> GraphRowDto {
        let mut base = json!({
            "row": 0,
            "oid": "c".repeat(40),
            "lane": 3,
            "color": 0,
            "authorId": 0,
            "time": 0,
            "subject": "s",
            "isMerge": false,
            "edges": [],
            "labels": [],
        });
        for (k, v) in over.as_object().unwrap() {
            base[k] = v.clone();
        }
        serde_json::from_value(base).unwrap()
    }

    #[test]
    fn graph_short_oid_lane_subject_and_labels_synthetic_rows_are_marked_empty_is_empty() {
        assert_eq!(render_graph(&[]), "");
        let text = render_graph(&[
            row(&json!({
                "subject": "with\nnewline",
                "labels": [
                    { "kind": "branch", "name": "main", "isHead": true, "grouped": [], "decorations": [] },
                    { "kind": "tag", "name": "v1", "isHead": false, "grouped": [], "decorations": [] },
                ],
            })),
            row(&json!({
                "subject": "",
                "synthetic": {
                    "kind": "wip",
                    "id": "w",
                    "worktreePath": "/p",
                    "isMain": true,
                    "counts": { "staged": 0, "unstaged": 0, "untracked": 0, "conflicted": 0 },
                },
            })),
        ]);
        assert_eq!(
            text,
            "cccccccc  3 with newline (main, v1)\ncccccccc  3 [wip]\n"
        );
    }

    fn ref_(name: &str, is_head: bool) -> Value {
        json!({ "name": name, "oid": "d".repeat(40), "objectType": "commit", "isHead": is_head })
    }

    #[test]
    fn refs_head_branches_remotes_tags_stashes() {
        let view = json!({
            "head": { "kind": "branch", "ref": "refs/heads/main", "oid": "d".repeat(40) },
            "local": [ref_("main", true), ref_("dev", false)],
            "remotes": [{ "remote": "origin", "refs": [ref_("origin/main", false)] }],
            "tags": [ref_("v1", false)],
            "stashes": [{
                "index": 0,
                "oid": "e".repeat(40),
                "baseOid": "e".repeat(40),
                "indexOid": "e".repeat(40),
                "message": "wip\nx",
                "time": 0,
            }],
            "counts": { "local": 2, "remote": 1, "tags": 1, "stashes": 1 },
            "generations": { "refs": 0, "head": 0, "stash": 0 },
        });
        let dto: RefsViewDto = serde_json::from_value(view.clone()).unwrap();
        assert_eq!(
            render_refs(&dto),
            [
                "HEAD on refs/heads/main dddddddd",
                "* main dddddddd",
                "  dev dddddddd",
                "  origin/main dddddddd",
                "  tag v1 dddddddd",
                "  stash@{0} wip x",
                "",
            ]
            .join("\n")
        );
        let mut unborn = view;
        unborn["head"] = json!({ "kind": "unborn" });
        for k in ["local", "remotes", "tags", "stashes"] {
            unborn[k] = json!([]);
        }
        let dto: RefsViewDto = serde_json::from_value(unborn).unwrap();
        assert_eq!(render_refs(&dto), "HEAD unborn\n");
    }

    #[test]
    fn status_branch_detached_and_unborn_headers_renames_truncation() {
        let entry = |over: Value| {
            let mut e = json!({
                "path": "a b.txt",
                "index": ".",
                "worktree": "M",
                "modes": { "head": "100644", "index": "100644", "worktree": "100644" },
                "pathLossy": false,
            });
            for (k, v) in over.as_object().unwrap() {
                e[k] = v.clone();
            }
            e
        };
        let base = json!({
            "head": { "kind": "branch", "ref": "refs/heads/main" },
            "entries": [entry(json!({})), entry(json!({ "path": "n", "origPath": "o", "index": "R", "worktree": "." }))],
            "operation": { "kind": "none" },
            "untrackedMode": "all",
            "truncated": true,
        });
        let dto: StatusDto = serde_json::from_value(base.clone()).unwrap();
        assert_eq!(
            render_status(&dto),
            "## refs/heads/main\n M a b.txt\nR  o -> n\n(list truncated)\n"
        );
        let mut detached = base.clone();
        detached["head"] = json!({ "kind": "detached", "oid": "f".repeat(40) });
        detached["entries"] = json!([]);
        detached["truncated"] = json!(false);
        let dto: StatusDto = serde_json::from_value(detached).unwrap();
        assert_eq!(render_status(&dto), "## HEAD (detached at ffffffff)\n");
        let mut unborn = base;
        unborn["head"] = json!({ "kind": "unborn" });
        unborn["entries"] = json!([]);
        unborn["truncated"] = json!(false);
        let dto: StatusDto = serde_json::from_value(unborn).unwrap();
        assert_eq!(render_status(&dto), "## (no commits yet)\n");
    }

    #[test]
    fn diff_statuses_renames_binary_files_truncation_empty() {
        let d: DiffDto = serde_json::from_value(json!({
            "files": [
                { "path": "p", "status": "M", "binary": false, "additions": 2, "deletions": 1 },
                { "path": "n", "origPath": "o", "status": "R", "binary": false },
                { "path": "img.png", "status": "M", "binary": true },
            ],
            "truncated": true,
        }))
        .unwrap();
        assert_eq!(
            render_diff(&d),
            "M p +2 -1\nR o -> n +0 -0\nM img.png binary\n(list truncated)\n"
        );
        let empty: DiffDto =
            serde_json::from_value(json!({ "files": [], "truncated": false })).unwrap();
        assert_eq!(render_diff(&empty), "(no changes)\n");
    }

    #[test]
    fn history_one_line_per_entry_empty_marker() {
        assert_eq!(render_history(&[]), "(no history)\n");
        let items: Vec<FileHistoryEntryDto> = serde_json::from_value(json!([{
            "commit": {
                "oid": "1".repeat(40),
                "parents": [],
                "author": { "name": "n", "email": "e", "time": 0, "offsetMinutes": 0 },
                "subject": "fix\nit",
            },
            "status": "M",
            "path": "a b",
        }]))
        .unwrap();
        assert_eq!(render_history(&items), "11111111 M a b fix it\n");
    }

    #[test]
    fn details_header_indented_message_parents_refs_and_files() {
        let c = commit();
        let d: CommitDetailsDto = serde_json::from_value(json!({
            "commit": c,
            "parents": [{ "oid": "9".repeat(40), "parents": [], "author": c["author"], "subject": "p" }],
            "refs": [{ "name": "main", "oid": c["oid"], "objectType": "commit", "isHead": true }],
            "files": {
                "files": [{ "path": "x", "status": "A", "binary": false, "additions": 1, "deletions": 0 }],
                "truncated": false,
            },
            "trailers": [],
            "coAuthors": [],
        }))
        .unwrap();
        let text = render_details(&d);
        assert!(text.contains(&format!("commit {}", "a".repeat(40))));
        assert!(text.contains("Author: Zoë <z@example.com>"));
        assert!(text.contains("Parents: 99999999"));
        assert!(text.contains("Refs: main"));
        assert!(text.contains("\n    Subject ünï\n"));
        assert!(text.contains("\n    Body line 1\n    Body line 2\n"));
        assert!(text.ends_with("A x +1 -0\n"));
    }

    // --- JSON numbers (Rust additions) ---------------------------------------------------------

    #[test]
    fn json_numbers_are_written_as_javascript_writes_them() {
        assert_eq!(normalize_number("1700000000.0"), "1700000000");
        assert_eq!(normalize_number("-0.0"), "0");
        assert_eq!(normalize_number("-3.0"), "-3");
        assert_eq!(normalize_number("1e16"), "10000000000000000");
        assert_eq!(normalize_number("1.5"), "1.5");
        assert_eq!(normalize_number("1e21"), "1e+21");
        assert_eq!(normalize_number("1.5e-7"), "1.5e-7");
        assert_eq!(
            to_js_json(&json!({ "t": 12.0, "s": "1.0 \"2.0\"", "n": [-1, 0.25] })),
            r#"{"n":[-1,0.25],"s":"1.0 \"2.0\"","t":12}"#
        );
        assert_eq!(js_number(&Number::from_f64(2.0).unwrap()), "2");
    }
}
