/**
 * Unit-test stack: the rewrite engine over a scripted `FakeProcessSpawner`, an in-memory file
 * system (git's state files are seeded by the tests, also "while git runs" through
 * {@link FakeRewriteStack.onGit}) and a scripted object pool.
 */
import type { RepositoryInfo } from '@git-averse/domain';
import {
  GitExecutor,
  ProcessScheduler,
  StderrClassifier,
  capabilitiesFor,
  parseGitVersion,
  type GitInstallation,
} from '@git-averse/git-cli-exec';
import { noopMetrics, type Result } from '@git-averse/kernel';
import type { Platform, ProcessSpec } from '@git-averse/ports';
import {
  FakeClock,
  FakeProcessSpawner,
  InMemoryFileSystem,
  RecordingLogger,
  type ScriptedResponse,
} from '@git-averse/testing';

import { ScriptedPool } from '../../read/__fixtures__/scripted-pool.js';
import { argvPrefix, fakeRepo } from '../../write/__fixtures__/fake-stack.js';
import { createGitCliRewriteEngine } from '../engine.js';
import type { RewriteEngine } from '../types.js';

export {
  OID_A,
  OID_B,
  OID_C,
  argvPrefix,
  fakeRepo,
  sha,
} from '../../write/__fixtures__/fake-stack.js';

export interface FakeRewriteStack {
  readonly spawner: FakeProcessSpawner;
  /** Spawns other than git (merge tools). */
  readonly toolSpawner: FakeProcessSpawner;
  readonly clock: FakeClock;
  readonly fs: InMemoryFileSystem;
  readonly logger: RecordingLogger;
  readonly installation: GitInstallation;
  readonly engine: RewriteEngine;
  readonly repo: RepositoryInfo;
  readonly pool: ScriptedPool;
  /** How many pools the engine asked for. */
  readonly poolsCreated: () => number;
  /** Argument lists after {@link argvPrefix}, one per git spawn. */
  argvs(): string[][];
  stdinOf(i: number): string;
  envOf(i: number): Readonly<Record<string, string>>;
  /**
   * Scripts a git command whose argv contains `tokens`; `effect` runs when it is spawned (to
   * leave state files behind, as git would).
   */
  onGit(tokens: readonly string[], effect?: () => void): ScriptedResponse;
  /** `<gitDir>/<rel>` of the fake repository. */
  gitPath(rel: string): string;
}

function unwrapLocal<T>(r: Result<T>): T {
  if (!r.ok) throw new Error(r.error.message.fallback);
  return r.value;
}

function contains(args: readonly string[], tokens: readonly string[]): boolean {
  for (let at = 0; at + tokens.length <= args.length; at++) {
    if (tokens.every((t, i) => args[at + i] === t)) return true;
  }
  return false;
}

export function fakeRewriteStack(
  o: { platform?: Platform; bare?: boolean; version?: string; noSpawner?: boolean } = {},
): FakeRewriteStack {
  const platform = o.platform ?? 'linux';
  const clock = new FakeClock();
  const spawner = new FakeProcessSpawner({ clock });
  const toolSpawner = new FakeProcessSpawner({ clock });
  const fs = new InMemoryFileSystem({ windows: platform === 'win32', clock });
  const logger = new RecordingLogger();
  const version = unwrapLocal(parseGitVersion(`git version ${o.version ?? '2.43.0'}`));
  const executable = platform === 'win32' ? 'C:\\Git\\cmd\\git.exe' : '/usr/bin/git';
  const installation: GitInstallation = {
    executable,
    version,
    capabilities: capabilitiesFor(version, executable, platform),
    env: { PATH: '/usr/bin:/bin', HOME: '/home/test', DISPLAY: ':0' },
    platform,
  };
  const scheduler = new ProcessScheduler({
    maxConcurrent: 4,
    reservedInteractive: 1,
    perRepoMax: 4,
    clock,
    metrics: noopMetrics,
  });
  const executor = new GitExecutor({
    spawner,
    scheduler,
    clock,
    logger,
    metrics: noopMetrics,
    classifier: new StderrClassifier(),
    indexLockRetryDelayMs: 0,
  });
  const pool = new ScriptedPool();
  let created = 0;
  const engine = createGitCliRewriteEngine({
    installation,
    executor,
    fs,
    clock,
    logger,
    pool: () => {
      created++;
      return pool;
    },
    ...(o.noSpawner === true ? {} : { spawner: toolSpawner }),
  });
  const repo = fakeRepo({ platform, ...(o.bare === undefined ? {} : { bare: o.bare }) });
  const sep = platform === 'win32' ? '\\' : '/';
  const dec = new TextDecoder();
  return {
    spawner,
    toolSpawner,
    clock,
    fs,
    logger,
    installation,
    engine,
    repo,
    pool,
    poolsCreated: () => created,
    argvs: () =>
      spawner.calls.map((c) => {
        const args = [...c.args];
        const head = args.slice(0, argvPrefix.length);
        if (head.join('\0') !== argvPrefix.join('\0'))
          throw new Error(`unexpected prefix ${head.join(' ')}`);
        return args.slice(argvPrefix.length);
      }),
    stdinOf: (i) => dec.decode(spawner.calls[i]?.stdin ?? new Uint8Array()),
    envOf: (i) => spawner.calls[i]?.spec.env ?? {},
    onGit: (tokens, effect) =>
      spawner.on((spec: ProcessSpec) => {
        if (!contains(spec.args, tokens)) return false;
        effect?.();
        return true;
      }),
    gitPath: (rel) => `${repo.gitDir}${sep}${rel.split('/').join(sep)}`,
  };
}

/** One `ls-files -u -z` record. */
export function unmergedRecord(mode: string, oid: string, stage: 1 | 2 | 3, path: string): string {
  return `${mode} ${oid} ${String(stage)}\t${path}\0`;
}

/**
 * Scripts the reads every settle does after a rewrite command: `ls-files -u -z` (the unmerged
 * listing) and `rev-parse HEAD^{commit}` (HEAD, or exit 1 for an unborn HEAD). Persistent.
 */
export function scriptSettle(
  s: FakeRewriteStack,
  o: { readonly unmerged?: string; readonly head?: string | null } = {},
): void {
  s.spawner
    .on(['ls-files', '-u', '-z'])
    .stdout(o.unmerged ?? '')
    .persist();
  if (o.head === null) s.spawner.on(['rev-parse', '-q', '--verify']).exit(1).persist();
  else
    s.spawner
      .on(['rev-parse', '-q', '--verify'])
      .stdout(`${o.head ?? 'a'.repeat(40)}\n`)
      .persist();
}
