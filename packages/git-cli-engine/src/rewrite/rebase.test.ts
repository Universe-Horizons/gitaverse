import { describe, expect, it } from 'vitest';

import { unsafeRefName, unsafeRevspec } from '@git-averse/domain';

import {
  OID_A,
  OID_B,
  OID_C,
  fakeRewriteStack,
  scriptSettle,
  type FakeRewriteStack,
} from './__fixtures__/fake-stack.js';
import type { RebaseStartOptions } from './types.js';

const rev = unsafeRevspec;

function rebaseInProgress(s: FakeRewriteStack, extra: Record<string, string> = {}): void {
  s.fs.seed({
    [s.gitPath('rebase-merge/interactive')]: '',
    [s.gitPath('rebase-merge/onto')]: `${OID_C}\n`,
    [s.gitPath('rebase-merge/head-name')]: 'refs/heads/topic\n',
    [s.gitPath('rebase-merge/msgnum')]: '2\n',
    [s.gitPath('rebase-merge/end')]: '3\n',
    ...extra,
  });
}

describe('RebaseCli.start argv', () => {
  it.each<[string, RebaseStartOptions, string[]]>([
    ['upstream', { upstream: rev('main') }, ['--end-of-options', 'main']],
    ['onto', { upstream: rev('a'), onto: rev('main') }, ['--onto=main', '--end-of-options', 'a']],
    [
      'range with branch',
      { upstream: rev('main'), range: { from: rev('a'), to: unsafeRefName('refs/heads/feat/x') } },
      ['--onto=main', '--end-of-options', 'a', 'feat/x'],
    ],
    [
      'range onto overrides upstream',
      { upstream: rev('main'), onto: rev('o'), range: { from: rev('a') } },
      ['--onto=o', '--end-of-options', 'a'],
    ],
    ['root', { root: true }, ['--root']],
    ['root onto', { root: true, onto: rev('main') }, ['--onto=main', '--root']],
    [
      'every flag',
      {
        upstream: rev('main'),
        rebaseMerges: true,
        autostash: true,
        updateRefs: true,
      },
      ['--rebase-merges', '--autostash', '--update-refs', '--end-of-options', 'main'],
    ],
    [
      'cousins, no autostash',
      { upstream: rev('main'), rebaseMerges: 'rebase-cousins', autostash: false },
      ['--rebase-merges=rebase-cousins', '--no-autostash', '--end-of-options', 'main'],
    ],
  ])('%s', async (_name, opts, tail) => {
    const s = fakeRewriteStack();
    s.onGit(['rebase']).stderr('Successfully rebased and updated refs/heads/topic.\n');
    scriptSettle(s, { head: OID_B });
    const r = await s.engine.rebase.start(s.repo, opts);
    expect(r).toEqual({ ok: true, value: { status: 'completed', head: OID_B } });
    expect(s.argvs()[0]).toEqual(['--literal-pathspecs', 'rebase', ...tail]);
    expect(s.envOf(0)).toMatchObject({ GIT_EDITOR: ':', GIT_SEQUENCE_EDITOR: ':' });
  });

  it('reads up to date and autostash results', async () => {
    const s = fakeRewriteStack();
    s.onGit(['rebase']).stdout('Current branch topic is up to date.\n');
    s.onGit(['rebase']).stderr('Applied autostash.\nSuccessfully rebased\n');
    s.onGit(['rebase']).stderr(
      'Applying autostash resulted in conflicts.\nYour changes are safe in the stash.\n',
    );
    scriptSettle(s, { head: OID_A });
    const opts = { upstream: rev('main'), autostash: true };
    expect(await s.engine.rebase.start(s.repo, opts)).toEqual({
      ok: true,
      value: { status: 'upToDate', head: OID_A },
    });
    expect(await s.engine.rebase.start(s.repo, opts)).toEqual({
      ok: true,
      value: { status: 'completed', head: OID_A, autostash: 'applied' },
    });
    expect(await s.engine.rebase.start(s.repo, opts)).toEqual({
      ok: true,
      value: { status: 'completed', head: OID_A, autostash: 'conflicted' },
    });
  });

  it.each<[string, RebaseStartOptions]>([
    ['nothing', {}],
    ['root with upstream', { root: true, upstream: rev('x') }],
    ['root with range', { root: true, range: { from: rev('x') } }],
    ['range without target', { range: { from: rev('x') } }],
    ['bad upstream', { upstream: '--exec=x' as never }],
    ['bad onto', { upstream: rev('x'), onto: '' as never }],
    ['bad range start', { upstream: rev('x'), range: { from: 'a\nb' as never } }],
    [
      'tag as branch',
      { upstream: rev('x'), range: { from: rev('y'), to: unsafeRefName('refs/tags/t') } },
    ],
    ['junk branch', { upstream: rev('x'), range: { from: rev('y'), to: 'not a ref' as never } }],
    ['non-string branch', { upstream: rev('x'), range: { from: rev('y'), to: 7 as never } }],
  ])('refuses %s before running git', async (_name, opts) => {
    const s = fakeRewriteStack();
    const r = await s.engine.rebase.start(s.repo, opts);
    expect(r.ok ? 'ok' : r.error.code).toBe('InvalidArgument');
    expect(s.spawner.calls).toHaveLength(0);
  });

  it('refuses a bare repository and reports unreadable state', async () => {
    const bare = fakeRewriteStack({ bare: true });
    const r = await bare.engine.rebase.start(bare.repo, { upstream: rev('x') });
    expect(r.ok ? 'ok' : r.error.code).toBe('PreconditionFailed');
    const s = fakeRewriteStack();
    s.fs.failNext('stat', 'Io');
    const r2 = await s.engine.rebase.start(s.repo, { upstream: rev('x') });
    expect(r2.ok ? 'ok' : r2.error.code).toBe('Io');
  });

  it.each([
    ['error: cannot rebase: You have unstaged changes.\n', 'UnstagedChanges'],
    ['error: cannot rebase: Your index contains uncommitted changes.\n', 'UnstagedChanges'],
    ["fatal: invalid upstream 'nope'\n", 'UnknownRevision'],
    ['fatal: no such branch: x\n', 'UnknownRevision'],
    ['error: nothing to do\n', 'InvalidArgument'],
    ['fatal: It seems that there is already a rebase-merge directory\n', 'OperationInProgress'],
  ])('maps %j to %s', async (stderr, code) => {
    const s = fakeRewriteStack();
    s.onGit(['rebase']).stderr(stderr).exit(1);
    scriptSettle(s);
    const r = await s.engine.rebase.start(s.repo, { upstream: rev('main') });
    expect(r.ok ? 'ok' : r.error.code).toBe(code);
  });
});

describe('RebaseCli.start stops', () => {
  it.each([
    ['edit (amend file present, exit 0)', 0, '', { 'rebase-merge/amend': OID_A }, 'edit'],
    ['break (exit 0, no amend file)', 0, 'Stopped at abc\n', {}, 'break'],
    ['failed exec', 1, 'warning: execution failed: false\n', {}, 'exec'],
    ['emptied commit', 1, 'The previous commit is now empty\n', {}, 'empty'],
    ['anything else', 1, 'error: something odd\n', {}, 'other'],
  ] as const)('%s', async (_name, exit, stderr, files, reason) => {
    const s = fakeRewriteStack();
    s.onGit(['rebase'], () => {
      rebaseInProgress(
        s,
        Object.fromEntries(Object.entries(files).map(([k, v]) => [s.gitPath(k), v])),
      );
    })
      .stderr(stderr)
      .exit(exit);
    scriptSettle(s, { head: OID_B });
    const r = await s.engine.rebase.start(s.repo, { upstream: rev('main') });
    expect(r).toEqual({
      ok: true,
      value: {
        status: 'stopped',
        reason,
        operation: {
          kind: 'rebase',
          interactive: true,
          onto: OID_C,
          headName: 'refs/heads/topic',
          current: 2,
          total: 3,
        },
        conflicts: [],
        head: OID_B,
      },
    });
  });

  it('a failure that changes nothing stays an error', async () => {
    const s = fakeRewriteStack();
    s.onGit(['rebase']).stderr('error: odd\n').exit(1);
    scriptSettle(s);
    const r = await s.engine.rebase.start(s.repo, { upstream: rev('main') });
    expect(r.ok ? 'ok' : r.error.code).toBe('GitFailed');
  });

  it('returns the command error when the state cannot be read afterwards', async () => {
    const s = fakeRewriteStack();
    s.onGit(['rebase'], () => {
      s.fs.failNext('stat', 'Io');
    })
      .stderr('error: odd\n')
      .exit(1);
    scriptSettle(s);
    const r = await s.engine.rebase.start(s.repo, { upstream: rev('main') });
    expect(r.ok ? 'ok' : r.error.code).toBe('GitFailed');
    const t = fakeRewriteStack();
    t.onGit(['rebase'], () => {
      t.fs.failNext('stat', 'Io');
    }).stdout('ok\n');
    scriptSettle(t);
    const r2 = await t.engine.rebase.start(t.repo, { upstream: rev('main') });
    expect(r2.ok ? 'ok' : r2.error.code).toBe('Io');
  });

  it('returns the command error when listing conflicts fails afterwards', async () => {
    const s = fakeRewriteStack();
    s.onGit(['rebase']).stderr('error: odd\n').exit(1);
    s.spawner.on(['ls-files']).stderr('fatal: index file corrupt\n').exit(128);
    const r = await s.engine.rebase.start(s.repo, { upstream: rev('main') });
    expect(r.ok ? 'ok' : r.error.code).toBe('GitFailed');
    const t = fakeRewriteStack();
    t.onGit(['rebase']).stdout('ok\n');
    t.spawner.on(['ls-files']).stderr('fatal: index file corrupt\n').exit(128);
    const r2 = await t.engine.rebase.start(t.repo, { upstream: rev('main') });
    expect(r2.ok ? 'ok' : r2.error.code).toBe('Io');
  });

  it('reports a HEAD it cannot read after finishing or stopping', async () => {
    const s = fakeRewriteStack();
    s.onGit(['rebase']).stdout('ok\n');
    s.spawner.on(['ls-files']).persist();
    s.spawner.on(['rev-parse']).stderr('fatal: bad object HEAD\n').exit(128).persist();
    const r = await s.engine.rebase.start(s.repo, { upstream: rev('main') });
    expect(r.ok ? 'ok' : r.error.code).toBe('UnknownRevision');
    const t = fakeRewriteStack();
    t.onGit(['rebase'], () => {
      rebaseInProgress(t);
    }).exit(0);
    t.spawner.on(['ls-files']).persist();
    t.spawner.on(['rev-parse']).stderr('fatal: bad object HEAD\n').exit(128).persist();
    const r2 = await t.engine.rebase.start(t.repo, { upstream: rev('main') });
    expect(r2.ok ? 'ok' : r2.error.code).toBe('UnknownRevision');
  });

  it('an unborn HEAD after the command is reported as null', async () => {
    const s = fakeRewriteStack();
    s.onGit(['rebase']).stdout('ok\n');
    scriptSettle(s, { head: null });
    const r = await s.engine.rebase.start(s.repo, { root: true });
    expect(r).toEqual({ ok: true, value: { status: 'completed', head: null } });
  });
});

describe('RebaseCli.start interactive', () => {
  it('prepares the bridge, passes editors and comment char, and removes it when done', async () => {
    const s = fakeRewriteStack();
    const seen: Record<string, string | undefined> = {};
    s.onGit(['rebase'], () => {
      for (const f of s.fs.list()) {
        if (f.kind === 'file' && f.path.includes('rebase-bridge')) {
          seen[f.path.slice(f.path.lastIndexOf('/') + 1)] = s.fs.peekText(f.path);
        }
      }
    }).stderr('Successfully rebased\n');
    scriptSettle(s, { head: OID_C });
    const r = await s.engine.rebase.start(s.repo, {
      upstream: rev('main'),
      interactive: [
        { action: 'pick', oid: OID_A, subject: 'first' },
        { action: 'reword', oid: OID_B, message: '#1 starts with a hash' },
      ],
    });
    expect(r).toEqual({ ok: true, value: { status: 'completed', head: OID_C } });
    expect(s.argvs()[0]).toEqual([
      '--literal-pathspecs',
      '-c',
      'core.commentChar=;',
      'rebase',
      '--interactive',
      '--end-of-options',
      'main',
    ]);
    const script = s.gitPath('git-averse/rebase-bridge/editor.sh');
    expect(s.envOf(0)['GIT_SEQUENCE_EDITOR']).toBe(`sh '${script}' seq`);
    expect(s.envOf(0)['GIT_EDITOR']).toBe(`sh '${script}' msg`);
    expect(seen['todo']).toBe(`pick ${OID_A} first\nreword ${OID_B}\n`);
    expect(seen[`msg-${OID_B}`]).toBe('#1 starts with a hash\n');
    expect(seen['comment-char']).toBe(';');
    expect(seen['editor.sh']).toContain('cat "$bridge/todo" > "$2"');
    expect(s.fs.list().some((f) => f.path.includes('rebase-bridge'))).toBe(false);
  });

  it('keeps no comment char without messages and keeps the bridge while stopped', async () => {
    const s = fakeRewriteStack();
    s.onGit(['rebase'], () => {
      rebaseInProgress(s);
    }).exit(0);
    scriptSettle(s, { head: OID_C });
    const r = await s.engine.rebase.start(s.repo, {
      upstream: rev('main'),
      interactive: [{ action: 'pick', oid: OID_A }, { action: 'break' }],
    });
    expect(r.ok && r.value.status).toBe('stopped');
    expect(s.argvs()[0]?.[1]).toBe('rebase');
    expect(s.fs.peekText(s.gitPath('git-averse/rebase-bridge/todo'))).toBe(
      `pick ${OID_A}\nbreak\n`,
    );
  });

  it('abandons the rebase when git rejects the todo', async () => {
    const s = fakeRewriteStack();
    s.onGit(['--interactive'], () => {
      rebaseInProgress(s);
    })
      .stderr(`error: invalid line 1: pick ${OID_A}\n`)
      .exit(1);
    s.onGit(['rebase', '--abort']).exit(0);
    const r = await s.engine.rebase.start(s.repo, {
      upstream: rev('main'),
      interactive: [{ action: 'pick', oid: OID_A }],
    });
    expect(r.ok ? 'ok' : r.error.code).toBe('InvalidArgument');
    expect(s.argvs()[1]).toEqual(['--literal-pathspecs', 'rebase', '--abort']);
    expect(s.fs.list().some((f) => f.path.includes('rebase-bridge'))).toBe(false);
  });

  it('logs a failed abandon and never touches a rebase git did not leave', async () => {
    const s = fakeRewriteStack();
    s.onGit(['--interactive'], () => {
      rebaseInProgress(s);
    })
      .stderr('error: could not parse x\n')
      .exit(1);
    s.onGit(['rebase', '--abort']).stderr('fatal: boom\n').exit(128);
    const r = await s.engine.rebase.start(s.repo, {
      upstream: rev('main'),
      interactive: [{ action: 'pick', oid: OID_A }],
    });
    expect(r.ok).toBe(false);
    expect(s.logger.find('rewrite.rebase.abandonFailed')).toHaveLength(1);
    const t = fakeRewriteStack();
    t.onGit(['--interactive']).stderr('error: invalid command\n').exit(1);
    const r2 = await t.engine.rebase.start(t.repo, {
      upstream: rev('main'),
      interactive: [{ action: 'pick', oid: OID_A }],
    });
    expect(r2.ok).toBe(false);
    expect(t.spawner.calls).toHaveLength(1);
  });

  it('refuses a todo whose messages leave no comment character', async () => {
    const s = fakeRewriteStack();
    const message = ['#', ';', '%', '@', '!', '&', '|', '~', '^', '$']
      .map((c) => `${c}x`)
      .join('\n');
    const r = await s.engine.rebase.start(s.repo, {
      upstream: rev('main'),
      interactive: [{ action: 'reword', oid: OID_A, message }],
    });
    expect(r.ok ? 'ok' : r.error.message.key).toBe('error.rewrite.todo.commentChar');
  });

  it('refuses while an operation is in progress and when the bridge cannot be written', async () => {
    const s = fakeRewriteStack();
    s.fs.seed({ [s.gitPath('MERGE_HEAD')]: `${OID_A}\n` });
    const r = await s.engine.rebase.start(s.repo, {
      upstream: rev('main'),
      interactive: [{ action: 'pick', oid: OID_A }],
    });
    expect(r.ok ? 'ok' : r.error.code).toBe('OperationInProgress');
    const t = fakeRewriteStack();
    t.fs.failNext('writeFileAtomic', 'Io');
    const r2 = await t.engine.rebase.start(t.repo, {
      upstream: rev('main'),
      interactive: [{ action: 'pick', oid: OID_A }],
    });
    expect(r2.ok ? 'ok' : r2.error.code).toBe('Io');
    expect(t.fs.list().some((f) => f.path.includes('rebase-bridge/'))).toBe(false);
    expect(t.spawner.calls).toHaveLength(0);
  });
});
