//! Pure mappers from Gitea REST JSON to the hosting port's records (port of `mappers.ts`).
//! Every mapper is total over arbitrary JSON: a payload that lacks required fields is a
//! `ParseError`, optional fields fall back to neutral values (Gitea versions and Forgejo differ
//! in what they send).

use gitaverse_hosting_common::js::{date_parse, is_js_whitespace};
use gitaverse_hosting_common::json::{JsonExt, JsonObject};
use gitaverse_kernel::Result;
use gitaverse_ports::{
    HostedCiCheck, HostedCiState, HostedCiStatus, HostedIssue, HostedIssueState, HostedPrSide,
    HostedPrState, HostedPrTemplate, HostedPullRequest, HostedRepo, HostedRepoId, HostedReview,
    HostedReviewEvent, HostedReviewState, HostedSshKey, HostedUser,
};
use serde_json::Value;

use crate::config::MAX_SAFE_INTEGER;
use crate::errors::bad_payload;

/// Where a payload came from: the connection's host and web root (for fallback URLs).
#[derive(Debug, Clone, Copy)]
pub(crate) struct MapContext<'a> {
    pub(crate) host: &'a str,
    pub(crate) web: &'a str,
    pub(crate) what: &'a str,
}

/// ISO 8601 to Unix seconds; invalid, missing or pre-1970 input (Go's zero time) is 0.
pub(crate) fn to_seconds(iso: Option<&str>) -> i64 {
    match iso.and_then(date_parse) {
        Some(ms) if ms >= 0 => ms.div_euclid(1000),
        _ => 0,
    }
}

/// Like [`to_seconds`], but `None` for missing values and Go's zero time (`0001-01-01`).
pub(crate) fn to_seconds_or_null(iso: Option<&Value>) -> Option<i64> {
    let ms = date_parse(iso?.as_str()?)?;
    (ms > 0).then(|| ms.div_euclid(1000))
}

/// A positive safe JavaScript integer (`Number.isSafeInteger(n) && n > 0`).
#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "the value is checked to be an integer in 1..=2^53-1 first"
)]
fn positive_safe_integer(n: f64) -> Option<u64> {
    #[expect(
        clippy::cast_precision_loss,
        reason = "2^53 - 1 is exactly representable"
    )]
    let max = MAX_SAFE_INTEGER as f64;
    (n.fract() == 0.0 && n >= 1.0 && n <= max).then_some(n as u64)
}

/// JavaScript `String(n)` of a JSON number.
fn number_string(v: &Value) -> String {
    if let Some(u) = v.as_u64() {
        return u.to_string();
    }
    if let Some(i) = v.as_i64() {
        return i.to_string();
    }
    match v.as_f64() {
        Some(f) if f.fract() == 0.0 && f.abs() < 1e21 => format!("{f:.0}"),
        Some(f) => f.to_string(),
        None => String::new(),
    }
}

/// A user record; `None` when `raw` is not a user.
pub(crate) fn map_user(raw: &Value) -> Option<HostedUser> {
    let o = raw.as_obj()?;
    let login = o.str("login").or_else(|| o.str("username"))?;
    if login.is_empty() {
        return None;
    }
    let non_empty = |key: &str| o.str(key).filter(|s| !s.is_empty()).map(str::to_owned);
    Some(HostedUser {
        login: login.to_owned(),
        name: non_empty("full_name"),
        avatar_url: non_empty("avatar_url"),
    })
}

/// The user of `GET /user`.
pub(crate) fn map_current_user(raw: &Value, ctx: MapContext<'_>) -> Result<HostedUser> {
    map_user(raw).ok_or_else(|| bad_payload(ctx.what, "missing login"))
}

fn users(o: &JsonObject, key: &str) -> Vec<HostedUser> {
    o.array(key).iter().filter_map(map_user).collect()
}

fn label_names(o: &JsonObject) -> Vec<String> {
    o.array("labels")
        .iter()
        .filter_map(|l| l.str("name"))
        .map(str::to_owned)
        .collect()
}

/// The repository id of a repository payload.
pub(crate) fn repo_id_of(raw: &JsonObject, ctx: MapContext<'_>) -> Option<HostedRepoId> {
    let name = raw.str("name");
    let mut owner_login = raw
        .obj("owner")
        .and_then(|owner| owner.str("login").or_else(|| owner.str("username")));
    if owner_login.is_none()
        && let Some(full) = raw.str("full_name")
        && let Some(slash) = full.find('/')
        && slash > 0
    {
        owner_login = full.get(..slash);
    }
    let owner = owner_login.filter(|o| !o.is_empty())?;
    let name = name.filter(|n| !n.is_empty())?;
    Some(HostedRepoId {
        host: ctx.host.to_owned(),
        owner: owner.to_owned(),
        name: name.to_owned(),
    })
}

/// A repository record.
pub(crate) fn map_repo(raw: &Value, ctx: MapContext<'_>) -> Result<HostedRepo> {
    let o = raw
        .as_obj()
        .ok_or_else(|| bad_payload(ctx.what, "repository is not an object"))?;
    let id = repo_id_of(o, ctx)
        .ok_or_else(|| bad_payload(ctx.what, "repository without owner or name"))?;
    let parent = o.obj("parent").and_then(|p| repo_id_of(p, ctx));
    let slug = format!("{}/{}", id.owner, id.name);
    let non_empty = |key: &str| o.str(key).filter(|s| !s.is_empty()).map(str::to_owned);
    Ok(HostedRepo {
        description: o.str("description").unwrap_or_default().to_owned(),
        private: o.bool("private") == Some(true),
        fork: o.bool("fork") == Some(true),
        parent,
        default_branch: non_empty("default_branch"),
        web_url: non_empty("html_url").unwrap_or_else(|| format!("{}/{slug}", ctx.web)),
        https_clone_url: non_empty("clone_url")
            .unwrap_or_else(|| format!("{}/{slug}.git", ctx.web)),
        ssh_clone_url: non_empty("ssh_url"),
        updated_at: to_seconds(o.str("updated_at")),
        id,
    })
}

fn starts_with_ci(text: &str, prefix: &str) -> bool {
    text.get(..prefix.len())
        .is_some_and(|p| p.eq_ignore_ascii_case(prefix))
}

/// The length of the work-in-progress prefix `^\s*(?:\[WIP\]|WIP:)\s*` (case-insensitive),
/// `None` without one.
fn wip_prefix_len(title: &str) -> Option<usize> {
    let trimmed = title.trim_start_matches(is_js_whitespace);
    let tag = if starts_with_ci(trimmed, "[wip]") {
        5
    } else if starts_with_ci(trimmed, "wip:") {
        4
    } else {
        return None;
    };
    let after = trimmed
        .get(tag..)
        .unwrap_or_default()
        .trim_start_matches(is_js_whitespace);
    Some(title.len() - after.len())
}

/// Whether a title carries Gitea's default work-in-progress prefix.
pub(crate) fn has_wip_prefix(title: &str) -> bool {
    wip_prefix_len(title).is_some()
}

/// `title` without the work-in-progress prefix.
pub(crate) fn strip_wip(title: &str) -> &str {
    wip_prefix_len(title)
        .and_then(|n| title.get(n..))
        .unwrap_or(title)
}

/// `title` with the work-in-progress prefix (added once).
pub(crate) fn add_wip(title: &str) -> String {
    if has_wip_prefix(title) {
        title.to_owned()
    } else {
        format!("WIP: {title}")
    }
}

fn map_side(raw: Option<&Value>, ctx: MapContext<'_>) -> HostedPrSide {
    let o = raw.and_then(Value::as_object);
    let repo_raw = o.and_then(|o| o.obj("repo"));
    let repo = repo_raw.and_then(|r| repo_id_of(r, ctx));
    let clone_url = match (&repo, repo_raw) {
        (Some(repo), Some(raw)) => {
            Some(raw.str("clone_url").filter(|c| !c.is_empty()).map_or_else(
                || format!("{}/{}/{}.git", ctx.web, repo.owner, repo.name),
                str::to_owned,
            ))
        }
        _ => None,
    };
    HostedPrSide {
        ref_name: o.and_then(|o| o.str("ref")).unwrap_or_default().to_owned(),
        sha: o.and_then(|o| o.str("sha")).unwrap_or_default().to_owned(),
        repo,
        clone_url,
    }
}

/// A pull request record. `review_state` defaults to what the payload shows (requested
/// reviewers make it `ReviewRequired`); `pull_requests().get` refines it from the review list.
pub(crate) fn map_pull(
    raw: &Value,
    ctx: MapContext<'_>,
    review_state: Option<HostedReviewState>,
) -> Result<HostedPullRequest> {
    let o = raw
        .as_obj()
        .ok_or_else(|| bad_payload(ctx.what, "pull request is not an object"))?;
    let number = o
        .num("number")
        .and_then(positive_safe_integer)
        .ok_or_else(|| bad_payload(ctx.what, "pull request without a number"))?;
    let author = o
        .get("user")
        .and_then(map_user)
        .ok_or_else(|| bad_payload(ctx.what, "pull request without an author"))?;
    let raw_title = o.str("title").unwrap_or_default();
    let merged = o.bool("merged") == Some(true);
    let state = if o.str("state") == Some("open") {
        HostedPrState::Open
    } else if merged {
        HostedPrState::Merged
    } else {
        HostedPrState::Closed
    };
    let draft = o.bool("draft") == Some(true) || has_wip_prefix(raw_title);
    let reviewers = users(o, "requested_reviewers");
    let mut assignees = users(o, "assignees");
    if assignees.is_empty()
        && let Some(single) = o.get("assignee").and_then(map_user)
    {
        assignees.push(single);
    }
    let mergeable = if state == HostedPrState::Open {
        o.bool("mergeable")
    } else {
        None
    };
    let head = map_side(o.get("head"), ctx);
    let base = map_side(o.get("base"), ctx);
    let fallback_web = match &base.repo {
        None => ctx.web.to_owned(),
        Some(r) => format!("{}/{}/{}/pulls/{number}", ctx.web, r.owner, r.name),
    };
    let review_state = review_state.unwrap_or(if reviewers.is_empty() {
        HostedReviewState::None
    } else {
        HostedReviewState::ReviewRequired
    });
    Ok(HostedPullRequest {
        number,
        title: strip_wip(raw_title).to_owned(),
        body: o.str("body").unwrap_or_default().to_owned(),
        state,
        draft,
        author,
        web_url: o
            .str("html_url")
            .filter(|w| !w.is_empty())
            .map_or(fallback_web, str::to_owned),
        head,
        base,
        checkout_ref: Some(format!("refs/pull/{number}/head")),
        labels: label_names(o),
        assignees,
        reviewers,
        review_state,
        mergeable,
        created_at: to_seconds(o.str("created_at")),
        updated_at: to_seconds(o.str("updated_at")),
        merged_at: if merged {
            to_seconds_or_null(o.get("merged_at"))
        } else {
            None
        },
    })
}

/// The aggregated review state: the newest decisive review (approved or changes requested,
/// neither dismissed) of every reviewer counts; any change request wins, then approvals, then a
/// pending review request.
pub(crate) fn aggregate_reviews(
    reviews: &[Value],
    requested_reviewers: usize,
) -> HostedReviewState {
    // Lower-case login → (id, state), in first-seen order.
    let mut latest: Vec<(String, f64, &str)> = Vec::new();
    for r in reviews {
        let Some(o) = r.as_obj() else {
            continue;
        };
        let Some(state) = o
            .str("state")
            .filter(|s| *s == "APPROVED" || *s == "REQUEST_CHANGES")
        else {
            continue;
        };
        if o.bool("dismissed") == Some(true) {
            continue;
        }
        let Some(login) = o
            .get("user")
            .and_then(map_user)
            .map(|u| u.login.to_lowercase())
        else {
            continue;
        };
        let id = o.num("id").unwrap_or(0.0);
        match latest.iter_mut().find(|(l, _, _)| *l == login) {
            Some(prev) if id >= prev.1 => {
                prev.1 = id;
                prev.2 = state;
            }
            Some(_) => {}
            None => latest.push((login, id, state)),
        }
    }
    if latest.iter().any(|(_, _, s)| *s == "REQUEST_CHANGES") {
        HostedReviewState::ChangesRequested
    } else if latest.iter().any(|(_, _, s)| *s == "APPROVED") {
        HostedReviewState::Approved
    } else if requested_reviewers > 0 {
        HostedReviewState::ReviewRequired
    } else {
        HostedReviewState::None
    }
}

/// An issue record; `Ok(None)` for a pull request (Gitea lists both under `/issues`).
pub(crate) fn map_issue(raw: &Value, ctx: MapContext<'_>) -> Result<Option<HostedIssue>> {
    let o = raw
        .as_obj()
        .ok_or_else(|| bad_payload(ctx.what, "issue is not an object"))?;
    if o.get("pull_request").is_some_and(|p| !p.is_null()) {
        return Ok(None);
    }
    let number = o
        .num("number")
        .and_then(positive_safe_integer)
        .ok_or_else(|| bad_payload(ctx.what, "issue without a number"))?;
    let author = o
        .get("user")
        .and_then(map_user)
        .ok_or_else(|| bad_payload(ctx.what, "issue without an author"))?;
    let slug = o
        .obj("repository")
        .and_then(|r| r.str("full_name"))
        .unwrap_or_default();
    let web_url = match o.str("html_url").filter(|w| !w.is_empty()) {
        Some(w) => w.to_owned(),
        None => format!("{}/{slug}/issues/{number}", ctx.web).replacen("//issues", "/issues", 1),
    };
    Ok(Some(HostedIssue {
        number,
        key: format!("#{number}"),
        title: o.str("title").unwrap_or_default().to_owned(),
        body: o.str("body").unwrap_or_default().to_owned(),
        state: if o.str("state") == Some("closed") {
            HostedIssueState::Closed
        } else {
            HostedIssueState::Open
        },
        author,
        web_url,
        labels: label_names(o),
        assignees: users(o, "assignees"),
        created_at: to_seconds(o.str("created_at")),
        updated_at: to_seconds(o.str("updated_at")),
    }))
}

/// Maps a commit status state; `warning` is not green, so it counts as `Pending`.
pub(crate) fn map_ci_state(raw: Option<&Value>) -> HostedCiState {
    match raw
        .and_then(Value::as_str)
        .map(str::to_lowercase)
        .as_deref()
    {
        Some("success") => HostedCiState::Success,
        Some("failure") => HostedCiState::Failure,
        Some("error") => HostedCiState::Error,
        Some("pending" | "warning") => HostedCiState::Pending,
        _ => HostedCiState::None,
    }
}

fn is_hex_sha(sha: &str) -> bool {
    (7..=64).contains(&sha.len()) && sha.bytes().all(|b| b.is_ascii_hexdigit())
}

/// The combined status of `GET /repos/{o}/{n}/commits/{ref}/status`.
pub(crate) fn map_ci_status(
    raw: &Value,
    ctx: MapContext<'_>,
    repo_web_url: &str,
) -> Result<HostedCiStatus> {
    let o = raw
        .as_obj()
        .ok_or_else(|| bad_payload(ctx.what, "status is not an object"))?;
    let mut checks = Vec::new();
    for s in o.array("statuses").iter().filter_map(Value::as_object) {
        let name = s.str("context").unwrap_or_default();
        let state_value = s
            .get("status")
            .filter(|v| !v.is_null())
            .or_else(|| s.get("state"));
        checks.push(HostedCiCheck {
            name: if name.is_empty() { "default" } else { name }.to_owned(),
            state: map_ci_state(state_value),
            url: s
                .str("target_url")
                .filter(|u| !u.is_empty())
                .map(str::to_owned),
            description: s
                .str("description")
                .filter(|d| !d.is_empty())
                .map(str::to_owned),
        });
    }
    let sha = o.str("sha").unwrap_or_default().to_owned();
    let combined = map_ci_state(o.get("state"));
    let state = if checks.is_empty() {
        HostedCiState::None
    } else if combined == HostedCiState::None {
        worst_state(&checks)
    } else {
        combined
    };
    let url = is_hex_sha(&sha).then(|| format!("{repo_web_url}/commit/{sha}"));
    Ok(HostedCiStatus {
        sha,
        state,
        checks,
        url,
    })
}

/// The most severe state of `checks` (error, failure, pending, success).
pub(crate) fn worst_state(checks: &[HostedCiCheck]) -> HostedCiState {
    [
        HostedCiState::Error,
        HostedCiState::Failure,
        HostedCiState::Pending,
        HostedCiState::Success,
        HostedCiState::None,
    ]
    .into_iter()
    .find(|s| checks.iter().any(|c| c.state == *s))
    .unwrap_or(HostedCiState::None)
}

/// A submitted review.
pub(crate) fn map_review(
    raw: &Value,
    ctx: MapContext<'_>,
    event: HostedReviewEvent,
) -> Result<HostedReview> {
    let o = raw
        .as_obj()
        .ok_or_else(|| bad_payload(ctx.what, "review is not an object"))?;
    let id = o
        .get("id")
        .filter(|v| v.is_number())
        .ok_or_else(|| bad_payload(ctx.what, "review without an id"))?;
    Ok(HostedReview {
        id: number_string(id),
        state: event,
        web_url: o
            .str("html_url")
            .filter(|u| !u.is_empty())
            .map(str::to_owned),
    })
}

/// An uploaded SSH key.
pub(crate) fn map_ssh_key(raw: &Value, ctx: MapContext<'_>) -> Result<HostedSshKey> {
    let o = raw
        .as_obj()
        .ok_or_else(|| bad_payload(ctx.what, "key is not an object"))?;
    let id = o
        .get("id")
        .filter(|v| v.is_number())
        .ok_or_else(|| bad_payload(ctx.what, "key without an id"))?;
    Ok(HostedSshKey {
        id: number_string(id),
        title: o.str("title").unwrap_or_default().to_owned(),
    })
}

/// A pull request template from its file name and text.
pub(crate) fn map_template(name: &str, body: String) -> HostedPrTemplate {
    HostedPrTemplate {
        name: name.to_owned(),
        body,
    }
}

#[cfg(test)]
#[path = "mappers_tests.rs"]
mod tests;
