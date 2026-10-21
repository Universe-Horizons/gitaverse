/**
 * `UndoJournal`: the per-worktree JSONL journal of undoable commands, and undo/redo on top of
 * it (architecture.md §13).
 *
 * Storage (through `DocumentStorePort`, names relative to the store):
 * - `undo-journal/<identity>/<worktree>/head` — `{ v: 1, segment: n }`, the current segment;
 * - `undo-journal/<identity>/<worktree>/<n>.jsonl` — a header line, then entry and marker lines.
 *
 * Appends are durable line appends. `prune` writes the kept lines to a new segment and moves
 * the `head` document compare-and-swap; the old segment is left behind (the port has no delete).
 */
import { z } from 'zod';

import { parseRefName, type ChangeArea, type RefName } from '@git-averse/domain';
import {
  AppError,
  err,
  ok,
  type AsyncResult,
  type CallOptions,
  type Logger,
  type Result,
} from '@git-averse/kernel';
import type { ClockPort, DocumentStorePort, FileSystemPort } from '@git-averse/ports';

import type { RepositorySession } from '../session/index.js';

import { pinIdentity, readIdentity, worktreeKey } from './internal/identity.js';
import type { RefsContent } from './internal/refs-blob.js';
import { recordHead, readState, transition, verifyAt } from './internal/state.js';
import type { StepRunner } from './internal/step.js';
import { commandError, fail } from './internal/support.js';
import {
  journalSchemaVersion,
  parseJournal,
  replayJournal,
  type JournalLine,
} from './journal-schema.js';
import type {
  CommandContext,
  CommandHandler,
  CommandResult,
  JournalEntry,
  RecordedState,
  RepoSnapshot,
  Warning,
} from './types.js';

/** What `prune` keeps: the newest `count` entries, optionally only those at most `days` old. */
export interface JournalKeep {
  readonly count: number;
  readonly days?: number;
}

/** Tuning of {@link UndoJournal}. */
export interface UndoJournalOptions {
  readonly logger?: Logger;
}

const headSchema = z.object({ v: z.literal(1), segment: z.number().int().nonnegative() });

interface Location {
  readonly identity: string;
  readonly worktree: string;
  readonly head: string;
}

interface Loaded {
  readonly segment: number;
  readonly headVersion: number | null;
  readonly entries: readonly JournalEntry[];
  /** The segment has a header line. */
  readonly hasHeader: boolean;
}

interface Cached {
  readonly loc: Location;
  entries: readonly JournalEntry[];
}

/**
 * Cache key of a session's journal: its id and its git dir. Linked worktrees share the
 * repository id (derived from the common dir), and an id freed by a closed session is reused
 * by the next worktree opened, so the id alone could hand one worktree another's journal.
 */
const cacheKey = (session: RepositorySession): string => `${session.id}\0${session.info.gitDir}`;

const segmentName = (loc: Location, n: number): string =>
  `undo-journal/${loc.identity}/${loc.worktree}/${String(n)}.jsonl`;

/** Areas an undo or redo of `entry` may change. */
function stepTouches(entry: JournalEntry): ChangeArea[] {
  return [...new Set<ChangeArea>([...entry.touches, 'refs', 'head'])];
}

/** The ref scope a snapshot was taken with. */
function scopeOf(content: RefsContent): Result<'all' | readonly RefName[]> {
  if (content.mode === 'all') return ok('all');
  const names: RefName[] = [];
  for (const n of Object.keys(content.refs)) {
    const r = parseRefName(n);
    if (!r.ok) return r;
    names.push(r.value);
  }
  return ok(names);
}

/** The pre-command state recorded by a snapshot, restricted like `after`. */
function beforeState(
  snap: RepoSnapshot,
  refs: Readonly<Record<string, string | null>>,
  after: RecordedState,
): RecordedState {
  // A list-mode snapshot records exactly the refs the command declared; HEAD may have moved to
  // another branch whose ref is then in neither state, which `transition` leaves alone.
  const merged: Record<string, string | null> = { ...refs };
  if (snap.refsMode === 'all') {
    for (const name of Object.keys(after.refs)) if (!(name in merged)) merged[name] = null;
  }
  return {
    head: recordHead(snap.head),
    refs: merged,
    ...(snap.indexTree === undefined ? {} : { indexTree: snap.indexTree }),
  };
}

/**
 * The undo journal. One instance serves every session; entries are cached per session and
 * re-read from the store before every change, so several instances (or processes) sharing a
 * store see each other's appends.
 */
export class UndoJournal {
  readonly #store: DocumentStorePort;
  readonly #clock: ClockPort;
  readonly #fs: FileSystemPort;
  readonly #logger: Logger | undefined;
  readonly #cache = new Map<string, Cached>();

  /**
   * @param fs additive: reads the repository identity (`realpath`, `.git/git-averse/id`); the
   * sketch's constructor has no other way to reach the file system.
   */
  constructor(
    store: DocumentStorePort,
    clock: ClockPort,
    fs: FileSystemPort,
    opts: UndoJournalOptions = {},
  ) {
    this.#store = store;
    this.#clock = clock;
    this.#fs = fs;
    this.#logger = opts.logger;
  }

  /** Entries of the session's worktree, oldest first, as last loaded (empty before `load`). */
  entries(session: RepositorySession): readonly JournalEntry[] {
    return this.#cache.get(cacheKey(session))?.entries ?? [];
  }

  /** Additive: (re)reads the session's journal from the store. */
  async load(session: RepositorySession, o?: CallOptions): AsyncResult<readonly JournalEntry[]> {
    const loc = await this.#location(session, o);
    if (!loc.ok) return loc;
    const loaded = await this.#read(loc.value, o);
    if (!loaded.ok) return loaded;
    this.#setCache(session, loc.value, loaded.value.entries);
    return ok(loaded.value.entries);
  }

  /**
   * Repository identity: the id pinned in `.git/git-averse/id` when present, else derived from
   * `realpath(commonDir)`. Never writes.
   */
  repoIdentity(session: RepositorySession, o?: CallOptions): AsyncResult<string> {
    return readIdentity(this.#fs, session.info, o);
  }

  /**
   * Appends `e` (a `done` entry) durably. The first append pins the repository identity in
   * `.git/git-averse/id`. Discards the redo branch (every `undone` entry).
   *
   * @returns Err with `InvalidArgument` for an entry that is not `done`, `ParseError` when the
   * journal was written by a newer version, `Io`/`Stale` from the store.
   */
  async append(session: RepositorySession, e: JournalEntry, o?: CallOptions): AsyncResult<void> {
    if (e.status !== 'done') {
      return fail('InvalidArgument', 'journal.notDone', 'Only done entries can be appended.');
    }
    const loc = await this.#location(session, o);
    if (!loc.ok) return loc;
    const pinned = await pinIdentity(this.#fs, session.info, loc.value.identity, o);
    if (!pinned.ok)
      this.#logger?.warn('could not pin repository identity', { code: pinned.error.code });
    const loaded = await this.#read(loc.value, o);
    if (!loaded.ok) return loaded;
    const line: JournalLine = {
      v: journalSchemaVersion,
      kind: 'entry',
      id: e.id,
      at: e.at,
      type: e.type,
      params: e.params,
      description: e.description,
      touches: [...e.touches],
      snapshot: e.snapshot,
      ...(e.snapshotCommit === undefined ? {} : { snapshotCommit: e.snapshotCommit }),
      result: e.result,
      after: e.after,
    };
    return this.#appendLines(session, loc.value, loaded.value, [line], o);
  }

  /**
   * Undoes the newest `done` entry through `executor` (lock, events, refresh): the handler's
   * `undo`, or by default the snapshot state restored compare-and-swap (refs, HEAD, index when
   * captured, backed-up worktree files).
   *
   * @returns the undone entry; Err with `NotFound` when there is nothing to undo or its snapshot
   * was pruned, `PreconditionFailed` for an entry without CAS data (schema 1), `UndoConflict`
   * when the repository changed since the command (nothing is changed), `Stale` when another
   * process changed the journal meanwhile.
   */
  async undo(
    session: RepositorySession,
    executor: StepRunner,
    o?: CallOptions,
  ): AsyncResult<CommandResult<JournalEntry>> {
    const loaded = await this.load(session, o);
    if (!loaded.ok) return loaded;
    const target = [...loaded.value].reverse().find((x) => x.status === 'done');
    if (target === undefined) {
      return fail('NotFound', 'journal.nothingToUndo', 'There is nothing to undo.');
    }
    const usable = undoable(target);
    if (!usable.ok) return usable;
    return executor.runStep(
      session,
      {
        type: 'undo',
        description: {
          key: 'commands.undo.step',
          fallback: `Undo: ${target.description.fallback}`,
          params: { entry: target.id },
        },
        touches: stepTouches(target),
        run: (ctx) =>
          this.#inStep(ctx, session, target, 'done', async (current, after, snapshotId) => {
            const snap = await executor.snapshots.read(ctx, snapshotId, {
              ...(current.snapshotCommit === undefined ? {} : { hint: current.snapshotCommit }),
            });
            if (!snap.ok) return snap;
            const handler = executor.registry.get(current.type);
            if (handler?.undo !== undefined) {
              const p = handler.schema.safeParse(current.params);
              if (!p.success) return invalidStored(current);
              const r = await handler.undo(ctx, p.data, snap.value, current.result);
              if (!r.ok) return r;
            } else {
              const refs = await executor.snapshots.refsOf(ctx, snap.value);
              if (!refs.ok) return refs;
              const before = beforeState(snap.value, refs.value.refs, after);
              const r = await transition(ctx, after, before, {
                index: snap.value.indexCaptured && current.touches.includes('index'),
                ...(snap.value.backup === undefined
                  ? {}
                  : { worktreeFrom: { commit: snap.value.backup, paths: snap.value.backupPaths } }),
                reason: `git-averse: undo ${current.type}`,
              });
              if (!r.ok) return r;
            }
            return ok([
              { v: journalSchemaVersion, kind: 'undone', id: current.id, at: this.#clock.now() },
            ]);
          }),
      },
      o,
    );
  }

  /**
   * Redoes the oldest `undone` entry: the handler's `redo`; for commands that discard worktree
   * data, the handler's `execute` again (after checking the repository is still at the
   * pre-command state, with a fresh snapshot and backup); otherwise the recorded post-command
   * state restored compare-and-swap.
   *
   * @returns the redone entry; Err with `NotFound` when there is nothing to redo,
   * `UndoConflict` when the repository changed since the undo, the handler's precondition error
   * when the command is re-executed.
   */
  async redo(
    session: RepositorySession,
    executor: StepRunner,
    o?: CallOptions,
  ): AsyncResult<CommandResult<JournalEntry>> {
    const loaded = await this.load(session, o);
    if (!loaded.ok) return loaded;
    const target = loaded.value.find((x) => x.status === 'undone');
    if (target === undefined) {
      return fail('NotFound', 'journal.nothingToRedo', 'There is nothing to redo.');
    }
    const usable = undoable(target);
    if (!usable.ok) return usable;
    return executor.runStep(
      session,
      {
        type: 'redo',
        description: {
          key: 'commands.redo.step',
          fallback: `Redo: ${target.description.fallback}`,
          params: { entry: target.id },
        },
        touches: stepTouches(target),
        run: (ctx) =>
          this.#inStep(ctx, session, target, 'undone', async (current, after, snapshotId) => {
            const snap = await executor.snapshots.read(ctx, snapshotId, {
              ...(current.snapshotCommit === undefined ? {} : { hint: current.snapshotCommit }),
            });
            if (!snap.ok) return snap;
            const refs = await executor.snapshots.refsOf(ctx, snap.value);
            if (!refs.ok) return refs;
            const before = beforeState(snap.value, refs.value.refs, after);
            const index = snap.value.indexCaptured && current.touches.includes('index');
            const handler = executor.registry.get(current.type);
            const parsed = handler?.schema.safeParse(current.params);
            if (handler !== undefined && parsed !== undefined && !parsed.success) {
              return invalidStored(current);
            }
            const params: unknown = parsed?.success === true ? parsed.data : current.params;
            if (handler?.redo !== undefined) {
              const r = await handler.redo(ctx, params, snap.value, current.result);
              if (!r.ok) return r;
              return ok([
                { v: journalSchemaVersion, kind: 'redone', id: current.id, at: this.#clock.now() },
              ]);
            }
            if (handler !== undefined && handler.discardsWorktree(params) !== false) {
              const scope = scopeOf(refs.value);
              if (!scope.ok) return scope;
              return this.#reexecute(ctx, executor, handler, params, current, {
                before,
                after,
                index,
                scope: scope.value,
              });
            }
            const r = await transition(ctx, before, after, {
              index,
              reason: `git-averse: redo ${current.type}`,
            });
            if (!r.ok) return r;
            return ok([
              { v: journalSchemaVersion, kind: 'redone', id: current.id, at: this.#clock.now() },
            ]);
          }),
      },
      o,
    );
  }

  /**
   * Keeps the newest `keep.count` entries (and, with `keep.days`, only those at most that old);
   * the redo branch is kept only when its entries are kept. No-op when nothing is dropped.
   *
   * @returns Err with `Stale` when another writer moved the journal meanwhile.
   */
  async prune(session: RepositorySession, keep: JournalKeep, o?: CallOptions): AsyncResult<void> {
    return session.lock.write(
      async (signal) => {
        const opts = { ...o, signal };
        const loc = await this.#location(session, opts);
        if (!loc.ok) return loc;
        const loaded = await this.#read(loc.value, opts);
        if (!loaded.ok) return loaded;
        const all = loaded.value.entries;
        const cutoff =
          keep.days === undefined ? -Infinity : this.#clock.now() - keep.days * 86_400_000;
        const count = Math.max(0, Math.floor(keep.count));
        const kept = all.filter((x, i) => i >= all.length - count && x.at >= cutoff);
        if (kept.length === all.length) return ok(undefined);
        const next = loaded.value.segment + 1;
        const lines: JournalLine[] = [this.#header(loc.value, session)];
        for (const x of kept) {
          lines.push({
            v: journalSchemaVersion,
            kind: 'entry',
            id: x.id,
            at: x.at,
            type: x.type,
            params: x.params,
            description: x.description,
            touches: [...x.touches],
            snapshot: x.snapshot,
            ...(x.snapshotCommit === undefined ? {} : { snapshotCommit: x.snapshotCommit }),
            result: x.result,
            after: x.after,
          });
        }
        // Undone entries come after done ones (a new entry drops the redo branch), so marking
        // them newest first restores the stack.
        for (const x of [...kept].reverse()) {
          if (x.status === 'undone')
            lines.push({ v: journalSchemaVersion, kind: 'undone', id: x.id, at: x.at });
        }
        for (const line of lines) {
          const r = await this.#store.appendLine(
            segmentName(loc.value, next),
            JSON.stringify(line),
            opts,
          );
          if (!r.ok) return r;
        }
        const moved = await this.#store.write(
          loc.value.head,
          { v: 1, segment: next },
          loaded.value.headVersion,
          opts,
        );
        if (!moved.ok) return moved;
        this.#setCache(session, loc.value, kept);
        return ok(undefined);
      },
      { touches: [], ...(o?.signal === undefined ? {} : { signal: o.signal }) },
    );
  }

  /** Additive: forgets the cached entries of `session` (e.g. when it closes). */
  forget(session: RepositorySession): void {
    this.#cache.delete(cacheKey(session));
  }

  /**
   * The common frame of undo and redo, inside the write lock: re-reads the journal, checks that
   * `target` is still the next entry with `status`, runs `body` and appends its marker lines.
   */
  async #inStep(
    ctx: CommandContext,
    session: RepositorySession,
    target: JournalEntry,
    status: JournalEntry['status'],
    body: (
      entry: JournalEntry,
      after: RecordedState,
      snapshot: string,
    ) => AsyncResult<readonly JournalLine[]>,
  ): AsyncResult<{ value: JournalEntry; warnings: readonly Warning[]; journalChanged: boolean }> {
    const o = { signal: ctx.signal };
    const loc = await this.#location(session, o);
    if (!loc.ok) return loc;
    const loaded = await this.#read(loc.value, o);
    if (!loaded.ok) return loaded;
    const entries = loaded.value.entries;
    const current =
      status === 'done'
        ? [...entries].reverse().find((x) => x.status === 'done')
        : entries.find((x) => x.status === 'undone');
    if (current?.id !== target.id) {
      return err(
        commandError('Stale', 'journal.changed', 'The undo history changed; try again.', {
          entry: target.id,
        }),
      );
    }
    const usable = undoable(current);
    if (!usable.ok) return usable;
    const lines = await body(current, usable.value.after, usable.value.snapshot);
    if (!lines.ok) return lines;
    const warnings: Warning[] = [];
    const appended = await this.#appendLines(session, loc.value, loaded.value, lines.value, o);
    if (!appended.ok) {
      warnings.push({
        code: 'journal.markerFailed',
        message: {
          key: 'commands.journal.markerFailed',
          fallback: 'The change was made but the undo history could not be updated.',
        },
        details: { reason: appended.error.code },
      });
    }
    const updated = this.entries(session).find((x) => x.id === current.id) ?? current;
    return ok({ value: updated, warnings, journalChanged: appended.ok });
  }

  /**
   * Redo by running the command again (it discards worktree data, so state alone is not enough):
   * the repository must be at the pre-command state, the handler's preconditions must hold
   * (their warnings are not repeated), then a fresh snapshot and the handler's `execute`.
   */
  async #reexecute(
    ctx: CommandContext,
    executor: StepRunner,
    handler: CommandHandler,
    params: unknown,
    entry: JournalEntry,
    states: {
      readonly before: RecordedState;
      readonly after: RecordedState;
      readonly index: boolean;
      readonly scope: 'all' | readonly RefName[];
    },
  ): AsyncResult<readonly JournalLine[]> {
    const verified = await verifyAt(ctx, states.before, states.after, states.index);
    if (!verified.ok) return verified;
    const own = await handler.preconditions(ctx, params);
    if (!own.ok) return own;
    const snap = await executor.snapshots.take(ctx, {
      refs: states.scope,
      index: states.index,
      backupPaths: handler.discardsWorktree(params),
      includeIgnored: handler.discardsIgnored?.(params) === true,
    });
    if (!snap.ok) return snap;
    const r = await handler.execute(ctx, params);
    if (!r.ok) return r;
    const state = await readState(ctx, states.scope, snap.value.indexCaptured);
    if (!state.ok) return state;
    return ok([
      {
        v: journalSchemaVersion,
        kind: 'redone',
        id: entry.id,
        at: this.#clock.now(),
        after: state.value,
        snapshot: snap.value.id,
        snapshotCommit: snap.value.commit,
      },
    ]);
  }

  #header(loc: Location, session: RepositorySession): JournalLine {
    return {
      v: journalSchemaVersion,
      kind: 'header',
      repo: loc.identity,
      worktree: session.info.worktree ?? session.info.gitDir,
    };
  }

  async #appendLines(
    session: RepositorySession,
    loc: Location,
    loaded: Loaded,
    lines: readonly JournalLine[],
    o: CallOptions | undefined,
  ): AsyncResult<void> {
    const name = segmentName(loc, loaded.segment);
    const all = loaded.hasHeader ? lines : [this.#header(loc, session), ...lines];
    for (const line of all) {
      const r = await this.#store.appendLine(name, JSON.stringify(line), o);
      if (!r.ok) return r;
    }
    const reread = await this.#read(loc, o);
    if (reread.ok) this.#setCache(session, loc, reread.value.entries);
    return ok(undefined);
  }

  async #location(session: RepositorySession, o?: CallOptions): AsyncResult<Location> {
    const cached = this.#cache.get(cacheKey(session));
    if (cached !== undefined) return ok(cached.loc);
    const identity = await readIdentity(this.#fs, session.info, o);
    if (!identity.ok) return identity;
    const worktree = worktreeKey(session.info);
    const loc: Location = {
      identity: identity.value,
      worktree,
      head: `undo-journal/${identity.value}/${worktree}/head`,
    };
    return ok(loc);
  }

  async #read(loc: Location, o: CallOptions | undefined): AsyncResult<Loaded> {
    const head = await this.#store.read(loc.head, o);
    if (!head.ok) return head;
    let segment = 0;
    let headVersion: number | null = null;
    if (head.value !== null) {
      const parsed = headSchema.safeParse(head.value.doc);
      if (!parsed.success) {
        return fail('ParseError', 'journal.head', 'The undo journal index is unreadable.');
      }
      segment = parsed.data.segment;
      headVersion = head.value.version;
    }
    const lines = await this.#store.readLines(segmentName(loc, segment), o);
    if (!lines.ok) return lines;
    const parsed = parseJournal(lines.value);
    if (!parsed.ok) return parsed;
    if (parsed.value.dropped.length > 0) {
      this.#logger?.warn('undo journal lines dropped', { dropped: parsed.value.dropped.length });
    }
    const replayed = replayJournal(parsed.value.lines);
    return ok({
      segment,
      headVersion,
      entries: replayed.entries,
      hasHeader: replayed.header !== undefined,
    });
  }

  #setCache(session: RepositorySession, loc: Location, entries: readonly JournalEntry[]): void {
    this.#cache.set(cacheKey(session), { loc, entries });
  }
}

/** The CAS data an entry needs to be undone or redone. */
function undoable(
  e: JournalEntry,
): Result<{ readonly after: RecordedState; readonly snapshot: string }> {
  if (e.after === null || e.snapshot === null) {
    return err(
      AppError.create({
        code: 'PreconditionFailed',
        message: {
          key: 'commands.journal.notUndoable',
          fallback: 'This entry was recorded without the data needed to undo it safely.',
        },
        details: { entry: e.id },
      }),
    );
  }
  return ok({ after: e.after, snapshot: e.snapshot });
}

function invalidStored(e: JournalEntry): Result<never> {
  return fail(
    'PreconditionFailed',
    'journal.invalidParams',
    'The recorded command parameters are no longer valid.',
    {
      entry: e.id,
    },
  );
}
