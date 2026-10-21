import { describe, expect, it } from 'vitest';

import { unsafeRevspec } from '@git-averse/domain';

import {
  OID_A,
  OID_B,
  OID_C,
  fakeRewriteStack,
  scriptSettle,
  unmergedRecord,
} from './__fixtures__/fake-stack.js';
import type { MergeOptions } from './types.js';

const rev = unsafeRevspec;

describe('MergeCli.merge argv', () => {
  it.each([
    ['auto', '--ff'],
    ['only', '--ff-only'],
    ['no', '--no-ff'],
  ] as const)('ff %s → %s, no editor, no timeout', async (ff, flag) => {
    const s = fakeRewriteStack();
    s.onGit(['merge']).stdout('Merge made by the ort strategy.\n');
    scriptSettle(s, { head: OID_B });
    const out = await s.engine.merge.merge(s.repo, { source: rev('feature'), ff });
    expect(out).toEqual({ ok: true, value: { status: 'merged', head: OID_B } });
    expect(s.argvs()[0]).toEqual([
      '--literal-pathspecs',
      'merge',
      '--no-edit',
      flag,
      '--end-of-options',
      'feature',
    ]);
    expect(s.envOf(0)).toMatchObject({ GIT_EDITOR: ':', GIT_SEQUENCE_EDITOR: ':' });
  });

  it('maps every option and passes the message through a removed file', async () => {
    const s = fakeRewriteStack();
    let messageSeen = '';
    s.onGit(['merge'], () => {
      const file = s.fs.list().find((f) => f.path.includes('merge-msg-'));
      messageSeen = file === undefined ? '' : (s.fs.peekText(file.path) ?? '');
    }).stdout('Merge made by the ort strategy.\n');
    scriptSettle(s, { head: OID_B });
    const message = 'Subject --x\n\n#1 body $(rm -rf /)\n';
    const r = await s.engine.merge.merge(s.repo, {
      source: rev('refs/heads/feature'),
      ff: 'no',
      message,
      allowUnrelatedHistories: true,
      noVerify: true,
    });
    expect(r.ok).toBe(true);
    const msgFile = s.gitPath('git-averse/merge-msg-1');
    expect(s.argvs()[0]).toEqual([
      '--literal-pathspecs',
      'merge',
      '--no-edit',
      '--no-ff',
      '--allow-unrelated-histories',
      '--no-verify',
      `-F`,
      msgFile,
      '--cleanup=whitespace',
      '--end-of-options',
      'refs/heads/feature',
    ]);
    expect(messageSeen).toBe(message);
    expect(s.fs.peek(msgFile)).toBeUndefined();
    expect(s.spawner.calls.flatMap((c) => c.args).some((a) => a.includes('rm -rf'))).toBe(false);
  });

  it('squash adds --squash and reports squashed', async () => {
    const s = fakeRewriteStack();
    s.onGit(['merge']).stdout('Squash commit -- not updating HEAD\n');
    scriptSettle(s, { head: OID_A });
    const r = await s.engine.merge.merge(s.repo, {
      source: rev('feature'),
      ff: 'auto',
      squash: true,
    });
    expect(r).toEqual({ ok: true, value: { status: 'squashed', head: OID_A } });
    expect(s.argvs()[0]).toContain('--squash');
  });

  it.each([
    ['Updating 1..2\nFast-forward\n f | 1 +\n', 'fastForward'],
    ['Already up to date.\n', 'upToDate'],
    ['Already up-to-date.\n', 'upToDate'],
  ] as const)('reads %j as %s', async (stdout, status) => {
    const s = fakeRewriteStack();
    s.onGit(['merge']).stdout(stdout);
    scriptSettle(s, { head: OID_C });
    const r = await s.engine.merge.merge(s.repo, { source: rev('x'), ff: 'auto', squash: false });
    expect(r).toEqual({ ok: true, value: { status, head: OID_C } });
  });

  it('a conflicted merge is a stopped outcome with the conflicts', async () => {
    const s = fakeRewriteStack();
    s.onGit(['merge'], () => {
      s.fs.seed({ [s.gitPath('MERGE_HEAD')]: `${OID_C}\n` });
    })
      .stdout('CONFLICT (content): Merge conflict in f\nAutomatic merge failed; fix conflicts\n')
      .exit(1);
    scriptSettle(s, {
      head: OID_A,
      unmerged:
        unmergedRecord('100644', OID_A, 1, 'f') +
        unmergedRecord('100644', OID_B, 2, 'f') +
        unmergedRecord('100644', OID_C, 3, 'f'),
    });
    const r = await s.engine.merge.merge(s.repo, { source: rev('x'), ff: 'no' });
    expect(r).toEqual({
      ok: true,
      value: {
        status: 'stopped',
        reason: 'conflicts',
        operation: { kind: 'merge', heads: [OID_C] },
        head: OID_A,
        conflicts: [
          {
            path: 'f',
            pathLossy: false,
            kind: 'bothModified',
            type: 'file',
            base: { mode: '100644', oid: OID_A },
            ours: { mode: '100644', oid: OID_B },
            theirs: { mode: '100644', oid: OID_C },
          },
        ],
      },
    });
  });

  it('a refusal that leaves no state stays an error', async () => {
    const s = fakeRewriteStack();
    s.onGit(['merge'])
      .stderr('error: Your local changes to the following files would be overwritten by merge:\n')
      .exit(1);
    scriptSettle(s);
    const r = await s.engine.merge.merge(s.repo, { source: rev('x'), ff: 'auto' });
    expect(r.ok ? 'ok' : r.error.code).toBe('WouldOverwrite');
  });

  it('an unresolved index is a refusal, not a stop', async () => {
    const s = fakeRewriteStack();
    s.fs.seed({ [s.gitPath('MERGE_HEAD')]: `${OID_C}\n` });
    s.onGit(['merge'])
      .stderr('error: Merging is not possible because you have unmerged files.\n')
      .exit(128);
    scriptSettle(s, { unmerged: unmergedRecord('100644', OID_A, 2, 'f') });
    const r = await s.engine.merge.merge(s.repo, { source: rev('x'), ff: 'auto' });
    expect(r.ok).toBe(false);
    if (!r.ok) {
      expect(r.error.code).toBe('Conflict');
      expect(r.error.details['reason']).toBe('unresolvedConflicts');
    }
    // Only the merge ran: no state was read after a refusal.
    expect(s.argvs()).toHaveLength(1);
  });

  it('maps an unknown source and an unborn squash', async () => {
    const s = fakeRewriteStack();
    s.onGit(['merge']).stderr('merge: nope - not something we can merge\n').exit(1);
    s.onGit(['merge']).stderr('fatal: Squash commit into empty head not supported yet\n').exit(128);
    scriptSettle(s);
    const a = await s.engine.merge.merge(s.repo, { source: rev('nope'), ff: 'auto' });
    expect(a.ok ? 'ok' : a.error.code).toBe('UnknownRevision');
    const b = await s.engine.merge.merge(s.repo, { source: rev('x'), ff: 'auto', squash: true });
    expect(b.ok ? 'ok' : `${b.error.code}/${String(b.error.details['reason'])}`).toBe(
      'PreconditionFailed/unbornBranch',
    );
  });

  it.each([
    [{ source: rev('x'), ff: 'sideways' } as unknown as MergeOptions, 'mergeFf'],
    [{ source: rev('x'), ff: 'no', squash: true }, 'mergeSquashNoFf'],
    [{ source: rev('x'), ff: 'auto', squash: true, message: 'm' }, 'mergeSquashMessage'],
    [{ source: rev('x'), ff: 'auto', message: '  \n' }, 'mergeMessage'],
    [{ source: rev('x'), ff: 'auto', message: 'a\0b' }, 'mergeMessage'],
  ] as const)('refuses %j before running git', async (opts, key) => {
    const s = fakeRewriteStack();
    const r = await s.engine.merge.merge(s.repo, opts);
    expect(r.ok ? 'ok' : r.error.message.key).toBe(`error.rewrite.${key}`);
    expect(s.spawner.calls).toHaveLength(0);
  });

  it('refuses a bare repository', async () => {
    const s = fakeRewriteStack({ bare: true });
    const r = await s.engine.merge.merge(s.repo, { source: rev('x'), ff: 'auto' });
    expect(r.ok ? 'ok' : r.error.code).toBe('PreconditionFailed');
  });

  it('reports a state file it cannot read', async () => {
    const s = fakeRewriteStack();
    s.fs.failNext('stat', 'Io');
    const r = await s.engine.merge.merge(s.repo, { source: rev('x'), ff: 'auto' });
    expect(r.ok ? 'ok' : r.error.code).toBe('Io');
    expect(s.spawner.calls).toHaveLength(0);
  });

  it('reports a failure to write the message file', async () => {
    const s = fakeRewriteStack();
    s.fs.failNext('writeFileAtomic', 'Io');
    const r = await s.engine.merge.merge(s.repo, { source: rev('x'), ff: 'no', message: 'm' });
    expect(r.ok ? 'ok' : r.error.code).toBe('Io');
    const t = fakeRewriteStack();
    t.fs.failNext('mkdirp', 'Io');
    const r2 = await t.engine.merge.merge(t.repo, { source: rev('x'), ff: 'no', message: 'm' });
    expect(r2.ok ? 'ok' : r2.error.code).toBe('Io');
  });

  it('logs a message file it cannot remove but still reports the merge', async () => {
    const s = fakeRewriteStack();
    s.onGit(['merge'], () => {
      s.fs.failNext('remove', 'Io');
    }).stdout('Merge made\n');
    scriptSettle(s, { head: OID_B });
    const r = await s.engine.merge.merge(s.repo, { source: rev('x'), ff: 'no', message: 'm' });
    expect(r.ok).toBe(true);
    expect(s.logger.find('rewrite.merge.messageCleanupFailed')).toHaveLength(1);
  });
});

describe('MergeCli.preview', () => {
  it('runs merge-tree read-only and parses a clean result', async () => {
    const s = fakeRewriteStack();
    s.onGit(['merge-tree']).stdout(`${OID_A}\0`);
    const r = await s.engine.merge.preview(s.repo, null, rev('main'), rev('topic'));
    expect(r).toEqual({
      ok: true,
      value: { tree: OID_A, clean: true, conflicts: [], messages: [] },
    });
    expect(s.argvs()[0]).toEqual([
      '--literal-pathspecs',
      'merge-tree',
      '--write-tree',
      '-z',
      '--end-of-options',
      'main',
      'topic',
    ]);
    expect(s.envOf(0)['GIT_OPTIONAL_LOCKS']).toBe('0');
  });

  it('passes the merge base and reads exit 1 as conflicts', async () => {
    const s = fakeRewriteStack();
    s.onGit(['merge-tree'])
      .stdout(
        `${OID_A}\x00100644 ${OID_B} 2\tf\x00100644 ${OID_C} 3\tf\0\0` +
          `1\x00f\0CONFLICT (add/add)\0CONFLICT (add/add): Merge conflict in f\n\0`,
      )
      .exit(1);
    const r = await s.engine.merge.preview(s.repo, rev('base'), rev('main'), rev('topic'));
    expect(s.argvs()[0]).toContain('--merge-base=base');
    expect(r.ok).toBe(true);
    if (r.ok) {
      expect(r.value.clean).toBe(false);
      expect(r.value.conflicts.map((c) => c.kind)).toEqual(['bothAdded']);
      expect(r.value.messages).toEqual([
        {
          paths: ['f'],
          type: 'CONFLICT (add/add)',
          message: 'CONFLICT (add/add): Merge conflict in f',
        },
      ]);
    }
  });

  it('needs git 2.40 for an explicit base', async () => {
    const s = fakeRewriteStack({ version: '2.39.2' });
    const r = await s.engine.merge.preview(s.repo, rev('b'), rev('m'), rev('t'));
    expect(r.ok ? 'ok' : r.error.code).toBe('Unsupported');
    const old = fakeRewriteStack({ version: '1.9.0' });
    const r2 = await old.engine.merge.preview(old.repo, rev('b'), rev('m'), rev('t'));
    expect(r2.ok ? 'ok' : r2.error.code).toBe('Unsupported');
    const t = fakeRewriteStack();
    const r3 = await t.engine.merge.preview(t.repo, '-x' as never, rev('m'), rev('t'));
    expect(r3.ok ? 'ok' : r3.error.code).toBe('InvalidArgument');
    expect(s.spawner.calls).toHaveLength(0);
  });

  it('maps failures and parse errors', async () => {
    const s = fakeRewriteStack();
    s.onGit(['merge-tree']).stderr('fatal: refusing to merge unrelated histories\n').exit(128);
    s.onGit(['merge-tree']).stderr('fatal: could not parse as tree x\n').exit(128);
    s.onGit(['merge-tree']).stdout('garbage');
    const a = await s.engine.merge.preview(s.repo, null, rev('m'), rev('t'));
    expect(a.ok ? 'ok' : a.error.code).toBe('UnrelatedHistories');
    const b = await s.engine.merge.preview(s.repo, null, rev('m'), rev('t'));
    expect(b.ok ? 'ok' : b.error.code).toBe('UnknownRevision');
    const c = await s.engine.merge.preview(s.repo, null, rev('m'), rev('t'));
    expect(c.ok ? 'ok' : c.error.code).toBe('ParseError');
  });
});
