//! `remote_port_ref_fetcher` (port of `integrations/ref-fetcher.ts`): a
//! [`PullRequestRefFetcher`] over `RemotePort::fetch` with an explicit refspec
//! (`+refs/pull/7/head:refs/remotes/origin/pr/7`), for pull requests whose head repository was
//! deleted. Not journaled (it only adds a remote-tracking ref of our own naming) and without the
//! credential prompt bridge: remotes that need a prompt fail with `AuthFailed`.

use std::sync::Arc;

use gitaverse_app_session::{RefreshCause, RepositorySession};
use gitaverse_domain::ChangeArea;
use gitaverse_kernel::{BoxFuture, CallOptions, ErrorCode, Result};
use gitaverse_ports::{FetchOptions, FetchRemotes, NetworkOptions, RemotePort};

use crate::pull_requests::PullRequestRefFetcher;
use crate::support::{integration_error, is_js_space};

fn digits(s: &str) -> bool {
    !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit())
}

/// `^\+refs/(?:pull|merge-requests|pull-requests)/\d+/[a-z]+:refs/remotes/[^\s:]+/pr/\d+$`.
fn is_pr_refspec(refspec: &str) -> bool {
    let Some(rest) = refspec.strip_prefix("+refs/") else {
        return false;
    };
    let Some((src, dst)) = rest.split_once(':') else {
        return false;
    };
    let mut parts = src.splitn(3, '/');
    let (Some(kind), Some(number), Some(what)) = (parts.next(), parts.next(), parts.next()) else {
        return false;
    };
    if !matches!(kind, "pull" | "merge-requests" | "pull-requests")
        || !digits(number)
        || what.is_empty()
        || !what.bytes().all(|b| b.is_ascii_lowercase())
    {
        return false;
    }
    let Some(dst) = dst.strip_prefix("refs/remotes/") else {
        return false;
    };
    let Some(pr) = dst.rfind("/pr/") else {
        return false;
    };
    let (remote, n) = (&dst[..pr], &dst[pr + 4..]);
    !remote.is_empty() && !remote.contains(|c: char| c == ':' || is_js_space(c)) && digits(n)
}

struct RemotePortRefFetcher {
    remote: Arc<dyn RemotePort>,
}

/// Adapts a `RemotePort` (refspecs are restricted to pull request refs).
pub fn remote_port_ref_fetcher(remote: Arc<dyn RemotePort>) -> Arc<dyn PullRequestRefFetcher> {
    Arc::new(RemotePortRefFetcher { remote })
}

impl PullRequestRefFetcher for RemotePortRefFetcher {
    fn fetch_ref<'a>(
        &'a self,
        session: &'a RepositorySession,
        remote: &'a str,
        refspec: &'a str,
        o: &'a CallOptions,
    ) -> BoxFuture<'a, Result<()>> {
        Box::pin(async move {
            if !is_pr_refspec(refspec) {
                return Err(integration_error(
                    ErrorCode::InvalidArgument,
                    "integration.pr.refspec",
                    "Not a pull request refspec.",
                )
                .with_detail("refspec", refspec));
            }
            let fetch = FetchOptions {
                remotes: FetchRemotes::Names(vec![remote.to_owned()]),
                refspecs: vec![refspec.to_owned()],
                ..FetchOptions::default()
            };
            let op = self
                .remote
                .fetch(&session.info, &fetch, &NetworkOptions::default(), o);
            op.result.await?;
            // The refresh scheduler reports its own failures; the fetch itself succeeded.
            session
                .refresh
                .force_refresh(&[ChangeArea::Refs], RefreshCause::Command)
                .await;
            Ok(())
        })
    }
}

#[cfg(test)]
mod tests {
    use super::is_pr_refspec;

    #[test]
    fn pull_request_refspecs_are_recognised() {
        for ok in [
            "+refs/pull/7/head:refs/remotes/origin/pr/7",
            "+refs/merge-requests/3/head:refs/remotes/up/pr/3",
            "+refs/pull-requests/12/from:refs/remotes/a/b/pr/12",
        ] {
            assert!(is_pr_refspec(ok), "{ok}");
        }
        for bad in [
            "+refs/heads/*:refs/heads/*",
            "refs/pull/1/head:refs/heads/main",
            "--upload-pack=evil",
            "+refs/pull/1/head:refs/remotes/o/pr/1 x",
            "+refs/pull/x/head:refs/remotes/o/pr/1",
            "+refs/pull/1/HEAD:refs/remotes/o/pr/1",
            "+refs/pull/1/head:refs/remotes//pr/1",
            "+refs/pull/1/head:refs/remotes/o:x/pr/1",
            "+refs/pull/1/head:refs/remotes/o/pr/",
        ] {
            assert!(!is_pr_refspec(bad), "{bad}");
        }
    }
}
