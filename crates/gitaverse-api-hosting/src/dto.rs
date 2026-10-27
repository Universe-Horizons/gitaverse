//! DTO mappers of the hosting group (port of `dto.ts`, the TS `hostingDto` object): application
//! records to the wire types of [`schemas`](crate::schemas).
//!
//! Every URL goes through the kernel's `redact` (credentials in a URL, credential query
//! parameters and registered secrets never reach a client). Free text that belongs to the
//! user's data (titles, bodies, diffs, labels) is passed through unchanged: it is content, not
//! configuration, and `redact` would rewrite legitimate text such as `?key=` in a description.
//! No mapper accepts a `Secret`: accounts, flows and events carry none by construction
//! (`HostingAccount` has no token field).

use gitaverse_api::js_len;
use gitaverse_application::{
    BranchFromIssueResult, HostedRemote, HostingAccount, IssueLink, IssueTrackerConfig,
    OAuthFlowInfo, PrDecorationSnapshot, PullRequestCheckoutResult,
};
use gitaverse_kernel::redact;
use gitaverse_ports::{
    HostedCiStatus, HostedIssue, HostedPrSide, HostedPullRequest, HostedRepo, HostedRepoId,
    HostedUser,
};
use serde::{Deserialize, Serialize};

use crate::rules::MAX_DIFF_CHARS;
use crate::schemas::{
    CiCheckDto, DecorationEntryDto, DecorationsDto, HostedCiStatusDto, HostedIssueDto,
    HostedPullRequestDto, HostedRemoteDto, HostedRepoDto, HostedRepoIdDto, HostedUserDto,
    HostingAccountDto, HostingPullDiffResult, IssueLinkDto, OAuthFlowInfoDto, PrSideDto,
    ProviderDto, PullRequestCheckoutDto, TrackerConfigDto,
};

/// Redacts a text: registered secrets, URL credentials, authorization headers (TS
/// `redactedText`).
pub fn redacted_text(text: &str) -> String {
    redact(text).into_owned()
}

fn url(u: Option<&String>) -> Option<String> {
    u.map(|u| redacted_text(u))
}

/// A user; absent optional fields stay absent.
pub fn user(u: &HostedUser) -> HostedUserDto {
    HostedUserDto {
        login: u.login.clone(),
        name: u.name.clone(),
        avatar_url: url(u.avatar_url.as_ref()),
    }
}

/// A repository identity.
pub fn repo_id(r: &HostedRepoId) -> HostedRepoIdDto {
    HostedRepoIdDto {
        host: r.host.clone(),
        owner: r.owner.clone(),
        name: r.name.clone(),
    }
}

/// A repository; clone and web URLs are redacted.
pub fn repo(r: &HostedRepo) -> HostedRepoDto {
    HostedRepoDto {
        id: repo_id(&r.id),
        description: r.description.clone(),
        private: r.private,
        fork: r.fork,
        parent: r.parent.as_ref().map(repo_id),
        default_branch: r.default_branch.clone(),
        web_url: redacted_text(&r.web_url),
        https_clone_url: redacted_text(&r.https_clone_url),
        ssh_clone_url: url(r.ssh_clone_url.as_ref()),
        updated_at: r.updated_at,
    }
}

fn side(s: &HostedPrSide) -> PrSideDto {
    PrSideDto {
        ref_name: s.ref_name.clone(),
        sha: s.sha.clone(),
        repo: s.repo.as_ref().map(repo_id),
        clone_url: url(s.clone_url.as_ref()),
    }
}

/// A pull request; the body is kept verbatim, URLs are redacted.
pub fn pull_request(p: &HostedPullRequest) -> HostedPullRequestDto {
    HostedPullRequestDto {
        number: p.number,
        title: p.title.clone(),
        body: p.body.clone(),
        state: p.state,
        draft: p.draft,
        author: user(&p.author),
        web_url: redacted_text(&p.web_url),
        head: side(&p.head),
        base: side(&p.base),
        checkout_ref: p.checkout_ref.clone(),
        labels: p.labels.clone(),
        assignees: p.assignees.iter().map(user).collect(),
        reviewers: p.reviewers.iter().map(user).collect(),
        review_state: p.review_state,
        mergeable: p.mergeable,
        created_at: p.created_at,
        updated_at: p.updated_at,
        merged_at: p.merged_at,
    }
}

/// An issue.
pub fn issue(i: &HostedIssue) -> HostedIssueDto {
    HostedIssueDto {
        number: i.number,
        key: i.key.clone(),
        title: i.title.clone(),
        body: i.body.clone(),
        state: i.state,
        author: user(&i.author),
        web_url: redacted_text(&i.web_url),
        labels: i.labels.clone(),
        assignees: i.assignees.iter().map(user).collect(),
        created_at: i.created_at,
        updated_at: i.updated_at,
    }
}

/// A CI status; an absent check description stays absent.
pub fn ci_status(s: &HostedCiStatus) -> HostedCiStatusDto {
    HostedCiStatusDto {
        sha: s.sha.clone(),
        state: s.state,
        checks: s
            .checks
            .iter()
            .map(|c| CiCheckDto {
                name: c.name.clone(),
                state: c.state,
                url: url(c.url.as_ref()),
                description: c.description.clone(),
            })
            .collect(),
        url: url(s.url.as_ref()),
    }
}

/// An account (it has no token to drop).
pub fn account(a: &HostingAccount) -> HostingAccountDto {
    HostingAccountDto {
        id: a.id.clone(),
        provider_id: a.provider_id.clone(),
        host: a.host.clone(),
        base_url: url(a.base_url.as_ref()),
        login: a.login.clone(),
        display_name: a.display_name.clone(),
        avatar_url: url(a.avatar_url.as_ref()),
        auth: a.auth,
        scopes: a.scopes.clone(),
        owners: a.owners.clone(),
        is_default: a.is_default,
        added_at: a.added_at,
    }
}

/// The info of an OAuth flow; URLs are redacted.
pub fn flow_info(i: &OAuthFlowInfo) -> OAuthFlowInfoDto {
    match i {
        OAuthFlowInfo::Pkce {
            flow_id,
            provider_id,
            host,
            authorize_url,
            expires_at,
        } => OAuthFlowInfoDto::Pkce {
            flow_id: flow_id.clone(),
            provider_id: provider_id.clone(),
            host: host.clone(),
            authorize_url: redacted_text(authorize_url),
            expires_at: *expires_at,
        },
        OAuthFlowInfo::Device {
            flow_id,
            provider_id,
            host,
            user_code,
            verification_uri,
            verification_uri_complete,
            expires_at,
        } => OAuthFlowInfoDto::Device {
            flow_id: flow_id.clone(),
            provider_id: provider_id.clone(),
            host: host.clone(),
            user_code: user_code.clone(),
            verification_uri: redacted_text(verification_uri),
            verification_uri_complete: url(verification_uri_complete.as_ref()),
            expires_at: *expires_at,
        },
    }
}

/// A hosted remote; the account becomes its id.
pub fn hosted_remote(r: &HostedRemote) -> HostedRemoteDto {
    HostedRemoteDto {
        remote: r.remote.clone(),
        url: redacted_text(&r.url),
        provider_id: r.provider_id.clone(),
        repo: repo_id(&r.repo),
        account_id: r.account.as_ref().map(|a| a.id.clone()),
    }
}

/// A registered provider.
pub fn provider(
    id: &str,
    display_name: &str,
    default_hosts: &[String],
    oauth: bool,
) -> ProviderDto {
    ProviderDto {
        id: id.to_owned(),
        display_name: display_name.to_owned(),
        default_hosts: default_hosts.to_vec(),
        oauth,
    }
}

/// An issue tracker setting.
pub fn tracker_config(c: &IssueTrackerConfig) -> TrackerConfigDto {
    match c {
        IssueTrackerConfig::Remote { remote } => TrackerConfigDto::Remote {
            remote: remote.clone(),
        },
        IssueTrackerConfig::Repository {
            provider_id,
            host,
            owner,
            name,
        } => TrackerConfigDto::Repository {
            provider_id: provider_id.clone(),
            host: host.clone(),
            owner: owner.clone(),
            name: name.clone(),
        },
        IssueTrackerConfig::None => TrackerConfigDto::None {},
    }
}

/// A branch → issue link.
pub fn issue_link(l: &IssueLink) -> IssueLinkDto {
    IssueLinkDto {
        provider_id: l.provider_id.clone(),
        host: l.host.clone(),
        owner: l.owner.clone(),
        name: l.name.clone(),
        number: l.number,
        key: l.key.clone(),
        title: l.title.clone(),
        web_url: redacted_text(&l.web_url),
    }
}

/// The decorations of a repository. Keys supplied by the provider stay plain map keys.
pub fn decorations(s: &PrDecorationSnapshot) -> DecorationsDto {
    DecorationsDto {
        provider_id: s.provider_id.clone(),
        partial: s.partial,
        entries: s
            .entries
            .iter()
            .map(|e| DecorationEntryDto {
                remote: e.remote.clone(),
                branch: e.branch.clone(),
                pull_request: pull_request(&e.pull_request),
            })
            .collect(),
        ci: s
            .ci
            .iter()
            .map(|(k, v)| (k.clone(), ci_status(v)))
            .collect(),
        issue_links: s
            .issue_links
            .iter()
            .map(|(k, v)| (k.clone(), issue_link(v)))
            .collect(),
    }
}

/// What a pull request checkout did.
pub fn checkout(r: &PullRequestCheckoutResult) -> PullRequestCheckoutDto {
    PullRequestCheckoutDto {
        pull_request: pull_request(&r.pull_request),
        branch: r.branch.clone(),
        remote: r.remote.clone(),
        added_remote: r.added_remote,
        reused_branch: r.reused_branch,
        tracking: r.tracking,
        start_point: r.start_point.clone(),
        worktree_path: r.worktree_path.clone(),
        journal_entry_ids: r.journal_entry_ids.clone(),
    }
}

/// The identifiers a created branch reports (TS `branchCreated`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BranchCreatedDto {
    /// The branch command's operation id.
    pub op_id: String,
    /// Its journal entry, when journaled.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub journal_entry_id: Option<String>,
}

/// The identifiers of the command that created a branch from an issue.
pub fn branch_created(r: &BranchFromIssueResult) -> BranchCreatedDto {
    let op_id = match &r.created {
        gitaverse_application::BranchFromIssueCreated::Created(c) => c.op_id.clone(),
        gitaverse_application::BranchFromIssueCreated::CheckedOut(c) => c.op_id.clone(),
    };
    BranchCreatedDto {
        op_id,
        journal_entry_id: r.created.journal_entry_id().map(str::to_owned),
    }
}

/// Cuts a diff at `max` characters (UTF-16 code units, as TS counts) and says so. A character
/// that would straddle the limit (an astral character, two code units) is left out, as TS
/// never splits a surrogate pair.
pub fn diff_with_limit(text: &str, max: usize) -> HostingPullDiffResult {
    if js_len(text) <= max {
        return HostingPullDiffResult {
            diff: text.to_owned(),
            truncated: false,
        };
    }
    let mut units = 0;
    let mut end = 0;
    for (at, c) in text.char_indices() {
        let next = units + c.len_utf16();
        if next > max {
            break;
        }
        units = next;
        end = at + c.len_utf8();
    }
    HostingPullDiffResult {
        diff: text.get(..end).unwrap_or_default().to_owned(),
        truncated: true,
    }
}

/// [`diff_with_limit`] at [`MAX_DIFF_CHARS`] (TS `hostingDto.diff(text)`).
pub fn diff(text: &str) -> HostingPullDiffResult {
    diff_with_limit(text, MAX_DIFF_CHARS)
}
