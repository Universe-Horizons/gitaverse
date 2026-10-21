/**
 * `createRemoteServices`: every remote facade, the credential flow, proxy, LFS and auto-fetch
 * wired over one executor and one remote port, plus the handlers to register (for the API
 * method group and the host).
 */
import type { AsyncResult, Logger } from '@git-averse/kernel';
import type { ClockPort, FileSystemPort } from '@git-averse/ports';

import type { CommandExecutor, CommandHandler, RunOptions } from '../commands/index.js';
import { CommitService, type CommitRequest } from '../local/index.js';
import type { RepositorySession } from '../session/index.js';

import { AutoFetchScheduler } from './auto-fetch.js';
import { CompositeCommand, type CompositeResult } from './composite.js';
import { CredentialRequestFlow } from './credential-flow.js';
import { remoteHandlers } from './handlers/index.js';
import { NetworkGate, type NetworkRuntime } from './internal/network.js';
import { LfsService } from './lfs-service.js';
import type {
  AskpassStarterPort,
  CredentialStorePort,
  PullMergePort,
  PullRebasePort,
  RemotePort,
} from './ports.js';
import { ProxyService } from './proxy-service.js';
import {
  CloneService,
  FetchService,
  PullService,
  PushService,
  RemoteService,
  type PushRequest,
} from './services.js';

/** Dependencies of {@link createRemoteServices}. */
export interface RemoteServicesDeps {
  readonly executor: CommandExecutor;
  /** The remote engine (`createGitCliRemoteEngine(...).remote` in the host). */
  readonly remote: RemotePort;
  readonly clock: ClockPort;
  readonly logger: Logger;
  /** Edits `.gitattributes` for LFS tracking. */
  readonly fs: FileSystemPort;
  /** Credential prompts of git and ssh (`AskpassBridge` in the host); none: prompts fail. */
  readonly askpass?: AskpassStarterPort;
  /** The user's credential helpers (`GitCredentialStore`), for "Forget all credentials". */
  readonly credentialStore?: CredentialStorePort;
  /** How long a credential prompt waits for the host (default 2 minutes). */
  readonly credentialTimeoutMs?: number;
  /** Merges for diverged pulls (M-29 `MergePort`). */
  readonly merge?: PullMergePort;
  /** Rebases for diverged pulls (M-29 `RebasePort`). */
  readonly rebase?: PullRebasePort;
  /** Network watchdog in ms (engine default when absent). */
  readonly stallTimeoutMs?: number;
  /** Longest auto-fetch backoff (default 60 minutes). */
  readonly autoFetchMaxBackoffMs?: number;
}

/** Every remote facade and the handlers they run. */
export interface RemoteServices {
  readonly remotes: RemoteService;
  readonly fetch: FetchService;
  readonly pull: PullService;
  readonly push: PushService;
  readonly clone: CloneService;
  readonly credentials: CredentialRequestFlow;
  readonly proxy: ProxyService;
  readonly lfs: LfsService;
  readonly autoFetch: AutoFetchScheduler;
  /** Register these on the executor's registry (`registry.register(h)` for each). */
  readonly handlers: readonly CommandHandler[];
  /**
   * Commit, then push (F-052). When the push fails the commit stays (journaled and undoable)
   * and the result is `partial` with the push's error; when the commit fails nothing is pushed
   * and the commit's error is returned.
   */
  commitAndPush(
    session: RepositorySession,
    commit: CommitRequest,
    push?: PushRequest,
    o?: RunOptions,
  ): AsyncResult<CompositeResult>;
  /** Stops auto-fetch and declines pending credential prompts. Idempotent. */
  dispose(): void;
}

/** Builds the remote services. */
export function createRemoteServices(deps: RemoteServicesDeps): RemoteServices {
  const credentials = new CredentialRequestFlow({
    clock: deps.clock,
    logger: deps.logger,
    ...(deps.credentialStore === undefined ? {} : { store: deps.credentialStore }),
    ...(deps.credentialTimeoutMs === undefined ? {} : { timeoutMs: deps.credentialTimeoutMs }),
  });
  const proxy = new ProxyService();
  const network: NetworkRuntime = {
    gate: new NetworkGate(),
    logger: deps.logger,
    askpass: deps.askpass,
    credentials,
    proxy: () => proxy.current(),
    stallTimeoutMs: deps.stallTimeoutMs,
  };
  const base = { executor: deps.executor, remote: deps.remote, network };
  const fetch = new FetchService(base);
  const push = new PushService(base);
  const commits = new CommitService({ executor: deps.executor });
  const autoFetch = new AutoFetchScheduler({
    fetch,
    clock: deps.clock,
    logger: deps.logger,
    ...(deps.autoFetchMaxBackoffMs === undefined
      ? {}
      : { maxBackoffMs: deps.autoFetchMaxBackoffMs }),
  });
  return {
    remotes: new RemoteService(base),
    fetch,
    pull: new PullService(base),
    push,
    clone: new CloneService({ remote: deps.remote, network }),
    credentials,
    proxy,
    lfs: new LfsService({ remote: deps.remote, fs: deps.fs }),
    autoFetch,
    handlers: remoteHandlers({
      remote: deps.remote,
      network,
      merge: deps.merge,
      rebase: deps.rebase,
    }),
    commitAndPush: (session, commit, pushReq = {}, o = {}) => {
      // One operation id per step: the executor refuses a second running op with the same id.
      const { opId, ...rest } = o;
      return new CompositeCommand('commitAndPush', [
        {
          name: 'commit',
          run: () => commits.commit(session, commit, o),
        },
        {
          name: 'push',
          run: () =>
            push.push(
              session,
              pushReq,
              opId === undefined ? rest : { ...rest, opId: `${opId}-push` },
            ),
        },
      ]).run(o.signal === undefined ? {} : { signal: o.signal });
    },
    dispose: () => {
      autoFetch.dispose();
      credentials.dispose();
    },
  };
}
