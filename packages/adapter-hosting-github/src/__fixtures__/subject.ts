/** Builds `HostingContractSubject`s over the simulator for the shared provider contract. */
import type { HttpClientPort } from '@git-averse/ports';

import type { HostingContractSubject } from '../hosting-provider.contract.js';

import { BAD_TOKEN, LIMITED_TOKEN, TOKEN, type GithubSimulator } from './github-server.js';
import { makeProvider } from './harness.js';

export interface SubjectOptions {
  readonly host: string;
  readonly baseUrl?: string;
}

/** `connect` returns the HTTP client serving `sim` (direct, or through undici's MockAgent). */
export async function githubSubject(
  sim: GithubSimulator,
  connect: (
    sim: GithubSimulator,
  ) => Promise<{ http: HttpClientPort; dispose?: () => Promise<void> }>,
  o: SubjectOptions,
): Promise<HostingContractSubject> {
  const { http, dispose } = await connect(sim);
  const make = (token: string | null) =>
    makeProvider(http, {
      host: o.host,
      ...(o.baseUrl === undefined ? {} : { baseUrl: o.baseUrl }),
      token,
    }).provider;
  return {
    provider: make(TOKEN),
    anonymous: make(null),
    badToken: make(BAD_TOKEN),
    rateLimited: make(LIMITED_TOKEN),
    host: o.host,
    login: 'octocat',
    repo: { host: o.host, owner: 'acme', name: 'app' },
    missingRepo: { host: o.host, owner: 'acme', name: 'does-not-exist' },
    openPr: 7,
    openIssue: 1,
    mutable: true,
    ...(dispose === undefined ? {} : { dispose }),
  };
}
