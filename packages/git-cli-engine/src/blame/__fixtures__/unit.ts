/** A blame port over a FakeProcessSpawner (unit tests). */
import { GitExecutor, ProcessScheduler, StderrClassifier } from '@git-averse/git-cli-exec';
import { noopMetrics } from '@git-averse/kernel';
import {
  FakeClock,
  FakeMetrics,
  FakeProcessSpawner,
  InMemoryFileSystem,
  RecordingLogger,
} from '@git-averse/testing';

import { fakeInstallation, stripPrefix } from '../../read/__fixtures__/helpers.js';
import { createGitCliBlame, type GitCliBlame } from '../engine.js';
import type { BlameHunk } from '../types.js';

import { renderPorcelain } from './render.js';

export interface UnitBlame {
  readonly blame: GitCliBlame;
  readonly spawner: FakeProcessSpawner;
  readonly logger: RecordingLogger;
  /** argv (without the engine's global prefix) of spawn `i`. */
  args(i: number): readonly string[];
  /** Every spawn's argv minus the global prefix. */
  allArgs(): (readonly string[])[];
}

export function unitBlame(o: { cacheMaxBytes?: number; version?: string } = {}): UnitBlame {
  const spawner = new FakeProcessSpawner();
  const clock = new FakeClock();
  const logger = new RecordingLogger();
  const executor = new GitExecutor({
    spawner,
    scheduler: new ProcessScheduler({
      maxConcurrent: 8,
      reservedInteractive: 1,
      perRepoMax: 8,
      clock,
      metrics: noopMetrics,
    }),
    clock,
    logger,
    metrics: new FakeMetrics(),
    classifier: new StderrClassifier(),
    indexLockRetryDelayMs: 0,
  });
  const blame = createGitCliBlame({
    installation: fakeInstallation(o.version),
    executor,
    fs: new InMemoryFileSystem({}),
    clock,
    logger,
    ...(o.cacheMaxBytes === undefined ? {} : { cacheMaxBytes: o.cacheMaxBytes }),
  });
  return {
    blame,
    spawner,
    logger,
    args: (i) => stripPrefix(spawner.calls[i]?.args ?? []),
    allArgs: () => spawner.calls.map((c) => stripPrefix(c.args)),
  };
}

/** A hunk with fixed metadata. */
export function hunk(
  oid: string,
  finalStart: number,
  lines: readonly string[],
  o: Partial<BlameHunk> = {},
): BlameHunk {
  return {
    oid: oid as BlameHunk['oid'],
    finalStart,
    lineCount: lines.length,
    origStart: finalStart,
    path: 'f.txt' as BlameHunk['path'],
    author: { name: 'Ann', email: 'ann@example.com', time: 1700000000, offsetMinutes: 0 },
    committer: { name: 'Ann', email: 'ann@example.com', time: 1700000000, offsetMinutes: 0 },
    summary: 'subject',
    boundary: false,
    lines,
    ...o,
  };
}

export const porcelain = renderPorcelain;
