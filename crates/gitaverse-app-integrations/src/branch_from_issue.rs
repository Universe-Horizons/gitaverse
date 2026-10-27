//! `BranchFromIssue` (F-124; port of `integrations/branch-from-issue.ts`): names a branch after
//! an issue through a naming template and creates it, recording the branch → issue link for the
//! tracker icon on the branch label.
//!
//! Template tokens: `{number}`, `{key}`, `{title}`, `{type}`, `{login}`, `{owner}`, `{repo}`,
//! `{provider}`. Every rendered name is a valid `git check-ref-format` branch name; titles in
//! any script are kept (accents are folded), anything git forbids becomes the separator.

use std::fmt;
use std::sync::Arc;

use gitaverse_app_commands::{CommandResult, RunOptions};
use gitaverse_app_local::{
    BranchCreateRequest, BranchCreateResult, CheckoutPolicy, CheckoutRequest, CheckoutResult,
};
use gitaverse_app_session::RepositorySession;
use gitaverse_domain::RefName;
use gitaverse_kernel::{AppError, CallOptions, ErrorCode, Result};
use gitaverse_ports::{HostedIssue, HostedRepoId};
use serde::{Deserialize, Serialize};
use unicode_normalization::UnicodeNormalization;

use crate::facades::BranchCommands;
use crate::support::{
    has_control_char, integration_error, is_js_space, is_letter_or_number, js_len, strip_marks,
};
use crate::trackers::{DefaultTrackerService, IssueLink};

/// The default template: `feature/42-add-dark-mode`.
pub const DEFAULT_BRANCH_TEMPLATE: &str = "{type}/{number}-{title}";

const TOKEN_NAMES: [&str; 8] = [
    "number", "key", "title", "type", "login", "owner", "repo", "provider",
];

/// The word separator of rendered names.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub enum BranchSeparator {
    /// `-` (the default).
    #[default]
    #[serde(rename = "-")]
    Dash,
    /// `_`.
    #[serde(rename = "_")]
    Underscore,
    /// `.`.
    #[serde(rename = ".")]
    Dot,
}

impl BranchSeparator {
    /// The separator character.
    pub fn as_char(self) -> char {
        match self {
            Self::Dash => '-',
            Self::Underscore => '_',
            Self::Dot => '.',
        }
    }
}

/// Options of [`render_branch_name`].
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct BranchNameOptions {
    /// The template (default [`DEFAULT_BRANCH_TEMPLATE`]).
    pub template: Option<String>,
    /// Longest name in UTF-16 code units (default 60, at least 8).
    pub max_length: Option<usize>,
    /// Lower-case the result (default true).
    pub lowercase: Option<bool>,
    /// Word separator (default `-`).
    pub separator: Option<BranchSeparator>,
}

/// Context values of the template.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct BranchNameContext {
    /// `{login}`.
    pub login: Option<String>,
    /// `{owner}` and `{repo}`.
    pub repo: Option<HostedRepoId>,
    /// `{provider}`.
    pub provider_id: Option<String>,
}

/// `^type:\s*<word>$`.
fn typed(label: &str, word: &str) -> bool {
    label
        .strip_prefix("type:")
        .is_some_and(|rest| rest.trim_start_matches(is_js_space) == word)
}

/// A label test of [`issue_branch_type`].
type LabelRule = fn(&str) -> bool;

/// The branch type from an issue's labels: `fix`, `feature`, `docs`, `chore`, else `issue`.
pub fn issue_branch_type(labels: &[String]) -> &'static str {
    let labels: Vec<String> = labels
        .iter()
        .map(|l| l.trim_matches(is_js_space).to_ascii_lowercase())
        .collect();
    let rules: [(&str, LabelRule); 4] = [
        ("fix", |l| {
            matches!(l, "bug" | "defect" | "regression" | "fix" | "kind/bug") || typed(l, "bug")
        }),
        ("feature", |l| {
            matches!(
                l,
                "enhancement" | "feature" | "feature request" | "kind/feature"
            ) || typed(l, "feature")
        }),
        ("docs", |l| {
            matches!(l, "doc" | "docs" | "documentation") || typed(l, "doc") || typed(l, "docs")
        }),
        ("chore", |l| {
            matches!(
                l,
                "chore" | "maintenance" | "tech-debt" | "tech debt" | "refactor" | "refactoring"
            )
        }),
    ];
    rules
        .iter()
        .find(|(_, rule)| labels.iter().any(|l| rule(l)))
        .map_or("issue", |(t, _)| t)
}

/// Characters git refuses in ref names, plus shell-unfriendly ones; controls are separate.
fn is_forbidden(c: char) -> bool {
    is_js_space(c) || "~^:?*[\\]@{}\"'`<>|!#$%&()+,;=".contains(c)
}

/// Collapses runs of `sep` and strips them at both ends.
fn trim_separators(s: &str, sep: char) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        if c == sep && out.ends_with(sep) {
            continue;
        }
        out.push(c);
    }
    out.trim_matches(sep).to_owned()
}

/// Folds accents and replaces everything that is not a letter or digit by `sep`.
fn slug(text: &str, sep: char, lowercase: bool) -> String {
    let folded: String = strip_marks(text).nfc().collect();
    let mut s = String::with_capacity(folded.len());
    let mut gap = false;
    for c in folded.chars() {
        if is_letter_or_number(c) {
            if gap {
                s.push(sep);
            }
            gap = false;
            s.push(c);
        } else if !gap {
            gap = true;
        }
    }
    if gap {
        s.push(sep);
    }
    let trimmed = trim_separators(&s, sep);
    if lowercase {
        trimmed.to_lowercase()
    } else {
        trimmed
    }
}

/// Makes one path component valid for git.
fn clean_component(c: &str, sep: char) -> String {
    let mut s = String::with_capacity(c.len());
    for ch in c.chars() {
        let ch = if has_control_char(ch.encode_utf8(&mut [0; 4])) || is_forbidden(ch) {
            sep
        } else {
            ch
        };
        if ch == '.' && s.ends_with('.') {
            continue;
        }
        s.push(ch);
    }
    let mut s = trim_separators(&s, sep)
        .trim_start_matches(['.', '-', '_'])
        .to_owned();
    loop {
        if s.to_lowercase().ends_with(".lock") {
            let keep = s.chars().count().saturating_sub(5);
            s = s.chars().take(keep).collect();
        } else if s.ends_with('.') {
            s.pop();
        } else {
            break;
        }
        s = trim_separators(&s, sep);
    }
    s
}

/// Truncates to `max` UTF-16 code units at a separator or `/` boundary, never splitting a
/// surrogate pair.
fn truncate(name: &str, max: usize, sep: char) -> String {
    if js_len(name) <= max {
        return name.to_owned();
    }
    let mut cut = String::new();
    let mut units = 0;
    let mut boundary = None;
    for c in name.chars() {
        if units + c.len_utf16() > max {
            break;
        }
        if c == sep || c == '/' {
            boundary = Some((units, cut.len()));
        }
        units += c.len_utf16();
        cut.push(c);
    }
    if let Some((at_units, at_bytes)) = boundary
        && at_units >= max / 2
    {
        cut.truncate(at_bytes);
    }
    cut
}

fn bad_template(template: &str, problem: &str) -> AppError {
    integration_error(
        ErrorCode::InvalidArgument,
        "integration.branchTemplate.invalid",
        "The branch name template is invalid ({problem}).",
    )
    .with_detail("template", template)
    .with_detail("problem", problem)
}

fn clean_path(name: &str, sep: char) -> String {
    name.split('/')
        .map(|c| clean_component(c, sep))
        .filter(|c| !c.is_empty())
        .collect::<Vec<_>>()
        .join("/")
}

/// Renders a branch name for `issue` (F-124): the short branch name (no `refs/heads/`).
///
/// # Errors
///
/// `InvalidArgument` for an unknown `{token}`, an unbalanced brace or an empty or overlong
/// template. A template that renders nothing usable gives `issue-<number>`.
pub fn render_branch_name(
    issue: &HostedIssue,
    ctx: &BranchNameContext,
    opts: &BranchNameOptions,
) -> Result<String> {
    let template = opts.template.as_deref().unwrap_or(DEFAULT_BRANCH_TEMPLATE);
    let sep = opts.separator.unwrap_or_default().as_char();
    let lower = opts.lowercase.unwrap_or(true);
    let max = opts.max_length.unwrap_or(60).max(8);
    let template_len = js_len(template);
    if template_len == 0 || template_len > 512 {
        return Err(bad_template(template, "length"));
    }
    let value = |token: &str| -> String {
        match token {
            "number" => issue.number.to_string(),
            "key" => slug(
                issue.key.strip_prefix('#').unwrap_or(&issue.key),
                sep,
                false,
            ),
            "title" => slug(&issue.title, sep, lower),
            "type" => issue_branch_type(&issue.labels).to_owned(),
            "login" => slug(ctx.login.as_deref().unwrap_or_default(), sep, lower),
            "owner" => slug(
                ctx.repo.as_ref().map_or("", |r| r.owner.as_str()),
                sep,
                lower,
            ),
            "repo" => slug(
                ctx.repo.as_ref().map_or("", |r| r.name.as_str()),
                sep,
                lower,
            ),
            _ => slug(ctx.provider_id.as_deref().unwrap_or_default(), sep, lower),
        }
    };
    let mut out = String::new();
    let mut rest = template;
    while let Some(c) = rest.chars().next() {
        match c {
            '}' => return Err(bad_template(template, "brace")),
            '{' => {
                let Some(close) = rest.find('}') else {
                    return Err(bad_template(template, "brace"));
                };
                let token = &rest[1..close];
                if !TOKEN_NAMES.contains(&token) {
                    return Err(bad_template(template, token));
                }
                out.push_str(&value(token));
                rest = &rest[close + 1..];
            }
            _ => {
                out.push(c);
                rest = &rest[c.len_utf8()..];
            }
        }
    }
    if lower {
        out = out.to_lowercase();
    }
    let name = clean_path(&truncate(&clean_path(&out, sep), max, sep), sep);
    if name.is_empty() || name == "HEAD" || RefName::parse(&format!("refs/heads/{name}")).is_err() {
        return Ok(format!("issue{sep}{}", issue.number));
    }
    Ok(name)
}

/// Input of [`BranchFromIssue::create`] (TS `BranchFromIssueRequest extends
/// BranchNameOptions`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BranchFromIssueRequest {
    /// The issue.
    pub issue: HostedIssue,
    /// Where the issue lives (for the link and the `{owner}`/`{repo}` tokens).
    pub repo: HostedRepoId,
    /// The provider's factory id.
    pub provider_id: String,
    /// `{login}`.
    pub login: Option<String>,
    /// Exact name instead of the template.
    pub name: Option<String>,
    /// Default HEAD.
    pub start_point: Option<String>,
    /// Switch to the new branch (with this policy for local changes).
    pub checkout: Option<CheckoutPolicy>,
    /// Template, length, case and separator.
    pub naming: BranchNameOptions,
}

impl BranchFromIssueRequest {
    /// A request for `issue` of `repo` on `provider_id`, every option unset.
    pub fn new(issue: HostedIssue, repo: HostedRepoId, provider_id: impl Into<String>) -> Self {
        Self {
            issue,
            repo,
            provider_id: provider_id.into(),
            login: None,
            name: None,
            start_point: None,
            checkout: None,
            naming: BranchNameOptions::default(),
        }
    }
}

/// The command that created the branch.
#[derive(Debug, Clone, PartialEq)]
pub enum BranchFromIssueCreated {
    /// `branch.create` (no checkout).
    Created(CommandResult<BranchCreateResult>),
    /// `branch.checkout` with `createBranch` (with a checkout policy).
    CheckedOut(CommandResult<CheckoutResult>),
}

impl BranchFromIssueCreated {
    /// The journal entry of the command.
    pub fn journal_entry_id(&self) -> Option<&str> {
        match self {
            Self::Created(r) => r.journal_entry_id.as_deref(),
            Self::CheckedOut(r) => r.journal_entry_id.as_deref(),
        }
    }
}

/// Outcome of [`BranchFromIssue::create`].
#[derive(Debug, Clone, PartialEq)]
pub struct BranchFromIssueResult {
    /// The branch (short name).
    pub branch: String,
    /// The command that created it.
    pub created: BranchFromIssueCreated,
    /// False when the link could not be recorded (the branch exists anyway).
    pub linked: bool,
}

/// Dependencies of [`BranchFromIssue`].
#[derive(Clone)]
pub struct BranchFromIssueDeps {
    /// Creates and checks out branches (journaled).
    pub branches: Arc<dyn BranchCommands>,
    /// Records the branch → issue link.
    pub trackers: Arc<DefaultTrackerService>,
}

impl fmt::Debug for BranchFromIssueDeps {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("BranchFromIssueDeps")
            .finish_non_exhaustive()
    }
}

/// Creates branches from issues (F-124).
#[derive(Debug, Clone)]
pub struct BranchFromIssue {
    deps: BranchFromIssueDeps,
}

impl BranchFromIssue {
    /// The service over `deps`.
    pub fn new(deps: BranchFromIssueDeps) -> Self {
        Self { deps }
    }

    /// The name the template gives (see [`render_branch_name`]).
    ///
    /// # Errors
    ///
    /// See [`render_branch_name`].
    pub fn name(&self, req: &BranchFromIssueRequest) -> Result<String> {
        render_branch_name(
            &req.issue,
            &BranchNameContext {
                login: req.login.clone(),
                repo: Some(req.repo.clone()),
                provider_id: Some(req.provider_id.clone()),
            },
            &req.naming,
        )
    }

    /// Creates the branch (undoable through the journal), optionally switches to it, and links
    /// it to the issue.
    ///
    /// # Errors
    ///
    /// `InvalidArgument` (template or name), and the branch command's errors
    /// (`PreconditionFailed` when it exists, `UnstagedChanges` for `Refuse`, ...).
    pub async fn create(
        &self,
        session: &Arc<RepositorySession>,
        req: &BranchFromIssueRequest,
        o: &RunOptions,
    ) -> Result<BranchFromIssueResult> {
        let name = match &req.name {
            None => self.name(req)?,
            Some(name) => {
                if name.starts_with('-') || RefName::parse(&format!("refs/heads/{name}")).is_err() {
                    return Err(integration_error(
                        ErrorCode::InvalidArgument,
                        "integration.branch.invalidName",
                        "Invalid branch name.",
                    )
                    .with_detail("name", name.as_str()));
                }
                name.clone()
            }
        };
        let created = match req.checkout {
            None => BranchFromIssueCreated::Created(
                self.deps
                    .branches
                    .create(
                        session,
                        &name,
                        &BranchCreateRequest {
                            start_point: req.start_point.clone(),
                            ..BranchCreateRequest::default()
                        },
                        o,
                    )
                    .await?,
            ),
            Some(policy) => BranchFromIssueCreated::CheckedOut(
                self.deps
                    .branches
                    .checkout(
                        session,
                        req.start_point.as_deref().unwrap_or("HEAD"),
                        &CheckoutRequest {
                            policy,
                            create_branch: Some(name.clone()),
                            detach: false,
                        },
                        o,
                    )
                    .await?,
            ),
        };
        let link = IssueLink {
            provider_id: req.provider_id.clone(),
            host: req.repo.host.clone(),
            owner: req.repo.owner.clone(),
            name: req.repo.name.clone(),
            number: req.issue.number,
            key: req.issue.key.clone(),
            title: req.issue.title.clone(),
            web_url: req.issue.web_url.clone(),
        };
        let linked = self
            .deps
            .trackers
            .link(
                session.id.as_str(),
                &name,
                &link,
                &CallOptions::with_cancel(o.call.cancel.clone()),
            )
            .await
            .is_ok();
        Ok(BranchFromIssueResult {
            branch: name,
            created,
            linked,
        })
    }
}
