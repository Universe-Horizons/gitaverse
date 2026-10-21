/**
 * Fake rewrite services for unit tests: every facade method records its call and answers what
 * the test scripted (or a plausible default), so a test sees exactly what a method call handed
 * to the services and controls what comes back. The banner watch keeps its listener so a test
 * can push banners.
 */
import {
  RebasePlan,
  type CommandResult,
  type ConflictEntry,
  type OperationBanner,
  type RewriteOutcome,
} from '@git-averse/application';
import type { Oid, RepoRelativePath } from '@git-averse/domain';
import { AppError, err, ok, type Release, type Result } from '@git-averse/kernel';

import type { RewriteApiServices } from '../methods.js';

/** One recorded call. */
export interface Call {
  readonly method: string;
  readonly args: readonly unknown[];
}

export const oid = (c: string): Oid => c.repeat(40) as Oid;

export const sampleOutcome: RewriteOutcome = {
  status: 'completed',
  conflicts: [],
  pre: { ref: 'refs/heads/main', oid: oid('a') },
  post: { ref: 'refs/heads/main', oid: oid('b') },
  target: { ref: 'refs/heads/main', before: oid('a') },
  refs: [{ ref: 'refs/heads/main', before: oid('a'), after: oid('b') }],
  indexBefore: oid('c'),
};

export const sampleConflict: ConflictEntry = {
  path: 'a.txt' as RepoRelativePath,
  pathLossy: false,
  kind: 'bothModified',
  type: 'file',
  base: { mode: '100644', oid: oid('1') },
  ours: { mode: '100644', oid: oid('2') },
  theirs: { mode: '100644', oid: oid('3') },
};

export const noBanner: OperationBanner = {
  operation: { kind: 'none' },
  kind: 'none',
  conflicts: [],
  sides: { ours: 'main', theirs: '' },
  actions: { continue: false, skip: false, abort: false },
};

export const rebaseBanner: OperationBanner = {
  operation: { kind: 'rebase', interactive: true, current: 1, total: 3 },
  kind: 'rebase',
  conflicts: [sampleConflict],
  stoppedAt: oid('d'),
  progress: { current: 1, total: 3 },
  remaining: 2,
  sides: { ours: 'main', theirs: 'topic' },
  actions: { continue: false, skip: true, abort: true },
};

const done = <V>(value: V, journalEntryId?: string): CommandResult<V> => ({
  opId: 'op-1',
  value,
  warnings: [],
  ...(journalEntryId === undefined ? {} : { journalEntryId }),
});

/** Scripted answers: `method` name to a function of the call arguments. */
export type Script = Partial<Record<string, (...args: never[]) => unknown>>;

/** The fakes and what they recorded. */
export interface FakeRewriteServices {
  readonly services: RewriteApiServices;
  readonly calls: Call[];
  /** Scripts the answer of one method (`'merge.merge'`, `'rebase.run'`, ...). */
  readonly script: Script;
  /** Calls of `method`. */
  callsTo(method: string): readonly Call[];
  /** Makes the next call of `method` fail with `code`. */
  failNext(method: string, code: 'Conflict' | 'Cancelled' | 'NotFound' | 'InvalidArgument'): void;
  /** Delays the answer of `method` until the returned function is called. */
  hold(method: string): () => void;
  /** Delivers a banner to every active watch (as `OperationStateService.watch` would). */
  pushBanner(sessionId: string | undefined, banner: OperationBanner): void;
  /** Number of active watches. */
  readonly watching: () => number;
  /** Ids of the sessions watched, in order. */
  readonly watched: string[];
}

/** Builds the fakes. */
export function fakeRewriteServices(): FakeRewriteServices {
  const calls: Call[] = [];
  const script: Script = {};
  const failures = new Map<string, AppError[]>();
  const holds = new Map<string, Promise<void>>();
  const listeners = new Map<Release, { id: string; fn: (b: OperationBanner) => void }>();
  const watched: string[] = [];

  async function respond<T>(
    method: string,
    args: readonly unknown[],
    fallback: () => T,
  ): Promise<Result<T>> {
    calls.push({ method, args });
    const hold = holds.get(method);
    if (hold !== undefined) {
      holds.delete(method);
      await hold;
    }
    const queued = failures.get(method)?.shift();
    if (queued !== undefined) return err(queued);
    const scripted = script[method];
    const value =
      scripted === undefined ? fallback() : (scripted as (...a: unknown[]) => T)(...args);
    return ok(value);
  }

  const cmd = <V>(method: string, args: readonly unknown[], value: V) =>
    respond(method, args, () => done(value, 'j-1'));

  const samplePlan = () =>
    RebasePlan.fromCommits(
      [
        { oid: oid('1'), subject: 'one' },
        { oid: oid('2'), subject: 'two' },
      ],
      { upstream: 'main' },
    );

  const services = {
    merge: {
      merge: (...args: unknown[]) => cmd('merge.merge', args, sampleOutcome),
      fastForward: (...args: unknown[]) => cmd('merge.fastForward', args, sampleOutcome),
      analyze: (...args: unknown[]) =>
        respond('merge.analyze', args, () => ({
          ours: oid('a'),
          theirs: oid('b'),
          mergeBase: oid('c'),
          upToDate: false,
          fastForward: false,
          preview: { tree: oid('e'), clean: false, conflicts: [sampleConflict], messages: [] },
        })),
    },
    squashMerge: {
      squash: (...args: unknown[]) =>
        cmd('squash.squash', args, { ...sampleOutcome, status: 'squashed' as const }),
      suggestedMessage: (...args: unknown[]) =>
        respond('squash.suggestedMessage', args, () => 'Squashed merge of topic\n'),
    },
    rebase: {
      plan: (...args: unknown[]) => respond('rebase.plan', args, samplePlan),
      run: (...args: unknown[]) => cmd('rebase.run', args, sampleOutcome),
      rebase: (...args: unknown[]) => cmd('rebase.rebase', args, sampleOutcome),
      reword: (...args: unknown[]) => cmd('rebase.reword', args, sampleOutcome),
      drop: (...args: unknown[]) => cmd('rebase.drop', args, sampleOutcome),
    },
    cherryPick: {
      pick: (...args: unknown[]) => cmd('cherryPick.pick', args, { ...sampleOutcome, picked: 1 }),
      plan: (...args: unknown[]) => respond('cherryPick.plan', args, samplePlan),
      runPlan: (...args: unknown[]) => cmd('cherryPick.runPlan', args, sampleOutcome),
    },
    conflicts: {
      list: (...args: unknown[]) =>
        respond('conflicts.list', args, () => ({
          operation: { kind: 'merge' as const, heads: [oid('b')] },
          entries: [sampleConflict],
          sides: { ours: 'main', theirs: 'topic' },
        })),
      stages: (...args: unknown[]) =>
        respond('conflicts.stages', args, () => ({
          path: sampleConflict.path,
          kind: sampleConflict.kind,
          type: sampleConflict.type,
          base: stage('base\n'),
          ours: stage('ours\n'),
          theirs: stage('theirs\n'),
        })),
      parse: (...args: unknown[]) => respond('conflicts.parse', args, () => parsedView()),
      takeSide: (...args: unknown[]) =>
        cmd('conflicts.takeSide', args, { paths: ['a.txt'], remaining: 0 }),
      resolve: (...args: unknown[]) =>
        cmd('conflicts.resolve', args, { paths: ['a.txt'], remaining: 0 }),
      markResolved: (...args: unknown[]) =>
        cmd('conflicts.markResolved', args, { paths: ['a.txt'], remaining: 0 }),
      launchTool: (...args: unknown[]) =>
        respond('conflicts.launchTool', args, () => ({ exitCode: 0, resolved: true })),
    },
    operationState: {
      get: (...args: unknown[]) => respond('operation.get', args, () => rebaseBanner),
      continue: (...args: unknown[]) =>
        cmd('operation.continue', args, {
          status: 'completed' as const,
          conflicts: [],
          head: oid('b'),
        }),
      skip: (...args: unknown[]) =>
        cmd('operation.skip', args, { status: 'upToDate' as const, conflicts: [], head: null }),
      abort: (...args: unknown[]) =>
        cmd('operation.abort', args, { aborted: 'rebase' as const, head: oid('a') }),
      watch: (
        session: { readonly id: string },
        listener: (b: OperationBanner) => void,
      ): Release => {
        calls.push({ method: 'operation.watch', args: [session.id] });
        watched.push(session.id);
        const handle: Release = {
          release: () => {
            listeners.delete(handle);
          },
        };
        listeners.set(handle, { id: session.id, fn: listener });
        listener(noBanner);
        return handle;
      },
    },
  } as unknown as RewriteApiServices;

  return {
    services,
    calls,
    script,
    watched,
    callsTo: (method) => calls.filter((c) => c.method === method),
    failNext: (method, code) => {
      const q = failures.get(method) ?? [];
      q.push(
        AppError.create({
          code,
          message: { key: `fake.${code}`, fallback: `fake ${code}` },
        }),
      );
      failures.set(method, q);
    },
    hold: (method) => {
      let release!: () => void;
      holds.set(
        method,
        new Promise<void>((r) => {
          release = r;
        }),
      );
      return release;
    },
    pushBanner: (id, banner) => {
      for (const l of [...listeners.values()]) if (id === undefined || l.id === id) l.fn(banner);
    },
    watching: () => listeners.size,
  };
}

function stage(text: string) {
  const bytes = new TextEncoder().encode(text);
  return { mode: '100644', oid: oid('9'), size: bytes.length, bytes, truncated: false };
}

function parsedView() {
  return {
    path: 'a.txt',
    file: {
      style: 'diff3' as const,
      markerSize: 7,
      eol: 'lf' as const,
      segments: [
        { kind: 'context' as const, startLine: 0, text: 'head\n' },
        {
          kind: 'conflict' as const,
          index: 0,
          startLine: 1,
          endLine: 8,
          ours: 'ours\n',
          base: 'base\n',
          theirs: 'theirs\n',
          labels: { ours: 'HEAD', base: 'merged common ancestors', theirs: 'topic' },
          markers: {
            open: '<<<<<<< HEAD\n',
            base: '||||||| base\n',
            separator: '=======\n',
            close: '>>>>>>> topic\n',
          },
        },
      ],
      chunks: [],
    },
    labels: {
      ours: { kind: 'head' as const, raw: 'HEAD', ref: 'HEAD', display: 'main' },
      base: { kind: 'other' as const, raw: 'merged common ancestors' },
      theirs: { kind: 'ref' as const, raw: 'topic', ref: 'topic', display: 'topic' },
    },
  };
}
