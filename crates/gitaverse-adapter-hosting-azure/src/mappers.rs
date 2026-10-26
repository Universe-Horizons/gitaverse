//! Pure mappers from Azure DevOps REST JSON to the hosting port records (port of
//! `mappers.ts`).

use std::collections::HashSet;

use gitaverse_hosting_common::json::{JsonExt, JsonObject};
use gitaverse_ports::{
    HostedCiCheck, HostedCiState, HostedCiStatus, HostedIssue, HostedIssueState, HostedPrSide,
    HostedPrState, HostedPullRequest, HostedRepo, HostedRepoId, HostedReviewState, HostedUser,
    RemotePathInput, RemoteScheme,
};
use serde_json::Value;
use url::Url;

use crate::json::{html_to_text, iso_seconds, split_identity};
use crate::remote_path::{
    AZURE_HOST, AzureLocation, collection_url, parse_azure_remote_path, project_url, repo_web_url,
};
use crate::util::{js_integer, js_trim};

/// The facts about a connection the mappers need.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct MapEnv {
    /// Host written into repository ids (`dev.azure.com` or the server host).
    pub(crate) host: String,
    /// API root without the collection (`https://dev.azure.com` or the base URL).
    pub(crate) root: String,
}

const ZERO_OID: &str = "0000000000000000000000000000000000000000";

/// `refs/heads/main` to `main`; other names are returned unchanged.
pub(crate) fn branch_name(reference: &str) -> &str {
    reference.strip_prefix("refs/heads/").unwrap_or(reference)
}

/// The `host` of a WHATWG URL (`host:port`, the port only when it is not the default).
pub(crate) fn url_host(url: &Url) -> String {
    let host = url.host_str().unwrap_or_default();
    match url.port() {
        Some(port) => format!("{host}:{port}"),
        None => host.to_owned(),
    }
}

/// Removes the `user@` part Azure puts into clone URLs; text that is not a URL is returned
/// unchanged.
pub(crate) fn strip_user_info(url: &str) -> String {
    match Url::parse(url) {
        Ok(mut u) => {
            // Both fail only for URLs without a host, which have no user info to remove.
            let _ = u.set_username("");
            let _ = u.set_password(None);
            u.to_string()
        }
        Err(_) => url.to_owned(),
    }
}

/// The user a graph/identity object describes (`uniqueName` is the sign-in name).
pub(crate) fn map_user(o: Option<&JsonObject>) -> Option<HostedUser> {
    let o = o?;
    let login = o
        .str("uniqueName")
        .or_else(|| o.str("mailAddress"))
        .or_else(|| o.str("displayName"))?;
    if login.is_empty() {
        return None;
    }
    let name = o.str("displayName").filter(|n| *n != login);
    Some(HostedUser {
        login: login.to_owned(),
        name: name.map(str::to_owned),
        avatar_url: o.str("imageUrl").map(str::to_owned),
    })
}

fn unknown_user() -> HostedUser {
    HostedUser {
        login: "unknown".to_owned(),
        name: None,
        avatar_url: None,
    }
}

/// Parses a work item identity field (object in 7.x, `Name <login>` string in older payloads).
pub(crate) fn map_identity_field(value: Option<&Value>) -> Option<HostedUser> {
    match value? {
        Value::Object(o) => map_user(Some(o)),
        Value::String(s) if !js_trim(s).is_empty() => {
            let trimmed = js_trim(s);
            Some(match split_identity(trimmed) {
                Some((name, login)) => HostedUser {
                    login: login.to_owned(),
                    name: (!name.is_empty()).then(|| name.to_owned()),
                    avatar_url: None,
                },
                None => HostedUser {
                    login: trimmed.to_owned(),
                    name: None,
                    avatar_url: None,
                },
            })
        }
        _ => None,
    }
}

/// Maps a `GitRepository`; `org` is the organisation (collection) the listing came from.
pub(crate) fn map_repo(json: &JsonObject, org: &str, env: &MapEnv) -> Option<HostedRepo> {
    let name = json.str("name")?;
    let project_obj = json.obj("project");
    let project = project_obj.and_then(|p| p.str("name"))?;
    let id = HostedRepoId {
        host: env.host.clone(),
        owner: format!("{org}/{project}"),
        name: name.to_owned(),
    };
    let loc = AzureLocation {
        collection_url: collection_url(&env.root, org),
        org: org.to_owned(),
        project: project.to_owned(),
        repo: name.to_owned(),
    };
    let remote = json.str("remoteUrl");
    let parent_json = json.obj("parentRepository");
    let parent = parent_json.and_then(|p| {
        let p_name = p.str("name");
        let p_project = p.obj("project").and_then(|o| o.str("name"));
        remote_to_id(p.str("remoteUrl"), env).or_else(|| match (p_name, p_project) {
            (Some(n), Some(pp)) => Some(HostedRepoId {
                host: env.host.clone(),
                owner: format!("{org}/{pp}"),
                name: n.to_owned(),
            }),
            _ => None,
        })
    });
    let default_branch = json.str("defaultBranch");
    let visibility = project_obj.and_then(|p| p.str("visibility"));
    let updated = iso_seconds(project_obj.and_then(|p| p.str("lastUpdateTime")));
    Some(HostedRepo {
        id,
        // Azure repositories have no description; the project's is the closest thing.
        description: project_obj
            .and_then(|p| p.str("description"))
            .unwrap_or_default()
            .to_owned(),
        private: visibility.map(str::to_lowercase).as_deref() != Some("public"),
        fork: json.bool("isFork") == Some(true) || parent_json.is_some(),
        parent,
        default_branch: default_branch
            .filter(|b| !b.is_empty())
            .map(|b| branch_name(b).to_owned()),
        web_url: json
            .str("webUrl")
            .map_or_else(|| repo_web_url(&loc), str::to_owned),
        https_clone_url: remote.map_or_else(|| repo_web_url(&loc), strip_user_info),
        ssh_clone_url: json.str("sshUrl").map(str::to_owned),
        updated_at: updated,
    })
}

/// The repository id a clone URL names (HTTPS or SSH), or `None`.
pub(crate) fn remote_to_id(remote: Option<&str>, env: &MapEnv) -> Option<HostedRepoId> {
    let u = Url::parse(remote?).ok()?;
    let path = u.path();
    let path = path.strip_suffix(".git").unwrap_or(path);
    let scheme = match u.scheme() {
        "ssh" => RemoteScheme::Ssh,
        "http" => RemoteScheme::Http,
        _ => RemoteScheme::Https,
    };
    let parsed = parse_azure_remote_path(&RemotePathInput {
        host: url_host(&u),
        path: path.to_owned(),
        scheme,
    })?;
    let host = if parsed.host == AZURE_HOST {
        env.host.clone()
    } else {
        parsed.host
    };
    Some(HostedRepoId { host, ..parsed })
}

fn pr_state(status: Option<&str>) -> HostedPrState {
    match status {
        Some("completed") => HostedPrState::Merged,
        Some("abandoned") => HostedPrState::Closed,
        _ => HostedPrState::Open,
    }
}

/// Review state from votes: -10 rejected and -5 waiting for author both ask for changes and
/// win over approvals; 5 (approved with suggestions) and 10 count as approval; reviewers
/// without a vote leave it at `ReviewRequired`; no reviewers at all is `None`.
pub(crate) fn review_state_of(reviewers: &[&JsonObject]) -> HostedReviewState {
    if reviewers.is_empty() {
        return HostedReviewState::None;
    }
    let mut approved = false;
    for r in reviewers {
        let vote = r.num("vote").unwrap_or(0.0);
        if vote < 0.0 {
            return HostedReviewState::ChangesRequested;
        }
        if vote > 0.0 {
            approved = true;
        }
    }
    if approved {
        HostedReviewState::Approved
    } else {
        HostedReviewState::ReviewRequired
    }
}

fn mergeable(status: Option<&str>) -> Option<bool> {
    match status {
        Some("succeeded") => Some(true),
        Some("conflicts" | "failure" | "rejectedByPolicy") => Some(false),
        _ => None,
    }
}

fn commit_id(json: &JsonObject, key: &str) -> String {
    json.obj(key)
        .and_then(|o| o.str("commitId"))
        .unwrap_or(ZERO_OID)
        .to_owned()
}

/// A positive integer id (`Number.isInteger(n) && n > 0`).
pub(crate) fn positive_id(value: Option<&Value>) -> Option<u64> {
    js_integer(value)
        .filter(|n| *n > 0)
        .and_then(|n| u64::try_from(n).ok())
}

/// Maps a `GitPullRequest` of the repository `base`. The head side names the fork repository
/// when `forkSource` is present; `repo`/`clone_url` are `None` when the fork is unresolvable.
pub(crate) fn map_pull_request(
    json: &JsonObject,
    base: &AzureLocation,
    env: &MapEnv,
) -> Option<HostedPullRequest> {
    let number = positive_id(json.get("pullRequestId"))?;
    let base_id = HostedRepoId {
        host: env.host.clone(),
        owner: format!("{}/{}", base.org, base.project),
        name: base.repo.clone(),
    };
    let base_clone = json.obj("repository").and_then(|r| r.str("remoteUrl"));
    let base_clone_url = base_clone.map_or_else(|| repo_web_url(base), strip_user_info);
    let base_side = HostedPrSide {
        ref_name: branch_name(json.str("targetRefName").unwrap_or_default()).to_owned(),
        sha: commit_id(json, "lastMergeTargetCommit"),
        repo: Some(base_id.clone()),
        clone_url: Some(base_clone_url.clone()),
    };
    let head_ref = branch_name(json.str("sourceRefName").unwrap_or_default()).to_owned();
    let head_sha = commit_id(json, "lastMergeSourceCommit");
    let head = match json.obj("forkSource") {
        None => HostedPrSide {
            ref_name: head_ref,
            sha: head_sha,
            repo: Some(base_id),
            clone_url: Some(base_clone_url),
        },
        Some(fork) => {
            let fork_repo = fork.obj("repository");
            let fork_remote = fork_repo.and_then(|r| r.str("remoteUrl"));
            let fork_name = fork_repo.and_then(|r| r.str("name"));
            let fork_project = fork_repo
                .and_then(|r| r.obj("project"))
                .and_then(|p| p.str("name"));
            let fork_id =
                remote_to_id(fork_remote, env).or_else(|| match (fork_name, fork_project) {
                    (Some(n), Some(p)) => Some(HostedRepoId {
                        host: env.host.clone(),
                        owner: format!("{}/{p}", base.org),
                        name: n.to_owned(),
                    }),
                    _ => None,
                });
            HostedPrSide {
                ref_name: head_ref,
                sha: head_sha,
                repo: fork_id,
                clone_url: fork_remote.map(strip_user_info),
            }
        }
    };
    let reviewer_objs = json.objects("reviewers");
    let state = pr_state(json.str("status"));
    let labels = json
        .objects("labels")
        .into_iter()
        .filter(|l| l.bool("active") != Some(false))
        .filter_map(|l| l.str("name").map(str::to_owned))
        .collect();
    let reviewers = reviewer_objs
        .iter()
        .filter(|r| r.bool("isContainer") != Some(true))
        .filter_map(|r| map_user(Some(r)))
        .collect();
    let closed = json.str("closedDate");
    let created = json.str("creationDate");
    Some(HostedPullRequest {
        number,
        title: json.str("title").unwrap_or_default().to_owned(),
        body: json.str("description").unwrap_or_default().to_owned(),
        state,
        draft: json.bool("isDraft") == Some(true),
        author: map_user(json.obj("createdBy")).unwrap_or_else(unknown_user),
        web_url: format!("{}/pullrequest/{number}", repo_web_url(base)),
        head,
        base: base_side,
        // Azure's `refs/pull/<n>/merge` is a merge commit, not the head: no checkout ref.
        checkout_ref: None,
        labels,
        assignees: Vec::new(),
        reviewers,
        review_state: review_state_of(&reviewer_objs),
        mergeable: if state == HostedPrState::Open {
            mergeable(json.str("mergeStatus"))
        } else {
            None
        },
        created_at: iso_seconds(created),
        updated_at: iso_seconds(closed.or(created)),
        merged_at: (state == HostedPrState::Merged).then(|| iso_seconds(closed)),
    })
}

/// Whether a work item state counts as closed (state category first, then well-known names).
pub(crate) fn is_closed_state(state: Option<&str>, category: Option<&str>) -> bool {
    if let Some(category) = category {
        return matches!(
            category.to_lowercase().as_str(),
            "completed" | "resolved" | "removed"
        );
    }
    state.is_some_and(|s| {
        matches!(
            s.to_lowercase().as_str(),
            "closed" | "done" | "removed" | "resolved" | "completed"
        )
    })
}

/// Splits `System.Tags` (`a; b;c`) into trimmed, non-empty, de-duplicated tags.
pub(crate) fn split_tags(tags: Option<&str>) -> Vec<String> {
    let mut seen = HashSet::new();
    tags.unwrap_or_default()
        .split(';')
        .map(js_trim)
        .filter(|t| !t.is_empty() && seen.insert(*t))
        .map(str::to_owned)
        .collect()
}

/// Maps a work item (`fields` bag) of `project`; `None` for other projects and malformed
/// items.
pub(crate) fn map_work_item(json: &JsonObject, project: &AzureLocation) -> Option<HostedIssue> {
    let id = positive_id(json.get("id"))?;
    let fields = json.obj("fields")?;
    if let Some(team_project) = fields.str("System.TeamProject")
        && team_project.to_lowercase() != project.project.to_lowercase()
    {
        return None;
    }
    let assignee = map_identity_field(fields.get("System.AssignedTo"));
    let closed = is_closed_state(
        fields.str("System.State"),
        fields.str("System.StateCategory"),
    );
    Some(HostedIssue {
        number: id,
        key: format!("#{id}"),
        title: fields.str("System.Title").unwrap_or_default().to_owned(),
        body: html_to_text(fields.str("System.Description").unwrap_or_default()),
        state: if closed {
            HostedIssueState::Closed
        } else {
            HostedIssueState::Open
        },
        author: map_identity_field(fields.get("System.CreatedBy")).unwrap_or_else(unknown_user),
        web_url: format!("{}/_workitems/edit/{id}", project_url(project)),
        labels: split_tags(fields.str("System.Tags")),
        assignees: assignee.into_iter().collect(),
        created_at: iso_seconds(fields.str("System.CreatedDate")),
        updated_at: iso_seconds(fields.str("System.ChangedDate")),
    })
}

fn status_state(state: Option<&str>) -> Option<HostedCiState> {
    match state {
        Some("succeeded") => Some(HostedCiState::Success),
        Some("failed") => Some(HostedCiState::Failure),
        Some("error") => Some(HostedCiState::Error),
        Some("pending") => Some(HostedCiState::Pending),
        _ => None, // notSet, notApplicable
    }
}

/// One Git commit status of `GET …/commits/<sha>/statuses` (newest first); `None` to skip.
pub(crate) fn map_commit_status(json: &JsonObject) -> Option<HostedCiCheck> {
    let state = status_state(json.str("state"))?;
    let context = json.obj("context");
    let genre = context.and_then(|c| c.str("genre"));
    let context_name = context.and_then(|c| c.str("name")).unwrap_or("status");
    let description = json.str("description").filter(|d| !d.is_empty());
    Some(HostedCiCheck {
        name: match genre {
            Some(g) if !g.is_empty() => format!("{g}/{context_name}"),
            _ => context_name.to_owned(),
        },
        state,
        url: json.str("targetUrl").map(str::to_owned),
        description: description.map(str::to_owned),
    })
}

/// One build of `GET _apis/build/builds`.
pub(crate) fn map_build(json: &JsonObject) -> Option<HostedCiCheck> {
    let name = json
        .obj("definition")
        .and_then(|d| d.str("name"))
        .or_else(|| json.str("buildNumber"))?;
    let state = if json.str("status") == Some("completed") {
        match json.str("result") {
            Some("succeeded") => HostedCiState::Success,
            Some("failed" | "partiallySucceeded") => HostedCiState::Failure,
            _ => HostedCiState::Error, // canceled, none
        }
    } else {
        HostedCiState::Pending // notStarted, inProgress, postponed, cancelling
    };
    let link = json
        .obj("_links")
        .and_then(|l| l.obj("web"))
        .and_then(|w| w.str("href"));
    Some(HostedCiCheck {
        name: format!("build/{name}"),
        state,
        url: link.map(str::to_owned),
        description: json.str("buildNumber").map(|n| format!("Build {n}")),
    })
}

/// Combines checks: failure > error > pending > success; no checks is `None`.
pub(crate) fn combine_ci(checks: &[HostedCiCheck]) -> HostedCiState {
    if checks.is_empty() {
        return HostedCiState::None;
    }
    for s in [
        HostedCiState::Failure,
        HostedCiState::Error,
        HostedCiState::Pending,
    ] {
        if checks.iter().any(|c| c.state == s) {
            return s;
        }
    }
    HostedCiState::Success
}

/// Builds the CI status record.
pub(crate) fn build_ci_status(
    sha: &str,
    checks: Vec<HostedCiCheck>,
    url: Option<String>,
) -> HostedCiStatus {
    HostedCiStatus {
        sha: sha.to_owned(),
        state: combine_ci(&checks),
        checks,
        url,
    }
}

/// The object elements under `value` of a collection response (`{ count, value: [...] }`).
/// The provider reads `value` from parsed objects directly; tests use this TS helper.
#[cfg(test)]
pub(crate) fn value_objects(json: Option<&Value>) -> Vec<&JsonObject> {
    json.map(|j| j.objects("value")).unwrap_or_default()
}
