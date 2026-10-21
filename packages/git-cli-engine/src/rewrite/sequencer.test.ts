import { describe, expect, it } from 'vitest';

import type { Oid } from '@git-averse/domain';

import {
  OID_A,
  OID_B,
  OID_C,
  fakeRewriteStack,
  scriptSettle,
  unmergedRecord,
  type FakeRewriteStack,
} from './__fixtures__/fake-stack.js';
import { cherryPickArgvLimit } from './cherry-pick.js';
import { countTodoCommands, lastDoneCommit } from './sequencer.js';

function seedRebase(s: FakeRewriteStack, extra: Record<string, string> = {}): void {
  s.fs.seed({
    [s.gitPath('rebase-merge/interactive')]: '',
    [s.gitPath('rebase-merge/onto')]: `${OID_C}\n`,
    ...Object.fromEntries(Object.entries(extra).map(([k, v]) => [s.gitPath(k), v])),
  });
}

describe('CherryPickCli.pick', () => {
  it('maps every option, oids after --end-of-options, no editor', async () => {
    const s = fakeRewriteStack();
    s.onGit(['cherry-pick']).stdout('[main 1234] t1\n');
    scriptSettle(s, { head: OID_C });
    const r = await s.engine.cherryPick.pick(s.repo, {
      oids: [OID_A, OID_B],
      noCommit: true,
      recordOrigin: true,
      mainline: 2,
      allowEmpty: true,
      keepRedundant: true,
    });
    expect(r).toEqual({ ok: true, value: { status: 'completed', head: OID_C } });
    expect(s.argvs()[0]).toEqual([
      '--literal-pathspecs',
      'cherry-pick',
      '--no-commit',
      '-x',
      '-m',
      '2',
      '--allow-empty',
      '--keep-redundant-commits',
      '--end-of-options',
      OID_A,
      OID_B,
    ]);
    expect(s.envOf(0)['GIT_EDITOR']).toBe(':');
  });

  it('passes more than cherryPickArgvLimit ids on stdin, in order', async () => {
    const s = fakeRewriteStack();
    s.onGit(['cherry-pick']).stdout('');
    scriptSettle(s, { head: OID_C });
    const oids = Array.from({ length: cherryPickArgvLimit + 1 }, (_, i) =>
      i % 2 === 0 ? OID_A : OID_B,
    );
    const r = await s.engine.cherryPick.pick(s.repo, { oids });
    expect(r.ok).toBe(true);
    expect(s.argvs()[0]).toEqual(['--literal-pathspecs', 'cherry-pick', '--stdin']);
    expect(s.stdinOf(0)).toBe(`${oids.join('\n')}\n`);
  });

  it.each([
    [{ oids: [] }],
    [{ oids: 'x' as never }],
    [{ oids: ['nope' as Oid] }],
    [{ oids: [7 as never] }],
    [{ oids: [OID_A], mainline: 0 }],
    [{ oids: [OID_A], mainline: Number.NaN }],
  ])('refuses %j', async (opts) => {
    const s = fakeRewriteStack();
    const r = await s.engine.cherryPick.pick(s.repo, opts);
    expect(r.ok ? 'ok' : r.error.code).toBe('InvalidArgument');
    expect(s.spawner.calls).toHaveLength(0);
  });

  it('refuses a bare repository and reports unreadable state', async () => {
    const bare = fakeRewriteStack({ bare: true });
    const r = await bare.engine.cherryPick.pick(bare.repo, { oids: [OID_A] });
    expect(r.ok ? 'ok' : r.error.code).toBe('PreconditionFailed');
    const s = fakeRewriteStack();
    s.fs.failNext('stat', 'Io');
    expect((await s.engine.cherryPick.pick(s.repo, { oids: [OID_A] })).ok).toBe(false);
  });

  it.each([
    [`error: commit ${OID_A} is a merge but no -m option was given.\n`, 'mainlineRequired'],
    [`error: mainline was specified but commit ${OID_A} is not a merge.\n`, 'notAMerge'],
  ])('maps %j', async (stderr, reason) => {
    const s = fakeRewriteStack();
    s.onGit(['cherry-pick']).stderr(stderr).exit(128);
    scriptSettle(s);
    const r = await s.engine.cherryPick.pick(s.repo, { oids: [OID_A] });
    expect(r.ok ? 'ok' : `${r.error.code}/${String(r.error.details['reason'])}`).toBe(
      `InvalidArgument/${reason}`,
    );
  });

  it('an emptied pick stops as empty; NothingToCommit too', async () => {
    for (const [stdout, stderr] of [
      ['', 'The previous cherry-pick is now empty, possibly due to conflict resolution.\n'],
      ['nothing to commit, working tree clean\n', ''],
    ] as const) {
      const s = fakeRewriteStack();
      s.onGit(['cherry-pick'], () => {
        s.fs.seed({ [s.gitPath('CHERRY_PICK_HEAD')]: `${OID_A}\n` });
      })
        .stdout(stdout)
        .stderr(stderr)
        .exit(1);
      scriptSettle(s, { head: OID_B });
      const r = await s.engine.cherryPick.pick(s.repo, { oids: [OID_A] });
      expect(r).toEqual({
        ok: true,
        value: {
          status: 'stopped',
          reason: 'empty',
          operation: { kind: 'cherryPick', head: OID_A },
          conflicts: [],
          head: OID_B,
        },
      });
    }
  });

  it('a stop for another reason is other', async () => {
    const s = fakeRewriteStack();
    s.onGit(['cherry-pick'], () => {
      s.fs.seed({ [s.gitPath('CHERRY_PICK_HEAD')]: `${OID_A}\n` });
    })
      .stderr('error: something\n')
      .exit(1);
    scriptSettle(s, { head: OID_B });
    const r = await s.engine.cherryPick.pick(s.repo, { oids: [OID_A] });
    expect(r.ok && r.value.status === 'stopped' && r.value.reason).toBe('other');
  });
});

describe('SequencerCli', () => {
  it.each([
    [{ MERGE_HEAD: `${OID_A}\n` }, 'merge'],
    [{ CHERRY_PICK_HEAD: `${OID_A}\n` }, 'cherry-pick'],
    [{ REVERT_HEAD: `${OID_A}\n` }, 'revert'],
    [{ 'rebase-merge/onto': `${OID_A}\n` }, 'rebase'],
  ] as const)('continue on %j runs git %s --continue', async (files, family) => {
    const s = fakeRewriteStack();
    s.fs.seed(Object.fromEntries(Object.entries(files).map(([k, v]) => [s.gitPath(k), v])));
    s.onGit([family, '--continue'], () => {
      for (const k of Object.keys(files)) void s.fs.remove(s.gitPath(k), { recursive: false });
      void s.fs.remove(s.gitPath('rebase-merge'), { recursive: true });
    });
    scriptSettle(s, { head: OID_B });
    const r = await s.engine.sequencer.continue(s.repo);
    expect(r).toEqual({ ok: true, value: { status: 'completed', head: OID_B } });
    const argv = s.argvs().find((a) => a.includes('--continue'));
    expect(argv).toEqual(['--literal-pathspecs', family, '--continue']);
  });

  it('continue refuses unresolved conflicts without running the command', async () => {
    const s = fakeRewriteStack();
    s.fs.seed({ [s.gitPath('MERGE_HEAD')]: `${OID_A}\n` });
    scriptSettle(s, { unmerged: unmergedRecord('100644', OID_A, 2, 'a b') });
    const r = await s.engine.sequencer.continue(s.repo);
    expect(r.ok).toBe(false);
    if (!r.ok) {
      expect(r.error.code).toBe('Conflict');
      expect(r.error.details).toMatchObject({ reason: 'unresolvedConflicts', paths: ['a b'] });
    }
    expect(s.argvs().some((a) => a.includes('--continue'))).toBe(false);
  });

  it('noOperation for none and bisect; skipUnsupported for a merge', async () => {
    const s = fakeRewriteStack();
    for (const call of [
      () => s.engine.sequencer.continue(s.repo),
      () => s.engine.sequencer.skip(s.repo),
      () => s.engine.sequencer.abort(s.repo),
    ]) {
      const r = await call();
      expect(r.ok ? 'ok' : r.error.details['reason']).toBe('noOperation');
    }
    s.fs.seed({ [s.gitPath('BISECT_START')]: 'main\n' });
    const b = await s.engine.sequencer.continue(s.repo);
    expect(b.ok ? 'ok' : b.error.details['reason']).toBe('noOperation');
    const m = fakeRewriteStack();
    m.fs.seed({ [m.gitPath('MERGE_HEAD')]: `${OID_A}\n` });
    const r = await m.engine.sequencer.skip(m.repo);
    expect(r.ok ? 'ok' : r.error.details['reason']).toBe('skipUnsupported');
    expect(m.spawner.calls).toHaveLength(0);
  });

  it('refuses a git am session (rebase-apply/applying) without running git', async () => {
    const s = fakeRewriteStack();
    s.fs.seed({
      [s.gitPath('rebase-apply/applying')]: '',
      [s.gitPath('rebase-apply/next')]: '1\n',
      [s.gitPath('rebase-apply/last')]: '2\n',
    });
    for (const call of [
      () => s.engine.sequencer.continue(s.repo),
      () => s.engine.sequencer.skip(s.repo),
      () => s.engine.sequencer.abort(s.repo),
    ]) {
      const r = await call();
      expect(r.ok ? 'ok' : `${r.error.code}:${String(r.error.details['reason'])}`).toBe(
        'Unsupported:amInProgress',
      );
    }
    expect(s.spawner.calls).toHaveLength(0);
  });

  it('maps git saying nothing is in progress', async () => {
    const s = fakeRewriteStack();
    s.fs.seed({ [s.gitPath('CHERRY_PICK_HEAD')]: `${OID_A}\n` });
    s.onGit(
      ['cherry-pick', '--skip'],
      () => void s.fs.remove(s.gitPath('CHERRY_PICK_HEAD'), { recursive: false }),
    )
      .stderr('error: no cherry-pick or revert in progress\n')
      .exit(128);
    scriptSettle(s);
    const r = await s.engine.sequencer.skip(s.repo);
    expect(r.ok ? 'ok' : r.error.details['reason']).toBe('noOperation');
  });

  it('rebase continue resumes the bridge editor and comment char, then cleans up', async () => {
    const s = fakeRewriteStack();
    seedRebase(s);
    s.fs.seed({
      [s.gitPath('git-averse/rebase-bridge/editor.sh')]: '#!/bin/sh\n',
      [s.gitPath('git-averse/rebase-bridge/comment-char')]: ';',
    });
    s.onGit(['rebase', '--continue'], () => {
      void s.fs.remove(s.gitPath('rebase-merge'), { recursive: true });
    });
    scriptSettle(s, { head: OID_B });
    const r = await s.engine.sequencer.continue(s.repo);
    expect(r.ok && r.value.status).toBe('completed');
    const i = s.argvs().findIndex((a) => a.includes('--continue'));
    expect(s.argvs()[i]).toEqual([
      '--literal-pathspecs',
      '-c',
      'core.commentChar=;',
      'rebase',
      '--continue',
    ]);
    const script = s.gitPath('git-averse/rebase-bridge/editor.sh');
    expect(s.envOf(i)['GIT_EDITOR']).toBe(`sh '${script}' msg`);
    expect(s.envOf(i)['GIT_SEQUENCE_EDITOR']).toBe(':');
    expect(s.fs.list().some((f) => f.path.includes('rebase-bridge'))).toBe(false);
  });

  it('rebase skip without bridge files uses no editor and keeps nothing; a stop keeps state', async () => {
    const s = fakeRewriteStack();
    seedRebase(s);
    s.onGit(['rebase', '--skip']).stderr('CONFLICT (content): x\n').exit(1);
    scriptSettle(s, {
      head: OID_A,
      unmerged: unmergedRecord('100644', OID_B, 3, 'x'),
    });
    const r = await s.engine.sequencer.skip(s.repo);
    expect(r.ok && r.value.status === 'stopped' && r.value.reason).toBe('conflicts');
    expect(s.envOf(0)['GIT_EDITOR'] ?? s.envOf(1)['GIT_EDITOR']).toBe(':');
  });

  it('a bridge without a comment char passes none', async () => {
    const s = fakeRewriteStack();
    seedRebase(s);
    s.fs.seed({ [s.gitPath('git-averse/rebase-bridge/editor.sh')]: '#!/bin/sh\n' });
    scriptSettle(s);
    s.onGit(['rebase', '--continue']).exit(0);
    const r = await s.engine.sequencer.continue(s.repo);
    expect(r.ok).toBe(true);
    const argv = s.argvs().find((a) => a.includes('--continue'));
    expect(argv).toEqual(['--literal-pathspecs', 'rebase', '--continue']);
  });

  it('abort runs git <op> --abort and removes the bridge once the rebase is gone', async () => {
    const s = fakeRewriteStack();
    seedRebase(s);
    s.fs.seed({ [s.gitPath('git-averse/rebase-bridge/editor.sh')]: '#!/bin/sh\n' });
    s.onGit(['rebase', '--abort'], () => {
      void s.fs.remove(s.gitPath('rebase-merge'), { recursive: true });
    });
    const r = await s.engine.sequencer.abort(s.repo);
    expect(r).toEqual({ ok: true, value: undefined });
    expect(s.argvs()[0]).toEqual(['--literal-pathspecs', 'rebase', '--abort']);
    expect(s.fs.list().some((f) => f.path.includes('rebase-bridge'))).toBe(false);

    const m = fakeRewriteStack();
    m.fs.seed({ [m.gitPath('MERGE_HEAD')]: `${OID_A}\n` });
    m.onGit(['merge', '--abort']).stderr('fatal: boom\n').exit(128);
    const r2 = await m.engine.sequencer.abort(m.repo);
    expect(r2.ok ? 'ok' : r2.error.code).toBe('GitFailed');
  });

  it('state reports rebase position from stopped-sha, done and the todo', async () => {
    const s = fakeRewriteStack();
    seedRebase(s, {
      'rebase-merge/stopped-sha': `${OID_B}\n`,
      'rebase-merge/git-rebase-todo': `pick ${OID_A} x\n# comment\n\nexec make\nbreak\n`,
    });
    scriptSettle(s);
    const r = await s.engine.sequencer.state(s.repo);
    expect(r).toEqual({
      ok: true,
      value: {
        operation: { kind: 'rebase', interactive: true, onto: OID_C },
        conflicts: [],
        stoppedAt: OID_B,
        remaining: 3,
      },
    });
    const t = fakeRewriteStack();
    seedRebase(t, {
      'rebase-merge/stopped-sha': 'abc1234\n',
      'rebase-merge/done': `pick ${OID_A} a\nfixup -C ${OID_C} c\nexec true\n`,
    });
    scriptSettle(t);
    const r2 = await t.engine.sequencer.state(t.repo);
    expect(r2.ok && r2.value.stoppedAt).toBe(OID_C);
    expect(r2.ok && r2.value.remaining).toBeUndefined();
  });

  it('state reports errors of the state files and of the listing', async () => {
    const s = fakeRewriteStack();
    s.fs.failNext('stat', 'Io');
    expect((await s.engine.sequencer.state(s.repo)).ok).toBe(false);
    const t = fakeRewriteStack();
    t.spawner.on(['ls-files']).stderr('fatal: index file corrupt\n').exit(128);
    expect((await t.engine.sequencer.state(t.repo)).ok).toBe(false);
    const u = fakeRewriteStack();
    u.fs.failNext('stat', 'Io');
    expect((await u.engine.sequencer.continue(u.repo)).ok).toBe(false);
    u.fs.failNext('stat', 'Io');
    expect((await u.engine.sequencer.skip(u.repo)).ok).toBe(false);
    u.fs.failNext('stat', 'Io');
    expect((await u.engine.sequencer.abort(u.repo)).ok).toBe(false);
    const v = fakeRewriteStack();
    v.fs.seed({ [v.gitPath('MERGE_HEAD')]: `${OID_A}\n` });
    v.spawner.on(['ls-files']).stderr('fatal: index file corrupt\n').exit(128);
    expect((await v.engine.sequencer.continue(v.repo)).ok).toBe(false);
  });
});

describe('todo helpers', () => {
  it('countTodoCommands counts commands, not comments or blanks', () => {
    expect(countTodoCommands('')).toBe(0);
    expect(countTodoCommands('pick a\r\n# x\n; y\n   \nu refs/heads/x\nnoop\n')).toBe(2);
  });

  it('lastDoneCommit takes the last replay line with a full id', () => {
    expect(lastDoneCommit(`pick ${OID_A} a\nmerge -c ${OID_B} lbl\nexec x\n`)).toBe(OID_B);
    expect(lastDoneCommit(`pick ${OID_A}\npick abc123 short\n`)).toBeUndefined();
    expect(lastDoneCommit('')).toBeUndefined();
  });
});
