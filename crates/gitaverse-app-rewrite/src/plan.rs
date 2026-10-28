//! [`RebasePlan`] (Builder, F-088): an immutable interactive-rebase plan (pick, reword, edit,
//! squash, fixup, drop, exec, break, `--rebase-merges` items and reordering) with a
//! CLI-compatible todo text ([`RebasePlan::to_todo`] / [`RebasePlan::from_todo`]). Port of
//! `rewrite/plan.ts`.
//!
//! The todo text is what `git rebase -i` reads: one item per line, full commit ids, `#` comments.
//! Replacement messages (which a git todo cannot hold) follow their item as comment lines
//! `# gitaverse message: <JSON string>`, which git ignores and `from_todo` reads back, so a plan
//! survives `from_todo(plan.to_todo())` unchanged.

use std::collections::HashSet;
use std::fmt;
use std::sync::Arc;

use gitaverse_domain::{Oid, RefName};
use gitaverse_kernel::{AppError, ErrorCode, Message, Result};
use gitaverse_ports::{FixupMessage, RebaseCommitAction};
use serde_json::Value;

use crate::internal::support::{is_js_whitespace, js_trim};
use crate::types::{PlanCommitEntry, PlanEntry, RebaseRange};

/// The prefix of the comment lines that carry replacement messages (TS `planMessagePrefix`).
pub const PLAN_MESSAGE_PREFIX: &str = "# gitaverse message: ";

/// Control characters other than TAB (TS `controlChars`).
fn is_control_not_tab(c: char) -> bool {
    matches!(c, '\u{0}'..='\u{8}' | '\u{a}'..='\u{1f}' | '\u{7f}')
}

/// 40 or 64 lower-case hex digits (TS `fullOid`).
fn is_full_oid(s: &str) -> bool {
    (s.len() == 40 || s.len() == 64) && s.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

/// 4 to 64 hex digits of any case (TS `hexPrefix`).
fn is_hex_prefix(s: &str) -> bool {
    (4..=64).contains(&s.len()) && s.bytes().all(|b| b.is_ascii_hexdigit())
}

/// An `InvalidArgument` with a `rewrite.plan.*` key whose params and details carry `name = n`.
fn plan_error(key: &'static str, fallback: &'static str, name: &'static str, n: usize) -> AppError {
    AppError::new(
        ErrorCode::InvalidArgument,
        Message::new(key, fallback).with_param(name, n),
    )
    .with_detail(name, n)
}

/// One line of text: control characters (line breaks included) become spaces, trimmed (TS
/// `oneLine`).
pub(crate) fn one_line(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut in_run = false;
    for c in s.chars() {
        if is_control_not_tab(c) {
            if !in_run {
                out.push(' ');
                in_run = true;
            }
        } else {
            out.push(c);
            in_run = false;
        }
    }
    js_trim(&out).to_owned()
}

/// A `label`/`reset`/`merge` head name git accepts (`refs/rewritten/<label>`).
fn is_label(label: &str) -> bool {
    if label.is_empty() || label.chars().any(|c| c == '#' || is_js_whitespace(c)) {
        return false;
    }
    RefName::parse(&format!("refs/rewritten/{label}")).is_ok()
}

/// Normalises an entry: subjects are one trimmed line (absent when empty), ids lower case,
/// exec commands trimmed.
fn normalise(e: &PlanEntry) -> PlanEntry {
    if let Some((action, c)) = e.as_commit() {
        let subject = c.subject.as_deref().map(one_line).unwrap_or_default();
        return PlanEntry::commit(
            action,
            PlanCommitEntry {
                oid: c.oid.to_lowercase(),
                subject: (!subject.is_empty()).then_some(subject),
                message: c.message.clone(),
                fixup_message: c.fixup_message,
            },
        );
    }
    match e {
        PlanEntry::Exec { command } => PlanEntry::Exec {
            command: js_trim(command).to_owned(),
        },
        PlanEntry::Merge {
            heads,
            original,
            message,
        } => PlanEntry::Merge {
            heads: heads.clone(),
            original: original.as_ref().map(|o| o.to_lowercase()),
            message: message.clone(),
        },
        other => other.clone(),
    }
}

/// Expands an abbreviated commit id (as git writes them in an editor) to the full id.
pub type ExpandOid = Arc<dyn Fn(&str) -> Option<String> + Send + Sync>;

/// Options of [`RebasePlan::from_todo`] (TS `FromTodoOptions`).
#[derive(Clone, Default)]
pub struct FromTodoOptions {
    /// Expands an abbreviated commit id to the full id.
    pub expand: Option<ExpandOid>,
    /// The range the plan applies to.
    pub range: Option<RebaseRange>,
}

impl fmt::Debug for FromTodoOptions {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("FromTodoOptions")
            .field("expand", &self.expand.is_some())
            .field("range", &self.range)
            .finish()
    }
}

impl FromTodoOptions {
    /// Options that expand abbreviated ids with `expand`.
    pub fn expanding(expand: impl Fn(&str) -> Option<String> + Send + Sync + 'static) -> Self {
        Self {
            expand: Some(Arc::new(expand)),
            range: None,
        }
    }
}

/// Options of [`RebasePlan::fixup`].
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FixupOptions {
    /// Replaces the group's message.
    pub message: Option<String>,
    /// Keeps this commit's message instead of the group's (`fixup -C`).
    pub keep_message: bool,
}

/// A commit a plan is made from (TS `{ oid, subject? }`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlanCommit {
    /// The commit id.
    pub oid: String,
    /// Its subject.
    pub subject: Option<String>,
}

impl PlanCommit {
    /// The commit `oid` with `subject`.
    pub fn new(oid: impl Into<String>, subject: Option<String>) -> Self {
        Self {
            oid: oid.into(),
            subject,
        }
    }
}

struct ParseState {
    entries: Vec<PlanEntry>,
    /// Index of the entry the next message comment belongs to.
    message_target: Option<usize>,
}

/// An interactive rebase plan. Instances are immutable; every edit returns a new plan. Edits
/// may produce plans that git would refuse (a `squash` first, a `reword` without a message):
/// call [`RebasePlan::validate`] before running one (`RebaseService::run` does).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RebasePlan {
    entries: Vec<PlanEntry>,
    range: Option<RebaseRange>,
    original: Option<Vec<String>>,
}

impl RebasePlan {
    fn build(
        entries: &[PlanEntry],
        range: Option<RebaseRange>,
        original: Option<Vec<String>>,
    ) -> Self {
        Self {
            entries: entries.iter().map(normalise).collect(),
            range,
            original,
        }
    }

    /// The items in execution order.
    pub fn entries(&self) -> &[PlanEntry] {
        &self.entries
    }

    /// What the plan replays and where to (`None`: given when it runs).
    pub fn range(&self) -> Option<&RebaseRange> {
        self.range.as_ref()
    }

    /// The commits the plan was made from, oldest first (to tell a plain rebase from an edit).
    pub fn original(&self) -> Option<&[String]> {
        self.original.as_deref()
    }

    /// A plan of `entries` as given (normalised, not validated).
    pub fn of(entries: &[PlanEntry], range: Option<RebaseRange>) -> Self {
        Self::build(entries, range, None)
    }

    /// A plan that picks `commits` (oldest first) unchanged: the plain rebase of the range.
    pub fn from_commits(commits: &[PlanCommit], range: Option<RebaseRange>) -> Self {
        let entries: Vec<PlanEntry> = commits
            .iter()
            .map(|c| {
                PlanEntry::Pick(PlanCommitEntry {
                    oid: c.oid.clone(),
                    subject: c.subject.clone(),
                    message: None,
                    fixup_message: None,
                })
            })
            .collect();
        let original = commits.iter().map(|c| c.oid.to_lowercase()).collect();
        Self::build(&entries, range, Some(original))
    }

    /// Parses a todo in git's syntax (long or one-letter commands, `fixup -C/-c`,
    /// `merge -C/-c`, `noop`, `#` comments, CRLF line ends) plus the message comments
    /// [`to_todo`](Self::to_todo) writes.
    ///
    /// # Errors
    ///
    /// `InvalidArgument` (`rewrite.plan.todo*`, `details.line`) for an unknown command, a
    /// missing or unexpandable commit id, an invalid label or message comment.
    pub fn from_todo(text: &str, o: &FromTodoOptions) -> Result<Self> {
        let mut state = ParseState {
            entries: Vec::new(),
            message_target: None,
        };
        for (i, line) in text.split('\n').enumerate() {
            let raw = line.strip_suffix('\r').unwrap_or(line);
            parse_line(js_trim(raw), i + 1, &mut state, o)?;
        }
        Ok(Self::build(&state.entries, o.range.clone(), None))
    }

    /// The todo text (see the module comment); always renders, also an invalid plan.
    pub fn to_todo(&self) -> String {
        let mut lines: Vec<String> = Vec::new();
        for e in &self.entries {
            lines.push(render_entry(e));
            if let Some(m) = e.message() {
                lines.push(format!(
                    "{PLAN_MESSAGE_PREFIX}{}",
                    Value::String(m.to_owned())
                ));
            }
        }
        if lines.is_empty() {
            String::new()
        } else {
            format!("{}\n", lines.join("\n"))
        }
    }

    /// Checks the plan as git and the engine will: at least one item; full commit ids; messages
    /// on `reword` (required), on the last `squash`/`fixup` of a group and on a `merge` with
    /// its original only; a `squash`/`fixup` needs an earlier commit; `exec` is one non-empty
    /// line; labels and `update-ref` refs are valid; one message per commit.
    ///
    /// # Errors
    ///
    /// `InvalidArgument` (`rewrite.plan.*`) naming the item (`details.item`, 0-based).
    pub fn validate(&self) -> Result<&Self> {
        if self.entries.is_empty() {
            return Err(AppError::new(
                ErrorCode::InvalidArgument,
                Message::new("rewrite.plan.empty", "The rebase plan is empty."),
            ));
        }
        let mut messages: HashSet<String> = HashSet::new();
        let mut has_base = false;
        for (i, e) in self.entries.iter().enumerate() {
            has_base = check_entry(e, i, self.entries.get(i + 1), has_base, &mut messages)?;
        }
        Ok(self)
    }

    /// The commit ids the plan keeps (every commit entry but `drop`), in order.
    pub fn commits(&self) -> Vec<String> {
        self.entries
            .iter()
            .filter_map(PlanEntry::as_commit)
            .filter(|(a, _)| *a != RebaseCommitAction::Drop)
            .map(|(_, c)| c.oid.clone())
            .collect()
    }

    /// True when the plan is the unchanged pick list it was made from
    /// ([`from_commits`](Self::from_commits)): running it is a plain rebase, no interactive
    /// todo needed.
    pub fn is_plain(&self) -> bool {
        let Some(original) = &self.original else {
            return false;
        };
        original.len() == self.entries.len()
            && self.entries.iter().zip(original).all(|(e, o)| {
                matches!(e, PlanEntry::Pick(c)
                    if c.message.is_none() && c.fixup_message.is_none() && &c.oid == o)
            })
    }

    /// A copy for another range.
    #[must_use]
    pub fn with_range(&self, range: Option<RebaseRange>) -> Self {
        Self {
            entries: self.entries.clone(),
            range,
            original: self.original.clone(),
        }
    }

    /// Moves the item at `from` to position `to` (both 0-based). TS `move`.
    ///
    /// # Errors
    ///
    /// `InvalidArgument` (`rewrite.plan.index`) for an index out of range.
    pub fn move_entry(&self, from: usize, to: usize) -> Result<Self> {
        self.index(from)?;
        self.index(to)?;
        let mut next = self.entries.clone();
        let item = next.remove(from);
        next.insert(to, item);
        Ok(self.with(&next))
    }

    /// Sets the action of the commit item at `index` (dropping a message the action cannot
    /// carry).
    ///
    /// # Errors
    ///
    /// `InvalidArgument` (`rewrite.plan.index`, `rewrite.plan.notCommit`).
    pub fn set_action(&self, index: usize, action: RebaseCommitAction) -> Result<Self> {
        self.edit_commit(index, |e| {
            let carries = matches!(
                action,
                RebaseCommitAction::Reword | RebaseCommitAction::Squash | RebaseCommitAction::Fixup
            );
            PlanEntry::commit(
                action,
                PlanCommitEntry {
                    oid: e.oid.clone(),
                    subject: e.subject.clone(),
                    message: e.message.clone().filter(|_| carries),
                    fixup_message: e
                        .fixup_message
                        .filter(|_| action == RebaseCommitAction::Fixup),
                },
            )
        })
    }

    /// `pick` the commit at `index`.
    ///
    /// # Errors
    ///
    /// As [`set_action`](Self::set_action).
    pub fn pick(&self, index: usize) -> Result<Self> {
        self.set_action(index, RebaseCommitAction::Pick)
    }

    /// `drop` the commit at `index`.
    ///
    /// # Errors
    ///
    /// As [`set_action`](Self::set_action).
    pub fn drop(&self, index: usize) -> Result<Self> {
        self.set_action(index, RebaseCommitAction::Drop)
    }

    /// `edit`: stop after the commit at `index` (to amend it).
    ///
    /// # Errors
    ///
    /// As [`set_action`](Self::set_action).
    pub fn edit(&self, index: usize) -> Result<Self> {
        self.set_action(index, RebaseCommitAction::Edit)
    }

    /// `reword` the commit at `index` with `message`.
    ///
    /// # Errors
    ///
    /// As [`set_action`](Self::set_action).
    pub fn reword(&self, index: usize, message: &str) -> Result<Self> {
        self.edit_commit(index, |e| {
            PlanEntry::Reword(PlanCommitEntry {
                oid: e.oid.clone(),
                subject: e.subject.clone(),
                message: Some(message.to_owned()),
                fixup_message: None,
            })
        })
    }

    /// `squash` the commit at `index` into the one before (with the group's new message).
    ///
    /// # Errors
    ///
    /// As [`set_action`](Self::set_action).
    pub fn squash(&self, index: usize, message: Option<&str>) -> Result<Self> {
        self.edit_commit(index, |e| {
            PlanEntry::Squash(PlanCommitEntry {
                oid: e.oid.clone(),
                subject: e.subject.clone(),
                message: message.map(str::to_owned),
                fixup_message: None,
            })
        })
    }

    /// `fixup` the commit at `index` into the one before: its message is discarded, replaced
    /// by `o.message`, or kept instead of the group's (`o.keep_message`, `fixup -C`).
    ///
    /// # Errors
    ///
    /// As [`set_action`](Self::set_action).
    pub fn fixup(&self, index: usize, o: &FixupOptions) -> Result<Self> {
        self.edit_commit(index, |e| {
            PlanEntry::Fixup(PlanCommitEntry {
                oid: e.oid.clone(),
                subject: e.subject.clone(),
                message: o.message.clone(),
                fixup_message: o.keep_message.then_some(FixupMessage::Use),
            })
        })
    }

    /// Inserts `entry` before position `index` (`entries().len()` appends).
    ///
    /// # Errors
    ///
    /// `InvalidArgument` (`rewrite.plan.index`) for an index past the end.
    pub fn insert(&self, index: usize, entry: PlanEntry) -> Result<Self> {
        if index > self.entries.len() {
            return Err(index_error(index));
        }
        let mut next = self.entries.clone();
        next.insert(index, entry);
        Ok(self.with(&next))
    }

    /// Removes the item at `index` (for a commit, removing is dropping it).
    ///
    /// # Errors
    ///
    /// `InvalidArgument` (`rewrite.plan.index`).
    pub fn remove(&self, index: usize) -> Result<Self> {
        self.index(index)?;
        let mut next = self.entries.clone();
        next.remove(index);
        Ok(self.with(&next))
    }

    /// True when both plans have the same items (range ignored).
    pub fn equals(&self, other: &Self) -> bool {
        self.entries == other.entries
    }

    fn with(&self, entries: &[PlanEntry]) -> Self {
        Self::build(entries, self.range.clone(), self.original.clone())
    }

    fn index(&self, index: usize) -> Result<usize> {
        if index >= self.entries.len() {
            return Err(index_error(index));
        }
        Ok(index)
    }

    fn edit_commit(
        &self,
        index: usize,
        f: impl FnOnce(&PlanCommitEntry) -> PlanEntry,
    ) -> Result<Self> {
        self.index(index)?;
        let Some((_, e)) = self.entries.get(index).and_then(PlanEntry::as_commit) else {
            return Err(plan_error(
                "rewrite.plan.notCommit",
                "Item {index} of the rebase plan is not a commit.",
                "index",
                index,
            ));
        };
        let replaced = f(e);
        let mut next = self.entries.clone();
        if let Some(slot) = next.get_mut(index) {
            *slot = replaced;
        }
        Ok(self.with(&next))
    }
}

fn index_error(index: usize) -> AppError {
    plan_error(
        "rewrite.plan.index",
        "No item {index} in the rebase plan.",
        "index",
        index,
    )
}

fn action_name(a: RebaseCommitAction) -> &'static str {
    match a {
        RebaseCommitAction::Pick => "pick",
        RebaseCommitAction::Reword => "reword",
        RebaseCommitAction::Edit => "edit",
        RebaseCommitAction::Squash => "squash",
        RebaseCommitAction::Fixup => "fixup",
        RebaseCommitAction::Drop => "drop",
    }
}

fn render_entry(e: &PlanEntry) -> String {
    if let Some((action, c)) = e.as_commit() {
        let verb = match (action, c.fixup_message) {
            (RebaseCommitAction::Fixup, Some(FixupMessage::Use)) => "fixup -C",
            (RebaseCommitAction::Fixup, _) if c.message.is_some() => "fixup -c",
            (a, _) => action_name(a),
        };
        return match &c.subject {
            None => format!("{verb} {}", c.oid),
            // A subject starting with `#` gets git 2.50's `# ` marker, so reading the line back
            // (which drops that marker) keeps it.
            Some(s) if s.starts_with('#') => format!("{verb} {} # {s}", c.oid),
            Some(s) => format!("{verb} {} {s}", c.oid),
        };
    }
    match e {
        PlanEntry::Exec { command } => format!("exec {command}"),
        PlanEntry::Label { label } => format!("label {label}"),
        PlanEntry::Reset { label } => format!("reset {label}"),
        PlanEntry::Merge {
            heads,
            original,
            message,
        } => {
            let flag = match original {
                None => String::new(),
                Some(o) => format!("{} {o} ", if message.is_none() { "-C" } else { "-c" }),
            };
            format!("merge {flag}{}", heads.join(" "))
        }
        PlanEntry::UpdateRef { ref_name } => format!("update-ref {ref_name}"),
        PlanEntry::Break
        | PlanEntry::Pick(_)
        | PlanEntry::Reword(_)
        | PlanEntry::Edit(_)
        | PlanEntry::Squash(_)
        | PlanEntry::Fixup(_)
        | PlanEntry::Drop(_) => "break".to_owned(),
    }
}

fn line_error(line: usize, key: &'static str, fallback: &'static str) -> AppError {
    plan_error(key, fallback, "line", line)
}

fn expand_oid(token: Option<&str>, line: usize, o: &FromTodoOptions) -> Result<String> {
    let Some(token) = token.filter(|t| is_hex_prefix(t)) else {
        return Err(line_error(
            line,
            "rewrite.plan.todoOid",
            "Line {line} of the todo: a commit id is missing.",
        ));
    };
    let lower = token.to_lowercase();
    if is_full_oid(&lower) {
        return Ok(lower);
    }
    match o.expand.as_ref().and_then(|f| f(&lower)) {
        Some(full) if is_full_oid(&full.to_lowercase()) => Ok(full.to_lowercase()),
        _ => Err(line_error(
            line,
            "rewrite.plan.todoAbbrev",
            "Line {line} of the todo: the abbreviated commit id is unknown.",
        )),
    }
}

/// The JSON after the message prefix (TS `trimmed.slice(planMessagePrefix.length)`: the first
/// character after `# gitaverse message:` is skipped whatever it is).
fn message_json(trimmed: &str) -> &str {
    let head = PLAN_MESSAGE_PREFIX.trim_end();
    let rest = trimmed.get(head.len()..).unwrap_or("");
    let mut chars = rest.chars();
    chars.next();
    chars.as_str()
}

fn parse_message_comment(trimmed: &str, line: usize, state: &mut ParseState) -> Result<()> {
    let orphan = || {
        line_error(
            line,
            "rewrite.plan.todoMessage",
            "Line {line} of the todo: a message comment must follow a commit or merge.",
        )
    };
    let Some(target) = state.message_target else {
        return Err(orphan());
    };
    if state.entries.get(target).is_none() {
        return Err(orphan());
    }
    let Ok(Value::String(message)) = serde_json::from_str::<Value>(message_json(trimmed)) else {
        // An unparsable message comment is input, not a defect.
        return Err(line_error(
            line,
            "rewrite.plan.todoMessage",
            "Line {line} of the todo: the message comment is not a JSON string.",
        ));
    };
    let Some(entry) = state.entries.get_mut(target) else {
        return Err(orphan());
    };
    match entry {
        PlanEntry::Pick(c)
        | PlanEntry::Reword(c)
        | PlanEntry::Edit(c)
        | PlanEntry::Squash(c)
        | PlanEntry::Fixup(c)
        | PlanEntry::Drop(c) => c.message = Some(message),
        PlanEntry::Merge { message: m, .. } => *m = Some(message),
        PlanEntry::Exec { .. }
        | PlanEntry::Break
        | PlanEntry::Label { .. }
        | PlanEntry::Reset { .. }
        | PlanEntry::UpdateRef { .. } => return Err(orphan()),
    }
    state.message_target = None;
    Ok(())
}

/// The text after the first `from` tokens, inner whitespace kept (subjects may hold tabs).
fn rest_after(trimmed: &str, from: usize) -> &str {
    let b = trimmed.as_bytes();
    let blank = |c: u8| c == b' ' || c == b'\t';
    let mut at = 0;
    for _ in 0..from {
        while at < b.len() && b.get(at).is_some_and(|c| blank(*c)) {
            at += 1;
        }
        while at < b.len() && b.get(at).is_some_and(|c| !blank(*c)) {
            at += 1;
        }
    }
    js_trim(trimmed.get(at..).unwrap_or(""))
}

fn short_verb(first: &str) -> &str {
    match first {
        "p" => "pick",
        "r" => "reword",
        "e" => "edit",
        "s" => "squash",
        "f" => "fixup",
        "d" => "drop",
        "x" => "exec",
        "b" => "break",
        "l" => "label",
        "t" => "reset",
        "m" => "merge",
        "u" => "update-ref",
        other => other,
    }
}

fn commit_action(verb: &str) -> Option<RebaseCommitAction> {
    match verb {
        "pick" => Some(RebaseCommitAction::Pick),
        "reword" => Some(RebaseCommitAction::Reword),
        "edit" => Some(RebaseCommitAction::Edit),
        "squash" => Some(RebaseCommitAction::Squash),
        "fixup" => Some(RebaseCommitAction::Fixup),
        "drop" => Some(RebaseCommitAction::Drop),
        _ => None,
    }
}

fn parse_line(
    trimmed: &str,
    line: usize,
    state: &mut ParseState,
    o: &FromTodoOptions,
) -> Result<()> {
    if trimmed.starts_with(PLAN_MESSAGE_PREFIX.trim_end()) {
        return parse_message_comment(trimmed, line, state);
    }
    if trimmed.is_empty() || trimmed.starts_with('#') {
        return Ok(());
    }
    state.message_target = None;
    let tokens: Vec<&str> = trimmed
        .split([' ', '\t'])
        .filter(|t| !t.is_empty())
        .collect();
    let first = tokens.first().copied().unwrap_or("");
    let verb = short_verb(first);
    if verb == "noop" {
        return Ok(());
    }
    if let Some(action) = commit_action(verb) {
        let mut at = 1;
        let mut fixup_message = None;
        if verb == "fixup"
            && let Some(flag) = tokens.get(1).filter(|t| **t == "-C" || **t == "-c")
        {
            // `-C` keeps this commit's message; `-c` (edit it) is expressed by a message
            // comment.
            if *flag == "-C" {
                fixup_message = Some(FixupMessage::Use);
            }
            at = 2;
        }
        let oid = expand_oid(tokens.get(at).copied(), line, o)?;
        let subject = rest_after(trimmed, at + 1);
        // git 2.50+ writes `pick <oid> # <subject>`; the `# ` marker is not part of the subject.
        let subject = if subject == "#" {
            ""
        } else {
            subject.strip_prefix("# ").map_or(subject, js_trim)
        };
        state.entries.push(PlanEntry::commit(
            action,
            PlanCommitEntry {
                oid,
                subject: (!subject.is_empty()).then(|| subject.to_owned()),
                message: None,
                fixup_message,
            },
        ));
        state.message_target = Some(state.entries.len() - 1);
        return Ok(());
    }
    match verb {
        "exec" => {
            let command = js_trim(trimmed.get(first.len()..).unwrap_or(""));
            if command.is_empty() {
                return Err(line_error(
                    line,
                    "rewrite.plan.todoExec",
                    "Line {line} of the todo: exec needs a command.",
                ));
            }
            state.entries.push(PlanEntry::Exec {
                command: command.to_owned(),
            });
            Ok(())
        }
        "break" => {
            state.entries.push(PlanEntry::Break);
            Ok(())
        }
        "label" | "reset" => {
            let Some(label) = tokens.get(1).filter(|l| is_label(l)) else {
                return Err(line_error(
                    line,
                    "rewrite.plan.todoLabel",
                    "Line {line} of the todo: the label is invalid.",
                ));
            };
            let label = (*label).to_owned();
            state.entries.push(if verb == "label" {
                PlanEntry::Label { label }
            } else {
                PlanEntry::Reset { label }
            });
            Ok(())
        }
        "merge" => parse_merge(&tokens, line, state, o),
        "update-ref" => {
            let Some(r) = tokens
                .get(1)
                .filter(|r| r.starts_with("refs/") && RefName::parse(r).is_ok())
            else {
                return Err(line_error(
                    line,
                    "rewrite.plan.todoRef",
                    "Line {line} of the todo: update-ref needs a full ref name.",
                ));
            };
            state.entries.push(PlanEntry::UpdateRef {
                ref_name: (*r).to_owned(),
            });
            Ok(())
        }
        _ => Err(line_error(
            line,
            "rewrite.plan.todoCommand",
            "Line {line} of the todo: unknown command.",
        )),
    }
}

fn parse_merge(
    tokens: &[&str],
    line: usize,
    state: &mut ParseState,
    o: &FromTodoOptions,
) -> Result<()> {
    let mut at = 1;
    let mut original = None;
    if tokens.get(1).is_some_and(|t| *t == "-C" || *t == "-c") {
        original = Some(expand_oid(tokens.get(2).copied(), line, o)?);
        at = 3;
    }
    let mut heads: Vec<String> = Vec::new();
    for t in tokens.iter().skip(at) {
        if t.starts_with('#') {
            break;
        }
        if !is_label(t) {
            return Err(line_error(
                line,
                "rewrite.plan.todoLabel",
                "Line {line} of the todo: the label is invalid.",
            ));
        }
        heads.push((*t).to_owned());
    }
    if heads.is_empty() {
        return Err(line_error(
            line,
            "rewrite.plan.todoMerge",
            "Line {line} of the todo: merge needs a head.",
        ));
    }
    let has_original = original.is_some();
    state.entries.push(PlanEntry::Merge {
        heads,
        original,
        message: None,
    });
    state.message_target = has_original.then(|| state.entries.len() - 1);
    Ok(())
}

fn check_message(message: &str, item: usize) -> Result<()> {
    if message.contains('\0') {
        return Err(plan_error(
            "rewrite.plan.messageNul",
            "The message of item {item} contains NUL.",
            "item",
            item,
        ));
    }
    if js_trim(message).is_empty() {
        return Err(plan_error(
            "rewrite.plan.messageEmpty",
            "The message of item {item} is empty.",
            "item",
            item,
        ));
    }
    Ok(())
}

fn is_folding(e: &PlanEntry) -> bool {
    matches!(e, PlanEntry::Squash(_) | PlanEntry::Fixup(_))
}

/// Checks one item; returns whether a later squash/fixup has something to fold into.
fn check_entry(
    e: &PlanEntry,
    i: usize,
    next: Option<&PlanEntry>,
    has_base: bool,
    messages: &mut HashSet<String>,
) -> Result<bool> {
    let item_error =
        |key: &'static str, fallback: &'static str| plan_error(key, fallback, "item", i);
    if let Some((action, c)) = e.as_commit() {
        if !is_full_oid(&c.oid) || Oid::parse(&c.oid).is_err() {
            return Err(item_error(
                "rewrite.plan.oid",
                "Item {item} needs a full commit id.",
            ));
        }
        let folding = is_folding(e);
        if folding && !has_base {
            return Err(item_error(
                "rewrite.plan.squashFirst",
                "Item {item} has no earlier commit to fold into.",
            ));
        }
        let group_end = folding && !next.is_some_and(is_folding);
        if action == RebaseCommitAction::Reword && c.message.is_none() {
            return Err(item_error(
                "rewrite.plan.rewordMessage",
                "Item {item} (reword) needs a message.",
            ));
        }
        if c.fixup_message.is_some() && action != RebaseCommitAction::Fixup {
            return Err(item_error(
                "rewrite.plan.fixupOnly",
                "Item {item}: only fixup keeps a message.",
            ));
        }
        if let Some(message) = &c.message {
            if !(action == RebaseCommitAction::Reword || group_end) {
                return Err(item_error(
                    "rewrite.plan.messageNotAllowed",
                    "Item {item} cannot carry a message.",
                ));
            }
            if action == RebaseCommitAction::Fixup && c.fixup_message == Some(FixupMessage::Use) {
                return Err(item_error(
                    "rewrite.plan.fixupMessage",
                    "Item {item} cannot both keep and set a message.",
                ));
            }
            check_message(message, i)?;
            if !messages.insert(c.oid.clone()) {
                return Err(item_error(
                    "rewrite.plan.duplicateMessage",
                    "Item {item} repeats a commit.",
                ));
            }
        }
        return Ok(has_base || action != RebaseCommitAction::Drop);
    }
    match e {
        PlanEntry::Exec { command } => {
            if js_trim(command).is_empty() || command.chars().any(is_control_not_tab) {
                return Err(item_error(
                    "rewrite.plan.exec",
                    "Item {item} needs a one-line command.",
                ));
            }
            Ok(has_base)
        }
        PlanEntry::Label { label } => {
            if is_label(label) {
                Ok(has_base)
            } else {
                Err(item_error(
                    "rewrite.plan.label",
                    "Item {item} has an invalid label.",
                ))
            }
        }
        PlanEntry::Reset { label } => {
            if is_label(label) {
                Ok(true)
            } else {
                Err(item_error(
                    "rewrite.plan.label",
                    "Item {item} has an invalid label.",
                ))
            }
        }
        PlanEntry::Merge {
            heads,
            original,
            message,
        } => {
            if heads.is_empty() || !heads.iter().all(|h| is_label(h)) {
                return Err(item_error(
                    "rewrite.plan.mergeHeads",
                    "Item {item} needs valid heads.",
                ));
            }
            if original.as_deref().is_some_and(|o| !is_full_oid(o)) {
                return Err(item_error(
                    "rewrite.plan.oid",
                    "Item {item} needs a full commit id.",
                ));
            }
            if let Some(message) = message {
                let Some(original) = original else {
                    return Err(item_error(
                        "rewrite.plan.mergeMessage",
                        "Item {item} needs the original merge for a message.",
                    ));
                };
                check_message(message, i)?;
                if !messages.insert(original.clone()) {
                    return Err(item_error(
                        "rewrite.plan.duplicateMessage",
                        "Item {item} repeats a commit.",
                    ));
                }
            }
            Ok(true)
        }
        PlanEntry::UpdateRef { ref_name } => {
            if ref_name.starts_with("refs/") && RefName::parse(ref_name).is_ok() {
                Ok(has_base)
            } else {
                Err(item_error(
                    "rewrite.plan.updateRef",
                    "Item {item} needs a full ref name.",
                ))
            }
        }
        PlanEntry::Break
        | PlanEntry::Pick(_)
        | PlanEntry::Reword(_)
        | PlanEntry::Edit(_)
        | PlanEntry::Squash(_)
        | PlanEntry::Fixup(_)
        | PlanEntry::Drop(_) => Ok(has_base),
    }
}
