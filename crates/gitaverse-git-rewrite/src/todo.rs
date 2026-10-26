//! Rendering and validation of an interactive rebase todo ([`RebaseTodo`]) into the text
//! `git rebase -i` reads, plus the commit messages the editor bridge must supply (port of
//! `rewrite/todo.ts`).

use gitaverse_domain::{Oid, RefName};
use gitaverse_kernel::{AppError, ErrorCode, Message, Result};
use gitaverse_ports::{FixupMessage, RebaseCommitAction, RebaseTodo, RebaseTodoItem};

/// A rendered todo (TS `RenderedTodo`, exported as `RenderedRebaseTodo`): the text for git, and
/// the messages keyed by the commit id git reports.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct RenderedRebaseTodo {
    /// The todo text, one item per line, ending with a line feed.
    pub text: String,
    /// Commit id (as written in the todo) → replacement message (LF line ends), in todo order.
    pub messages: Vec<(Oid, String)>,
}

fn invalid(key: &'static str, fallback: &'static str, index: usize) -> AppError {
    let item = i64::try_from(index).unwrap_or(i64::MAX);
    AppError::new(
        ErrorCode::InvalidArgument,
        Message::new(key, fallback).with_param("item", item.saturating_add(1)),
    )
    .with_detail("item", item)
}

/// Control characters other than TAB.
fn is_control(c: char) -> bool {
    matches!(c, '\u{0}'..='\u{8}' | '\u{a}'..='\u{1f}' | '\u{7f}')
}

/// One line of text (line breaks and other control characters become spaces).
fn one_line(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut in_run = false;
    for c in s.chars() {
        if is_control(c) {
            if !in_run {
                out.push(' ');
            }
            in_run = true;
        } else {
            out.push(c);
            in_run = false;
        }
    }
    out.trim().to_owned()
}

/// Normalises a message for a commit: LF line ends, ends with one LF.
pub(crate) fn normalise_message(message: &str) -> String {
    let lf = message.replace("\r\n", "\n").replace('\r', "\n");
    if lf.ends_with('\n') {
        lf
    } else {
        format!("{lf}\n")
    }
}

/// JavaScript `\s` (Rust's whitespace plus the BOM).
fn is_js_space(c: char) -> bool {
    c.is_whitespace() || c == '\u{feff}'
}

/// A `label`/`reset`/`merge` head name: what git accepts as `refs/rewritten/<label>`.
fn is_label(label: &str) -> bool {
    if label.is_empty() || label.chars().any(|c| is_js_space(c) || c == '#') {
        return false;
    }
    RefName::parse(&format!("refs/rewritten/{label}")).is_ok()
}

fn check_message(message: &str, index: usize) -> Result<String> {
    if message.contains('\0') {
        return Err(invalid(
            "error.rewrite.todo.messageNul",
            "The message of todo item {item} is invalid.",
            index,
        ));
    }
    if message.trim_matches(is_js_space).is_empty() {
        return Err(invalid(
            "error.rewrite.todo.messageEmpty",
            "The message of todo item {item} is empty.",
            index,
        ));
    }
    Ok(normalise_message(message))
}

fn is_folding(item: &RebaseTodoItem) -> bool {
    matches!(item, RebaseTodoItem::Squash(_) | RebaseTodoItem::Fixup(_))
}

fn action_name(action: RebaseCommitAction) -> &'static str {
    match action {
        RebaseCommitAction::Pick => "pick",
        RebaseCommitAction::Reword => "reword",
        RebaseCommitAction::Edit => "edit",
        RebaseCommitAction::Squash => "squash",
        RebaseCommitAction::Fixup => "fixup",
        RebaseCommitAction::Drop => "drop",
    }
}

fn add_message(
    messages: &mut Vec<(Oid, String)>,
    oid: &Oid,
    message: String,
    index: usize,
) -> Result<()> {
    if messages.iter().any(|(o, _)| o == oid) {
        return Err(invalid(
            "error.rewrite.todo.duplicateMessage",
            "Todo item {item} repeats a commit.",
            index,
        ));
    }
    messages.push((oid.clone(), message));
    Ok(())
}

/// Renders `todo` as git's todo text (one item per line, full commit ids) and collects the
/// messages to supply (TS `renderTodo`, exported as `renderRebaseTodo`). Validation (nothing
/// is written for an invalid todo):
///
/// - at least one item; labels are valid ref components (commit ids are full object ids by
///   type);
/// - `exec` commands are one non-empty line without control characters;
/// - `message` is allowed on `reword` (required there), on the last `squash`/`fixup` of a group
///   and on a `merge` with `original`; never on `pick`, `edit` or `drop`;
/// - a `squash`/`fixup` needs a commit to fold into before it;
/// - one message per commit id.
///
/// # Errors
///
/// `InvalidArgument` with the key `error.rewrite.todo.<rule>` and the 1-based `item` param.
pub fn render_rebase_todo(todo: &RebaseTodo) -> Result<RenderedRebaseTodo> {
    if todo.is_empty() {
        return Err(AppError::new(
            ErrorCode::InvalidArgument,
            Message::new("error.rewrite.todo.empty", "The rebase todo is empty."),
        ));
    }
    let mut lines: Vec<String> = Vec::with_capacity(todo.len());
    let mut messages: Vec<(Oid, String)> = Vec::new();
    let mut has_base = false;
    for (i, item) in todo.iter().enumerate() {
        let next = todo.get(i + 1);
        if let Some((action, commit)) = item.as_commit() {
            let folding = is_folding(item);
            if folding && !has_base {
                return Err(invalid(
                    "error.rewrite.todo.squashFirst",
                    "Todo item {item} has no earlier commit to fold into.",
                    i,
                ));
            }
            let group_end = folding && !next.is_some_and(is_folding);
            if action == RebaseCommitAction::Reword && commit.message.is_none() {
                return Err(invalid(
                    "error.rewrite.todo.rewordMessage",
                    "Todo item {item} (reword) needs a message.",
                    i,
                ));
            }
            if let Some(message) = &commit.message {
                if !(action == RebaseCommitAction::Reword || group_end) {
                    return Err(invalid(
                        "error.rewrite.todo.messageNotAllowed",
                        "Todo item {item} cannot carry a message.",
                        i,
                    ));
                }
                if action == RebaseCommitAction::Fixup
                    && commit.fixup_message == Some(FixupMessage::Use)
                {
                    return Err(invalid(
                        "error.rewrite.todo.fixupMessage",
                        "Todo item {item} cannot both keep and set a message.",
                        i,
                    ));
                }
                let message = check_message(message, i)?;
                add_message(&mut messages, &commit.oid, message, i)?;
            }
            if commit.fixup_message.is_some() && action != RebaseCommitAction::Fixup {
                return Err(invalid(
                    "error.rewrite.todo.fixupOnly",
                    "Todo item {item}: only fixup keeps a message.",
                    i,
                ));
            }
            let verb = match (action, commit.fixup_message, &commit.message) {
                (RebaseCommitAction::Fixup, Some(FixupMessage::Use), _) => "fixup -C",
                (RebaseCommitAction::Fixup, _, Some(_)) => "fixup -c",
                _ => action_name(action),
            };
            let subject = commit.subject.as_deref().map(one_line).unwrap_or_default();
            lines.push(if subject.is_empty() {
                format!("{verb} {}", commit.oid)
            } else {
                format!("{verb} {} {subject}", commit.oid)
            });
            if action != RebaseCommitAction::Drop {
                has_base = true;
            }
            continue;
        }
        match item {
            RebaseTodoItem::Exec { command } => {
                let command = command.trim_matches(is_js_space);
                if command.is_empty() || command.chars().any(is_control) {
                    return Err(invalid(
                        "error.rewrite.todo.exec",
                        "Todo item {item} needs a one-line command.",
                        i,
                    ));
                }
                lines.push(format!("exec {command}"));
            }
            RebaseTodoItem::Break => lines.push("break".to_owned()),
            RebaseTodoItem::Label { label } | RebaseTodoItem::Reset { label } => {
                if !is_label(label) {
                    return Err(invalid(
                        "error.rewrite.todo.label",
                        "Todo item {item} has an invalid label.",
                        i,
                    ));
                }
                let reset = matches!(item, RebaseTodoItem::Reset { .. });
                lines.push(format!("{} {label}", if reset { "reset" } else { "label" }));
                // `reset` moves HEAD to a commit; later squashes fold into what follows it.
                if reset {
                    has_base = true;
                }
            }
            RebaseTodoItem::Merge {
                heads,
                original,
                message,
            } => {
                if heads.is_empty() {
                    return Err(invalid(
                        "error.rewrite.todo.mergeHeads",
                        "Todo item {item} needs at least one head.",
                        i,
                    ));
                }
                if !heads.iter().all(|h| is_label(h)) {
                    return Err(invalid(
                        "error.rewrite.todo.label",
                        "Todo item {item} has an invalid label.",
                        i,
                    ));
                }
                let flags = match (original, message) {
                    (Some(oid), Some(message)) => {
                        let message = check_message(message, i)?;
                        add_message(&mut messages, oid, message, i)?;
                        format!("-c {oid} ")
                    }
                    (Some(oid), None) => format!("-C {oid} "),
                    (None, Some(_)) => {
                        return Err(invalid(
                            "error.rewrite.todo.mergeMessage",
                            "Todo item {item} needs the original merge for a message.",
                            i,
                        ));
                    }
                    (None, None) => String::new(),
                };
                lines.push(format!("merge {flags}{}", heads.join(" ")));
                has_base = true;
            }
            RebaseTodoItem::UpdateRef { ref_name } => {
                if !ref_name.as_str().starts_with("refs/") {
                    return Err(invalid(
                        "error.rewrite.todo.updateRef",
                        "Todo item {item} needs a full ref name.",
                        i,
                    ));
                }
                lines.push(format!("update-ref {ref_name}"));
            }
            RebaseTodoItem::Pick(_)
            | RebaseTodoItem::Reword(_)
            | RebaseTodoItem::Edit(_)
            | RebaseTodoItem::Squash(_)
            | RebaseTodoItem::Fixup(_)
            | RebaseTodoItem::Drop(_) => {
                return Err(AppError::internal(
                    "render_rebase_todo: a commit item was not handled as one",
                ));
            }
        }
    }
    let mut text = lines.join("\n");
    text.push('\n');
    Ok(RenderedRebaseTodo { text, messages })
}

/// Candidate comment characters, most familiar first.
pub(crate) const COMMENT_CANDIDATES: [char; 10] =
    ['#', ';', '%', '@', '!', '&', '|', '~', '^', '$'];

/// A comment character that starts no line of any message, so that git's message clean-up
/// (`strip`, which drops comment lines) keeps every line; `None` when there are no messages
/// (git's default is kept).
///
/// # Errors
///
/// `InvalidArgument` (`error.rewrite.todo.commentChar`) when every candidate starts some line.
pub(crate) fn choose_comment_char<'a>(
    messages: impl IntoIterator<Item = &'a str>,
) -> Result<Option<char>> {
    let mut first_chars: Vec<char> = Vec::new();
    let mut any = false;
    for m in messages {
        any = true;
        first_chars.extend(m.split('\n').filter_map(|line| line.chars().next()));
    }
    if !any {
        return Ok(None);
    }
    match COMMENT_CANDIDATES.iter().find(|c| !first_chars.contains(c)) {
        Some(c) => Ok(Some(*c)),
        None => Err(AppError::new(
            ErrorCode::InvalidArgument,
            Message::new(
                "error.rewrite.todo.commentChar",
                "The messages start lines with every possible comment character.",
            ),
        )),
    }
}
