/** Shared helpers of the host-node tests. */
import { mkdtemp } from 'node:fs/promises';
import { cpus, tmpdir } from 'node:os';
import { isAbsolute, join } from 'node:path';

import { NodeEnv } from '@git-averse/adapter-node';
import type { IsolatedGitEnv } from '@git-averse/git-fixtures';
import type { LogLevel, LogRecord, LoggerSink } from '@git-averse/kernel';
import {
  FakeClock,
  FakeEnv,
  FakeFileWatcher,
  FakeProcessSpawner,
  InMemoryDocumentStore,
  InMemoryFileSystem,
  type FakeEnvOptions,
} from '@git-averse/testing';

import { createCore, type Core, type CoreOptions } from '../core.js';

/** The error shapes of `AppError` and of the wire `ErrorDto`. */
export interface ErrorLike {
  readonly code: string;
  readonly message: { readonly fallback: string };
}

/** A `Result` of the core or of the API client. */
export type ResultLike<T, E extends ErrorLike = ErrorLike> =
  { readonly ok: true; readonly value: T } | { readonly ok: false; readonly error: E };

/** Unwraps an Ok or fails the test. */
export function must<T>(r: ResultLike<T>): T {
  if (!r.ok) throw new Error(`expected Ok, got Err ${r.error.code}: ${r.error.message.fallback}`);
  return r.value;
}

/** Unwraps an Err or fails the test. */
export function mustErr<T, E extends ErrorLike>(r: ResultLike<T, E>): E {
  if (r.ok) throw new Error('expected Err, got Ok');
  return r.error;
}

/** A sink that records what it is given and when it is flushed. */
export class RecordingSink implements LoggerSink {
  readonly records: LogRecord[] = [];
  /** `'flush'` markers interleaved with the `msg` of every record, in arrival order. */
  readonly timeline: string[] = [];
  flushes = 0;
  failFlush = false;

  write(record: LogRecord): void {
    this.records.push(record);
    this.timeline.push(record.msg);
  }

  flush(): Promise<void> {
    this.flushes++;
    this.timeline.push('flush');
    return this.failFlush ? Promise.reject(new Error('flush failed')) : Promise.resolve();
  }

  /** The `step` field of every `core.dispose.step` record, in order. */
  steps(): string[] {
    return this.records
      .filter((r) => r.msg === 'core.dispose.step')
      .map((r) => String(r.fields['step']));
  }

  find(msg: string): LogRecord[] {
    return this.records.filter((r) => r.msg === msg);
  }
}

/** Everything fake: a core over these starts without touching the machine. */
export interface FakeHost {
  readonly env: FakeEnv;
  readonly fs: InMemoryFileSystem;
  readonly spawner: FakeProcessSpawner;
  readonly clock: FakeClock;
  readonly store: InMemoryDocumentStore;
  readonly watcher: FakeFileWatcher;
  readonly sink: RecordingSink;
  readonly options: CoreOptions;
}

/** A host whose PATH holds a fake git 2.43.0 at `/usr/bin/git`. */
export function fakeHost(
  envOptions: FakeEnvOptions = {},
  extra: Partial<CoreOptions> = {},
  logLevel: LogLevel | null = 'debug',
): FakeHost {
  const env = new FakeEnv({ platform: 'linux', vars: { PATH: '/usr/bin' }, ...envOptions });
  const fs = new InMemoryFileSystem();
  fs.seed({ '/usr/bin/git': 'bin' });
  const spawner = new FakeProcessSpawner();
  spawner
    .on({ executable: '/usr/bin/git', args: ['--version'], exact: true })
    .stdout('git version 2.43.0\n')
    .exit(0)
    .persist();
  const clock = new FakeClock();
  const store = new InMemoryDocumentStore();
  const watcher = new FakeFileWatcher();
  const sink = new RecordingSink();
  const options: CoreOptions = {
    env,
    sinks: [sink],
    ...(logLevel === null ? {} : { logLevel }),
    overrides: { fs, spawner, clock, store, watcher },
    ...extra,
  };
  return { env, fs, spawner, clock, store, watcher, sink, options };
}

/** A `NodeEnv` whose HOME and XDG directories are the isolated git environment's. */
export function isolatedNodeEnv(iso: IsolatedGitEnv): NodeEnv {
  return new NodeEnv('git-averse', {
    platform: process.platform,
    env: iso.env,
    homedir: iso.home,
    tmpdir: tmpdir(),
    cpuCount: Math.max(1, cpus().length),
  });
}

/** Lets pending promise callbacks run. */
export async function flushMicrotasks(rounds = 10): Promise<void> {
  for (let i = 0; i < rounds; i++) await Promise.resolve();
}

/** The fixture git as `gitPath` when it is an absolute path (else the PATH search finds it). */
export function gitPathOf(iso: IsolatedGitEnv): { gitPath?: string } {
  return isAbsolute(iso.git) ? { gitPath: iso.git } : {};
}

/** Starts a real core (real git, real file system) in the isolated environment. */
export async function bootRealCore(
  iso: IsolatedGitEnv,
  extra: Partial<CoreOptions> = {},
): Promise<{ core: Core; appDataDir: string; sink: RecordingSink }> {
  const appDataDir = extra.appDataDir ?? (await mkdtemp(join(tmpdir(), 'ga-host-data-')));
  const sink = new RecordingSink();
  const created = await createCore({
    env: isolatedNodeEnv(iso),
    ...gitPathOf(iso),
    appDataDir,
    logLevel: 'debug',
    sinks: [sink],
    ...extra,
  });
  return { core: must(created), appDataDir, sink };
}
