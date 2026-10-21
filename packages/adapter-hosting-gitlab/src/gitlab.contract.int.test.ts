/**
 * The shared HostingProviderPort contract against recorded-shape GitLab fixtures served by an
 * undici MockAgent (no network), for gitlab.com and a self-managed instance with a relative URL
 * root and a non-default port.
 */
import { ok, secret } from '@git-averse/kernel';
import { FakeClock, RecordingLogger } from '@git-averse/testing';

import { badToken, rateLimitedToken, recordedGitlab } from './__fixtures__/recorded-gitlab.js';
import { UndiciHttpClient } from './__fixtures__/undici-http-client.js';
import {
  hostingProviderContract,
  type HostingContractSubject,
} from './hosting-provider.contract.js';

import { gitlabProvider } from './index.js';

const goodToken = 'glpat-FAKE-good-token';

function binding(
  host: string,
  origin: string,
  root: string,
): () => Promise<HostingContractSubject> {
  return () => {
    const agent = recordedGitlab({ origin, root, token: goodToken });
    const http = new UndiciHttpClient(agent);
    const connect = (token: string | null) =>
      gitlabProvider.create({
        http,
        clock: new FakeClock(),
        logger: new RecordingLogger(),
        host,
        ...(root === '' ? {} : { baseUrl: `${origin}${root}` }),
        token: () => Promise.resolve(ok(token === null ? null : secret(token))),
      });
    const repoHost = host;
    return Promise.resolve({
      provider: connect(goodToken),
      anonymous: connect(null),
      badToken: connect(badToken),
      rateLimited: connect(rateLimitedToken),
      host,
      login: 'ann',
      repo: { host: repoHost, owner: 'acme/platform', name: 'app' },
      missingRepo: { host: repoHost, owner: 'acme/platform', name: 'missing' },
      openPr: 7,
      openIssue: 3,
      dispose: () => agent.close(),
    });
  };
}

hostingProviderContract('gitlab.com (recorded)', binding('gitlab.com', 'https://gitlab.com', ''));
hostingProviderContract(
  'self-managed with relative URL root (recorded)',
  binding('git.corp.example:8443', 'https://git.corp.example:8443', '/gitlab'),
);
