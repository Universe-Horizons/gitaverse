/** Binds the shared HostingProviderPort contract to the provider over the in-memory Azure. */
import { makeHarness, repo } from './__fixtures__/harness.js';
import { hostingProviderContract } from './hosting-provider.contract.js';

hostingProviderContract('azure over FakeAzure', async () => {
  const h = makeHarness();
  const limited = makeHarness();
  limited.azure.inject(
    () => true,
    () => ({
      status: 429,
      headers: { 'retry-after': '60', 'content-type': 'application/json' },
      body: '{"message":"TF400733: slow down"}',
    }),
    false,
  );
  return {
    provider: h.provider,
    anonymous: h.make({ token: null }),
    badToken: h.make({ token: 'wrong-token' }),
    rateLimited: limited.provider,
    host: 'dev.azure.com',
    login: 'ada@example.com',
    repo,
    missingRepo: { ...repo, name: 'does-not-exist' },
    openPr: 7,
    openIssue: 12,
    mutable: true,
  };
});
