/**
 * `RemoteMatcher`: which of a repository's git remotes are hosted on a known provider, with the
 * account and connection to use for each (F-111), and which remote points at a given hosted
 * repository (PR checkout, fork detection).
 */
import { ok, type AsyncResult, type CallOptions } from '@git-averse/kernel';

import type { Remote } from '../remote/index.js';
import type { RepositorySession } from '../session/index.js';

import { integrationFail } from './internal/support.js';
import type { HostedRepoId, HostingProviderPort } from './ports.js';
import type { HostingAccount, ProviderRegistry } from './registry.js';
import { sameRepo } from './remote-url.js';

/** A git remote resolved to a hosted repository. */
export interface HostedRemote {
  /** The git remote's name. */
  readonly remote: string;
  /** Its fetch URL (redacted). */
  readonly url: string;
  readonly providerId: string;
  readonly repo: HostedRepoId;
  /** `null`: anonymous access. */
  readonly account: HostingAccount | null;
  readonly provider: HostingProviderPort;
}

/** Dependencies of {@link RemoteMatcher}. */
export interface RemoteMatcherDeps {
  readonly registry: ProviderRegistry;
  readonly accounts: { list(o?: CallOptions): AsyncResult<readonly HostingAccount[]> };
  readonly remotes: {
    list(session: RepositorySession, o?: CallOptions): AsyncResult<readonly Remote[]>;
  };
}

/** Remote names tried first for the repository's "home" on the provider. */
const primaryOrder = ['upstream', 'origin'];

/** Matches git remotes to hosting providers and accounts. */
export class RemoteMatcher {
  readonly #deps: RemoteMatcherDeps;

  constructor(deps: RemoteMatcherDeps) {
    this.#deps = deps;
  }

  /** Resolves one URL against `accounts` (no I/O). */
  matchUrl(
    remote: string,
    url: string,
    accounts: readonly HostingAccount[],
  ): HostedRemote | undefined {
    const r = this.#deps.registry.resolve(url, accounts);
    if (r === undefined) return undefined;
    return {
      remote,
      url,
      providerId: r.factory.id,
      repo: r.repo,
      account: r.account,
      provider: r.provider,
    };
  }

  /** Every remote of the repository that is hosted on a known provider, in config order. */
  async match(session: RepositorySession, o?: CallOptions): AsyncResult<readonly HostedRemote[]> {
    const remotes = await this.#deps.remotes.list(session, o);
    if (!remotes.ok) return remotes;
    const accounts = await this.#deps.accounts.list(o);
    if (!accounts.ok) return accounts;
    const out: HostedRemote[] = [];
    for (const r of remotes.value) {
      const url = r.fetchUrl ?? r.pushUrls[0];
      if (url === undefined) continue;
      const m = this.matchUrl(r.name, url, accounts.value);
      if (m !== undefined) out.push(m);
    }
    return ok(out);
  }

  /**
   * The repository's home on the provider: `upstream` (a fork's parent), else `origin`, else
   * the first hosted remote; `preferred` (a remote name) wins when it is hosted.
   *
   * @returns Err with `NotFound` (`reason: 'noHostedRemote'`) when no remote is hosted.
   */
  async primary(
    session: RepositorySession,
    preferred?: string,
    o?: CallOptions,
  ): AsyncResult<HostedRemote> {
    const all = await this.match(session, o);
    if (!all.ok) return all;
    const pick =
      (preferred === undefined ? undefined : all.value.find((r) => r.remote === preferred)) ??
      primaryOrder.map((n) => all.value.find((r) => r.remote === n)).find((r) => r !== undefined) ??
      all.value[0];
    if (pick === undefined) {
      return integrationFail(
        'NotFound',
        'remote.notHosted',
        'No remote of this repository is on a connected hosting service.',
        { reason: 'noHostedRemote' },
      );
    }
    return ok(pick);
  }

  /** The remote that points at `repo`, if any (preferring `origin`/`upstream` on ties). */
  async remoteFor(
    session: RepositorySession,
    repo: HostedRepoId,
    o?: CallOptions,
  ): AsyncResult<HostedRemote | undefined> {
    const all = await this.match(session, o);
    if (!all.ok) return all;
    const hits = all.value.filter((r) => sameRepo(r.repo, repo));
    return ok(
      primaryOrder.map((n) => hits.find((r) => r.remote === n)).find((r) => r !== undefined) ??
        hits[0],
    );
  }
}
