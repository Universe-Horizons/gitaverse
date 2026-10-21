/**
 * M-38 `adapter-hosting-azure` (milestone 0.5, F-108): `HostingProviderPort` for Azure DevOps
 * Services (`dev.azure.com`, legacy `*.visualstudio.com`) and Azure DevOps Server (`baseUrl`),
 * over REST 7.1 through the injected `HttpClientPort`. PAT (Basic) and Entra ID OAuth (Bearer,
 * recognised by its JWT shape) are both accepted from `ProviderContext.token`.
 *
 * Deviations from the plan (minimal, each forced by the dependency rules or by Azure):
 * 1. Port types. `@git-averse/ports` has no hosting ports and this package may not import
 *    `application`, so `hosting-types.ts` is a verbatim local copy of M-33's `ports.ts`
 *    (structurally identical, hence assignable to M-33's `ProviderFactory`). The lead swaps it
 *    for a re-export once the types live in `@git-averse/ports`; the shared contract suite
 *    (`hosting-provider.contract.ts`) is copied the same way.
 * 2. Repository ids are `{ owner: '<organization>/<project>', name }` (`collection/project` on
 *    Server); `createRepo` therefore needs `owner`, and `forks.create` accepts a project name.
 * 3. Azure has no repository description/visibility (the project's applies), no PR assignees
 *    (non-empty `assignees` and the `assignee` filter are `Unsupported`) and no refs that hold a
 *    PR head, so `checkoutRef` is absent; work items back the issues (one assignee, tags as
 *    labels, HTML descriptions converted to text); suggestions in review comments are rendered
 *    as fenced blocks. `uploadSshKey` is `Unsupported` (no public API).
 * 4. The PR diff is assembled locally from iteration changes and file contents (no patch
 *    endpoint exists), capped at 500 files, 2 MiB per file (larger: "Binary files differ") and
 *    32 MiB in total (`PreconditionFailed`, `reason: 'tooLarge'`).
 * 5. Merge completion is asynchronous on Azure; `merge` polls up to about 12 s and returns
 *    `{ merged: false, sha: null }` when the server is still working.
 * 6. Without a token, `currentUser` is `AuthFailed`; other reads try anonymously (public projects).
 */
import type { ProviderFactory } from './hosting-types.js';
import { createAzureProvider } from './provider.js';
import { azureHost, isAzureCloudHost, parseAzureRemotePath } from './remote-path.js';

/** Azure DevOps resource id used as the OAuth scope. */
const azureDevOpsResource = '499b84ac-1321-427f-aa17-267ca6975798';

/** The Azure DevOps provider factory, registered in `ProviderRegistry`. */
export const azureProvider: ProviderFactory = {
  id: 'azure',
  displayName: 'Azure DevOps',
  defaultHosts: [azureHost, 'ssh.dev.azure.com', 'vs-ssh.visualstudio.com'],
  matches: isAzureCloudHost,
  parseRemotePath: parseAzureRemotePath,
  oauth: (host, baseUrl) =>
    baseUrl === undefined && isAzureCloudHost(host)
      ? {
          authorizeUrl: 'https://login.microsoftonline.com/organizations/oauth2/v2.0/authorize',
          tokenUrl: 'https://login.microsoftonline.com/organizations/oauth2/v2.0/token',
          deviceAuthorizationUrl:
            'https://login.microsoftonline.com/organizations/oauth2/v2.0/devicecode',
          scopes: [`${azureDevOpsResource}/.default`, 'offline_access'],
          pkce: true,
        }
      : undefined,
  create: (ctx) => createAzureProvider(ctx),
};

export { createAzureProvider } from './provider.js';
export type { AzureProviderOptions } from './provider.js';
export { parseAzureRemotePath, isAzureCloudHost } from './remote-path.js';
export type { RetryPolicy } from './transport.js';
