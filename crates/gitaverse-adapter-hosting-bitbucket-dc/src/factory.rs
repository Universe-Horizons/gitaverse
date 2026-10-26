//! The `ProviderFactory` of Bitbucket Data Center (port of `factory.ts`).

use std::sync::Arc;

use gitaverse_ports::{
    HostingProviderPort, ProviderContext, ProviderFactory, RemotePathInput, RemotePathMatch,
};

use crate::client::RetryOptions;
use crate::provider::{BitbucketDcProvider, PROVIDER_ID};
use crate::urls::parse_dc_remote_path;

/// The Data Center factory. Data Center is self-hosted only: no default hosts, no OAuth
/// (access tokens only), and [`matches`](ProviderFactory::matches) is false for every host.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct BitbucketDcFactory {
    retry: RetryOptions,
}

/// Builds a Data Center factory; `retry` tunes backoff (tests use tiny delays).
pub fn create_bitbucket_dc_provider(retry: RetryOptions) -> BitbucketDcFactory {
    BitbucketDcFactory { retry }
}

/// The registered factory (`bitbucketDc`) with the default backoff (TS `bitbucketDcProvider`).
pub fn bitbucket_dc_provider() -> BitbucketDcFactory {
    BitbucketDcFactory::default()
}

impl ProviderFactory for BitbucketDcFactory {
    fn id(&self) -> &str {
        PROVIDER_ID
    }

    fn display_name(&self) -> &'static str {
        "Bitbucket Data Center"
    }

    fn default_hosts(&self) -> &[String] {
        &[]
    }

    fn matches(&self, _host: &str) -> bool {
        false
    }

    fn parse_remote_path(&self, input: &RemotePathInput) -> RemotePathMatch {
        parse_dc_remote_path(input).map_or(RemotePathMatch::NotARepository, RemotePathMatch::Repo)
    }

    fn create(&self, ctx: ProviderContext) -> Arc<dyn HostingProviderPort> {
        Arc::new(BitbucketDcProvider::new(ctx, self.retry))
    }
}
