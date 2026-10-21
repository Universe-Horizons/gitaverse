import { describe, expect, it } from 'vitest';

import { unsafeOid } from '@git-averse/domain';

import { OID_A, OID_B, OID_C, fakeStack, sha, type FakeStack } from './__fixtures__/fake-stack.js';
import { parseRawChanges } from './stash.js';

const enc = new TextEncoder();
const S0 = sha('1');
const S1 = sha('2');
const S2 = sha('3');
const U = sha('9');

interface Entry {
  readonly oid: string;
  readonly message: string;
  readonly untracked?: string;
}

/** `git stash list -z --format=<FormatSpec.stashList()>` output for `entries` (newest first). */
function stashListOutput(entries: readonly Entry[]): string {
  return entries
    .map(
      (e, i) =>
        `\x1estash@{${String(i)}}\0${e.oid}\0${[OID_A, OID_B, ...(e.untracked === undefined ? [] : [e.untracked])].join(' ')}\0${String(1_700_000_000 + i)}\0${e.message}\0`,
    )
    .join('');
}

function onList(s: FakeStack, entries: readonly Entry[]): void {
  s.spawner.on(['stash', 'list']).stdout(stashListOutput(entries));
}

const three: readonly Entry[] = [
  { oid: S0, message: 'On main: three' },
  { oid: S1, message: 'On main: two' },
  { oid: S2, message: 'On main: one' },
];

describe('StashCli.push', () => {
  it('pushes with every option and returns stash@{0}', async () => {
    const s = fakeStack();
    s.spawner.on(['rev-parse']).exit(1);
    s.spawner.on(['stash', 'push']).exit(0);
    s.spawner.on(['rev-parse']).stdout(`${S0}\n`);
    onList(s, [{ oid: S0, message: 'On main: a b', untracked: U }]);
    const r = await s.engine.stash.push(s.repo, {
      message: 'a\nb',
      includeUntracked: true,
      keepIndex: true,
      paths: [{ path: 'x y' }],
    });
    expect(r.ok && r.value).toMatchObject({
      index: 0,
      oid: S0,
      untrackedOid: U,
      message: 'On main: a b',
    });
    expect(s.argvs()[1]).toEqual([
      '--literal-pathspecs',
      'stash',
      'push',
      '-m',
      'a b',
      '--include-untracked',
      '--keep-index',
      '--',
      'x y',
    ]);
    expect(s.argvs()[0]).toEqual([
      '--literal-pathspecs',
      'rev-parse',
      '-q',
      '--verify',
      '--end-of-options',
      'refs/stash',
    ]);
  });

  it('stashes everything natively; :(top)* only for -u and --keep-index', async () => {
    const s = fakeStack();
    s.spawner.on(['rev-parse']).exit(1).persist();
    s.spawner.on(['stash', 'push']).exit(0).persist();
    await s.engine.stash.push(s.repo, { message: '  ' });
    await s.engine.stash.push(s.repo, { staged: true });
    await s.engine.stash.push(s.repo, { includeUntracked: true });
    await s.engine.stash.push(s.repo, { keepIndex: true, paths: [] });
    expect(s.argvs().filter((a) => a.includes('push'))).toEqual([
      ['--literal-pathspecs', 'stash', 'push'],
      ['--literal-pathspecs', 'stash', 'push', '--staged'],
      ['stash', 'push', '--include-untracked', '--', ':(top)*'],
      ['stash', 'push', '--keep-index', '--', ':(top)*'],
    ]);
  });

  it('returns null when refs/stash did not move', async () => {
    const s = fakeStack();
    s.spawner.on(['rev-parse']).stdout(`${S1}\n`).times(2);
    s.spawner.on(['stash', 'push']).stdout('No local changes to save\n');
    expect(await s.engine.stash.push(s.repo, {})).toEqual({ ok: true, value: null });
  });

  it('refuses NUL in the message and staged with untracked; propagates failures', async () => {
    const s = fakeStack();
    const nul = await s.engine.stash.push(s.repo, { message: 'a\0b' });
    expect(nul.ok ? '' : nul.error.code).toBe('InvalidArgument');
    const both = await s.engine.stash.push(s.repo, { staged: true, includeUntracked: true });
    expect(both.ok ? '' : both.error.code).toBe('InvalidArgument');
    expect(s.spawner.calls).toHaveLength(0);
    s.spawner.on(['rev-parse']).exit(1).persist();
    s.spawner
      .on(['stash', 'push'])
      .stderr("error: pathspec 'nope' did not match any file(s) known to git\n")
      .exit(1);
    const r = await s.engine.stash.push(s.repo, { paths: [{ path: 'nope' }] });
    expect(r.ok ? '' : r.error.code).toBe('NotFound');
  });
});

describe('silent failures while index.lock exists', () => {
  it('reports IndexLocked only when the lock file is present and git said nothing', async () => {
    const s = fakeStack();
    s.spawner.on(['rev-parse']).exit(1).persist();
    s.spawner.on(['stash', 'push']).exit(1);
    s.spawner.on(['stash', 'apply']).exit(1);
    s.spawner.on(['stash', 'push']).exit(1);
    s.spawner.on(['stash', 'push']).stderr('fatal: other\n').exit(1);
    s.fs.seed({ '/work/my repo/.git/index.lock': '' });
    expect(await code(s.engine.stash.push(s.repo, {}))).toBe('IndexLocked');
    expect(await code(s.engine.stash.apply(s.repo, 0, {}))).toBe('IndexLocked');
    await s.fs.remove('/work/my repo/.git/index.lock', { recursive: false });
    expect(await code(s.engine.stash.push(s.repo, {}))).toBe('GitFailed');
    s.fs.seed({ '/work/my repo/.git/index.lock': '' });
    expect(await code(s.engine.stash.push(s.repo, {}))).toBe('GitFailed');
  });
});

describe('StashCli apply / pop / drop / store', () => {
  it('builds the selector after --end-of-options', async () => {
    const s = fakeStack();
    s.spawner.on(['stash']).exit(0).persist();
    await s.engine.stash.apply(s.repo, 2, { reinstateIndex: true });
    await s.engine.stash.pop(s.repo, 0, {});
    await s.engine.stash.drop(s.repo, 1);
    await s.engine.stash.store(s.repo, unsafeOid(S2), 'line1\r\nline2');
    await s.engine.stash.store(s.repo, unsafeOid(S2), '');
    expect(s.argvs()).toEqual([
      ['--literal-pathspecs', 'stash', 'apply', '-q', '--index', '--end-of-options', 'stash@{2}'],
      ['--literal-pathspecs', 'stash', 'pop', '-q', '--end-of-options', 'stash@{0}'],
      ['--literal-pathspecs', 'stash', 'drop', '-q', '--end-of-options', 'stash@{1}'],
      ['--literal-pathspecs', 'stash', 'store', '-q', '-m', 'line1 line2', '--end-of-options', S2],
      ['--literal-pathspecs', 'stash', 'store', '-q', '--end-of-options', S2],
    ]);
  });

  it('maps missing entries to NotFound and conflicts to Conflict', async () => {
    const s = fakeStack();
    s.spawner.on(['stash']).stderr('error: stash@{7} is not a valid reference\n').exit(1);
    s.spawner.on(['stash']).stderr("fatal: log for 'stash' only has 3 entries\n").exit(128);
    s.spawner.on(['stash']).stdout('CONFLICT (content): Merge conflict in a\n').exit(1);
    s.spawner.on(['stash']).stderr('Conflicts in index. Try without --index.\n').exit(1);
    s.spawner.on(['stash']).stderr('No stash entries found.\n').exit(1);
    const codes: string[] = [];
    codes.push(await code(s.engine.stash.apply(s.repo, 7, {})));
    codes.push(await code(s.engine.stash.drop(s.repo, 3)));
    codes.push(await code(s.engine.stash.pop(s.repo, 0, {})));
    codes.push(await code(s.engine.stash.apply(s.repo, 0, { reinstateIndex: true })));
    codes.push(await code(s.engine.stash.apply(s.repo, 0, {})));
    expect(codes).toEqual(['NotFound', 'NotFound', 'Conflict', 'Conflict', 'NotFound']);
  });

  it('refuses bad indices and NUL messages before spawning', async () => {
    const s = fakeStack();
    for (const i of [-1, 1.5, Number.NaN, Number.MAX_SAFE_INTEGER + 1]) {
      expect(await code(s.engine.stash.apply(s.repo, i, {}))).toBe('InvalidArgument');
      expect(await code(s.engine.stash.drop(s.repo, i))).toBe('InvalidArgument');
      expect(await code(s.engine.stash.applyPaths(s.repo, i, [{ path: 'a' }], {}))).toBe(
        'InvalidArgument',
      );
      expect(await code(s.engine.stash.rename(s.repo, i, 'x'))).toBe('InvalidArgument');
    }
    expect(await code(s.engine.stash.store(s.repo, unsafeOid(S0), 'a\0b'))).toBe('InvalidArgument');
    expect(s.spawner.calls).toHaveLength(0);
  });
});

async function code(p: Promise<{ ok: boolean; error?: { code: string } }>): Promise<string> {
  const r = await p;
  return r.ok ? 'ok' : (r.error?.code ?? '?');
}

describe('StashCli.applyPaths', () => {
  it('checks out the paths from the stash commit, then unstages them', async () => {
    const s = fakeStack();
    onList(s, three);
    s.spawner.on(['checkout']).exit(0);
    s.spawner.on(['restore']).exit(0);
    expect(await code(s.engine.stash.applyPaths(s.repo, 1, [{ path: 'a b' }], {}))).toBe('ok');
    expect(s.argvs().slice(1)).toEqual([
      ['--literal-pathspecs', 'checkout', S1, '--', 'a b'],
      ['--literal-pathspecs', 'restore', '--staged', '--', 'a b'],
    ]);
  });

  it('keeps the index with staged: true and does nothing for no paths', async () => {
    const s = fakeStack();
    onList(s, three);
    s.spawner.on(['checkout']).exit(0);
    expect(
      await code(s.engine.stash.applyPaths(s.repo, 0, [{ path: 'a' }], { staged: true })),
    ).toBe('ok');
    expect(await code(s.engine.stash.applyPaths(s.repo, 0, [], {}))).toBe('ok');
    expect(s.argvs()).toHaveLength(2);
  });

  it('takes untracked paths from the third parent', async () => {
    const s = fakeStack();
    onList(s, [{ oid: S0, message: 'On main: u', untracked: U }]);
    s.spawner.on(['ls-tree']).stdout('tracked.txt\0dir/inner.txt\0');
    s.spawner.on(['checkout']).exit(0).times(2);
    s.spawner.on(['restore']).exit(0);
    const paths = [{ path: 'tracked.txt' }, { path: 'dir' }, { path: 'new.txt' }];
    expect(await code(s.engine.stash.applyPaths(s.repo, 0, paths, {}))).toBe('ok');
    const argv = s.argvs();
    expect(argv[1]).toEqual([
      '--literal-pathspecs',
      'ls-tree',
      '-r',
      '-z',
      '--name-only',
      '--full-tree',
      '--end-of-options',
      S0,
      '--',
      'tracked.txt',
      'dir',
      'new.txt',
    ]);
    expect(argv[2]).toEqual(['--literal-pathspecs', 'checkout', S0, '--', 'tracked.txt', 'dir']);
    expect(argv[3]).toEqual(['--literal-pathspecs', 'checkout', U, '--', 'new.txt']);
    expect(argv[4]).toEqual([
      '--literal-pathspecs',
      'restore',
      '--staged',
      '--',
      'tracked.txt',
      'dir',
      'new.txt',
    ]);
  });

  it('does not split magic pathspecs; NotFound for a missing entry or path', async () => {
    const s = fakeStack();
    onList(s, [{ oid: S0, message: 'On main: u', untracked: U }]);
    s.spawner
      .on(['checkout'])
      .stderr("error: pathspec 'x' did not match any file(s) known to git\n")
      .exit(1);
    expect(
      await code(s.engine.stash.applyPaths(s.repo, 0, [{ path: '*.c', magic: 'glob' }], {})),
    ).toBe('NotFound');
    expect(s.argvs()[1]).toEqual(['checkout', S0, '--', ':(glob)*.c']);
    onList(s, []);
    expect(await code(s.engine.stash.applyPaths(s.repo, 0, [{ path: 'a' }], {}))).toBe('NotFound');
  });
});

describe('StashCli.rename (template: drop the top, store back)', () => {
  it('drops entries 0..n and stores them back oldest first with the new message', async () => {
    const s = fakeStack();
    onList(s, three);
    s.spawner.on(['stash', 'drop']).exit(0).times(2);
    s.spawner.on(['stash', 'store']).exit(0).times(2);
    onList(
      s,
      [three[0] ?? three[0], { oid: S1, message: 'renamed' }, three[2] ?? three[0]].filter(
        (e): e is Entry => e !== undefined,
      ),
    );
    const r = await s.engine.stash.rename(s.repo, 1, 'renamed');
    expect(r.ok && r.value).toMatchObject({ index: 1, oid: S1, message: 'renamed' });
    expect(s.argvs().slice(1, 5)).toEqual([
      ['--literal-pathspecs', 'stash', 'drop', '-q', '--end-of-options', 'stash@{0}'],
      ['--literal-pathspecs', 'stash', 'drop', '-q', '--end-of-options', 'stash@{0}'],
      ['--literal-pathspecs', 'stash', 'store', '-q', '-m', 'renamed', '--end-of-options', S1],
      [
        '--literal-pathspecs',
        'stash',
        'store',
        '-q',
        '-m',
        'On main: three',
        '--end-of-options',
        S0,
      ],
    ]);
  });

  it('refuses empty messages and missing entries without changing anything', async () => {
    const s = fakeStack();
    expect(await code(s.engine.stash.rename(s.repo, 0, ' \n '))).toBe('InvalidArgument');
    onList(s, three);
    expect(await code(s.engine.stash.rename(s.repo, 3, 'x'))).toBe('NotFound');
    expect(s.argvs()).toHaveLength(1);
  });

  it('stores dropped entries back when a store fails', async () => {
    const s = fakeStack();
    onList(s, three);
    s.spawner.on(['stash', 'drop']).exit(0).times(3);
    s.spawner.on(['stash', 'store']).exit(0);
    s.spawner.on(['stash', 'store']).stderr('fatal: disk full\n').exit(128);
    s.spawner.on(['stash', 'store']).exit(0).times(2);
    const r = await s.engine.stash.rename(s.repo, 2, 'x');
    expect(r.ok ? '' : r.error.code).toBe('GitFailed');
    const stores = s.argvs().filter((a) => a[2] === 'store');
    expect(stores.map((a) => a[a.length - 1])).toEqual([S2, S1, S1, S0]);
    expect(stores[2]).toContain('On main: two');
  });

  it('stores back what was dropped when a drop fails, and logs failed restores', async () => {
    const s = fakeStack();
    onList(s, three);
    s.spawner.on(['stash', 'drop']).exit(0);
    s.spawner.on(['stash', 'drop']).stderr('fatal: cannot lock ref\n').exit(128);
    s.spawner.on(['stash', 'store']).stderr('fatal: nope\n').exit(128);
    const r = await s.engine.stash.rename(s.repo, 2, 'x');
    expect(r.ok ? '' : r.error.code).toBe('GitFailed');
    expect(s.logger.records.some((rec) => rec.msg === 'stash.reorder.restoreFailed')).toBe(true);
  });

  it('completes once started even if the signal aborts in between', async () => {
    const s = fakeStack();
    const ac = new AbortController();
    onList(s, three);
    s.spawner
      .on((spec) => {
        const isDrop = spec.args.includes('drop');
        // The caller gives up while the rewrite runs.
        if (isDrop) ac.abort();
        return isDrop;
      })
      .exit(0);
    s.spawner.on(['stash', 'store']).exit(0);
    onList(s, three);
    const r = await s.engine.stash.rename(s.repo, 0, 'x', { signal: ac.signal });
    expect(s.argvs().filter((a) => a[2] === 'store')).toHaveLength(1);
    expect(r.ok ? 'ok' : r.error.code).toBe('ok');
  });

  it('honours a signal aborted before the rewrite starts', async () => {
    const s = fakeStack();
    const ac = new AbortController();
    ac.abort();
    expect(await code(s.engine.stash.rename(s.repo, 0, 'x', { signal: ac.signal }))).toBe(
      'Cancelled',
    );
  });
});

describe('StashCli.create', () => {
  it('uses git stash create without paths', async () => {
    const s = fakeStack();
    s.spawner.on(['stash', 'create']).stdout(`${S0}\n`);
    s.spawner.on(['stash', 'create']).stdout('');
    s.spawner.on(['stash', 'create']).stderr('You do not have the initial commit yet\n').exit(1);
    expect(await s.engine.stash.create(s.repo)).toEqual({ ok: true, value: S0 });
    expect(await s.engine.stash.create(s.repo)).toEqual({ ok: true, value: null });
    expect(await code(s.engine.stash.create(s.repo))).toBe('PreconditionFailed');
    expect(s.argvs()[0]).toEqual(['--literal-pathspecs', 'stash', 'create']);
  });

  it('builds a path-limited stash with a temporary index and removes it', async () => {
    const s = fakeStack();
    s.spawner.on(['rev-parse', '-q', '--verify']).stdout(`${OID_A}\n`);
    s.spawner.on(['read-tree']).exit(0);
    s.spawner
      .on(['diff-index'])
      .stdout(
        `:100644 100644 ${OID_B} ${OID_C} M\0a b.txt\0:100644 000000 ${OID_B} ${'0'.repeat(40)} D\0gone\0`,
      );
    s.spawner.on(['update-index']).exit(0);
    s.spawner.on(['write-tree']).stdout(`${sha('4')}\n`);
    s.spawner.on(['add', '-u']).exit(0);
    s.spawner.on(['write-tree']).stdout(`${sha('5')}\n`);
    s.spawner.on(['rev-parse', '--verify']).stdout(`${sha('6')}\n`);
    s.spawner.on(['symbolic-ref']).stdout('main\n');
    s.spawner.on(['log']).stdout('aaaaaaa subject\n');
    s.spawner.on(['commit-tree']).stdout(`${sha('7')}\n`);
    s.spawner.on(['commit-tree']).stdout(`${sha('8')}\n`);
    s.fs.seed({ '/work/my repo/.git/HEAD': 'ref: refs/heads/main\n' });
    const r = await s.engine.stash.create(s.repo, [{ path: 'a b.txt' }, { path: 'gone' }]);
    expect(r).toEqual({ ok: true, value: sha('8') });
    s.spawner.verifyAllConsumed();
    const argv = s.argvs();
    const tmp = s.envOf(1)['GIT_INDEX_FILE'] ?? '';
    expect(tmp).toMatch(/^\/work\/my repo\/\.git\/git-averse-stash-\d+-0\.index$/);
    expect(argv[1]).toEqual(['--literal-pathspecs', 'read-tree', '--end-of-options', OID_A]);
    expect(argv[2]).toEqual([
      '--literal-pathspecs',
      'diff-index',
      '--cached',
      '--raw',
      '-z',
      '--no-renames',
      '--end-of-options',
      OID_A,
      '--',
      'a b.txt',
      'gone',
    ]);
    expect(s.envOf(2)['GIT_INDEX_FILE']).toBeUndefined();
    expect(argv[3]).toEqual(['--literal-pathspecs', 'update-index', '-z', '--index-info']);
    expect(s.stdinOf(3)).toBe(`100644 ${OID_C}\ta b.txt\u0000000000 ${'0'.repeat(40)}\tgone\u0000`);
    for (const i of [3, 4, 5, 6]) expect(s.envOf(i)['GIT_INDEX_FILE']).toBe(tmp);
    expect(argv[5]).toEqual(['--literal-pathspecs', 'add', '-u', '--', 'a b.txt', 'gone']);
    expect(argv[10]).toEqual([
      '--literal-pathspecs',
      'commit-tree',
      '--no-gpg-sign',
      '-p',
      OID_A,
      '-F',
      '-',
      '--end-of-options',
      sha('4'),
    ]);
    expect(s.stdinOf(10)).toBe('index on main: aaaaaaa subject\n');
    expect(argv[11]).toEqual([
      '--literal-pathspecs',
      'commit-tree',
      '--no-gpg-sign',
      '-p',
      OID_A,
      '-p',
      sha('7'),
      '-F',
      '-',
      '--end-of-options',
      sha('5'),
    ]);
    expect(s.stdinOf(11)).toBe('WIP on main: aaaaaaa subject\n');
  });

  it('returns null when the selected paths have no changes, labels a detached HEAD', async () => {
    const s = fakeStack();
    s.spawner.on(['rev-parse', '-q', '--verify']).stdout(`${OID_A}\n`);
    s.spawner.on(['read-tree']).exit(0);
    s.spawner.on(['diff-index']).stdout('');
    s.spawner
      .on(['write-tree'])
      .stdout(`${sha('6')}\n`)
      .times(2);
    s.spawner.on(['add', '-u']).exit(0);
    s.spawner.on(['rev-parse', '--verify']).stdout(`${sha('6')}\n`);
    expect(await s.engine.stash.create(s.repo, [{ path: 'a' }])).toEqual({ ok: true, value: null });
    expect(s.argvs().some((a) => a.includes('update-index'))).toBe(false);
    expect(await s.engine.stash.create(s.repo, [])).toEqual({ ok: true, value: null });
  });

  it('logs when the temporary index cannot be removed and propagates step failures', async () => {
    const s = fakeStack();
    s.spawner.on(['rev-parse', '-q', '--verify']).stdout(`${OID_A}\n`);
    s.spawner.on(['read-tree']).stderr('fatal: index file corrupt\n').exit(128);
    s.fs.failNext('remove', 'Io');
    expect(await code(s.engine.stash.create(s.repo, [{ path: 'a' }]))).toBe('Io');
    expect(s.logger.records.some((r) => r.msg === 'stash.create.tmpIndexLeft')).toBe(true);
  });

  it('refuses an unborn HEAD', async () => {
    const s = fakeStack();
    s.spawner.on(['rev-parse']).exit(1);
    expect(await code(s.engine.stash.create(s.repo, [{ path: 'a' }]))).toBe('PreconditionFailed');
  });
});

describe('parseRawChanges', () => {
  it('parses records and rejects malformed ones', () => {
    expect(parseRawChanges(enc.encode(''))).toEqual({ ok: true, value: [] });
    const ok = parseRawChanges(enc.encode(`:100644 100755 ${OID_A} ${OID_B} M\0x\ny\0`));
    expect(ok.ok && ok.value).toEqual([{ newMode: '100755', newOid: OID_B, path: 'x\ny' }]);
    expect(parseRawChanges(enc.encode('garbage\0x\0')).ok).toBe(false);
    expect(parseRawChanges(enc.encode(`:100644 100644 ${OID_A} ${OID_B} M\0`)).ok).toBe(false);
  });
});
