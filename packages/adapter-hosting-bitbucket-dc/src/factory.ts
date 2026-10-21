/** The `ProviderFactory` of Bitbucket Data Center. */
import type { RetryOptions } from './client.js';
import type { ProviderContext, ProviderFactory } from './ports.js';
import { BitbucketDcProvider, providerId } from './provider.js';
import { parseDcRemotePath } from './urls.js';

/**
 * Builds a Data Center factory; `retry` tunes backoff (tests use tiny delays).
 * Data Center is self-hosted only: no default hosts, no OAuth (access tokens only).
 */
export function createBitbucketDcProvider(retry: Partial<RetryOptions> = {}): ProviderFactory {
  return {
    id: providerId,
    displayName: 'Bitbucket Data Center',
    defaultHosts: [],
    matches: () => false,
    parseRemotePath: parseDcRemotePath,
    create: (ctx: ProviderContext) => new BitbucketDcProvider(ctx, retry),
  };
}

/** The registered factory (`bitbucketDc`). */
export const bitbucketDcProvider: ProviderFactory = createBitbucketDcProvider();
