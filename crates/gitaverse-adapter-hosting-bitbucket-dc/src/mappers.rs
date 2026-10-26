//! Pure mappers from the Bitbucket Data Center REST 1.0 JSON model to the `Hosted*` records
//! (port of `mappers.ts`). They return [`Malformed`] for a missing required field; the provider
//! converts that into `Err(Io)` with [`guard`](crate::util::guard).

use gitaverse_hosting_common::js::encode_uri_component;
use gitaverse_hosting_common::json::{JsonExt, JsonObject};
use gitaverse_ports::{
    HostedCiCheck, HostedCiState, HostedCiStatus, HostedPrSide, HostedPrState, HostedPullRequest,
    HostedRepo, HostedRepoId, HostedReviewState, HostedUser,
};
use serde_json::Value;

use crate::urls::strip_userinfo;
use crate::util::{
    Malformed, Mapped, opt_bool, opt_str, req_arr, req_rec, req_str, safe_uint, to_seconds,
};

/// Where the server lives; needed for ids and fallback links.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct MapContext {
    /// Host (with port) as the account knows it.
    pub(crate) host: String,
    /// Server root URL without trailing slash.
    pub(crate) root: String,
}

/// A user plus the slug the REST paths need.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct DcUser {
    pub(crate) login: String,
    pub(crate) slug: String,
    pub(crate) name: Option<String>,
    pub(crate) avatar_url: Option<String>,
}

impl DcUser {
    /// The port's record (TS `stripSlug`).
    pub(crate) fn to_hosted(&self) -> HostedUser {
        HostedUser {
            login: self.login.clone(),
            name: self.name.clone(),
            avatar_url: self.avatar_url.clone(),
        }
    }
}

fn is_http_url(url: &str) -> bool {
    let lower = url.get(..8).unwrap_or(url).to_ascii_lowercase();
    lower.starts_with("http://") || lower.starts_with("https://")
}

/// A `user` JSON object (`name`, `slug`, `displayName`).
pub(crate) fn map_user(raw: Option<&Value>, ctx: &MapContext, what: &str) -> Mapped<DcUser> {
    let u = req_rec(raw, what)?;
    let login = u
        .str("name")
        .or_else(|| u.str("slug"))
        .or_else(|| u.str("emailAddress"));
    let Some(login) = login.filter(|l| !l.is_empty()) else {
        return Err(Malformed::new(format!("{what}.name is missing")));
    };
    let display = u.str("displayName").filter(|d| !d.is_empty());
    Ok(DcUser {
        login: login.to_owned(),
        slug: u.str("slug").unwrap_or(login).to_owned(),
        name: display.map(str::to_owned),
        avatar_url: absolute_url(u.str("avatarUrl"), &ctx.root),
    })
}

fn absolute_url(url: Option<&str>, root: &str) -> Option<String> {
    let url = url.filter(|u| !u.is_empty())?;
    if is_http_url(url) {
        return Some(url.to_owned());
    }
    url.starts_with('/').then(|| format!("{root}{url}"))
}

fn self_link(r: &JsonObject) -> Option<&str> {
    let links = r.obj("links")?;
    links
        .get("self")?
        .as_array()?
        .iter()
        .filter_map(|l| opt_str(l.as_object(), "href"))
        .find(|href| is_http_url(href))
}

fn clone_link<'a>(r: &'a JsonObject, names: &[&str]) -> Option<&'a str> {
    let clone = r.obj("links")?.get("clone")?.as_array()?;
    names.iter().find_map(|n| {
        clone.iter().find_map(|l| {
            let o = l.as_object();
            (opt_str(o, "name").map(str::to_lowercase).as_deref() == Some(*n))
                .then(|| opt_str(o, "href").filter(|h| !h.is_empty()))
                .flatten()
        })
    })
}

/// `repository` JSON to its id.
pub(crate) fn map_repo_id(
    raw: Option<&Value>,
    ctx: &MapContext,
    what: &str,
) -> Mapped<HostedRepoId> {
    let r = req_rec(raw, what)?;
    let project = req_rec(r.get("project"), &format!("{what}.project"))?;
    Ok(HostedRepoId {
        host: ctx.host.clone(),
        owner: req_str(project, "key", &format!("{what}.project"))?.to_owned(),
        name: req_str(r, "slug", what)?.to_owned(),
    })
}

/// `repository` JSON to a [`HostedRepo`]; the default branch is filled in by the caller.
pub(crate) fn map_repo(raw: Option<&Value>, ctx: &MapContext) -> Mapped<HostedRepo> {
    let r = req_rec(raw, "repository")?;
    let id = map_repo_id(raw, ctx, "repository")?;
    let origin = r.get("origin");
    let web = match self_link(r) {
        Some(s) => s
            .strip_suffix("/browse/")
            .or_else(|| s.strip_suffix("/browse"))
            .unwrap_or(s)
            .to_owned(),
        None => format!(
            "{}/projects/{}/repos/{}",
            ctx.root,
            encode_uri_component(&id.owner),
            encode_uri_component(&id.name)
        ),
    };
    let http = clone_link(r, &["http", "https"]).map_or_else(
        || {
            format!(
                "{}/scm/{}/{}.git",
                ctx.root,
                encode_uri_component(&id.owner.to_lowercase()),
                encode_uri_component(&id.name)
            )
        },
        str::to_owned,
    );
    let ssh = clone_link(r, &["ssh"]);
    let parent = match origin {
        Some(o) if o.is_object() => Some(map_repo_id(Some(o), ctx, "repository.origin")?),
        _ => None,
    };
    Ok(HostedRepo {
        description: r.str("description").unwrap_or_default().to_owned(),
        // A repository is public only when it says so itself; the project flag alone does not
        // open it.
        private: r.bool("public") != Some(true),
        fork: origin.is_some_and(|o| !o.is_null()),
        parent,
        default_branch: None,
        web_url: web,
        https_clone_url: strip_userinfo(&http),
        ssh_clone_url: ssh.map(strip_userinfo),
        // Data Center does not report a repository update time.
        updated_at: 0,
        id,
    })
}

fn pr_state(state: &str) -> Option<HostedPrState> {
    match state {
        "OPEN" => Some(HostedPrState::Open),
        "MERGED" => Some(HostedPrState::Merged),
        "DECLINED" => Some(HostedPrState::Closed),
        _ => None,
    }
}

fn branch_name(r: &JsonObject, what: &str) -> Mapped<String> {
    if let Some(display) = r.str("displayId").filter(|d| !d.is_empty()) {
        return Ok(display.to_owned());
    }
    let id = req_str(r, "id", what)?;
    let short = id
        .strip_prefix("refs/heads/")
        .or_else(|| id.strip_prefix("refs/tags/"))
        .unwrap_or(id);
    Ok(short.to_owned())
}

fn map_side(raw: Option<&Value>, ctx: &MapContext, what: &str) -> Mapped<HostedPrSide> {
    let r = req_rec(raw, what)?;
    let repo_raw = r.get("repository");
    let (repo, clone_url) = match repo_raw {
        Some(rr @ Value::Object(o)) => {
            let repo_what = format!("{what}.repository");
            let repo = map_repo_id(Some(rr), ctx, &repo_what)?;
            let clone = clone_link(o, &["http", "https"]).map(strip_userinfo);
            (Some(repo), clone)
        }
        _ => (None, None),
    };
    Ok(HostedPrSide {
        ref_name: branch_name(r, what)?,
        sha: req_str(r, "latestCommit", what)?.to_owned(),
        repo,
        clone_url,
    })
}

/// Aggregates reviewer states: any `NEEDS_WORK` wins, then all-approved.
pub(crate) fn review_state_of(reviewers: &[Value]) -> HostedReviewState {
    if reviewers.is_empty() {
        return HostedReviewState::None;
    }
    let mut approved = 0;
    for rv in reviewers {
        let o = rv.as_object();
        let status = opt_str(o, "status");
        if status == Some("NEEDS_WORK") {
            return HostedReviewState::ChangesRequested;
        }
        if status == Some("APPROVED") || opt_bool(o, "approved") == Some(true) {
            approved += 1;
        }
    }
    if approved == reviewers.len() {
        HostedReviewState::Approved
    } else {
        HostedReviewState::ReviewRequired
    }
}

/// `properties.mergeResult.outcome`: `CLEAN` true, `CONFLICTED` false, otherwise unknown.
pub(crate) fn mergeable_of(props: Option<&JsonObject>) -> Option<bool> {
    let outcome = opt_str(props.and_then(|p| p.obj("mergeResult")), "outcome");
    match outcome {
        Some("CLEAN") => Some(true),
        Some("CONFLICTED") => Some(false),
        _ => None,
    }
}

/// `pull request` JSON to a [`HostedPullRequest`].
pub(crate) fn map_pull_request(raw: Option<&Value>, ctx: &MapContext) -> Mapped<HostedPullRequest> {
    let p = req_rec(raw, "pullRequest")?;
    let id = p
        .num("id")
        .ok_or_else(|| Malformed::new("pullRequest.id is missing"))?;
    let number = safe_uint(id)
        .filter(|n| *n > 0)
        .ok_or_else(|| Malformed::new("pullRequest.id"))?;
    let state = pr_state(req_str(p, "state", "pullRequest")?)
        .ok_or_else(|| Malformed::new("pullRequest.state"))?;
    let from = map_side(p.get("fromRef"), ctx, "pullRequest.fromRef")?;
    let to = map_side(p.get("toRef"), ctx, "pullRequest.toRef")?;
    let author = map_user(
        req_rec(p.get("author"), "pullRequest.author")?.get("user"),
        ctx,
        "pullRequest.author.user",
    )?;
    let reviewers_raw: &[Value] = match p.get("reviewers") {
        None => &[],
        Some(r) => req_arr(Some(r), "pullRequest.reviewers")?,
    };
    let reviewers = reviewers_raw
        .iter()
        .map(|r| {
            let user = req_rec(Some(r), "reviewer")?.get("user");
            map_user(user, ctx, "reviewer.user").map(|u| u.to_hosted())
        })
        .collect::<Mapped<Vec<_>>>()?;
    let created = to_seconds(p.num("createdDate"));
    let updated = to_seconds(p.num("updatedDate"));
    let closed = p.num("closedDate");
    let web = self_link(p).map_or_else(
        || {
            format!(
                "{}/projects/{}/repos/{}/pull-requests/{number}",
                ctx.root,
                encode_uri_component(to.repo.as_ref().map_or("", |r| r.owner.as_str())),
                encode_uri_component(to.repo.as_ref().map_or("", |r| r.name.as_str())),
            )
        },
        str::to_owned,
    );
    Ok(HostedPullRequest {
        number,
        title: req_str(p, "title", "pullRequest")?.to_owned(),
        body: p.str("description").unwrap_or_default().to_owned(),
        state,
        draft: p.bool("draft") == Some(true),
        author: author.to_hosted(),
        web_url: web,
        head: from,
        base: to,
        // Data Center keeps the source commit under this ref in the target repository.
        checkout_ref: Some(format!("refs/pull-requests/{number}/from")),
        labels: Vec::new(),
        assignees: Vec::new(),
        reviewers,
        review_state: review_state_of(reviewers_raw),
        mergeable: if state == HostedPrState::Open {
            mergeable_of(p.obj("properties"))
        } else {
            None
        },
        created_at: created,
        updated_at: if updated == 0 { created } else { updated },
        merged_at: (state == HostedPrState::Merged)
            .then(|| to_seconds(closed.or_else(|| p.num("updatedDate")))),
    })
}

/// Build state of the build-status API to the port's CI state.
pub(crate) fn ci_state_of(state: Option<&str>) -> HostedCiState {
    match state {
        Some("SUCCESSFUL") => HostedCiState::Success,
        Some("FAILED") => HostedCiState::Failure,
        Some("INPROGRESS") => HostedCiState::Pending,
        _ => HostedCiState::Error,
    }
}

/// One build status entry.
pub(crate) fn map_ci_check(raw: &Value) -> Mapped<HostedCiCheck> {
    let s = req_rec(Some(raw), "buildStatus")?;
    let name = s.str("name").or_else(|| s.str("key"));
    let Some(name) = name.filter(|n| !n.is_empty()) else {
        return Err(Malformed::new("buildStatus.name"));
    };
    let url = s.str("url").filter(|u| is_http_url(u));
    Ok(HostedCiCheck {
        name: name.to_owned(),
        state: ci_state_of(s.str("state")),
        url: url.map(str::to_owned),
        description: s
            .str("description")
            .filter(|d| !d.is_empty())
            .map(str::to_owned),
    })
}

/// Failure beats error beats pending beats success; no checks is `none`.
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

/// Combined status of a commit.
pub(crate) fn build_ci_status(
    sha: &str,
    checks: Vec<HostedCiCheck>,
    url: String,
) -> HostedCiStatus {
    HostedCiStatus {
        sha: sha.to_owned(),
        state: combine_ci(&checks),
        checks,
        url: Some(url),
    }
}

#[cfg(test)]
mod tests;
