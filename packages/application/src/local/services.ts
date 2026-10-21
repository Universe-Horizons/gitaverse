/**
 * Facade services of the 0.2 local commands. Every mutation goes through the `CommandExecutor`
 * (lock, preconditions, snapshot, journal, refresh, events); the services only convert their
 * arguments (native paths, domain selections) into command parameters. A few read helpers
 * (lists, the commit template) read through the session's engine directly.
 */
import {
  joinRepoPath,
  parseRepoRelativePath,
  type HunkSelection,
  type Identity,
  type Oid,
  type RepoPath,
  type StashRef,
  type Submodule,
  type Worktree,
} from '@git-averse/domain';
import { err, ok, type AsyncResult, type CallOptions, type Result } from '@git-averse/kernel';
import type { EnvPort, FileSystemPort, HookInfo } from '@git-averse/ports';

import type { CommandExecutor, CommandResult, RunOptions } from '../commands/index.js';
import type { RepositorySession } from '../session/index.js';

import { toRepoRelative, toRepoRelativeList } from './internal/paths.js';
import { localFail } from './internal/support.js';
import { previewTrailers, stripTemplateComments } from './trailers.js';
import type {
  CheckoutPolicy,
  DiscardTarget,
  HunkSelectionParams,
  IgnoreFile,
  LocalCommandKind,
  LocalCommandParams,
  LocalCommandResults,
  LocalResetMode,
  StashPushParams,
  TagCreateParams,
  WorktreeAddParams,
} from './types.js';

/** What every local service needs. */
export interface LocalServiceDeps {
  readonly executor: CommandExecutor;
}

/** Options of the hunk/line operations: the context lines of the diff the selection is from. */
export interface SelectionOptions extends RunOptions {
  readonly context?: number;
}

/** Runs `type` with `params` (Template method: every service mutation ends here). */
abstract class CommandFacade {
  protected readonly executor: CommandExecutor;

  constructor(deps: LocalServiceDeps) {
    this.executor = deps.executor;
  }

  protected async run<K extends LocalCommandKind>(
    session: RepositorySession,
    type: K,
    params: LocalCommandParams[K],
    o?: RunOptions,
  ): AsyncResult<CommandResult<LocalCommandResults[K]>> {
    const r = await this.executor.run(session, { type, params }, o);
    // The value comes from the handler registered for `type` (`localHandlers`), whose execute
    // returns `LocalCommandResults[K]`; the pipeline's own result map is `unknown` for it.
    return r as Result<CommandResult<LocalCommandResults[K]>>;
  }

  /** Converts the inputs, then runs; conversion errors are returned without running. */
  protected runWith<K extends LocalCommandKind, T>(
    converted: Result<T>,
    session: RepositorySession,
    type: K,
    build: (value: T) => LocalCommandParams[K],
    o?: RunOptions,
  ): AsyncResult<CommandResult<LocalCommandResults[K]>> {
    if (!converted.ok) return Promise.resolve(err(converted.error));
    return this.run(session, type, build(converted.value), o);
  }
}

function selectionParams(sel: HunkSelection): HunkSelectionParams {
  return {
    path: sel.path,
    hunks: sel.hunks.map((h) =>
      h.lines === undefined ? { index: h.index } : { index: h.index, lines: [...h.lines] },
    ),
  };
}

function isSelection(x: readonly string[] | 'all' | HunkSelection): x is HunkSelection {
  return typeof x === 'object' && !Array.isArray(x) && 'hunks' in x;
}

/** Staging, discarding and restoring (F-040, F-041, F-042, F-045, F-046). */
export class StagingService extends CommandFacade {
  /** Stages paths (native or repository-relative) or everything. */
  stage(session: RepositorySession, paths: readonly string[] | 'all', o?: RunOptions) {
    return this.runWith(
      toRepoRelativeList(session.info, paths),
      session,
      'stage',
      (p) => ({ paths: p }),
      o,
    );
  }

  /** Unstages paths or everything (also before the first commit). */
  unstage(session: RepositorySession, paths: readonly string[] | 'all', o?: RunOptions) {
    return this.runWith(
      toRepoRelativeList(session.info, paths),
      session,
      'unstage',
      (p) => ({ paths: p }),
      o,
    );
  }

  /** Stages selected hunks/lines of the unstaged diff of one file. */
  stageHunks(session: RepositorySession, sel: HunkSelection, o?: SelectionOptions) {
    return this.run(
      session,
      'stageHunks',
      { selection: selectionParams(sel), context: o?.context ?? 3 },
      o,
    );
  }

  /** Unstages selected hunks/lines of the staged diff of one file. */
  unstageHunks(session: RepositorySession, sel: HunkSelection, o?: SelectionOptions) {
    return this.run(
      session,
      'unstageHunks',
      { selection: selectionParams(sel), context: o?.context ?? 3 },
      o,
    );
  }

  /** Applies a raw unified patch to the index and/or the worktree. */
  applyPatch(
    session: RepositorySession,
    patch: string,
    opts: {
      readonly index?: boolean;
      readonly worktree?: boolean;
      readonly reverse?: boolean;
    } = {},
    o?: RunOptions,
  ) {
    return this.run(
      session,
      'applyPatch',
      {
        patch,
        index: opts.index ?? true,
        worktree: opts.worktree ?? false,
        reverse: opts.reverse ?? false,
      },
      o,
    );
  }

  /**
   * Discards changes of paths (or everything), or a hunk/line selection of the unstaged diff.
   * `untracked` also deletes untracked files under the paths, `ignored` ignored ones, `staged`
   * drops staged changes too. Undoable: the files are backed up first.
   */
  discard(
    session: RepositorySession,
    target: readonly string[] | 'all' | HunkSelection,
    opts: {
      readonly untracked?: boolean;
      readonly ignored?: boolean;
      readonly staged?: boolean;
    } = {},
    o?: SelectionOptions,
  ) {
    const flags = {
      staged: opts.staged ?? false,
      untracked: opts.untracked ?? false,
      ignored: opts.ignored ?? false,
    };
    if (isSelection(target)) {
      const t: DiscardTarget = {
        kind: 'hunks',
        selection: selectionParams(target),
        context: o?.context ?? 3,
      };
      return this.run(session, 'discard', { target: t, ...flags }, o);
    }
    return this.runWith(
      toRepoRelativeList(session.info, target),
      session,
      'discard',
      (paths) => ({ target: { kind: 'paths' as const, paths }, ...flags }),
      o,
    );
  }

  /** Discards a hunk/line selection of the unstaged diff. */
  discardHunks(session: RepositorySession, sel: HunkSelection, o?: SelectionOptions) {
    return this.discard(session, sel, {}, o);
  }

  /** Deletes untracked (and with `ignored`, ignored) files. */
  clean(
    session: RepositorySession,
    opts: {
      readonly paths?: readonly string[];
      readonly directories?: boolean;
      readonly ignored?: boolean;
    } = {},
    o?: RunOptions,
  ) {
    const paths =
      opts.paths === undefined ? ok(undefined) : toRepoRelativeList(session.info, opts.paths);
    return this.runWith(
      paths,
      session,
      'clean',
      (p) => ({
        ...(p === undefined || p === 'all' ? {} : { paths: p }),
        directories: opts.directories ?? true,
        ignored: opts.ignored ?? false,
      }),
      o,
    );
  }

  /** Reverse-applies a hunk/line selection of commit `oid` to the worktree (and the index). */
  revertHunkFromCommit(
    session: RepositorySession,
    oid: Oid,
    sel: HunkSelection,
    opts: { readonly toIndex?: boolean } = {},
    o?: SelectionOptions,
  ) {
    return this.run(
      session,
      'revertHunkFromCommit',
      {
        oid,
        selection: selectionParams(sel),
        context: o?.context ?? 3,
        toIndex: opts.toIndex ?? false,
      },
      o,
    );
  }

  /** Restores paths (index and worktree) as they were in commit `oid`. */
  restoreFromCommit(
    session: RepositorySession,
    oid: Oid,
    paths: readonly string[],
    o?: RunOptions,
  ) {
    return this.runWith(
      toRepoRelativeList(session.info, paths),
      session,
      'restoreFromCommit',
      (p) => ({ oid, paths: p === 'all' ? ['.'] : p, staged: true }),
      o,
    );
  }
}

/** Options of {@link CommitService.commit}. */
export interface CommitRequest {
  readonly message: string;
  readonly amend?: boolean;
  readonly noVerify?: boolean;
  readonly sign?: boolean;
  readonly coAuthors?: readonly Identity[];
  readonly allowEmpty?: boolean;
}

/** Dependencies of {@link CommitService}. */
export interface CommitServiceDeps extends LocalServiceDeps {
  /** Reads the commit template; without it `template` reports `source: 'none'`. */
  readonly fs?: FileSystemPort;
  /** Expands `~/` in `commit.template`. */
  readonly env?: EnvPort;
}

/** Where the commit template came from. */
export type CommitTemplateSource = 'repo' | 'global' | 'none';

/** Commits, amend, co-authors and templates (F-043, F-044, F-047, F-048, F-053). */
export class CommitService extends CommandFacade {
  readonly #fs: FileSystemPort | undefined;
  readonly #env: EnvPort | undefined;

  constructor(deps: CommitServiceDeps) {
    super(deps);
    this.#fs = deps.fs;
    this.#env = deps.env;
  }

  /**
   * Commits the index (co-authors become trailers). Amending a published commit succeeds with a
   * `commit.amendPublished` warning.
   *
   * @returns the new commit; Err with `NothingToCommit`, `HookRejected` (hook output in
   * `details.hookOutput`, also streamed as `op.output`), `AuthFailed` when signing fails.
   */
  commit(
    session: RepositorySession,
    req: CommitRequest,
    o?: RunOptions,
  ): AsyncResult<CommandResult<Oid>> {
    return this.run(
      session,
      'commit',
      {
        message: req.message,
        amend: req.amend ?? false,
        noVerify: req.noVerify ?? false,
        ...(req.sign === undefined ? {} : { sign: req.sign }),
        coAuthors: req.coAuthors ?? [],
        allowEmpty: req.allowEmpty ?? false,
      },
      o,
    );
  }

  /** Rewords HEAD keeping its tree (staged changes stay staged). */
  amendMessage(
    session: RepositorySession,
    message: string,
    o?: RunOptions,
  ): AsyncResult<CommandResult<Oid>> {
    return this.run(session, 'commit.amendMessage', { message, noVerify: false }, o);
  }

  /**
   * The commit template (`commit.template`) without comment lines (`core.commentChar`).
   *
   * @returns `source: 'none'` and empty text when none is configured; Err with `NotFound` when
   * the configured file does not exist.
   */
  async template(
    session: Pick<RepositorySession, 'info' | 'engine'>,
    o?: CallOptions,
  ): AsyncResult<{ readonly text: string; readonly source: CommitTemplateSource }> {
    const listed = await session.engine.config.list(session.info, o);
    if (!listed.ok) return listed;
    let entry: { value: string; scope: string } | undefined;
    let commentChar = '#';
    for (const e of listed.value) {
      const key = e.key.toLowerCase();
      if (key === 'commit.template') entry = e;
      if (key === 'core.commentchar' && e.value !== 'auto' && e.value !== '')
        commentChar = e.value.slice(0, 1);
    }
    if (entry === undefined || this.#fs === undefined || entry.value === '')
      return ok({ text: '', source: 'none' });
    const path = await this.#templatePath(session.info.worktree, entry.value);
    if (!path.ok) return path;
    const text = await this.#fs.readText(path.value, o);
    if (!text.ok) return text;
    const source: CommitTemplateSource =
      entry.scope === 'local' || entry.scope === 'worktree' ? 'repo' : 'global';
    return ok({ text: stripTemplateComments(text.value, commentChar), source });
  }

  async #templatePath(worktree: RepoPath | null, value: string): AsyncResult<string> {
    if (value.startsWith('~/') || value === '~') {
      const home = this.#env?.homeDir;
      if (home === undefined) {
        return localFail('NotFound', 'commit.templateHome', 'The home directory is unknown.');
      }
      return ok(`${home.replace(/[\\/]+$/, '')}/${value.slice(2)}`);
    }
    if (value.startsWith('/') || /^[A-Za-z]:[\\/]/.test(value) || worktree === null)
      return ok(value);
    const rel = parseRepoRelativePath(value.replace(/^\.\//, ''));
    return rel.ok ? ok(joinRepoPath(worktree, rel.value)) : ok(value);
  }

  /** The message as it will be committed with `coAuthors` (pure; see `previewTrailers`). */
  previewTrailers(message: string, coAuthors: readonly Identity[]): string {
    return previewTrailers(message, coAuthors);
  }
}

/** Branches (F-055, F-056). */
export class BranchService extends CommandFacade {
  /** Creates a branch at `startPoint` (default HEAD). */
  create(
    session: RepositorySession,
    name: string,
    opts: { readonly startPoint?: string; readonly force?: boolean; readonly track?: boolean } = {},
    o?: RunOptions,
  ) {
    return this.run(
      session,
      'branch.create',
      {
        name,
        ...(opts.startPoint === undefined ? {} : { startPoint: opts.startPoint }),
        force: opts.force ?? false,
        track: opts.track ?? false,
      },
      o,
    );
  }

  /** Deletes branches (with `remote`, remote-tracking refs such as `origin/x`). */
  delete(
    session: RepositorySession,
    names: readonly string[],
    opts: { readonly remote?: boolean; readonly force?: boolean } = {},
    o?: RunOptions,
  ) {
    return this.run(
      session,
      'branch.delete',
      { names, force: opts.force ?? false, remote: opts.remote ?? false },
      o,
    );
  }

  /** Renames a branch (upstream and HEAD follow). */
  rename(
    session: RepositorySession,
    from: string,
    to: string,
    opts: { readonly force?: boolean } = {},
    o?: RunOptions,
  ) {
    return this.run(session, 'branch.rename', { from, to, force: opts.force ?? false }, o);
  }

  /**
   * Checks out a branch or revision; `policy` decides what happens to local changes
   * (`refuse`: fail with `UnstagedChanges`; `autostash`; `force`: discard, undoable).
   */
  checkout(
    session: RepositorySession,
    target: string,
    opts: {
      readonly policy: CheckoutPolicy;
      readonly createBranch?: string;
      readonly detach?: boolean;
    },
    o?: RunOptions,
  ) {
    return this.run(
      session,
      'branch.checkout',
      {
        target,
        policy: opts.policy,
        ...(opts.createBranch === undefined ? {} : { createBranch: opts.createBranch }),
        detach: opts.detach ?? false,
      },
      o,
    );
  }

  /** Sets (`origin/main`) or removes (`null`) the upstream of `branch`. */
  setUpstream(session: RepositorySession, branch: string, upstream: string | null, o?: RunOptions) {
    return this.run(session, 'branch.setUpstream', { branch, upstream }, o);
  }
}

/** Tags (F-057, F-061). */
export class TagService extends CommandFacade {
  /** Creates a lightweight (no `message`) or annotated tag. */
  create(
    session: RepositorySession,
    name: string,
    opts: Partial<Omit<TagCreateParams, 'name'>> = {},
    o?: RunOptions,
  ) {
    return this.run(
      session,
      'tag.create',
      {
        name,
        ...(opts.target === undefined ? {} : { target: opts.target }),
        ...(opts.message === undefined ? {} : { message: opts.message }),
        ...(opts.sign === undefined ? {} : { sign: opts.sign }),
        force: opts.force ?? false,
      },
      o,
    );
  }

  /** Deletes one tag or several. */
  delete(session: RepositorySession, names: string | readonly string[], o?: RunOptions) {
    return this.run(
      session,
      'tag.delete',
      { names: typeof names === 'string' ? [names] : names },
      o,
    );
  }

  /** Renames a tag (one command: create under the new name, delete the old one). */
  rename(session: RepositorySession, from: string, to: string, o?: RunOptions) {
    return this.run(session, 'tag.rename', { from, to }, o);
  }

  /** Points a tag at another commit. */
  move(session: RepositorySession, name: string, target: string, o?: RunOptions) {
    return this.run(session, 'tag.move', { name, target }, o);
  }
}

/** Stashes (F-058, F-059, F-060). */
export class StashService extends CommandFacade {
  /** The stash entries (newest first). */
  async list(
    session: Pick<RepositorySession, 'info' | 'engine'>,
    o?: CallOptions,
  ): AsyncResult<readonly StashRef[]> {
    const r = await session.engine.refs.stashes(session.info, o);
    return r.ok ? ok([...r.value].sort((a, b) => a.index - b.index)) : r;
  }

  /** Stashes changes (partial with `paths`; `keepIndex`, `staged`, `includeUntracked`). */
  push(session: RepositorySession, opts: Partial<StashPushParams> = {}, o?: RunOptions) {
    const paths =
      opts.paths === undefined ? ok(undefined) : toRepoRelativeList(session.info, opts.paths);
    return this.runWith(
      paths,
      session,
      'stash.push',
      (p) => ({
        ...(opts.message === undefined ? {} : { message: opts.message }),
        ...(p === undefined || p === 'all' ? {} : { paths: p }),
        includeUntracked: opts.includeUntracked ?? false,
        keepIndex: opts.keepIndex ?? false,
        staged: opts.staged ?? false,
      }),
      o,
    );
  }

  /** Applies an entry (keeps it). */
  apply(
    session: RepositorySession,
    index: number,
    opts: { readonly reinstateIndex?: boolean } = {},
    o?: RunOptions,
  ) {
    return this.run(
      session,
      'stash.apply',
      { index, reinstateIndex: opts.reinstateIndex ?? false },
      o,
    );
  }

  /** Applies and drops an entry (kept on conflict). */
  pop(
    session: RepositorySession,
    index: number,
    opts: { readonly reinstateIndex?: boolean } = {},
    o?: RunOptions,
  ) {
    return this.run(
      session,
      'stash.pop',
      { index, reinstateIndex: opts.reinstateIndex ?? false },
      o,
    );
  }

  /** Drops one entry or several (bulk); undo puts them back at their positions. */
  drop(session: RepositorySession, indices: readonly number[], o?: RunOptions) {
    return this.run(session, 'stash.drop', { indices }, o);
  }

  /** Restores single files from an entry. */
  applyPaths(
    session: RepositorySession,
    index: number,
    paths: readonly string[],
    opts: { readonly staged?: boolean } = {},
    o?: RunOptions,
  ) {
    return this.runWith(
      toRepoRelativeList(session.info, paths),
      session,
      'stash.applyPaths',
      (p) => ({ index, paths: p === 'all' ? ['.'] : p, staged: opts.staged ?? false }),
      o,
    );
  }

  /** Changes an entry's message, keeping its position. */
  rename(session: RepositorySession, index: number, message: string, o?: RunOptions) {
    return this.run(session, 'stash.rename', { index, message }, o);
  }
}

/** Reset and revert (F-062, F-063). */
export class HistorySafetyService extends CommandFacade {
  /** Moves the branch (or detached HEAD) to `target`; `mode` decides index and worktree. */
  reset(session: RepositorySession, target: string, mode: LocalResetMode, o?: RunOptions) {
    return this.run(session, 'reset', { target, mode }, o);
  }

  /** Reverts commits (a merge needs `mainline`). */
  revert(
    session: RepositorySession,
    oids: readonly Oid[],
    opts: { readonly noCommit?: boolean; readonly mainline?: number } = {},
    o?: RunOptions,
  ) {
    return this.run(
      session,
      'revert',
      {
        oids,
        noCommit: opts.noCommit ?? false,
        ...(opts.mainline === undefined ? {} : { mainline: opts.mainline }),
      },
      o,
    );
  }
}

/** Linked worktrees (F-066). */
export class WorktreeService extends CommandFacade {
  /** Every worktree of the repository (the main one included). */
  list(
    session: Pick<RepositorySession, 'info' | 'engine'>,
    o?: CallOptions,
  ): AsyncResult<readonly Worktree[]> {
    const port = session.engine.worktree;
    if (port === undefined)
      return Promise.resolve(
        localFail('Unsupported', 'worktree.unsupported', 'Worktrees are not supported.'),
      );
    return port.list(session.info, o);
  }

  /** Adds a worktree at a native absolute path. */
  add(
    session: RepositorySession,
    opts: Partial<WorktreeAddParams> & { readonly path: string },
    o?: RunOptions,
  ) {
    return this.run(
      session,
      'worktree.add',
      {
        path: opts.path,
        ...(opts.branch === undefined ? {} : { branch: opts.branch }),
        ...(opts.newBranch === undefined ? {} : { newBranch: opts.newBranch }),
        ...(opts.commitish === undefined ? {} : { commitish: opts.commitish }),
        detach: opts.detach ?? false,
        force: opts.force ?? false,
      },
      o,
    );
  }

  /** Removes a linked worktree (optionally its branch). */
  remove(
    session: RepositorySession,
    path: string,
    opts: { readonly force: boolean; readonly deleteBranch?: boolean },
    o?: RunOptions,
  ) {
    return this.run(
      session,
      'worktree.remove',
      { path, force: opts.force, deleteBranch: opts.deleteBranch ?? false },
      o,
    );
  }

  /** Locks a worktree against pruning. */
  lock(session: RepositorySession, path: string, reason?: string, o?: RunOptions) {
    return this.run(
      session,
      'worktree.lock',
      { path, ...(reason === undefined ? {} : { reason }) },
      o,
    );
  }

  /** Unlocks a worktree. */
  unlock(session: RepositorySession, path: string, o?: RunOptions) {
    return this.run(session, 'worktree.unlock', { path }, o);
  }

  /** Prunes administrative data of missing worktrees (not undoable). */
  prune(session: RepositorySession, o?: RunOptions) {
    return this.run(session, 'worktree.prune', {}, o);
  }
}

/** Submodules (F-067). */
export class SubmoduleService extends CommandFacade {
  /** The submodules of the repository. */
  list(
    session: Pick<RepositorySession, 'info' | 'engine'>,
    o?: CallOptions,
  ): AsyncResult<readonly Submodule[]> {
    const port = session.engine.submodule;
    if (port === undefined)
      return Promise.resolve(
        localFail('Unsupported', 'submodule.unsupported', 'Submodules are not supported.'),
      );
    return port.list(session.info, o);
  }

  /** Adds a submodule (clones `url` at `path`). */
  add(
    session: RepositorySession,
    opts: {
      readonly url: string;
      readonly path: string;
      readonly name?: string;
      readonly branch?: string;
    },
    o?: RunOptions,
  ) {
    return this.runWith(
      toRepoRelative(session.info, opts.path),
      session,
      'submodule.add',
      (path) => ({
        url: opts.url,
        path,
        ...(opts.name === undefined ? {} : { name: opts.name }),
        ...(opts.branch === undefined ? {} : { branch: opts.branch }),
      }),
      o,
    );
  }

  /** Registers submodules (all, or `paths`) in the local config. */
  init(session: RepositorySession, paths?: readonly string[], o?: RunOptions) {
    const converted = paths === undefined ? ok(undefined) : toRepoRelativeList(session.info, paths);
    return this.runWith(
      converted,
      session,
      'submodule.init',
      (p) => (p === undefined || p === 'all' ? {} : { paths: p }),
      o,
    );
  }

  /** Clones/checks out submodules at their recorded commits (not undoable). */
  update(
    session: RepositorySession,
    opts: {
      readonly paths?: readonly string[];
      readonly init?: boolean;
      readonly recursive?: boolean;
    } = {},
    o?: RunOptions,
  ) {
    const converted =
      opts.paths === undefined ? ok(undefined) : toRepoRelativeList(session.info, opts.paths);
    return this.runWith(
      converted,
      session,
      'submodule.update',
      (p) => ({
        ...(p === undefined || p === 'all' ? {} : { paths: p }),
        init: opts.init ?? true,
        recursive: opts.recursive ?? false,
      }),
      o,
    );
  }

  /** Removes a submodule completely. */
  remove(session: RepositorySession, path: string, o?: RunOptions) {
    return this.runWith(
      toRepoRelative(session.info, path),
      session,
      'submodule.remove',
      (p) => ({ path: p }),
      o,
    );
  }
}

/** `.gitignore`, `.git/info/exclude` and stop tracking (F-051). */
export class IgnoreService extends CommandFacade {
  /** Adds a pattern to the root or a nested `.gitignore`, or to `.git/info/exclude`. */
  ignore(
    session: RepositorySession,
    req: { readonly pattern: string; readonly file: IgnoreFile },
    o?: RunOptions,
  ) {
    return this.run(session, 'ignore.add', { pattern: req.pattern, file: req.file }, o);
  }

  /** Removes paths from the index, keeping the files. */
  stopTracking(session: RepositorySession, paths: readonly string[], o?: RunOptions) {
    return this.runWith(
      toRepoRelativeList(session.info, paths),
      session,
      'ignore.stopTracking',
      (p) => ({ paths: p === 'all' ? ['.'] : p }),
      o,
    );
  }
}

/** Hooks of a repository and where they come from. */
export interface HooksView {
  /** Absolute hooks directory. */
  readonly path: string;
  /** `core.hooksPath` in the local config (`null`: default directory or set elsewhere). */
  readonly configured: string | null;
  readonly hooks: readonly HookInfo[];
}

/** Hooks management (F-065). */
export class HooksService extends CommandFacade {
  /** The hooks directory and its hooks. */
  async list(
    session: Pick<RepositorySession, 'info' | 'engine'>,
    o?: CallOptions,
  ): AsyncResult<HooksView> {
    const port = session.engine.hooks;
    if (port === undefined)
      return localFail('Unsupported', 'hooks.unsupported', 'Hooks are not supported.');
    const path = await port.hooksPath(session.info, o);
    if (!path.ok) return path;
    const hooks = await port.list(session.info, o);
    if (!hooks.ok) return hooks;
    const config = await session.engine.config.list(session.info, o);
    if (!config.ok) return config;
    let configured: string | null = null;
    for (const e of config.value)
      if (e.scope === 'local' && e.key.toLowerCase() === 'core.hookspath') configured = e.value;
    return ok({ path: path.value, configured, hooks: hooks.value });
  }

  /** Sets `core.hooksPath` in the local config (`null` unsets it). */
  setHooksPath(session: RepositorySession, path: string | null, o?: RunOptions) {
    return this.run(session, 'hooks.setHooksPath', { path }, o);
  }

  /** Enables or disables one hook. */
  setEnabled(session: RepositorySession, name: string, enabled: boolean, o?: RunOptions) {
    return this.run(session, 'hooks.setEnabled', { name, enabled }, o);
  }
}
