/** The Azure DevOps `HostingProviderPort` implementation. */
import { err, ok, type AsyncResult, type CallOptions } from '@git-averse/kernel';

import { AzureApi, unsupported } from './api.js';
import { ciApi } from './ci.js';
import type {
  HostedSshKey,
  HostedUser,
  HostingProviderPort,
  ProviderContext,
} from './hosting-types.js';
import { issueApi } from './issues.js';
import { pullRequestApi } from './pull-requests.js';
import { isAzureCloudHost, normalizeHostName } from './remote-path.js';
import { repoApi } from './repos.js';
import type { RetryPolicy } from './transport.js';

/** Test hooks of {@link createAzureProvider}. */
export interface AzureProviderOptions {
  /** Retry policy (tests shorten the delays). */
  readonly retry?: RetryPolicy;
}

/** Builds a connection to Azure DevOps Services or Server for one account. */
export function createAzureProvider(
  ctx: ProviderContext,
  options: AzureProviderOptions = {},
): HostingProviderPort {
  const api = new AzureApi(ctx, options.retry);
  const own = normalizeHostName(ctx.host);
  const ownCloud = isAzureCloudHost(own) && ctx.baseUrl === undefined;
  const { repos, repo, forks, createRepo } = repoApi(api);
  const { ciStatus, templates } = ciApi(api);

  const currentUser = (o?: CallOptions): AsyncResult<HostedUser> =>
    api.scope(o, async (c) => {
      const conn = await api.connection(api.root, c);
      return conn.ok ? ok(conn.value.user) : conn;
    });

  const uploadSshKey = (): AsyncResult<HostedSshKey> =>
    Promise.resolve(
      err(
        unsupported(
          'uploadSshKey',
          'Azure DevOps has no public API for SSH keys; add the key in the web portal.',
        ),
      ),
    );

  return {
    id: 'azure',
    matches: (host) => {
      const h = normalizeHostName(host);
      return h === own || (ownCloud && isAzureCloudHost(h));
    },
    currentUser,
    repos,
    repo,
    forks,
    createRepo,
    pullRequests: pullRequestApi(api),
    issues: issueApi(api),
    ciStatus,
    templates,
    uploadSshKey,
  };
}
