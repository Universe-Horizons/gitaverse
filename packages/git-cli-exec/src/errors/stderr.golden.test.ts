/**
 * Golden corpus of git stderr (ADR-0003 layer G): every case maps to its expected ErrorCode,
 * and the benign set (warnings, hints, progress, hook chatter) never matches a matcher — it is
 * success on exit 0 and GitFailed otherwise. Real samples were recorded from git 2.43.0 under
 * LC_ALL=C (temporary paths rewritten to /tmp/fx); remote/forge texts are transcribed.
 */
import { readFileSync, readdirSync } from 'node:fs';
import { dirname, join } from 'node:path';
import { fileURLToPath } from 'node:url';

import { describe, expect, it } from 'vitest';

import type { ErrorCode } from '@git-averse/kernel';
import { FakeProcessSpawner } from '@git-averse/testing';

import {
  fakeInstallation,
  fakeRepo,
  makeExecutor,
  unwrap,
  unwrapErr,
} from '../__fixtures__/helpers.js';
import { GitCommandBuilder } from '../command/builder.js';
import type { GitCommand } from '../command/git-command.js';
import { isGitSubcommand } from '../command/subcommands.js';

import { StderrClassifier, defaultStderrMatchers } from './stderr-classifier.js';

const root = join(dirname(fileURLToPath(import.meta.url)), '__golden__');

interface Case {
  readonly subcommand: string;
  readonly exitCode: number;
  readonly code: ErrorCode;
  readonly source: string;
}
interface BenignCase {
  readonly subcommand: string;
  readonly source: string;
}

function load<T>(dir: string): Record<string, T> {
  // expected.json is test data maintained next to the corpus; its shape is checked below.
  return JSON.parse(readFileSync(join(root, dir, 'expected.json'), 'utf8')) as Record<string, T>;
}

function read(dir: string, file: string): string {
  try {
    return readFileSync(join(root, dir, file), 'utf8');
  } catch {
    return '';
  }
}

function cmdFor(sub: string): GitCommand {
  expect(isGitSubcommand(sub), sub).toBe(true);
  return GitCommandBuilder.for(fakeRepo(), fakeInstallation())
    .sub(sub as 'status')
    .build();
}

const cases = load<Case>('stderr');
const benign = load<BenignCase>('benign');
const classifier = new StderrClassifier();

describe('stderr corpus', () => {
  it('has at least 40 cases, each with an input file, and no orphan files', () => {
    const names = Object.keys(cases);
    expect(names.length).toBeGreaterThanOrEqual(40);
    const files = readdirSync(join(root, 'stderr')).filter((f) => f !== 'expected.json');
    for (const f of files) {
      const base = f.replace(/\.stdout\.txt$|\.txt$/, '');
      expect(names, `orphan golden file ${f}`).toContain(base);
    }
    for (const n of names) expect(files, n).toContain(`${n}.txt`);
  });

  it.each(Object.entries(cases))('%s', (name, c) => {
    const stderr = read('stderr', `${name}.txt`);
    const stdout = read('stderr', `${name}.stdout.txt`);
    const e = classifier.classify(cmdFor(c.subcommand), c.exitCode, null, stderr, stdout);
    expect(e.code, `${name}: ${String(e.details['matcher'])}`).toBe(c.code);
    expect(e.details.exitCode).toBe(c.exitCode);
    expect(e.details.gitVersion).toBe('2.43.0');
    expect(e.details.command?.[0]).toBe('git');
    expect(typeof e.details.stderrTail).toBe('string');
    expect(e.message.fallback.length).toBeGreaterThan(0);
  });

  it('covers every matcher of the default chain', () => {
    const fired = new Set<string>();
    for (const [name, c] of Object.entries(cases)) {
      const m = classifier.match({
        cmd: cmdFor(c.subcommand),
        exitCode: c.exitCode,
        signal: null,
        stderr: read('stderr', `${name}.txt`),
        stdout: read('stderr', `${name}.stdout.txt`),
      });
      if (m !== undefined) fired.add(m.id);
    }
    expect(defaultStderrMatchers.map((m) => m.id).filter((id) => !fired.has(id))).toEqual([]);
  });
});

describe('benign stderr', () => {
  it('has a non-trivial set', () => {
    expect(Object.keys(benign).length).toBeGreaterThanOrEqual(20);
  });

  it.each(Object.entries(benign))(
    '%s maps to GitFailed on a non-zero exit (no false positive)',
    (name, c) => {
      const stderr = read('benign', `${name}.txt`);
      for (const exitCode of [1, 128]) {
        const e = classifier.classify(cmdFor(c.subcommand), exitCode, null, stderr);
        expect(e.code, `${name} matched ${String(e.details['matcher'])}`).toBe('GitFailed');
      }
    },
  );

  it.each(Object.entries(benign))('%s stays a success on exit 0', async (name, c) => {
    const stderr = read('benign', `${name}.txt`);
    const spawner = new FakeProcessSpawner();
    spawner.on([]).stderr(stderr).exit(0);
    const { executor } = makeExecutor(spawner);
    const out = unwrap(await executor.run(cmdFor(c.subcommand)));
    expect(out.stderr).toBe(stderr);
    spawner.on([]).stderr(stderr).exit(2);
    expect(unwrapErr(await executor.run(cmdFor(c.subcommand))).code).toBe('GitFailed');
  });
});
