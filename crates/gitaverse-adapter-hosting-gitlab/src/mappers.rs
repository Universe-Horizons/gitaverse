//! Pure mappers from GitLab JSON payloads to the `Hosted*` records. Port of `mappers.ts`.

use gitaverse_hosting_common::js::{date_parse, is_js_whitespace};
use gitaverse_hosting_common::json::{JsonExt, JsonObject};
use gitaverse_kernel::{ErrorCode, Message, Result};
use gitaverse_ports::{
    HostedCiCheck, HostedCiState, HostedCiStatus, HostedIssue, HostedIssueState, HostedPrSide,
    HostedPrState, HostedPrTemplate, HostedPullRequest, HostedRepo, HostedRepoId,
    HostedReviewState, HostedUser,
};
use serde_json::{Number, Value};

use crate::errors::gitlab_error;
use crate::urls::split_full_path;

/// A payload problem; [`mapped`] turns it into `ParseError` (TS `PayloadError`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct PayloadError(pub(crate) String);

/// What the readers return.
pub(crate) type Payload<T> = std::result::Result<T, PayloadError>;

fn problem(text: impl Into<String>) -> PayloadError {
    PayloadError(text.into())
}

/// Runs a mapper, turning payload problems into `Err(ParseError)` (key
/// `hosting.gitlab.badPayload`, detail `what`).
pub(crate) fn mapped<T>(what: &str, f: impl FnOnce() -> Payload<T>) -> Result<T> {
    f().map_err(|PayloadError(text)| {
        gitlab_error(
            ErrorCode::ParseError,
            Message::new(
                "hosting.gitlab.badPayload",
                "Unexpected GitLab {what}: {problem}.",
            )
            .with_param("what", what)
            .with_param("problem", text),
        )
        .with_detail("what", what)
    })
}

fn req_object<'a>(x: &'a Value, what: &str) -> Payload<&'a JsonObject> {
    x.as_object()
        .ok_or_else(|| problem(format!("{what} is not an object")))
}

fn opt_str<'a>(o: &'a JsonObject, k: &str) -> Option<&'a str> {
    o.str(k)
}

fn req_str<'a>(o: &'a JsonObject, k: &str) -> Payload<&'a str> {
    o.str(k)
        .ok_or_else(|| problem(format!("missing string field {k}")))
}

/// Largest integer JavaScript represents exactly (`Number.MAX_SAFE_INTEGER`).
pub(crate) const MAX_SAFE_INTEGER: i64 = 9_007_199_254_740_991;

/// A JSON number that is a safe integer (TS `Number.isSafeInteger`; `7.0` counts).
pub(crate) fn safe_integer(v: &Value) -> Option<i64> {
    let n = v.as_number()?;
    let i = if let Some(i) = n.as_i64() {
        i
    } else {
        let f = n.as_f64()?;
        if f.fract() != 0.0 || f.abs() > 9_007_199_254_740_991.0 {
            return None;
        }
        #[expect(
            clippy::cast_possible_truncation,
            reason = "an integral value within the safe range converts exactly"
        )]
        let i = f as i64;
        i
    };
    (i.abs() <= MAX_SAFE_INTEGER).then_some(i)
}

/// A positive (non-negative) number field read as a record number. Rust records hold `u64`,
/// so a negative `iid` (never sent by GitLab) is refused as a payload problem.
fn req_number(o: &JsonObject, k: &str) -> Payload<u64> {
    o.get(k)
        .and_then(safe_integer)
        .and_then(|i| u64::try_from(i).ok())
        .ok_or_else(|| problem(format!("missing integer field {k}")))
}

/// `String(n)` of a JavaScript number, for ids that end up in paths and records.
pub(crate) fn js_number_text(n: &Number) -> String {
    if let Some(i) = n.as_i64() {
        return i.to_string();
    }
    if let Some(u) = n.as_u64() {
        return u.to_string();
    }
    match n.as_f64() {
        Some(f) if f.fract() == 0.0 && f.abs() < 1e21 => format!("{f:.0}"),
        Some(f) => f.to_string(),
        None => n.to_string(),
    }
}

/// Unix seconds of an ISO-8601 timestamp; `fallback` when absent or malformed.
pub(crate) fn seconds(value: Option<&Value>, fallback: Option<i64>) -> Option<i64> {
    let Some(Value::String(text)) = value else {
        return fallback;
    };
    date_parse(text).map_or(fallback, |ms| Some(ms.div_euclid(1000)))
}

/// A user payload.
pub(crate) fn map_user(x: &Value) -> Payload<HostedUser> {
    map_user_object(req_object(x, "user")?)
}

fn map_user_object(o: &JsonObject) -> Payload<HostedUser> {
    let non_empty = |k: &str| opt_str(o, k).filter(|s| !s.is_empty()).map(str::to_owned);
    Ok(HostedUser {
        login: req_str(o, "username")?.to_owned(),
        name: non_empty("name"),
        avatar_url: non_empty("avatar_url"),
    })
}

/// A possibly absent user (deleted accounts): a placeholder instead of failing the listing.
fn map_author(x: Option<&Value>) -> Payload<HostedUser> {
    match x.and_then(Value::as_object) {
        None => Ok(HostedUser {
            login: "ghost".to_owned(),
            ..HostedUser::default()
        }),
        Some(o) => map_user_object(o),
    }
}

fn users(o: &JsonObject, k: &str) -> Payload<Vec<HostedUser>> {
    o.objects(k).into_iter().map(map_user_object).collect()
}

/// Label names (plain strings, or detailed label objects).
fn labels(o: &JsonObject) -> Vec<String> {
    o.array("labels")
        .iter()
        .filter_map(|l| match l {
            Value::String(s) => Some(s.clone()),
            other => other.str("name").map(str::to_owned),
        })
        .collect()
}

/// A project payload; `host` is the connection's host.
pub(crate) fn map_repo(x: &Value, host: &str) -> Payload<HostedRepo> {
    let o = req_object(x, "project")?;
    let full = req_str(o, "path_with_namespace")?;
    let id = split_full_path(host, full)
        .ok_or_else(|| problem(format!("project path {full} has no namespace")))?;
    let forked = o.get("forked_from_project");
    let parent = forked
        .and_then(|f| f.str("path_with_namespace"))
        .and_then(|p| split_full_path(host, p));
    let non_empty = |k: &str| opt_str(o, k).filter(|s| !s.is_empty()).map(str::to_owned);
    Ok(HostedRepo {
        id,
        description: opt_str(o, "description").unwrap_or_default().to_owned(),
        private: opt_str(o, "visibility") != Some("public"),
        fork: forked.is_some_and(|f| !f.is_null()),
        parent,
        default_branch: non_empty("default_branch"),
        web_url: req_str(o, "web_url")?.to_owned(),
        https_clone_url: req_str(o, "http_url_to_repo")?.to_owned(),
        ssh_clone_url: non_empty("ssh_url_to_repo"),
        updated_at: seconds(o.get("last_activity_at"), None)
            .or_else(|| seconds(o.get("updated_at"), None))
            .or_else(|| seconds(o.get("created_at"), Some(0)))
            .unwrap_or(0),
    })
}

/// Maps a list payload with `item`; the first bad element fails the whole page.
pub(crate) fn map_list<T>(
    x: &Value,
    what: &'static str,
    item: impl Fn(&Value) -> Payload<T>,
) -> Result<Vec<T>> {
    let Some(list) = x.as_array() else {
        return Err(gitlab_error(
            ErrorCode::ParseError,
            Message::new(
                "hosting.gitlab.badPayload",
                "Unexpected GitLab {what}: not a list.",
            )
            .with_param("what", what),
        )
        .with_detail("what", what));
    };
    mapped(what, || list.iter().map(item).collect())
}

// ---------------------------------------------------------------------------------------------
// Merge requests
// ---------------------------------------------------------------------------------------------

/// The head side's repository, resolved by the caller.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub(crate) struct ResolvedSource {
    pub(crate) repo: Option<HostedRepoId>,
    pub(crate) clone_url: Option<String>,
}

/// What [`map_merge_request`] needs besides the payload.
#[derive(Debug, Clone)]
pub(crate) struct MrContext<'a> {
    /// The base (target) repository.
    pub(crate) base: &'a HostedRepoId,
    /// Its clone URL (`<web>/<path>.git`).
    pub(crate) base_clone_url: &'a str,
    /// Source repository of a fork merge request (`source_project_id` differs from the
    /// target's).
    pub(crate) source: Option<&'a ResolvedSource>,
    /// Approvals, when fetched (`approved_by`, `approvals_left`).
    pub(crate) approvals: Option<&'a JsonObject>,
}

/// The `source_project_id` of a fork merge request: a map key and its path text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct SourceId {
    /// The id's numeric value (bits of the `f64`, `-0` folded into `0`), as a map key.
    pub(crate) key: u64,
    /// `String(id)`.
    pub(crate) text: String,
}

/// The `source_project_id` of a merge request payload when it differs from the target's.
pub(crate) fn fork_source_id(x: &Value) -> Option<SourceId> {
    let source = x.get("source_project_id")?.as_number()?;
    let value = source.as_f64()?;
    if x.num("target_project_id") == Some(value) {
        return None;
    }
    let value = if value == 0.0 { 0.0 } else { value };
    Some(SourceId {
        key: value.to_bits(),
        text: js_number_text(source),
    })
}

/// `Draft:` / `[Draft]` / `(Draft)` / `WIP:` prefixes GitLab keeps in the title of drafts
/// (TS `/^\s*(?:\[draft\]|\(draft\)|draft:|\[wip\]|wip:)\s*/i`): the title without the prefix
/// and the whitespace around it, or `None` without a prefix.
pub(crate) fn strip_draft_prefix(title: &str) -> Option<&str> {
    let rest = title.trim_start_matches(is_js_whitespace);
    for prefix in ["[draft]", "(draft)", "draft:", "[wip]", "wip:"] {
        if let Some(head) = rest.get(..prefix.len())
            && head.eq_ignore_ascii_case(prefix)
        {
            let after = rest.get(prefix.len()..).unwrap_or_default();
            return Some(after.trim_start_matches(is_js_whitespace));
        }
    }
    None
}

/// The review state from the payload's merge status and the approvals.
pub(crate) fn review_state_of(o: &JsonObject, approvals: Option<&JsonObject>) -> HostedReviewState {
    let detailed = opt_str(o, "detailed_merge_status");
    if detailed == Some("requested_changes") {
        return HostedReviewState::ChangesRequested;
    }
    let by = approvals.map_or(0, |a| a.array("approved_by").len());
    let left = approvals.and_then(|a| a.num("approvals_left"));
    if by > 0 && left.is_none_or(|l| l <= 0.0) {
        return HostedReviewState::Approved;
    }
    if detailed == Some("not_approved") || (by > 0 && left.is_some_and(|l| l > 0.0)) {
        return HostedReviewState::ReviewRequired;
    }
    HostedReviewState::None
}

/// `Some(true)`: can merge now; `Some(false)`: blocked; `None`: unknown or still being
/// computed.
pub(crate) fn mergeable_of(o: &JsonObject) -> Option<bool> {
    if let Some(detailed) = opt_str(o, "detailed_merge_status") {
        if detailed == "mergeable" {
            return Some(true);
        }
        if matches!(
            detailed,
            "checking" | "unchecked" | "preparing" | "approvals_syncing"
        ) {
            return None;
        }
        return Some(false);
    }
    if o.bool("has_conflicts") == Some(true) {
        return Some(false);
    }
    match opt_str(o, "merge_status") {
        Some("can_be_merged") => Some(true),
        Some("cannot_be_merged") => Some(false),
        _ => None,
    }
}

/// A merge request payload.
pub(crate) fn map_merge_request(x: &Value, c: &MrContext<'_>) -> Payload<HostedPullRequest> {
    let o = req_object(x, "merge request")?;
    let number = req_number(o, "iid")?;
    let state = match req_str(o, "state")? {
        "closed" => HostedPrState::Closed,
        "merged" => HostedPrState::Merged,
        // `opened`, `locked` and anything unknown.
        _ => HostedPrState::Open,
    };
    let draft = o.bool("draft") == Some(true) || o.bool("work_in_progress") == Some(true);
    let raw_title = req_str(o, "title")?;
    let empty = JsonObject::new();
    let diff_refs = o.obj("diff_refs").unwrap_or(&empty);
    let same_project = fork_source_id(x).is_none();
    let fallback = ResolvedSource::default();
    let (head_repo, head_clone) = if same_project {
        (Some(c.base.clone()), Some(c.base_clone_url.to_owned()))
    } else {
        let s = c.source.unwrap_or(&fallback);
        (s.repo.clone(), s.clone_url.clone())
    };
    let head = HostedPrSide {
        ref_name: req_str(o, "source_branch")?.to_owned(),
        sha: opt_str(o, "sha")
            .or_else(|| diff_refs.str("head_sha"))
            .unwrap_or_default()
            .to_owned(),
        repo: head_repo,
        clone_url: head_clone,
    };
    let base = HostedPrSide {
        ref_name: req_str(o, "target_branch")?.to_owned(),
        sha: diff_refs
            .str("start_sha")
            .or_else(|| diff_refs.str("base_sha"))
            .unwrap_or_default()
            .to_owned(),
        repo: Some(c.base.clone()),
        clone_url: Some(c.base_clone_url.to_owned()),
    };
    let title = if draft {
        strip_draft_prefix(raw_title).unwrap_or(raw_title)
    } else {
        raw_title
    };
    Ok(HostedPullRequest {
        number,
        title: title.to_owned(),
        body: opt_str(o, "description").unwrap_or_default().to_owned(),
        state,
        draft,
        author: map_author(o.get("author"))?,
        web_url: req_str(o, "web_url")?.to_owned(),
        head,
        base,
        checkout_ref: Some(format!("refs/merge-requests/{number}/head")),
        labels: labels(o),
        assignees: users(o, "assignees")?,
        reviewers: users(o, "reviewers")?,
        review_state: review_state_of(o, c.approvals),
        mergeable: if state == HostedPrState::Open {
            mergeable_of(o)
        } else {
            None
        },
        created_at: seconds(o.get("created_at"), Some(0)).unwrap_or(0),
        updated_at: seconds(o.get("updated_at"), Some(0)).unwrap_or(0),
        merged_at: seconds(o.get("merged_at"), None),
    })
}

// ---------------------------------------------------------------------------------------------
// Issues
// ---------------------------------------------------------------------------------------------

/// An issue payload.
pub(crate) fn map_issue(x: &Value) -> Payload<HostedIssue> {
    let o = req_object(x, "issue")?;
    let number = req_number(o, "iid")?;
    Ok(HostedIssue {
        number,
        key: format!("#{number}"),
        title: req_str(o, "title")?.to_owned(),
        body: opt_str(o, "description").unwrap_or_default().to_owned(),
        state: if opt_str(o, "state") == Some("closed") {
            HostedIssueState::Closed
        } else {
            HostedIssueState::Open
        },
        author: map_author(o.get("author"))?,
        web_url: req_str(o, "web_url")?.to_owned(),
        labels: labels(o),
        assignees: users(o, "assignees")?,
        created_at: seconds(o.get("created_at"), Some(0)).unwrap_or(0),
        updated_at: seconds(o.get("updated_at"), Some(0)).unwrap_or(0),
    })
}

// ---------------------------------------------------------------------------------------------
// CI
// ---------------------------------------------------------------------------------------------

/// GitLab job and pipeline statuses to the CI states; `None` for ones that report nothing.
pub(crate) fn ci_state_of(status: &str) -> HostedCiState {
    match status {
        "success" => HostedCiState::Success,
        "failed" => HostedCiState::Failure,
        "canceled" | "canceling" => HostedCiState::Error,
        "created"
        | "pending"
        | "running"
        | "preparing"
        | "waiting_for_resource"
        | "waiting_for_callback"
        | "scheduled" => HostedCiState::Pending,
        // skipped, manual, and anything a newer GitLab invents: no verdict.
        _ => HostedCiState::None,
    }
}

/// One mapped commit status.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct MappedCheck {
    pub(crate) check: HostedCiCheck,
    /// A failure the job allows (`allow_failure`): a warning, not a failure.
    pub(crate) allowed_failure: bool,
}

/// One commit status; a failure the job allows (`allow_failure`) is a warning, not a failure.
pub(crate) fn map_check(x: &Value) -> Payload<MappedCheck> {
    let o = req_object(x, "commit status")?;
    let status = req_str(o, "status")?;
    let allowed = o.bool("allow_failure") == Some(true) && status == "failed";
    let state = if allowed {
        HostedCiState::Error
    } else {
        ci_state_of(status)
    };
    let non_empty = |k: &str| opt_str(o, k).filter(|s| !s.is_empty()).map(str::to_owned);
    Ok(MappedCheck {
        allowed_failure: allowed,
        check: HostedCiCheck {
            name: opt_str(o, "name")
                .or_else(|| opt_str(o, "ref"))
                .unwrap_or("status")
                .to_owned(),
            state,
            url: non_empty("target_url"),
            description: non_empty("description"),
        },
    })
}

/// Combines check states: failure beats error beats pending beats success; `None` when empty.
pub(crate) fn combine_ci(states: &[HostedCiState]) -> HostedCiState {
    [
        HostedCiState::Failure,
        HostedCiState::Error,
        HostedCiState::Pending,
        HostedCiState::Success,
    ]
    .into_iter()
    .find(|s| states.contains(s))
    .unwrap_or(HostedCiState::None)
}

/// The commit's CI from its statuses and (when there are none) its latest pipeline.
pub(crate) fn map_ci_status(
    sha: &str,
    statuses: &[Value],
    pipeline: Option<&JsonObject>,
) -> Payload<HostedCiStatus> {
    let mapped_checks = statuses
        .iter()
        .map(map_check)
        .collect::<Payload<Vec<_>>>()?;
    let counted: Vec<HostedCiState> = mapped_checks
        .iter()
        .filter(|m| !m.allowed_failure)
        .map(|m| m.check.state)
        .collect();
    let mut state = combine_ci(&counted);
    if mapped_checks.is_empty()
        && let Some(p) = pipeline
    {
        state = ci_state_of(opt_str(p, "status").unwrap_or_default());
    }
    let url = pipeline
        .and_then(|p| opt_str(p, "web_url"))
        .filter(|u| !u.is_empty())
        .map(str::to_owned);
    Ok(HostedCiStatus {
        sha: sha.to_owned(),
        state,
        checks: mapped_checks.into_iter().map(|m| m.check).collect(),
        url,
    })
}

// ---------------------------------------------------------------------------------------------
// Templates and diffs
// ---------------------------------------------------------------------------------------------

/// A template: the file name `default` for GitLab's `Default` template.
pub(crate) fn map_template(key: &str, x: &Value) -> Payload<HostedPrTemplate> {
    let o = req_object(x, "template")?;
    let name = if key.to_lowercase() == "default" {
        "default"
    } else {
        key
    };
    Ok(HostedPrTemplate {
        name: name.to_owned(),
        body: req_str(o, "content")?.to_owned(),
    })
}

/// Renders a `/changes` entry as a git-style unified diff (older GitLab has no raw diff).
pub(crate) fn render_change(x: &Value) -> Payload<String> {
    let o = req_object(x, "change")?;
    let old_path = req_str(o, "old_path")?;
    let new_path = req_str(o, "new_path")?;
    let created = o.bool("new_file") == Some(true);
    let deleted = o.bool("deleted_file") == Some(true);
    let renamed = o.bool("renamed_file") == Some(true) && old_path != new_path;
    let a_mode = opt_str(o, "a_mode").unwrap_or("100644");
    let b_mode = opt_str(o, "b_mode").unwrap_or("100644");
    let mut lines = vec![format!("diff --git a/{old_path} b/{new_path}")];
    if created {
        lines.push(format!("new file mode {b_mode}"));
    } else if deleted {
        lines.push(format!("deleted file mode {a_mode}"));
    } else if a_mode != b_mode {
        lines.push(format!("old mode {a_mode}"));
        lines.push(format!("new mode {b_mode}"));
    }
    if renamed {
        lines.push(format!("rename from {old_path}"));
        lines.push(format!("rename to {new_path}"));
    }
    let diff = opt_str(o, "diff").unwrap_or_default();
    if !diff.is_empty() {
        lines.push(if created {
            "--- /dev/null".to_owned()
        } else {
            format!("--- a/{old_path}")
        });
        lines.push(if deleted {
            "+++ /dev/null".to_owned()
        } else {
            format!("+++ b/{new_path}")
        });
        let newline = if diff.ends_with('\n') { "" } else { "\n" };
        return Ok(format!("{}\n{diff}{newline}", lines.join("\n")));
    }
    Ok(format!("{}\n", lines.join("\n")))
}

#[cfg(test)]
#[path = "mappers_tests.rs"]
mod tests;
