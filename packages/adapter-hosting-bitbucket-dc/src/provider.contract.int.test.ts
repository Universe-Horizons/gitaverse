/** The shared HostingProviderPort contract against the fake Data Center served through undici. */
import { harness, host, seed, token } from './__fixtures__/harness.js';
import { hostingProviderContract } from './hosting-provider.contract.js';

hostingProviderContract('bitbucket data center (MockAgent, /bitbucket prefix)', () => {
  const h = harness();
  const { repo } = seed(h.server);
  const limited = harness();
  seed(limited.server);
  limited.server.rateLimit(60, 1, /pull-requests/);
  return Promise.resolve({
    provider: h.provider(token, { baseDelayMs: 1 }),
    anonymous: h.provider(null),
    badToken: h.provider('fake-wrong-token'),
    rateLimited: limited.provider(token, { maxAttempts: 1 }),
    host,
    login: 'ann',
    repo,
    missingRepo: { host, owner: 'PRJ', name: 'missing' },
    openPr: 1,
    openIssue: 1,
    mutable: true,
    issues: 'none',
  });
});
