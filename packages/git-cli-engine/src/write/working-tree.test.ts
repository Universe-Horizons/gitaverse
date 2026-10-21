import { describe, expect, it } from 'vitest';

import { unsafeRevspec } from '@git-averse/domain';

import { OID_A, fakeStack } from './__fixtures__/fake-stack.js';
import { parseCleanOutput } from './working-tree.js';

const enc = new TextEncoder();
const lockMessage = "fatal: Unable to create '/work/my repo/.git/index.lock': File exists.\n";

describe('WorkingTreeCli argv', () => {
  it('stages paths literally after --', async () => {
    const s = fakeStack();
    s.spawner.on(['add']).exit(0);
    const r = await s.engine.workingTree.stage(s.repo, [
      { path: 'a b.txt' },
      { path: 'ü/[x].txt' },
    ]);
    expect(r.ok).toBe(true);
    expect(s.argvs()).toEqual([['--literal-pathspecs', 'add', '-A', '--', 'a b.txt', 'ü/[x].txt']]);
    expect(s.spawner.calls[0]?.spec.cwd).toBe('/work/my repo');
  });

  it("stages everything with 'all' and nothing for an empty list", async () => {
    const s = fakeStack();
    s.spawner.on(['add']).exit(0);
    expect((await s.engine.workingTree.stage(s.repo, 'all')).ok).toBe(true);
    expect((await s.engine.workingTree.stage(s.repo, [])).ok).toBe(true);
    expect(s.argvs()).toEqual([['--literal-pathspecs', 'add', '-A']]);
  });

  it('renders magic pathspecs explicitly (no --literal-pathspecs)', async () => {
    const s = fakeStack();
    s.spawner.on(['add']).exit(0);
    await s.engine.workingTree.stage(s.repo, [{ path: '*.ts', magic: 'glob' }, { path: 'x' }]);
    expect(s.argvs()).toEqual([['add', '-A', '--', ':(glob)*.ts', ':(literal)x']]);
  });

  it('maps an ignored path to PreconditionFailed and a held index.lock to IndexLocked', async () => {
    const s = fakeStack();
    s.spawner
      .on(['add'])
      .stderr('The following paths are ignored by one of your .gitignore files:\nx.log\n')
      .exit(1);
    s.spawner.on(['add']).stderr(lockMessage).exit(128);
    const ignored = await s.engine.workingTree.stage(s.repo, [{ path: 'x.log' }]);
    expect(ignored.ok ? '' : ignored.error.code).toBe('PreconditionFailed');
    expect(ignored.ok ? '' : ignored.error.details['reason']).toBe('ignored');
    const locked = await s.engine.workingTree.stage(s.repo, [{ path: 'y' }]);
    expect(locked.ok ? '' : locked.error.code).toBe('IndexLocked');
  });

  it('unstages with restore --staged, or reset -q for all', async () => {
    const s = fakeStack();
    s.spawner.on(['rev-parse']).stdout(`${OID_A}\n`).times(2);
    s.spawner.on(['restore']).exit(0);
    s.spawner.on(['reset']).exit(0);
    await s.engine.workingTree.unstage(s.repo, [{ path: 'a' }]);
    await s.engine.workingTree.unstage(s.repo, 'all');
    expect(s.argvs()).toEqual([
      ['--literal-pathspecs', 'rev-parse', '-q', '--verify', '--end-of-options', 'HEAD^{commit}'],
      ['--literal-pathspecs', 'restore', '--staged', '--', 'a'],
      ['--literal-pathspecs', 'rev-parse', '-q', '--verify', '--end-of-options', 'HEAD^{commit}'],
      ['--literal-pathspecs', 'reset', '-q'],
    ]);
    s.spawner.verifyAllConsumed();
  });

  it('unstages with rm --cached on an unborn branch', async () => {
    const s = fakeStack();
    s.spawner.on(['rev-parse']).exit(1).times(2);
    s.spawner.on(['rm']).exit(0).times(2);
    await s.engine.workingTree.unstage(s.repo, 'all');
    await s.engine.workingTree.unstage(s.repo, [{ path: 'n.txt' }]);
    expect(s.argvs().filter((a) => a.includes('rm'))).toEqual([
      ['--literal-pathspecs', 'rm', '--cached', '-r', '-q', '--ignore-unmatch', '--', '.'],
      ['--literal-pathspecs', 'rm', '--cached', '-r', '-q', '--ignore-unmatch', '--', 'n.txt'],
    ]);
    expect((await s.engine.workingTree.unstage(s.repo, [])).ok).toBe(true);
    expect(s.spawner.calls).toHaveLength(4);
  });

  it('applies patches through stdin with the right target flags', async () => {
    const s = fakeStack();
    s.spawner.on(['apply']).exit(0).persist();
    const patch = 'diff --git a/x b/x\n--- a/x\n+++ b/x\n@@ -1 +1 @@\n-a\r\n+b\r\n';
    const wt = s.engine.workingTree;
    await wt.applyPatch(s.repo, patch, { index: true, worktree: false, reverse: false });
    await wt.applyPatch(s.repo, patch, { index: true, worktree: true, reverse: true });
    await wt.applyPatch(s.repo, patch, {
      index: false,
      worktree: true,
      reverse: false,
      check: true,
    });
    expect(s.argvs()).toEqual([
      ['--literal-pathspecs', 'apply', '--cached', '--whitespace=nowarn'],
      ['--literal-pathspecs', 'apply', '--index', '--reverse', '--whitespace=nowarn'],
      ['--literal-pathspecs', 'apply', '--check', '--whitespace=nowarn'],
    ]);
    expect(s.stdinOf(0)).toBe(patch);
    expect(s.spawner.calls[0]?.args.some((a) => a.includes('diff --git'))).toBe(false);
  });

  it('refuses invalid applyPatch input before spawning; maps apply failures', async () => {
    const s = fakeStack();
    const wt = s.engine.workingTree;
    const none = await wt.applyPatch(s.repo, 'x', {
      index: false,
      worktree: false,
      reverse: false,
    });
    expect(none.ok ? '' : none.error.code).toBe('InvalidArgument');
    const empty = await wt.applyPatch(s.repo, '', { index: true, worktree: false, reverse: false });
    expect(empty.ok ? '' : empty.error.code).toBe('InvalidArgument');
    expect(s.spawner.calls).toHaveLength(0);
    s.spawner
      .on(['apply'])
      .stderr('error: No valid patches in input (allow with "--allow-empty")\n')
      .exit(128);
    s.spawner
      .on(['apply'])
      .stderr('error: patch failed: x:1\nerror: x: patch does not apply\n')
      .exit(1);
    s.spawner.on(['apply']).stderr('error: y: does not exist in index\n').exit(1);
    s.spawner.on(['apply']).stderr('error: corrupt patch at line 3\n').exit(128);
    const codes: string[] = [];
    for (let i = 0; i < 4; i++) {
      const r = await wt.applyPatch(s.repo, 'p', { index: true, worktree: false, reverse: false });
      codes.push(r.ok ? 'ok' : r.error.code);
    }
    expect(codes).toEqual(['InvalidArgument', 'Conflict', 'Conflict', 'InvalidArgument']);
  });

  it('discards per side', async () => {
    const s = fakeStack();
    s.spawner.on(['restore']).exit(0).persist();
    s.spawner.on(['rev-parse']).stdout(`${OID_A}\n`).times(2);
    const wt = s.engine.workingTree;
    await wt.discard(s.repo, [{ path: 'a' }], { staged: false, worktree: true });
    await wt.discard(s.repo, [{ path: 'a' }], { staged: true, worktree: true });
    await wt.discard(s.repo, [{ path: 'a' }], { staged: true, worktree: false });
    expect(s.argvs().filter((a) => a.includes('restore'))).toEqual([
      ['--literal-pathspecs', 'restore', '--worktree', '--', 'a'],
      ['--literal-pathspecs', 'restore', '--source=HEAD', '--staged', '--worktree', '--', 'a'],
      ['--literal-pathspecs', 'restore', '--staged', '--', 'a'],
    ]);
    const bad = await wt.discard(s.repo, [{ path: 'a' }], { staged: false, worktree: false });
    expect(bad.ok ? '' : bad.error.code).toBe('InvalidArgument');
    expect((await wt.discard(s.repo, [], { staged: true, worktree: true })).ok).toBe(true);
  });

  it('discards staged additions with rm -f on an unborn branch', async () => {
    const s = fakeStack();
    s.spawner.on(['rev-parse']).exit(1);
    s.spawner.on(['rm']).exit(0);
    await s.engine.workingTree.discard(s.repo, [{ path: 'n' }], { staged: true, worktree: true });
    expect(s.argvs()[1]).toEqual([
      '--literal-pathspecs',
      'rm',
      '-f',
      '-r',
      '-q',
      '--ignore-unmatch',
      '--',
      'n',
    ]);
  });

  it('cleans with the requested flags and parses quoted output', async () => {
    const s = fakeStack();
    s.spawner
      .on(['clean', '-n'])
      .stdout('Would remove "tab\\there"\nWould remove dir with space/\n');
    s.spawner.on(['clean', '-f']).stdout('Removing x\n');
    const listed = await s.engine.workingTree.clean(s.repo, undefined, {
      directories: true,
      ignored: true,
      dryRun: true,
    });
    expect(listed.ok ? listed.value : []).toEqual(['tab\there', 'dir with space']);
    const removed = await s.engine.workingTree.clean(s.repo, [{ path: 'x' }], {
      directories: false,
      ignored: false,
    });
    expect(removed.ok ? removed.value : []).toEqual(['x']);
    expect(s.argvs()).toEqual([
      ['--literal-pathspecs', 'clean', '-n', '-d', '-x'],
      ['--literal-pathspecs', 'clean', '-f', '--', 'x'],
    ]);
    expect(
      (await s.engine.workingTree.clean(s.repo, [], { directories: true, ignored: true })).ok,
    ).toBe(true);
    expect(s.spawner.calls).toHaveLength(2);
  });

  it('restores from a revision and removes from the index', async () => {
    const s = fakeStack();
    s.spawner.on(['restore']).exit(0);
    s.spawner.on(['rm']).exit(0);
    await s.engine.workingTree.restore(s.repo, unsafeRevspec('v1~2'), [{ path: 'a' }], {
      staged: true,
      worktree: false,
    });
    await s.engine.workingTree.removeFromIndex(s.repo, [{ path: 'dir' }], { cached: true });
    expect(s.argvs()).toEqual([
      ['--literal-pathspecs', 'restore', '--source=v1~2', '--staged', '--', 'a'],
      ['--literal-pathspecs', 'rm', '--cached', '-r', '-q', '--', 'dir'],
    ]);
    const none = await s.engine.workingTree.restore(
      s.repo,
      unsafeRevspec('HEAD'),
      [{ path: 'a' }],
      {
        staged: false,
        worktree: false,
      },
    );
    expect(none.ok ? '' : none.error.code).toBe('InvalidArgument');
    expect(
      (
        await s.engine.workingTree.restore(s.repo, unsafeRevspec('HEAD'), [], {
          staged: true,
          worktree: true,
        })
      ).ok,
    ).toBe(true);
    expect((await s.engine.workingTree.removeFromIndex(s.repo, [], { cached: true })).ok).toBe(
      true,
    );
    expect(s.spawner.calls).toHaveLength(2);
  });

  it('returns Cancelled without spawning when the signal is already aborted', async () => {
    const s = fakeStack();
    const ac = new AbortController();
    ac.abort();
    const r = await s.engine.workingTree.stage(s.repo, 'all', { signal: ac.signal });
    expect(r.ok ? '' : r.error.code).toBe('Cancelled');
    expect(s.spawner.calls).toHaveLength(0);
  });
});

describe('parseCleanOutput', () => {
  it('ignores unrelated lines and CR, strips the directory slash', () => {
    const out = enc.encode('warning: x\nRemoving a/\r\nWould remove b\n\nSkipping repository c/\n');
    expect(parseCleanOutput(out)).toEqual(['a', 'b']);
  });
});
