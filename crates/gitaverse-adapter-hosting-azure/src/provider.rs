//! The Azure DevOps `HostingProviderPort` implementation and its factory (port of
//! `provider.ts` and `index.ts`).

use std::collections::HashMap;
use std::fmt;
use std::sync::{Arc, Mutex};

use gitaverse_kernel::{BoxFuture, CallOptions, Result};
use gitaverse_ports::{
    HostedCiStatus, HostedPage, HostedPrTemplate, HostedRepo, HostedRepoId, HostedRepoQuery,
    HostedRepoSpec, HostedSshKey, HostedUser, HostingForks, HostingIssues, HostingProviderPort,
    HostingPullRequests, OAuthEndpoints, ProviderContext, ProviderFactory, RemotePathInput,
    RemotePathMatch,
};

use crate::api::{AzureApi, unsupported};
use crate::remote_path::{
    AZURE_HOST, is_azure_cloud_host, normalize_host_name, parse_azure_remote_path,
};
use crate::transport::RetryPolicy;

/// Runs `$body` (a future using the scope's options `$c`) in the cancellation scope of one
/// public call.
macro_rules! scoped {
    ($api:expr, $opts:expr, |$c:ident| $body:expr) => {{
        let scope = $api.scope($opts)?;
        let $c = scope.opts();
        let result = $body.await;
        scope.finish(result)
    }};
}
pub(crate) use scoped;

/// Options of [`create_azure_provider`] (TS `AzureProviderOptions`, the test hooks).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct AzureProviderOptions {
    /// Retry policy (tests shorten the delays).
    pub retry: RetryPolicy,
}

/// One connection to Azure DevOps Services or Server for one account.
pub struct AzureProvider {
    pub(crate) api: AzureApi,
    own: String,
    own_cloud: bool,
    /// Work item type used for issues, per lower-cased `<collection URL>/<project>`.
    pub(crate) issue_types: Mutex<HashMap<String, String>>,
}

impl fmt::Debug for AzureProvider {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("AzureProvider")
            .field("host", &self.own)
            .field("root", &self.api.root)
            .finish_non_exhaustive()
    }
}

/// Builds a connection to Azure DevOps Services or Server for one account.
pub fn create_azure_provider(
    ctx: &ProviderContext,
    options: AzureProviderOptions,
) -> AzureProvider {
    let own = normalize_host_name(&ctx.host);
    let own_cloud = is_azure_cloud_host(&own) && ctx.base_url.is_none();
    AzureProvider {
        api: AzureApi::new(ctx, options.retry),
        own,
        own_cloud,
        issue_types: Mutex::new(HashMap::new()),
    }
}

impl HostingProviderPort for AzureProvider {
    fn id(&self) -> &'static str {
        "azure"
    }

    fn matches(&self, host: &str) -> bool {
        let h = normalize_host_name(host);
        h == self.own || (self.own_cloud && is_azure_cloud_host(&h))
    }

    fn current_user<'a>(&'a self, opts: &'a CallOptions) -> BoxFuture<'a, Result<HostedUser>> {
        Box::pin(async move {
            scoped!(self.api, opts, |c| async {
                Ok(self.api.connection(&self.api.root, c).await?.user)
            })
        })
    }

    fn repos<'a>(
        &'a self,
        query: &'a HostedRepoQuery,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<HostedPage<HostedRepo>>> {
        Box::pin(async move { scoped!(self.api, opts, |c| self.list_repos(query, c)) })
    }

    fn repo<'a>(
        &'a self,
        id: &'a HostedRepoId,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<HostedRepo>> {
        Box::pin(async move {
            scoped!(self.api, opts, |c| async {
                let loc = self.api.loc(id)?;
                self.fetch_repo(&loc, c).await
            })
        })
    }

    fn forks(&self) -> &dyn HostingForks {
        self
    }

    fn create_repo<'a>(
        &'a self,
        spec: &'a HostedRepoSpec,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<HostedRepo>> {
        Box::pin(async move { scoped!(self.api, opts, |c| self.create_repository(spec, c)) })
    }

    fn pull_requests(&self) -> &dyn HostingPullRequests {
        self
    }

    fn issues(&self) -> &dyn HostingIssues {
        self
    }

    fn ci_status<'a>(
        &'a self,
        repo: &'a HostedRepoId,
        reference: &'a str,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<HostedCiStatus>> {
        Box::pin(async move { scoped!(self.api, opts, |c| self.ci(repo, reference, c)) })
    }

    fn templates<'a>(
        &'a self,
        repo: &'a HostedRepoId,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Vec<HostedPrTemplate>>> {
        Box::pin(async move { scoped!(self.api, opts, |c| self.pr_templates(repo, c)) })
    }

    fn upload_ssh_key<'a>(
        &'a self,
        _title: &'a str,
        _public_key: &'a str,
        _opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<HostedSshKey>> {
        Box::pin(std::future::ready(Err(unsupported(
            "uploadSshKey",
            "Azure DevOps has no public API for SSH keys; add the key in the web portal.",
        ))))
    }
}

/// Azure DevOps resource id used as the OAuth scope.
const AZURE_DEVOPS_RESOURCE: &str = "499b84ac-1321-427f-aa17-267ca6975798";

/// The Azure DevOps provider factory, registered in the provider registry (TS `azureProvider`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AzureProviderFactory {
    default_hosts: Vec<String>,
}

impl AzureProviderFactory {
    /// The factory.
    pub fn new() -> Self {
        Self {
            default_hosts: vec![
                AZURE_HOST.to_owned(),
                "ssh.dev.azure.com".to_owned(),
                "vs-ssh.visualstudio.com".to_owned(),
            ],
        }
    }
}

impl Default for AzureProviderFactory {
    fn default() -> Self {
        Self::new()
    }
}

impl ProviderFactory for AzureProviderFactory {
    fn id(&self) -> &'static str {
        "azure"
    }

    fn display_name(&self) -> &'static str {
        "Azure DevOps"
    }

    fn default_hosts(&self) -> &[String] {
        &self.default_hosts
    }

    fn matches(&self, host: &str) -> bool {
        is_azure_cloud_host(host)
    }

    fn parse_remote_path(&self, input: &RemotePathInput) -> RemotePathMatch {
        parse_azure_remote_path(input)
            .map_or(RemotePathMatch::NotARepository, RemotePathMatch::Repo)
    }

    fn oauth(&self, host: &str, base_url: Option<&str>) -> Option<OAuthEndpoints> {
        if base_url.is_some() || !is_azure_cloud_host(host) {
            return None;
        }
        let login = "https://login.microsoftonline.com/organizations/oauth2/v2.0";
        Some(OAuthEndpoints {
            authorize_url: format!("{login}/authorize"),
            token_url: format!("{login}/token"),
            device_authorization_url: Some(format!("{login}/devicecode")),
            scopes: vec![
                format!("{AZURE_DEVOPS_RESOURCE}/.default"),
                "offline_access".to_owned(),
            ],
            scope_separator: None,
            pkce: Some(true),
        })
    }

    fn create(&self, ctx: ProviderContext) -> Arc<dyn HostingProviderPort> {
        Arc::new(create_azure_provider(&ctx, AzureProviderOptions::default()))
    }
}
