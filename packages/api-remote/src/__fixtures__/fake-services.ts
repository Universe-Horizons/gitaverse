/**
 * Fake remote services for unit tests: every facade method records its call and answers what the
 * test scripted (or a plausible default), so a test sees exactly what a method call handed to the
 * services and controls what comes back. Credentials use the real `CredentialRequestFlow` (the
 * correlation of requests and responses is part of what is under test) and auto-fetch has a real
 * event bus.
 */
import {
  CredentialRequestFlow,
  type AutoFetchEvents,
  type CommandResult,
  type CompositeResult,
  type FetchOutcome,
  type LsRemoteResult,
  type PullResult,
  type PushOutcome,
  type PushParams,
  type PushRefsOutcome,
  type Remote,
  type RemoteRemoveResult,
  type RemoteSetUrlResult,
} from '@git-averse/application';
import type { Oid } from '@git-averse/domain';
import { AppError, EventBus, err, ok, type Result } from '@git-averse/kernel';
import type { ClockPort } from '@git-averse/ports';

import type { RemoteApiServices } from '../methods.js';

/** One recorded call. */
export interface Call {
  readonly method: string;
  readonly args: readonly unknown[];
}

const oid = (c: string): Oid => c.repeat(40) as Oid;

export const sampleRemote: Remote = {
  name: 'origin',
  fetchUrl: 'https://example.test/o/r.git',
  pushUrls: [],
  fetchRefspecs: ['+refs/heads/*:refs/remotes/origin/*'],
  credentialsInUrl: false,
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
export interface FakeRemoteServices {
  readonly services: RemoteApiServices;
  readonly calls: Call[];
  /** Scripts the answer of one method (`'fetch.fetch'`, `'push.push'`, ...). */
  readonly script: Script;
  readonly credentials: CredentialRequestFlow;
  readonly autoFetchEvents: EventBus<AutoFetchEvents>;
  readonly pauses: Set<string>;
  /** Calls of `method`. */
  callsTo(method: string): readonly Call[];
  /** Makes the next call of `method` fail with `code`. */
  failNext(method: string, code: 'AuthFailed' | 'Cancelled' | 'NotFound' | 'InvalidArgument'): void;
  /** Delays the answer of `method` until the returned function is called. */
  hold(method: string): () => void;
}

/** Builds the fakes on `clock`. */
export function fakeRemoteServices(clock: ClockPort): FakeRemoteServices {
  const calls: Call[] = [];
  const script: Script = {};
  const failures = new Map<string, AppError[]>();
  const holds = new Map<string, Promise<void>>();
  const pauses = new Set<string>();
  const autoFetchEvents = new EventBus<AutoFetchEvents>();
  const credentials = new CredentialRequestFlow({ clock, timeoutMs: 60_000 });

  /** Records, then answers: failure, script, or `fallback`. */
  async function call<V>(
    method: string,
    args: readonly unknown[],
    fallback: V,
  ): Promise<Result<V>> {
    calls.push({ method, args });
    const held = holds.get(method);
    if (held !== undefined) await held;
    const failure = failures.get(method)?.shift();
    if (failure !== undefined) return err(failure);
    const scripted = script[method];
    if (scripted !== undefined) {
      const v = (await (scripted as (...a: unknown[]) => unknown)(...args)) as Result<V> | V;
      // A scripted answer is a Result or a plain value.
      if (typeof v === 'object' && v !== null && 'ok' in v) return v;
      return ok(v);
    }
    return ok(fallback);
  }

  const noUpdates: FetchOutcome = { remotes: 'all', updates: [], warnings: [] };
  const pullResult: PullResult = {
    branch: 'refs/heads/main',
    upstream: 'refs/remotes/origin/main',
    strategy: 'ffOnly',
    status: 'upToDate',
    before: oid('a'),
    after: oid('a'),
    fetched: [],
    conflicts: 0,
  };
  const pushOutcome: PushOutcome = {
    remote: 'origin',
    branch: 'refs/heads/main',
    remoteBranch: 'refs/heads/main',
    updates: [
      {
        src: 'refs/heads/main',
        dst: 'refs/heads/main',
        status: 'fastForward',
        summary: 'aaa..bbb',
      },
    ],
    forced: false,
    upstreamSet: false,
  };
  const pushRefs: PushRefsOutcome = { remote: 'origin', updates: [] };
  const plan: PushParams = {
    remote: 'origin',
    branch: 'refs/heads/main',
    remoteBranch: 'refs/heads/main',
    force: false,
    setUpstream: false,
    followTags: false,
    noVerify: false,
  };

  const services: RemoteApiServices = {
    remotes: {
      list: (...a) => call('remotes.list', a, [sampleRemote]),
      add: (...a) => call('remotes.add', a, done(sampleRemote, 'j1')),
      remove: (...a) =>
        call(
          'remotes.remove',
          a,
          done<RemoteRemoveResult>(
            {
              remote: sampleRemote,
              url: sampleRemote.fetchUrl,
              noTags: false,
              refs: [{ ref: 'refs/remotes/origin/main', oid: oid('a') }],
              upstreams: [{ branch: 'main', upstream: 'origin/main' }],
            },
            'j2',
          ),
        ),
      rename: (...a) => call('remotes.rename', a, done({ ...sampleRemote, name: 'up' }, 'j3')),
      setUrl: (...a) =>
        call(
          'remotes.setUrl',
          a,
          done<RemoteSetUrlResult>({ remote: sampleRemote, previous: null }, 'j4'),
        ),
      lsRemote: (...a) =>
        call<LsRemoteResult>('remotes.lsRemote', a, {
          refs: [{ name: 'refs/heads/main', oid: oid('a') }],
          head: 'refs/heads/main',
        }),
    },
    fetch: { fetch: (...a) => call('fetch.fetch', a, noUpdates) },
    pull: { pull: (...a) => call('pull.pull', a, done(pullResult, 'j5')) },
    push: {
      push: (...a) => call('push.push', a, done(pushOutcome)),
      pushTags: (...a) => call('push.pushTags', a, done(pushRefs)),
      deleteRemoteRefs: (...a) => call('push.deleteRemoteRefs', a, done(pushRefs)),
      resolve: (...a) => call('push.resolve', a, plan),
    },
    clone: {
      clone: (...a) =>
        call('clone.clone', a, { path: '/tmp/clone' as never, kinds: ['full'] as const }),
    },
    credentials,
    proxy: {
      current: () => script['proxy.current']?.() as never,
      configure: (...a) => {
        calls.push({ method: 'proxy.configure', args: a });
        const f = script['proxy.configure'];
        return f === undefined ? ok(undefined) : (f as (...x: unknown[]) => Result<void>)(...a);
      },
      read: (...a) => call('proxy.read', a, { proxy: null, caInfo: null }),
      write: (...a) => call('proxy.write', a, undefined),
    },
    lfs: {
      status: (...a) => call('lfs.status', a, { installed: true, tracked: false, patterns: [] }),
      track: (...a) => call('lfs.track', a, { added: ['*.psd'] as readonly string[] }),
      untrack: (...a) => call('lfs.untrack', a, { removed: ['*.psd'] as readonly string[] }),
    },
    autoFetch: {
      events: autoFetchEvents,
      get pauses() {
        return [...pauses].sort();
      },
      configure: (...a) => {
        calls.push({ method: 'autoFetch.configure', args: a });
        const f = script['autoFetch.configure'];
        return f === undefined ? ok(undefined) : (f as (...x: unknown[]) => Result<void>)(...a);
      },
      pause: (r) => {
        calls.push({ method: 'autoFetch.pause', args: [r] });
        pauses.add(r);
      },
      resume: (r) => {
        calls.push({ method: 'autoFetch.resume', args: [r] });
        if (r === undefined) pauses.clear();
        else pauses.delete(r);
      },
      status: (s) => {
        calls.push({ method: 'autoFetch.status', args: [s] });
        return script['autoFetch.status']?.() as never;
      },
    },
    commitAndPush: (...a) =>
      call<CompositeResult>('commitAndPush', a, {
        status: 'completed',
        steps: [
          { name: 'commit', status: 'ok', value: done({ oid: oid('c') }, 'jc') },
          { name: 'push', status: 'ok', value: done(pushOutcome) },
        ],
      }),
  };

  return {
    services,
    calls,
    script,
    credentials,
    autoFetchEvents,
    pauses,
    callsTo: (method) => calls.filter((c) => c.method === method),
    failNext: (method, code) => {
      const list = failures.get(method) ?? [];
      list.push(AppError.create({ code, message: { key: `fake.${code}`, fallback: code } }));
      failures.set(method, list);
    },
    hold: (method) => {
      let release: () => void = () => undefined;
      holds.set(
        method,
        new Promise<void>((resolve) => {
          release = () => {
            holds.delete(method);
            resolve();
          };
        }),
      );
      return release;
    },
  };
}
