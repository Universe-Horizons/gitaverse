/** Composition of the remote engine (Adapter over the git CLI for {@link RemotePort}). */
import type { RepositoryInfo } from '@git-averse/domain';
import type { AsyncResult, CallOptions } from '@git-averse/kernel';

import { clone } from './clone.js';
import { fetch } from './fetch.js';
import { RemoteContext, type GitCliRemoteEngineDeps } from './internal/context.js';
import { lfsStatus } from './lfs.js';
import { lsRemote } from './ls-remote.js';
import { push } from './push.js';
import { RemotesCli } from './remotes.js';
import type {
  CloneOptions,
  CloneResult,
  FetchOptions,
  FetchResult,
  LfsStatus,
  LsRemoteOptions,
  LsRemoteResult,
  NetworkOperation,
  NetworkOptions,
  PushOptions,
  PushResult,
  Remote,
  RemoteAddOptions,
  RemoteEngine,
  RemotePort,
  RemoteSetUrlOptions,
} from './types.js';

/** {@link RemotePort} over the git CLI. */
class RemoteCli implements RemotePort {
  readonly #ctx: RemoteContext;
  readonly #remotes: RemotesCli;

  constructor(ctx: RemoteContext) {
    this.#ctx = ctx;
    this.#remotes = new RemotesCli(ctx);
  }

  list(repo: RepositoryInfo, o?: CallOptions): AsyncResult<readonly Remote[]> {
    return this.#remotes.list(repo, o);
  }

  add(repo: RepositoryInfo, opts: RemoteAddOptions, o?: CallOptions): AsyncResult<Remote> {
    return this.#remotes.add(repo, opts, o);
  }

  remove(repo: RepositoryInfo, name: string, o?: CallOptions): AsyncResult<void> {
    return this.#remotes.remove(repo, name, o);
  }

  rename(repo: RepositoryInfo, from: string, to: string, o?: CallOptions): AsyncResult<Remote> {
    return this.#remotes.rename(repo, from, to, o);
  }

  setUrl(
    repo: RepositoryInfo,
    name: string,
    url: string,
    opts?: RemoteSetUrlOptions,
    o?: CallOptions,
  ): AsyncResult<Remote> {
    return this.#remotes.setUrl(repo, name, url, opts, o);
  }

  lsRemote(
    repo: RepositoryInfo | null,
    remoteOrUrl: string,
    o?: LsRemoteOptions,
  ): AsyncResult<LsRemoteResult> {
    return lsRemote(this.#ctx, repo, remoteOrUrl, o);
  }

  fetch(
    repo: RepositoryInfo,
    opts: FetchOptions,
    o?: NetworkOptions,
  ): NetworkOperation<FetchResult> {
    return fetch(this.#ctx, repo, opts, o);
  }

  push(repo: RepositoryInfo, opts: PushOptions, o?: NetworkOptions): NetworkOperation<PushResult> {
    return push(this.#ctx, repo, opts, o);
  }

  clone(
    url: string,
    dest: string,
    opts?: CloneOptions,
    o?: NetworkOptions,
  ): NetworkOperation<CloneResult> {
    return clone(this.#ctx, url, dest, opts, o);
  }

  lfsStatus(repo: RepositoryInfo, o?: CallOptions): AsyncResult<LfsStatus> {
    return lfsStatus(this.#ctx, repo, o);
  }
}

/**
 * Creates the git CLI remote engine. It shares the installation, executor and file system of
 * the read and write engines; network commands run with cancellation class `kill`, a stall
 * watchdog and the stale lock policy, and close the repository's `cat-file` pools first where
 * `deps.poolDisposal` says so (default: on Windows).
 */
export function createGitCliRemoteEngine(deps: GitCliRemoteEngineDeps): RemoteEngine {
  return Object.freeze({ remote: new RemoteCli(new RemoteContext(deps)) });
}
