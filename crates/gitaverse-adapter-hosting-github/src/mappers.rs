//! Pure mappers from GitHub REST payloads to the hosting port's records (port of
//! `mappers.ts`). Payloads are untrusted JSON: every access is checked, missing essentials give
//! `ParseError`, optional fields default.

use gitaverse_hosting_common::js::date_parse;
use gitaverse_hosting_common::json::{JsonExt, JsonObject};
use gitaverse_kernel::{AppError, Result};
use gitaverse_ports::{
    HostedCiCheck, HostedCiState, HostedCiStatus, HostedIssue, HostedIssueState, HostedPrSide,
    HostedPrState, HostedPullRequest, HostedRepo, HostedRepoId, HostedReviewState, HostedUser,
};
use serde_json::Value;

use crate::config::MAX_SAFE_INTEGER;
use crate::errors::bad_payload;

/// ISO 8601 (anything `Date.parse` reads) to Unix seconds; 0 when absent or invalid.
pub(crate) fn seconds(x: Option<&Value>) -> i64 {
    x.and_then(Value::as_str).map_or(0, seconds_of)
}

fn seconds_of(text: &str) -> i64 {
    date_parse(text).map_or(0, |ms| ms.div_euclid(1000))
}

fn missing(what: &str, field: &str) -> AppError {
    bad_payload(what, &format!("missing or invalid \"{field}\""))
}

/// A JSON value that JavaScript sees as a safe non-negative integer (TS
/// `typeof x === 'number' && Number.isSafeInteger(x)`; negative numbers, which no GitHub id
/// is, are refused because the port's numbers are unsigned).
pub(crate) fn safe_uint(x: Option<&Value>) -> Option<u64> {
    let n = x?.as_number()?;
    if let Some(u) = n.as_u64() {
        return (u <= MAX_SAFE_INTEGER).then_some(u);
    }
    let f = n.as_f64()?;
    let in_range = f.fract() == 0.0 && (0.0..=9_007_199_254_740_991.0).contains(&f);
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "an integral double in 0..=2^53-1 converts exactly"
    )]
    let exact = f as u64;
    in_range.then_some(exact)
}

/// Maps a user payload.
pub(crate) fn map_user(x: Option<&Value>) -> Result<HostedUser> {
    let Some(o) = x.and_then(Value::as_object) else {
        return Err(missing("reading a user", "login"));
    };
    let login = match o.str("login") {
        Some(login) if !login.is_empty() => login,
        _ => return Err(missing("reading a user", "login")),
    };
    Ok(HostedUser {
        login: login.to_owned(),
        name: o.str("name").filter(|n| !n.is_empty()).map(str::to_owned),
        avatar_url: o
            .str("avatar_url")
            .filter(|a| !a.is_empty())
            .map(str::to_owned),
    })
}

/// A user that may be `null` (deleted accounts show as `ghost`).
pub(crate) fn map_user_or_ghost(x: Option<&Value>) -> HostedUser {
    map_user(x).unwrap_or_else(|_| HostedUser {
        login: "ghost".to_owned(),
        ..HostedUser::default()
    })
}

fn map_users(x: Option<&Value>) -> Vec<HostedUser> {
    x.and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .filter_map(|u| map_user(Some(u)).ok())
                .collect()
        })
        .unwrap_or_default()
}

/// The id of a repository payload (`owner.login` and `name`, falling back to `full_name`).
#[cfg(test)]
pub(crate) fn map_repo_id(x: Option<&Value>, host: &str) -> Result<HostedRepoId> {
    let Some(o) = x.and_then(Value::as_object) else {
        return Err(missing("reading a repository", "repository"));
    };
    map_repo_id_object(o, host)
}

fn map_repo_id_object(o: &JsonObject, host: &str) -> Result<HostedRepoId> {
    let mut owner = o.obj("owner").and_then(|w| w.str("login"));
    let mut name = o.str("name");
    if (owner.is_none() || name.is_none())
        && let Some(full) = o.str("full_name")
        && let Some(i) = full.find('/')
        && i > 0
    {
        owner = owner.or_else(|| full.get(..i));
        name = name.or_else(|| full.get(i + 1..));
    }
    let owner = match owner {
        Some(owner) if !owner.is_empty() => owner,
        _ => return Err(missing("reading a repository", "owner.login")),
    };
    let name = match name {
        Some(name) if !name.is_empty() => name,
        _ => return Err(missing("reading a repository", "name")),
    };
    Ok(HostedRepoId {
        host: host.to_owned(),
        owner: owner.to_owned(),
        name: name.to_owned(),
    })
}

/// Maps a repository payload.
pub(crate) fn map_repo(x: Option<&Value>, host: &str) -> Result<HostedRepo> {
    let Some(o) = x.and_then(Value::as_object) else {
        return Err(missing("reading a repository", "repository"));
    };
    let id = map_repo_id_object(o, host)?;
    let Some(web) = o.str("html_url") else {
        return Err(missing("reading a repository", "html_url"));
    };
    let Some(https) = o.str("clone_url") else {
        return Err(missing("reading a repository", "clone_url"));
    };
    let parent = o
        .obj("parent")
        .and_then(|p| map_repo_id_object(p, host).ok());
    let updated_at = match seconds(o.get("pushed_at")) {
        0 => seconds(o.get("updated_at")),
        pushed => pushed,
    };
    Ok(HostedRepo {
        id,
        description: o.str("description").unwrap_or_default().to_owned(),
        private: o.bool("private").unwrap_or(false),
        fork: o.bool("fork").unwrap_or(false),
        parent,
        default_branch: o
            .str("default_branch")
            .filter(|b| !b.is_empty())
            .map(str::to_owned),
        web_url: web.to_owned(),
        https_clone_url: https.to_owned(),
        ssh_clone_url: o
            .str("ssh_url")
            .filter(|s| !s.is_empty())
            .map(str::to_owned),
        updated_at,
    })
}

fn map_side(x: Option<&Value>, host: &str) -> Result<HostedPrSide> {
    let o = x.and_then(Value::as_object);
    let Some((o, reference)) = o.and_then(|o| o.str("ref").map(|r| (o, r))) else {
        return Err(missing("reading a pull request", "ref"));
    };
    let Some(sha) = o.str("sha") else {
        return Err(missing("reading a pull request", "sha"));
    };
    let repo = o.obj("repo");
    Ok(HostedPrSide {
        ref_name: reference.to_owned(),
        sha: sha.to_owned(),
        repo: repo.and_then(|r| map_repo_id_object(r, host).ok()),
        clone_url: repo
            .and_then(|r| r.str("clone_url"))
            .filter(|c| !c.is_empty())
            .map(str::to_owned),
    })
}

/// The state of a pull request payload: `merged_at` or `merged` wins, then `closed`, then open.
pub(crate) fn pr_state(o: &JsonObject) -> HostedPrState {
    if o.str("merged_at").is_some() || o.bool("merged") == Some(true) {
        HostedPrState::Merged
    } else if o.str("state") == Some("closed") {
        HostedPrState::Closed
    } else {
        HostedPrState::Open
    }
}

/// Maps a pull request payload with the given review state.
pub(crate) fn map_pr(
    x: Option<&Value>,
    host: &str,
    review_state: HostedReviewState,
) -> Result<HostedPullRequest> {
    let o = x.and_then(Value::as_object);
    let Some((o, number)) = o.and_then(|o| safe_uint(o.get("number")).map(|n| (o, n))) else {
        return Err(missing("reading a pull request", "number"));
    };
    let head = map_side(o.get("head"), host)?;
    let base = map_side(o.get("base"), host)?;
    let Some(web) = o.str("html_url") else {
        return Err(missing("reading a pull request", "html_url"));
    };
    let merged_at = o.str("merged_at").map(seconds_of);
    Ok(HostedPullRequest {
        number,
        title: o.str("title").unwrap_or_default().to_owned(),
        body: o.str("body").unwrap_or_default().to_owned(),
        state: pr_state(o),
        draft: o.bool("draft").unwrap_or(false),
        author: map_user_or_ghost(o.get("user")),
        web_url: web.to_owned(),
        head,
        base,
        checkout_ref: Some(format!("refs/pull/{number}/head")),
        labels: label_names(o.get("labels")),
        assignees: map_users(o.get("assignees")),
        reviewers: map_users(o.get("requested_reviewers")),
        review_state,
        mergeable: o.bool("mergeable"),
        created_at: seconds(o.get("created_at")),
        updated_at: seconds(o.get("updated_at")),
        merged_at,
    })
}

fn label_names(x: Option<&Value>) -> Vec<String> {
    x.and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .filter_map(|l| match l {
                    Value::String(name) => Some(name.as_str()),
                    other => other.str("name"),
                })
                .filter(|name| !name.is_empty())
                .map(str::to_owned)
                .collect()
        })
        .unwrap_or_default()
}

/// Maps an issue payload.
pub(crate) fn map_issue(x: Option<&Value>) -> Result<HostedIssue> {
    let o = x.and_then(Value::as_object);
    let Some((o, number)) = o.and_then(|o| safe_uint(o.get("number")).map(|n| (o, n))) else {
        return Err(missing("reading an issue", "number"));
    };
    let Some(web) = o.str("html_url") else {
        return Err(missing("reading an issue", "html_url"));
    };
    Ok(HostedIssue {
        number,
        key: format!("#{number}"),
        title: o.str("title").unwrap_or_default().to_owned(),
        body: o.str("body").unwrap_or_default().to_owned(),
        state: if o.str("state") == Some("closed") {
            HostedIssueState::Closed
        } else {
            HostedIssueState::Open
        },
        author: map_user_or_ghost(o.get("user")),
        web_url: web.to_owned(),
        labels: label_names(o.get("labels")),
        assignees: map_users(o.get("assignees")),
        created_at: seconds(o.get("created_at")),
        updated_at: seconds(o.get("updated_at")),
    })
}

/// Whether an `issues` payload entry is really a pull request (it has a `pull_request` key).
pub(crate) fn is_pull_request_entry(x: &Value) -> bool {
    x.as_object()
        .is_some_and(|o| o.contains_key("pull_request"))
}

/// GraphQL `reviewDecision` to the port's review state.
pub(crate) fn review_state_of(decision: Option<&Value>) -> HostedReviewState {
    match decision.and_then(Value::as_str) {
        Some("APPROVED") => HostedReviewState::Approved,
        Some("CHANGES_REQUESTED") => HostedReviewState::ChangesRequested,
        Some("REVIEW_REQUIRED") => HostedReviewState::ReviewRequired,
        _ => HostedReviewState::None,
    }
}

fn status_state(s: Option<&str>) -> HostedCiState {
    match s {
        Some("success") => HostedCiState::Success,
        Some("failure") => HostedCiState::Failure,
        Some("pending") => HostedCiState::Pending,
        _ => HostedCiState::Error,
    }
}

fn conclusion_state(status: Option<&str>, conclusion: Option<&str>) -> HostedCiState {
    if status != Some("completed") {
        return HostedCiState::Pending;
    }
    match conclusion {
        Some("success" | "neutral" | "skipped") => HostedCiState::Success,
        Some("failure" | "timed_out" | "action_required" | "startup_failure") => {
            HostedCiState::Failure
        }
        // cancelled, stale, unknown
        _ => HostedCiState::Error,
    }
}

/// Worst state wins: failure, error, pending, success; no checks is `None`.
pub(crate) fn combine_ci(states: &[HostedCiState]) -> HostedCiState {
    if states.is_empty() {
        return HostedCiState::None;
    }
    [
        HostedCiState::Failure,
        HostedCiState::Error,
        HostedCiState::Pending,
    ]
    .into_iter()
    .find(|s| states.contains(s))
    .unwrap_or(HostedCiState::Success)
}

/// Check contexts of a combined-status payload.
pub(crate) fn map_statuses(x: &Value) -> Vec<HostedCiCheck> {
    x.array("statuses")
        .iter()
        .filter_map(Value::as_object)
        .filter_map(|o| {
            let name = o.str("context")?;
            Some(HostedCiCheck {
                name: name.to_owned(),
                state: status_state(o.str("state")),
                url: o.str("target_url").map(str::to_owned),
                description: o.str("description").map(str::to_owned),
            })
        })
        .collect()
}

/// Checks of a check-runs payload.
pub(crate) fn map_check_runs(x: &Value) -> Vec<HostedCiCheck> {
    x.array("check_runs")
        .iter()
        .filter_map(Value::as_object)
        .filter_map(|o| {
            let name = o.str("name")?;
            Some(HostedCiCheck {
                name: name.to_owned(),
                state: conclusion_state(o.str("status"), o.str("conclusion")),
                url: o.str("html_url").map(str::to_owned),
                description: o
                    .obj("output")
                    .and_then(|out| out.str("title"))
                    .filter(|t| !t.is_empty())
                    .map(str::to_owned),
            })
        })
        .collect()
}

/// The CI status record.
pub(crate) fn build_ci_status(
    sha: &str,
    checks: Vec<HostedCiCheck>,
    url: Option<String>,
) -> HostedCiStatus {
    let states: Vec<HostedCiState> = checks.iter().map(|c| c.state).collect();
    HostedCiStatus {
        sha: sha.to_owned(),
        state: combine_ci(&states),
        checks,
        url,
    }
}

#[cfg(test)]
mod tests;
