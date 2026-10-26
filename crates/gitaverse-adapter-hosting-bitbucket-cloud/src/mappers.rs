//! Pure mappers from Bitbucket Cloud 2.0 JSON to the hosting port records (TS `mappers.ts`).

use gitaverse_hosting_common::json::{JsonExt, JsonObject};
use gitaverse_ports::{
    HostedCiCheck, HostedCiState, HostedCiStatus, HostedIssue, HostedIssueState, HostedPrSide,
    HostedPrState, HostedPullRequest, HostedRepo, HostedRepoId, HostedReviewState, HostedUser,
};
use url::Url;

use crate::json::{id_of, seconds};

/// Splits `workspace/slug` on the last `/`; `None` when it has no two non-empty parts (TS
/// `repoIdOfFullName`).
pub(crate) fn repo_id_of_full_name(host: &str, full_name: Option<&str>) -> Option<HostedRepoId> {
    let full_name = full_name?;
    let cut = full_name.rfind('/')?;
    if cut == 0 || cut == full_name.len() - 1 {
        return None;
    }
    Some(HostedRepoId {
        host: host.to_owned(),
        owner: full_name.get(..cut)?.to_owned(),
        name: full_name.get(cut + 1..)?.to_owned(),
    })
}

/// `https://<host>/<workspace>/<slug>.git`, the credential-free HTTPS clone URL.
pub(crate) fn https_clone_url(id: &HostedRepoId) -> String {
    format!("https://{}/{}/{}.git", id.host, id.owner, id.name)
}

/// Removes `user:pass@` from a URL (Bitbucket embeds the user name in clone links); text that
/// is not an absolute URL is returned as it is (TS `stripUserInfo`).
pub(crate) fn strip_user_info(href: &str) -> String {
    match Url::parse(href) {
        Ok(mut url) => {
            // Both fail only for URLs that cannot carry credentials, which have none to strip.
            let _ = url.set_username("");
            let _ = url.set_password(None);
            url.into()
        }
        Err(_) => href.to_owned(),
    }
}

/// A user record; `None` when it names nobody (TS `mapUser`).
pub(crate) fn map_user(o: Option<&JsonObject>) -> Option<HostedUser> {
    let o = o?;
    let login = ["nickname", "username", "display_name", "account_id", "uuid"]
        .iter()
        .find_map(|k| o.str(k))?;
    if login.is_empty() {
        return None;
    }
    let name = o.str("display_name").filter(|n| *n != login);
    let avatar = o
        .obj("links")
        .and_then(|l| l.obj("avatar"))
        .and_then(|a| a.str("href"));
    Some(HostedUser {
        login: login.to_owned(),
        name: name.map(str::to_owned),
        avatar_url: avatar.map(str::to_owned),
    })
}

fn unknown_user() -> HostedUser {
    HostedUser {
        login: "unknown".to_owned(),
        name: None,
        avatar_url: None,
    }
}

fn html_link(o: &JsonObject) -> Option<&str> {
    o.obj("links")
        .and_then(|l| l.obj("html"))
        .and_then(|h| h.str("href"))
}

/// A repository record; `None` when the object is not a repository (TS `mapRepo`).
pub(crate) fn map_repo(host: &str, o: &JsonObject) -> Option<HostedRepo> {
    let id = repo_id_of_full_name(host, o.str("full_name"))?;
    let links = o.obj("links");
    let clones = links.map(|l| l.objects("clone")).unwrap_or_default();
    let clone_href = |name: &str| {
        clones
            .iter()
            .find(|c| c.str("name") == Some(name))
            .and_then(|c| c.str("href"))
    };
    let parent = repo_id_of_full_name(host, o.obj("parent").and_then(|p| p.str("full_name")));
    let https_href = clone_href("https");
    let ssh_href = clone_href("ssh");
    Some(HostedRepo {
        description: o.str("description").unwrap_or_default().to_owned(),
        private: o.bool("is_private").unwrap_or(true),
        fork: parent.is_some(),
        default_branch: o
            .obj("mainbranch")
            .and_then(|b| b.str("name"))
            .map(str::to_owned),
        web_url: html_link(o).map_or_else(
            || format!("https://{host}/{}/{}", id.owner, id.name),
            str::to_owned,
        ),
        https_clone_url: https_href.map_or_else(|| https_clone_url(&id), strip_user_info),
        ssh_clone_url: ssh_href.map(str::to_owned),
        updated_at: seconds(o.str("updated_on")),
        parent,
        id,
    })
}

/// `Open`, `Closed` (declined or superseded) or `Merged` (TS `mapPrState`).
pub(crate) fn map_pr_state(state: Option<&str>) -> HostedPrState {
    match state.map(str::to_uppercase).as_deref() {
        Some("MERGED") => HostedPrState::Merged,
        Some("DECLINED" | "SUPERSEDED") => HostedPrState::Closed,
        _ => HostedPrState::Open,
    }
}

/// Aggregated review state from `participants`: any `changes_requested` wins; with reviewers,
/// all approved is `Approved` and otherwise `ReviewRequired`; without reviewers any approval
/// counts (TS `reviewStateOf`).
pub(crate) fn review_state_of(participants: &[&JsonObject]) -> HostedReviewState {
    let approved =
        |p: &&JsonObject| p.bool("approved") == Some(true) || p.str("state") == Some("approved");
    if participants
        .iter()
        .any(|p| p.str("state") == Some("changes_requested"))
    {
        return HostedReviewState::ChangesRequested;
    }
    let reviewers: Vec<&&JsonObject> = participants
        .iter()
        .filter(|p| p.str("role") == Some("REVIEWER"))
        .collect();
    if !reviewers.is_empty() {
        return if reviewers.iter().all(|p| approved(p)) {
            HostedReviewState::Approved
        } else {
            HostedReviewState::ReviewRequired
        };
    }
    if participants.iter().any(approved) {
        HostedReviewState::Approved
    } else {
        HostedReviewState::None
    }
}

fn map_side(host: &str, o: Option<&JsonObject>) -> HostedPrSide {
    let repo = repo_id_of_full_name(
        host,
        o.and_then(|o| o.obj("repository"))
            .and_then(|r| r.str("full_name")),
    );
    HostedPrSide {
        ref_name: o
            .and_then(|o| o.obj("branch"))
            .and_then(|b| b.str("name"))
            .unwrap_or_default()
            .to_owned(),
        sha: o
            .and_then(|o| o.obj("commit"))
            .and_then(|c| c.str("hash"))
            .unwrap_or_default()
            .to_owned(),
        clone_url: repo.as_ref().map(https_clone_url),
        repo,
    }
}

/// A pull request record; `None` when the object has no id (TS `mapPullRequest`).
pub(crate) fn map_pull_request(host: &str, o: &JsonObject) -> Option<HostedPullRequest> {
    let number = id_of(o, "id")?;
    let state = map_pr_state(o.str("state"));
    let reviewers = o
        .objects("reviewers")
        .into_iter()
        .filter_map(|r| map_user(Some(r)))
        .collect();
    let base = map_side(host, o.obj("destination"));
    let web_url = html_link(o).map_or_else(
        || match &base.repo {
            None => format!("https://{host}"),
            Some(r) => format!(
                "https://{host}/{}/{}/pull-requests/{number}",
                r.owner, r.name
            ),
        },
        str::to_owned,
    );
    Some(HostedPullRequest {
        number,
        title: o.str("title").unwrap_or_default().to_owned(),
        body: o.str("description").unwrap_or_default().to_owned(),
        state,
        draft: o.bool("draft").unwrap_or(false),
        author: map_user(o.obj("author")).unwrap_or_else(unknown_user),
        web_url,
        head: map_side(host, o.obj("source")),
        base,
        checkout_ref: None,
        labels: Vec::new(),
        assignees: Vec::new(),
        reviewers,
        review_state: review_state_of(&o.objects("participants")),
        mergeable: None,
        created_at: seconds(o.str("created_on")),
        updated_at: seconds(o.str("updated_on")),
        merged_at: (state == HostedPrState::Merged).then(|| seconds(o.str("updated_on"))),
    })
}

const CLOSED_ISSUE_STATES: [&str; 5] = ["resolved", "duplicate", "invalid", "wontfix", "closed"];

/// `Open` for new, open and on hold; `Closed` for every resolved state (TS `mapIssueState`).
pub(crate) fn map_issue_state(state: Option<&str>) -> HostedIssueState {
    match state {
        Some(s) if CLOSED_ISSUE_STATES.contains(&s.to_lowercase().as_str()) => {
            HostedIssueState::Closed
        }
        _ => HostedIssueState::Open,
    }
}

/// An issue record; `None` when the object has no id (TS `mapIssue`).
pub(crate) fn map_issue(host: &str, repo: &HostedRepoId, o: &JsonObject) -> Option<HostedIssue> {
    let number = id_of(o, "id")?;
    let assignee = map_user(o.obj("assignee"));
    Some(HostedIssue {
        number,
        key: format!("#{number}"),
        title: o.str("title").unwrap_or_default().to_owned(),
        body: o
            .obj("content")
            .and_then(|c| c.str("raw"))
            .unwrap_or_default()
            .to_owned(),
        state: map_issue_state(o.str("state")),
        author: map_user(o.obj("reporter")).unwrap_or_else(unknown_user),
        web_url: html_link(o).map_or_else(
            || {
                format!(
                    "https://{host}/{}/{}/issues/{number}",
                    repo.owner, repo.name
                )
            },
            str::to_owned,
        ),
        labels: Vec::new(),
        assignees: assignee.into_iter().collect(),
        created_at: seconds(o.str("created_on")),
        updated_at: seconds(o.str("updated_on")),
    })
}

/// Bitbucket commit-status states to [`HostedCiState`] (TS `mapCiState`).
pub(crate) fn map_ci_state(state: Option<&str>) -> HostedCiState {
    match state.map(str::to_uppercase).as_deref() {
        Some("SUCCESSFUL") => HostedCiState::Success,
        Some("FAILED") => HostedCiState::Failure,
        Some("INPROGRESS") => HostedCiState::Pending,
        _ => HostedCiState::Error,
    }
}

/// Combined state: failure beats error beats pending beats success; no checks is `None` (TS
/// `combineCi`).
pub(crate) fn combine_ci(checks: &[HostedCiCheck]) -> HostedCiState {
    if checks.is_empty() {
        return HostedCiState::None;
    }
    [
        HostedCiState::Failure,
        HostedCiState::Error,
        HostedCiState::Pending,
    ]
    .into_iter()
    .find(|s| checks.iter().any(|c| c.state == *s))
    .unwrap_or(HostedCiState::Success)
}

/// Latest status per `key` (Bitbucket lists history), mapped to checks and combined;
/// `page_url` is the provider's page for the commit (TS `mapCiStatus`). Checks keep the order
/// in which their key first appeared, as a JavaScript `Map` does.
pub(crate) fn map_ci_status(sha: &str, statuses: &[&JsonObject], page_url: &str) -> HostedCiStatus {
    let at = |x: &JsonObject| seconds(x.str("updated_on").or_else(|| x.str("created_on")));
    let mut latest: Vec<(String, &JsonObject)> = Vec::new();
    for s in statuses {
        let key = ["key", "name", "uuid"]
            .iter()
            .find_map(|k| s.str(k))
            .unwrap_or_default();
        match latest.iter_mut().find(|(k, _)| k == key) {
            Some(slot) => {
                if at(s) >= at(slot.1) {
                    slot.1 = s;
                }
            }
            None => latest.push((key.to_owned(), s)),
        }
    }
    let checks: Vec<HostedCiCheck> = latest
        .into_iter()
        .map(|(key, s)| HostedCiCheck {
            name: s.str("name").map_or(key, str::to_owned),
            state: map_ci_state(s.str("state")),
            url: s.str("url").map(str::to_owned),
            description: s
                .str("description")
                .filter(|d| !d.is_empty())
                .map(str::to_owned),
        })
        .collect();
    HostedCiStatus {
        sha: sha.to_owned(),
        state: combine_ci(&checks),
        checks,
        url: Some(page_url.to_owned()),
    }
}

#[cfg(test)]
mod tests;

#[cfg(test)]
mod props;
