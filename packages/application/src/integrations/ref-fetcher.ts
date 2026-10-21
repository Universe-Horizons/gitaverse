/**
 * `remotePortRefFetcher`: a `PullRequestRefFetcher` over M-25's `RemotePort.fetch` with an
 * explicit refspec (`+refs/pull/7/head:refs/remotes/origin/pr/7`), for pull requests whose head
 * repository was deleted. Not journaled (it only adds a remote-tracking ref of our own naming)
 * and without the credential prompt bridge: remotes that need a prompt fail with `AuthFailed`.
 */
import { ok, type AsyncResult, type CallOptions } from '@git-averse/kernel';

import type { RemotePort } from '../remote/index.js';
import type { RepositorySession } from '../session/index.js';

import { integrationFail } from './internal/support.js';
import type { PullRequestRefFetcher } from './pull-requests.js';

/** `+<src>:refs/remotes/<remote>/pr/<n>` with a provider PR ref as `<src>`. */
const prRefspec =
  /^\+refs\/(?:pull|merge-requests|pull-requests)\/\d+\/[a-z]+:refs\/remotes\/[^\s:]+\/pr\/\d+$/;

/** Adapts a `RemotePort` (refspecs are restricted to pull request refs). */
export function remotePortRefFetcher(remote: Pick<RemotePort, 'fetch'>): PullRequestRefFetcher {
  return {
    async fetchRef(
      session: RepositorySession,
      remoteName: string,
      refspec: string,
      o?: CallOptions,
    ): AsyncResult<void> {
      if (!prRefspec.test(refspec)) {
        return integrationFail('InvalidArgument', 'pr.refspec', 'Not a pull request refspec.', {
          refspec,
        });
      }
      const op = remote.fetch(session.info, { remotes: [remoteName], refspecs: [refspec] }, o);
      const r = await op.result;
      if (!r.ok) return r;
      try {
        await session.refresh.forceRefresh(['refs'], 'command');
      } catch {
        // The refresh scheduler reports its own failures; the fetch itself succeeded.
      }
      return ok(undefined);
    },
  };
}
