import { describe, expect, it } from 'vitest';

import { STDERR_TAIL_MAX, secret } from '@git-averse/kernel';

import { fakeInstallation, fakeRepo } from '../__fixtures__/helpers.js';
import { GitCommandBuilder } from '../command/builder.js';
import type { GitSubcommand } from '../command/subcommands.js';

import {
  StderrClassifier,
  defaultStderrMatchers,
  type StderrMatcher,
} from './stderr-classifier.js';

const cmd = (sub: GitSubcommand = 'status') =>
  GitCommandBuilder.for(fakeRepo(), fakeInstallation()).sub(sub).build();
const c = new StderrClassifier();

describe('StderrClassifier', () => {
  it('falls through to GitFailed with exit code and redacted details', () => {
    const e = c.classify(cmd('log'), 2, null, 'weird\n');
    expect(e.code).toBe('GitFailed');
    expect(e.message).toMatchObject({
      key: 'error.git.failed',
      params: { subcommand: 'log', exitCode: 2 },
    });
    expect(e.details).toMatchObject({ exitCode: 2, stderrTail: 'weird\n', gitVersion: '2.43.0' });
    expect(e.details['matcher']).toBeUndefined();
  });

  it('a signal death is GitFailed naming the signal, whatever stderr says', () => {
    const e = c.classify(cmd(), null, 'SIGKILL', 'fatal: not a git repository');
    expect(e.code).toBe('GitFailed');
    expect(e.message.key).toBe('error.git.killed');
    expect(e.details['signal']).toBe('SIGKILL');
    expect(e.details.exitCode).toBeUndefined();
  });

  it('keeps only the last 4 KB of stderr and redacts credentials', () => {
    const long = `${'x'.repeat(10_000)}\nfatal: not a git repository\n`;
    const e = c.classify(cmd(), 128, null, long);
    expect(e.code).toBe('NotARepository');
    expect(e.details.stderrTail?.length).toBeLessThanOrEqual(STDERR_TAIL_MAX);
    const s = secret('classifier-secret-123');
    const leaky = c.classify(
      cmd('fetch'),
      128,
      null,
      `fatal: unable to access 'https://u:pw@h/r/': x ${s}\n`,
    );
    expect(leaky.details.stderrTail).not.toContain('pw@');
    expect(leaky.details.stderrTail).not.toContain(s);
  });

  it('marks network failures retryable and lock failures retryable by default', () => {
    expect(
      c.classify(cmd('fetch'), 128, null, "fatal: unable to access 'x': Could not resolve host: h")
        .retryable,
    ).toBe(true);
    expect(
      c.classify(cmd(), 128, null, "fatal: Unable to create '/r/.git/index.lock': File exists.")
        .retryable,
    ).toBe(true);
    expect(c.classify(cmd(), 128, null, 'fatal: not a git repository').retryable).toBe(false);
  });

  it('attaches fixed details of the matcher (reason)', () => {
    const e = c.classify(
      cmd('push'),
      128,
      null,
      'fatal: The current branch x has no upstream branch.\n',
    );
    expect(e.details).toMatchObject({ matcher: 'noUpstream', reason: 'noUpstream' });
  });

  it('reads stdout only for the matchers and subcommands that report there', () => {
    const conflict = 'CONFLICT (content): Merge conflict in f\n';
    expect(c.classify(cmd('merge'), 1, null, '', conflict).code).toBe('Conflict');
    // A log subject that looks like a merge report is not a conflict.
    expect(c.classify(cmd('log'), 1, null, '', conflict).code).toBe('GitFailed');
    expect(
      c.classify(cmd('commit'), 1, null, '', 'nothing to commit, working tree clean\n').code,
    ).toBe('NothingToCommit');
    expect(c.classify(cmd('show'), 1, null, '', 'nothing to commit\n').code).toBe('GitFailed');
  });

  it('matches conflicts reported after a carriage-return progress line', () => {
    const e = c.classify(
      cmd('rebase'),
      1,
      null,
      'Rebasing (1/1)\rerror: could not apply abc1234... msg\n',
    );
    expect(e.code).toBe('Conflict');
  });

  it('distinguishes ref CAS failures from ref lock contention', () => {
    expect(
      c.classify(
        cmd('update-ref'),
        128,
        null,
        "fatal: cannot lock ref 'refs/heads/x': is at 1111111 but expected 2222222",
      ).code,
    ).toBe('PreconditionFailed');
    expect(
      c.classify(
        cmd('update-ref'),
        128,
        null,
        "fatal: cannot lock ref 'refs/heads/x': Unable to create '/r/.git/refs/heads/x.lock': File exists.",
      ).code,
    ).toBe('IndexLocked');
  });

  it('distinguishes ssh authentication from local permission errors', () => {
    expect(c.classify(cmd('fetch'), 128, null, 'git@h: Permission denied (publickey).').code).toBe(
      'AuthFailed',
    );
    expect(c.classify(cmd('add'), 128, null, 'error: open("f"): Permission denied\n').code).toBe(
      'Io',
    );
  });

  it('custom matchers run in order; the chain can be extended', () => {
    const custom: StderrMatcher = {
      id: 'lfs',
      code: 'Unsupported',
      message: { key: 'error.git.lfs', fallback: 'Git LFS is missing.' },
      stderr: [/git-lfs filter-process: git-lfs: command not found/],
    };
    const chain = new StderrClassifier([custom, ...defaultStderrMatchers]);
    expect(chain.matchers[0]).toBe(custom);
    expect(
      chain.classify(
        cmd('checkout'),
        128,
        null,
        'git-lfs filter-process: git-lfs: command not found',
      ).code,
    ).toBe('Unsupported');
    expect(chain.classify(cmd(), 128, null, 'fatal: not a git repository').code).toBe(
      'NotARepository',
    );
  });

  it('supports predicate-only matchers, subcommand filters and retryable overrides', () => {
    const exit5: StderrMatcher = {
      id: 'exit5',
      code: 'Stale',
      message: { key: 'k', fallback: 'f' },
      retryable: false,
      subcommands: ['fetch'],
      when: (i) => i.exitCode === 5,
    };
    const never: StderrMatcher = {
      id: 'never',
      code: 'Internal',
      message: { key: 'k', fallback: 'f' },
    };
    const chain = new StderrClassifier([never, exit5]);
    const e = chain.classify(cmd('fetch'), 5, null, '');
    expect(e.code).toBe('Stale');
    expect(e.retryable).toBe(false);
    expect(chain.classify(cmd('push'), 5, null, '').code).toBe('GitFailed');
    expect(chain.classify(cmd('fetch'), 4, null, '').code).toBe('GitFailed');
    const gated: StderrMatcher = { ...exit5, id: 'gated', stderr: [/boom/], when: () => false };
    expect(new StderrClassifier([gated]).classify(cmd('fetch'), 5, null, 'boom').code).toBe(
      'GitFailed',
    );
  });

  it('is stable for global regular expressions (lastIndex is reset)', () => {
    const g: StderrMatcher = {
      id: 'g',
      code: 'Io',
      message: { key: 'k', fallback: 'f' },
      stderr: [/disk/g],
    };
    const chain = new StderrClassifier([g]);
    for (let i = 0; i < 3; i++)
      expect(chain.classify(cmd(), 1, null, 'the disk is full').code).toBe('Io');
  });

  it('has unique matcher ids and a message for each', () => {
    const ids = defaultStderrMatchers.map((m) => m.id);
    expect(new Set(ids).size).toBe(ids.length);
    for (const m of defaultStderrMatchers) {
      expect(m.message.key).toBe(`error.git.${m.id}`);
      expect((m.stderr?.length ?? 0) + (m.stdout?.length ?? 0)).toBeGreaterThan(0);
    }
  });

  it('reports details precisely: exit code, signal, version, tail boundary', () => {
    const exact = 'y'.repeat(STDERR_TAIL_MAX);
    expect(c.classify(cmd(), 1, null, exact).details.stderrTail).toBe(exact);
    const over = `z${exact}`;
    expect(c.classify(cmd(), 1, null, over).details.stderrTail).toBe(exact);
    const weird = c.classify(cmd(), null, null, '');
    expect(weird.code).toBe('GitFailed');
    expect(weird.message.params).toEqual({ subcommand: 'status', exitCode: -1 });
    expect('exitCode' in weird.details).toBe(false);
    expect('signal' in weird.details).toBe(false);
    const noVersion = { ...cmd() };
    delete (noVersion as { gitVersion?: string }).gitVersion;
    expect('gitVersion' in c.classify(noVersion, 1, null, '').details).toBe(false);
    const killed = c.classify(cmd('fetch'), null, 'SIGTERM', '');
    expect(killed.message).toEqual({
      key: 'error.git.killed',
      fallback: 'git {subcommand} was terminated by {signal}.',
      params: { subcommand: 'fetch', signal: 'SIGTERM' },
    });
    expect(c.classify(cmd('log'), 3, null, '').message.fallback).toBe(
      'git {subcommand} failed with exit code {exitCode}.',
    );
    // Without an override the code's default retryability applies.
    expect(c.classify(cmd(), 128, null, 'fatal: not a git repository').retryable).toBe(false);
  });

  it('every default matcher has a translatable message', () => {
    for (const m of defaultStderrMatchers) {
      expect(m.message.fallback.trim().length, m.id).toBeGreaterThan(10);
      expect(m.message.fallback, m.id).toMatch(/\.$/);
      expect(m.message.fallback.includes('{'), m.id).toBe(false);
    }
    const e = c.classify(cmd(), 128, null, 'fatal: not a git repository');
    expect(e.message).toEqual({
      key: 'error.git.notARepository',
      fallback: 'This folder is not a git repository.',
    });
  });
});
