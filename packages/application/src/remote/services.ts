/**
 * The remote facades: `RemoteService` (F-079), `FetchService` (F-073, F-082), `PullService`
 * (F-075), `PushService` (F-076–F-078) and `CloneService` (F-072). Mutations of the repository
 * run through the command pipeline (lock, journal, events); the fetch transfer itself runs
 * outside the write lock (see `FetchService`).
 */
import { parseRefName, type Ref } from '@git-averse/domain';
import {
  ok,
  type AsyncResult,
  type CallOptions,
  type Logger,
  type Result,
} from '@git-averse/kernel';

import type {
  CommandExecutor,
  CommandResult,
  CommandSpec,
  RunOptions,
  Warning,
} from '../commands/index.js';
import type { RepositorySession } from '../session/index.js';

import { publicChanges } from './handlers/network-step.js';
import { runNetwork, withNetworkOptions, type NetworkRuntime } from './internal/network.js';
import {
  branchShortName,
  isValidRemoteName,
  readBranch,
  readConfig,
  readHead,
  remoteFail,
} from './internal/support.js';
import type {
  CloneOptions,
  CloneResult,
  FetchOptions,
  LsRemoteResult,
  ProgressEvent,
  RefChange,
  Remote,
  RemotePort,
} from './ports.js';
import type {
  PullMode,
  PullParams,
  PullResult,
  PushOutcome,
  PushParams,
  PushRefsOutcome,
  RemoteCommandKind,
  RemoteCommandParams,
  RemoteCommandResults,
  RemoteRemoveResult,
  RemoteSetUrlResult,
} from './types.js';

/** Dependencies of the facades. */
export interface RemoteServiceDeps {
  readonly executor: CommandExecutor;
  readonly remote: RemotePort;
  readonly network: NetworkRuntime;
}

/** Call options of network facades: progress of the transfer, as git reports it. */
export interface NetworkCallOptions extends RunOptions {
  /** Receives git's progress meters and messages (throttle at the API boundary). */
  readonly onProgress?: (e: ProgressEvent) => void;
}

abstract class RemoteFacade {
  protected readonly deps: RemoteServiceDeps;

  constructor(deps: RemoteServiceDeps) {
    this.deps = deps;
  }

  protected get logger(): Logger {
    return this.deps.network.logger;
  }

  protected async run<K extends RemoteCommandKind>(
    session: RepositorySession,
    type: K,
    params: RemoteCommandParams[K],
    o?: RunOptions,
  ): AsyncResult<CommandResult<RemoteCommandResults[K]>> {
    // The remote kinds are outside the pipeline's closed `CommandKind` union (index.ts,
    // deviation 2); the executor looks handlers up by the kind string.
    const spec = { type, params } as unknown as CommandSpec;
    const r = await this.deps.executor.run(session, spec, o);
    // The value was produced by the handler registered for `type` (`remoteHandlers`).
    return r as Result<CommandResult<RemoteCommandResults[K]>>;
  }
}

function invalidRemote(name: string): Result<never> {
  return remoteFail('InvalidArgument', 'remote.invalidName', 'This is not a valid remote name.', {
    name,
  });
}

/** Remotes: list, add, remove, rename, change URLs, list a remote's refs (F-079). */
export class RemoteService extends RemoteFacade {
  /** Remotes in configuration order (URLs redacted). */
  list(session: RepositorySession, o?: CallOptions): AsyncResult<readonly Remote[]> {
    return this.deps.remote.list(session.info, o);
  }

  /**
   * Adds a remote (undoable).
   *
   * @returns Err with `PreconditionFailed` (`reason: 'alreadyExists'`), `InvalidArgument` for a
   * bad name or a URL with credentials.
   */
  add(
    session: RepositorySession,
    req: { readonly name: string; readonly url: string; readonly noTags?: boolean },
    o?: RunOptions,
  ): AsyncResult<CommandResult<Remote>> {
    return this.run(
      session,
      'remote.add',
      { name: req.name, url: req.url, noTags: req.noTags ?? false },
      o,
    );
  }

  /** Removes a remote with its remote-tracking refs (undoable: both come back). */
  remove(
    session: RepositorySession,
    name: string,
    o?: RunOptions,
  ): AsyncResult<CommandResult<RemoteRemoveResult>> {
    return this.run(session, 'remote.remove', { name }, o);
  }

  /** Renames a remote (git moves its refs and upstream settings; undoable). */
  rename(
    session: RepositorySession,
    from: string,
    to: string,
    o?: RunOptions,
  ): AsyncResult<CommandResult<Remote>> {
    return this.run(session, 'remote.rename', { from, to }, o);
  }

  /** Changes the fetch URL, or the push URL with `push` (undoable). */
  setUrl(
    session: RepositorySession,
    name: string,
    url: string,
    opts: { readonly push?: boolean } = {},
    o?: RunOptions,
  ): AsyncResult<CommandResult<RemoteSetUrlResult>> {
    return this.run(session, 'remote.setUrl', { name, url, push: opts.push ?? false }, o);
  }

  /**
   * The refs a remote advertises (`git ls-remote`), by remote name in `session`, or by URL
   * (`session` may be `null`). Credential prompts go through the credential flow.
   */
  lsRemote(
    session: RepositorySession | null,
    remoteOrUrl: string,
    o: CallOptions & {
      readonly heads?: boolean;
      readonly tags?: boolean;
      readonly patterns?: readonly string[];
    } = {},
  ): AsyncResult<LsRemoteResult> {
    return withNetworkOptions(
      this.deps.network,
      {
        operation: 'lsRemote',
        ...(session === null ? {} : { repoId: session.id }),
        signal: o.signal,
        priority: o.priority,
      },
      (no) =>
        this.deps.remote.lsRemote(session?.info ?? null, remoteOrUrl, {
          ...no,
          ...(o.heads === undefined ? {} : { heads: o.heads }),
          ...(o.tags === undefined ? {} : { tags: o.tags }),
          ...(o.patterns === undefined ? {} : { patterns: o.patterns }),
        }),
    );
  }
}

/** Input of {@link FetchService.fetch}. */
export interface FetchRequest {
  /** Remote names, or every remote (default). */
  readonly remotes?: readonly string[] | 'all';
  /** Delete stale remote-tracking refs (F-082); default: `fetch.prune` / `remote.<n>.prune`. */
  readonly prune?: boolean;
  readonly pruneTags?: boolean;
  readonly tags?: boolean;
  readonly depth?: number;
  readonly unshallow?: boolean;
}

/** Call options of {@link FetchService.fetch}. */
export interface FetchCallOptions extends NetworkCallOptions {
  /**
   * Journal the ref changes as an undoable `fetch` entry (default true). Auto-fetch passes
   * false so background fetches do not fill the undo history.
   */
  readonly record?: boolean;
}

/** What a fetch did. */
export interface FetchOutcome {
  readonly remotes: readonly string[] | 'all';
  /** Local refs the fetch created, moved or deleted (our own refs excluded). */
  readonly updates: readonly RefChange[];
  /** The undo journal entry, when recorded. */
  readonly journalEntryId?: string;
  /** `fetch.notRecorded` when the changes could not be journaled (the fetch still happened). */
  readonly warnings: readonly Warning[];
}

/**
 * Fetches remotes (F-073, F-082).
 *
 * The transfer runs outside the repository's write lock, so reads (graph, diffs, status) are
 * never blocked by a slow network: only `git fetch` itself touches the refs, atomically per ref.
 * Fetches of one repository are serialised (`NetworkGate`). Afterwards, the ref changes are
 * journaled as a short `fetch` command (inside the lock) whose undo moves them back.
 */
export class FetchService extends RemoteFacade {
  /**
   * Fetches.
   *
   * @returns the ref changes; Err with `InvalidArgument` for a bad remote name or depth,
   * `NotFound` for an unknown remote, `AuthFailed`, `Timeout` (`networkStalled`), `Cancelled`
   * (git is killed; refs it already moved stay moved, which a later fetch completes).
   */
  async fetch(
    session: RepositorySession,
    req: FetchRequest = {},
    o: FetchCallOptions = {},
  ): AsyncResult<FetchOutcome> {
    const remotes = req.remotes ?? 'all';
    if (remotes !== 'all') {
      if (remotes.length === 0) {
        return remoteFail('InvalidArgument', 'fetch.noRemotes', 'Choose at least one remote.');
      }
      for (const r of remotes) if (!isValidRemoteName(r)) return invalidRemote(r);
    }
    if (req.depth !== undefined && (!Number.isSafeInteger(req.depth) || req.depth < 1)) {
      return remoteFail(
        'InvalidArgument',
        'fetch.invalidDepth',
        'The depth must be a positive integer.',
      );
    }
    const opts: FetchOptions = {
      remotes,
      ...(req.prune === undefined ? {} : { prune: req.prune }),
      ...(req.pruneTags === undefined ? {} : { pruneTags: req.pruneTags }),
      ...(req.tags === undefined ? {} : { tags: req.tags }),
      ...(req.depth === undefined ? {} : { depth: req.depth }),
      ...(req.unshallow === undefined ? {} : { unshallow: req.unshallow }),
    };
    const net = this.deps.network;
    const fetched = await net.gate.run(session.id, o.signal, () =>
      runNetwork(
        net,
        {
          operation: 'fetch',
          repoId: session.id,
          signal: o.signal,
          priority: o.priority,
          onProgress: o.onProgress,
        },
        (no) => this.deps.remote.fetch(session.info, opts, no),
      ),
    );
    if (!fetched.ok) {
      // A killed fetch may have moved some refs already; let the read models catch up.
      await this.#refresh(session);
      return fetched;
    }
    const updates = publicChanges(fetched.value.updates);
    if (updates.length === 0) return ok({ remotes, updates, warnings: [] });
    if (o.record === false) {
      await this.#refresh(session);
      return ok({ remotes, updates, warnings: [] });
    }
    const recorded = await this.run(
      session,
      'fetch',
      { remotes, updates },
      {
        ...(o.opId === undefined ? {} : { opId: o.opId }),
        ...(o.priority === undefined ? {} : { priority: o.priority }),
      },
    );
    if (recorded.ok) {
      return ok({
        remotes,
        updates,
        ...(recorded.value.journalEntryId === undefined
          ? {}
          : { journalEntryId: recorded.value.journalEntryId }),
        warnings: recorded.value.warnings,
      });
    }
    this.logger.warn('fetch not recorded', { code: recorded.error.code });
    await this.#refresh(session);
    return ok({
      remotes,
      updates,
      warnings: [
        {
          code: 'fetch.notRecorded',
          message: {
            key: 'remote.fetch.notRecorded',
            fallback: 'The fetch succeeded but cannot be undone.',
          },
          details: { reason: recorded.error.code },
        },
      ],
    });
  }

  async #refresh(session: RepositorySession): Promise<void> {
    try {
      await session.refresh.forceRefresh(['refs'], 'command');
    } catch (e: unknown) {
      // The refresh scheduler reports its own read failures as events; a throw is a defect.
      this.logger.error('refresh after fetch failed', { error: e });
    }
  }
}

/** The checked-out branch with its ref (`DetachedHead` / unborn otherwise). */
async function currentBranch(session: RepositorySession, o?: CallOptions): AsyncResult<Ref> {
  const scope = { session, engine: session.engine, signal: o?.signal };
  const head = await readHead(scope);
  if (!head.ok) return head;
  if (head.value.kind === 'detached' || head.value.ref === undefined) {
    return remoteFail(
      'DetachedHead',
      'branch.detached',
      'HEAD is detached; check out a branch first.',
    );
  }
  if (head.value.kind === 'unborn') {
    return remoteFail('PreconditionFailed', 'branch.unborn', 'The branch has no commits yet.', {
      reason: 'unbornBranch',
    });
  }
  const ref = await readBranch(scope, head.value.ref);
  if (!ref.ok) return ref;
  if (ref.value === null) {
    return remoteFail('NotFound', 'branch.notFound', 'The checked-out branch does not exist.');
  }
  return ok(ref.value);
}

/** Input of {@link PullService.pull}. */
export interface PullRequest {
  /** Default `auto` (from `branch.<name>.rebase`, `pull.rebase`, `pull.ff`). */
  readonly mode?: PullMode;
  /** Rebase with autostash (default true). */
  readonly autostash?: boolean;
}

/** Pulls the checked-out branch from its upstream (F-075). */
export class PullService extends RemoteFacade {
  /**
   * Fetches the upstream's remote and integrates the upstream (undoable).
   *
   * @returns the outcome (`status: 'conflicts'` leaves a merge or rebase in progress); Err with
   * `DetachedHead`, `PreconditionFailed` (`reason: 'noUpstream' | 'unbornBranch'`),
   * `NonFastForward` (`ff-only` and diverged), `WouldOverwrite` (local changes in the way),
   * `Unsupported` (diverged and no merge/rebase port), network errors of the fetch.
   */
  async pull(
    session: RepositorySession,
    req: PullRequest = {},
    o?: RunOptions,
  ): AsyncResult<CommandResult<PullResult>> {
    const branch = await currentBranch(session, o);
    if (!branch.ok) return branch;
    const b = branch.value;
    if (b.upstream === undefined || b.upstreamRemote === undefined) {
      return remoteFail(
        'PreconditionFailed',
        'pull.noUpstream',
        'The branch {branch} has no upstream to pull from.',
        { reason: 'noUpstream', branch: branchShortName(b.name) },
      );
    }
    const params: PullParams = {
      mode: req.mode ?? 'auto',
      autostash: req.autostash ?? true,
      branch: b.name,
      remote: b.upstreamRemote,
      upstream: b.upstream,
    };
    return this.run(session, 'pull', params, o);
  }
}

/** Input of {@link PushService.push}. */
export interface PushRequest {
  /** Branch to push (short or full name); default the checked-out branch. */
  readonly branch?: string;
  /** `lease`: force push with `--force-with-lease` (offered after a non-fast-forward). */
  readonly force?: 'lease' | false;
  /** The remote value the user saw (lease); default the remote-tracking ref. */
  readonly expect?: string | null;
  /**
   * Upstream creation (F-076): `{ remote, branch }` pushes there and records it as upstream;
   * `true` uses the default remote and the same branch name.
   */
  readonly setUpstream?: boolean | { readonly remote: string; readonly branch: string };
  readonly followTags?: boolean;
  readonly noVerify?: boolean;
}

/** Pushes branches and tags and deletes remote refs (F-076–F-078). */
export class PushService extends RemoteFacade {
  /**
   * Pushes one branch.
   *
   * @returns the per-ref outcome; Err with `PreconditionFailed` (`reason: 'noUpstream'`, with
   * `details.suggestedRemote`, `suggestedBranch` and `remotes` for the upstream prompt),
   * `NonFastForward` (`details.suggestion: 'forceWithLease'`, `details.expect`), `StaleInfo`
   * (the lease failed: fetch first), `HookRejected`, `AuthFailed`, network errors.
   */
  async push(
    session: RepositorySession,
    req: PushRequest = {},
    o?: RunOptions,
  ): AsyncResult<CommandResult<PushOutcome>> {
    const resolved = await this.resolve(session, req, o);
    if (!resolved.ok) return resolved;
    return this.run(session, 'push', resolved.value, o);
  }

  /** Pushes tags (`'all'` or names / full refs) to `remote` (default: the default remote). */
  async pushTags(
    session: RepositorySession,
    req: { readonly remote?: string; readonly tags: readonly string[] | 'all' },
    o?: RunOptions,
  ): AsyncResult<CommandResult<PushRefsOutcome>> {
    const remote = await this.#remoteOrDefault(session, req.remote, null, o);
    if (!remote.ok) return remote;
    const tags =
      req.tags === 'all'
        ? 'all'
        : req.tags.map((t) => (t.startsWith('refs/tags/') ? t : `refs/tags/${t}`));
    return this.run(session, 'push.tags', { remote: remote.value, tags }, o);
  }

  /** Deletes branches/tags on the remote (full ref names, or `branches`/`tags` short names). */
  deleteRemoteRefs(
    session: RepositorySession,
    req: {
      readonly remote: string;
      readonly branches?: readonly string[];
      readonly tags?: readonly string[];
    },
    o?: RunOptions,
  ): AsyncResult<CommandResult<PushRefsOutcome>> {
    const refs = [
      ...(req.branches ?? []).map((b) => (b.startsWith('refs/heads/') ? b : `refs/heads/${b}`)),
      ...(req.tags ?? []).map((t) => (t.startsWith('refs/tags/') ? t : `refs/tags/${t}`)),
    ];
    return this.run(session, 'push.delete', { remote: req.remote, refs }, o);
  }

  /**
   * Resolves what `push` would do (remote, remote branch, lease), without pushing: the host
   * uses it to pre-fill the upstream prompt.
   */
  async resolve(
    session: RepositorySession,
    req: PushRequest,
    o?: CallOptions,
  ): AsyncResult<PushParams> {
    const scope = { session, engine: session.engine, signal: o?.signal };
    let ref: Ref;
    if (req.branch === undefined) {
      const current = await currentBranch(session, o);
      if (!current.ok) return current;
      ref = current.value;
    } else {
      const full = req.branch.startsWith('refs/heads/') ? req.branch : `refs/heads/${req.branch}`;
      if (!parseRefName(full).ok) {
        return remoteFail(
          'InvalidArgument',
          'push.invalidBranch',
          'This is not a valid branch name.',
          {
            branch: req.branch,
          },
        );
      }
      const found = await readBranch(scope, full);
      if (!found.ok) return found;
      if (found.value === null) {
        return remoteFail('NotFound', 'push.noBranch', 'The branch {branch} does not exist.', {
          branch: req.branch,
        });
      }
      ref = found.value;
    }
    const short = branchShortName(ref.name);
    const common = {
      branch: ref.name,
      force: req.force ?? false,
      ...(req.expect === undefined ? {} : { expect: req.expect }),
      followTags: req.followTags ?? false,
      noVerify: req.noVerify ?? false,
    } as const;
    if (typeof req.setUpstream === 'object') {
      const target = req.setUpstream;
      if (!isValidRemoteName(target.remote)) return invalidRemote(target.remote);
      const remoteBranch = target.branch.startsWith('refs/heads/')
        ? target.branch
        : `refs/heads/${target.branch}`;
      if (!parseRefName(remoteBranch).ok) {
        return remoteFail(
          'InvalidArgument',
          'push.invalidBranch',
          'This is not a valid branch name.',
          {
            branch: target.branch,
          },
        );
      }
      const listed = await this.deps.remote.list(session.info, o);
      if (!listed.ok) return listed;
      if (!listed.value.some((r) => r.name === target.remote)) {
        return remoteFail('NotFound', 'remote.notFound', 'There is no remote named {name}.', {
          name: target.remote,
        });
      }
      return ok({ ...common, remote: target.remote, remoteBranch, setUpstream: true });
    }
    if (
      ref.upstream !== undefined &&
      ref.upstreamRemote !== undefined &&
      ref.upstreamRemote !== '.'
    ) {
      const merge = await readConfig(scope, `branch.${short}.merge`);
      if (!merge.ok) return merge;
      const prefix = `refs/remotes/${ref.upstreamRemote}/`;
      const remoteBranch =
        merge.value?.startsWith('refs/heads/') === true
          ? merge.value
          : `refs/heads/${ref.upstream.startsWith(prefix) ? ref.upstream.slice(prefix.length) : short}`;
      return ok({
        ...common,
        remote: ref.upstreamRemote,
        remoteBranch,
        setUpstream: req.setUpstream === true,
      });
    }
    const fallback = await this.#remoteOrDefault(session, undefined, short, o);
    if (req.setUpstream === true && fallback.ok) {
      return ok({ ...common, remote: fallback.value, remoteBranch: ref.name, setUpstream: true });
    }
    const listed = await this.deps.remote.list(session.info, o);
    if (!listed.ok) return listed;
    if (req.setUpstream === true && !fallback.ok) return fallback;
    return remoteFail(
      'PreconditionFailed',
      'push.noUpstream',
      'The branch {branch} has no upstream. Choose a remote and a branch name to push to.',
      {
        reason: 'noUpstream',
        branch: short,
        suggestedRemote: fallback.ok ? fallback.value : '',
        suggestedBranch: short,
        remotes: listed.value.map((r) => r.name),
      },
    );
  }

  /**
   * `remote` when given, else `branch.<b>.pushRemote`, `remote.pushDefault`, the only remote,
   * or `origin`; `NotFound` when none applies.
   */
  async #remoteOrDefault(
    session: RepositorySession,
    remote: string | undefined,
    branch: string | null,
    o?: CallOptions,
  ): AsyncResult<string> {
    if (remote !== undefined) return isValidRemoteName(remote) ? ok(remote) : invalidRemote(remote);
    const scope = { session, engine: session.engine, signal: o?.signal };
    const listed = await this.deps.remote.list(session.info, o);
    if (!listed.ok) return listed;
    const names = listed.value.map((r) => r.name);
    const candidates: string[] = [];
    if (branch !== null) {
      const pushRemote = await readConfig(scope, `branch.${branch}.pushRemote`);
      if (!pushRemote.ok) return pushRemote;
      if (pushRemote.value !== null) candidates.push(pushRemote.value);
    }
    const pushDefault = await readConfig(scope, 'remote.pushDefault');
    if (!pushDefault.ok) return pushDefault;
    if (pushDefault.value !== null) candidates.push(pushDefault.value);
    if (names.length === 1 && names[0] !== undefined) candidates.push(names[0]);
    candidates.push('origin');
    const chosen = candidates.find((c) => names.includes(c));
    if (chosen !== undefined) return ok(chosen);
    // No remote at all, or several and none is a default: the host must ask.
    return remoteFail('NotFound', 'push.noRemote', 'There is no default remote to push to.', {
      remotes: names,
    });
  }
}

/** Absolute native path (POSIX `/...`, Windows `C:\...` / `\\server\share`). */
function isAbsolutePath(p: string): boolean {
  return p.startsWith('/') || /^[A-Za-z]:[\\/]/.test(p) || p.startsWith('\\\\');
}

/** Clones repositories (F-072): shallow, since a date, single branch, blobless, sparse. */
export class CloneService {
  readonly #remote: RemotePort;
  readonly #network: NetworkRuntime;

  constructor(deps: { readonly remote: RemotePort; readonly network: NetworkRuntime }) {
    this.#remote = deps.remote;
    this.#network = deps.network;
  }

  /**
   * Clones `url` into `dest` (absolute; missing or an empty directory). A failed or cancelled
   * clone removes what it created.
   *
   * @returns the new repository's path and the clone kinds; Err with `InvalidArgument` (relative
   * destination, bad URL or options), `PreconditionFailed` (destination not empty),
   * `AuthFailed`, network errors, `Cancelled`.
   */
  clone(
    url: string,
    dest: string,
    opts: CloneOptions = {},
    o: CallOptions & { readonly onProgress?: (e: ProgressEvent) => void } = {},
  ): AsyncResult<CloneResult> {
    // eslint-disable-next-line no-control-regex -- control characters are what is refused
    if (url.length === 0 || url.startsWith('-') || /[\x00-\x1f\x7f]/.test(url)) {
      return Promise.resolve(
        remoteFail('InvalidArgument', 'clone.invalidUrl', 'This is not a valid repository URL.'),
      );
    }
    // eslint-disable-next-line no-control-regex -- control characters are what is refused
    if (!isAbsolutePath(dest) || /[\x00-\x1f\x7f]/.test(dest)) {
      return Promise.resolve(
        remoteFail(
          'InvalidArgument',
          'clone.relativeDestination',
          'The destination must be an absolute path.',
          {
            path: dest,
          },
        ),
      );
    }
    const invalid = invalidCloneOptions(opts);
    if (invalid !== undefined) {
      return Promise.resolve(
        remoteFail('InvalidArgument', 'clone.invalidOptions', 'The clone options are invalid.', {
          option: invalid,
        }),
      );
    }
    return this.#network.gate.run(`clone:${dest}`, o.signal, () =>
      runNetwork(
        this.#network,
        { operation: 'clone', signal: o.signal, priority: o.priority, onProgress: o.onProgress },
        (no) => this.#remote.clone(url, dest, opts, no),
      ),
    );
  }
}

/** The first invalid clone option, or `undefined`. */
function invalidCloneOptions(opts: CloneOptions): string | undefined {
  if (opts.depth !== undefined && (!Number.isSafeInteger(opts.depth) || opts.depth < 1))
    return 'depth';
  if (opts.since !== undefined && (!Number.isSafeInteger(opts.since) || opts.since < 0))
    return 'since';
  if (opts.origin !== undefined && !isValidRemoteName(opts.origin)) return 'origin';
  if (opts.branch !== undefined && (opts.branch.length === 0 || opts.branch.startsWith('-')))
    return 'branch';
  if (
    typeof opts.filter === 'object' &&
    (!Number.isSafeInteger(opts.filter.blobLimitBytes) || opts.filter.blobLimitBytes < 0)
  ) {
    return 'filter';
  }
  if (opts.bare === true && opts.sparsePaths !== undefined && opts.sparsePaths.length > 0)
    return 'sparsePaths';
  return undefined;
}
