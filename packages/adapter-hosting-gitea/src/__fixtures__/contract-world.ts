/** The data every contract binding of this adapter runs against. */
import type { HostedRepoId } from '../hosting-port.js';

import { FakeGitea } from './fake-gitea.js';
import { goodToken, host } from './harness.js';

export interface ContractWorld {
  readonly world: FakeGitea;
  readonly limited: FakeGitea;
  readonly repo: HostedRepoId;
  readonly missingRepo: HostedRepoId;
  readonly openPr: number;
  readonly openIssue: number;
}

export function contractWorld(): ContractWorld {
  const world = new FakeGitea(host);
  world.addUser('ann', goodToken);
  world.addUser('bob', 'fake-gitea-token-0002');
  const repo = world.addRepo('acme', 'app');
  world.addBranch(repo, 'contract-branch');
  const pr = world.addPull(repo, {
    number: 1,
    title: 'Open one',
    head: { ref: 'feature' },
    user: 'bob',
  });
  world.addPull(repo, { number: 2, title: 'Closed one', state: 'closed', head: { ref: 'old' } });
  repo.statuses.set(pr.head.sha, [{ context: 'ci/build', status: 'success' }]);
  world.addIssue(repo, { number: 3, title: 'An issue' });
  const limited = new FakeGitea(host);
  limited.addUser('ann', goodToken);
  limited.addRepo('acme', 'app');
  limited.rateLimitNext = 60;
  return {
    world,
    limited,
    repo: { host, owner: 'acme', name: 'app' },
    missingRepo: { host, owner: 'acme', name: 'missing' },
    openPr: 1,
    openIssue: 3,
  };
}
