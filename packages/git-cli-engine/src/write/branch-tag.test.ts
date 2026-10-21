import { describe, expect, it } from 'vitest';

import { unsafeRefName, unsafeRevspec } from '@git-averse/domain';
import { FormatSpec } from '@git-averse/git-cli-parsers';

import { OID_A, OID_B, fakeStack, type FakeStack } from './__fixtures__/fake-stack.js';

const ref = unsafeRefName;
const rev = unsafeRevspec;

/** A for-each-ref record for `name` in the FormatSpec base layout. */
function refRecord(s: FakeStack, name: string, oid: string, type = 'commit', head = ''): string {
  const spec = FormatSpec.forEachRef(s.installation.capabilities, {
    enrich: name.startsWith('refs/tags/') ? ['annotation'] : [],
  });
  const known: Readonly<Record<string, string>> = {
    refname: name,
    objectname: oid,
    objecttype: type,
    HEAD: head,
  };
  const values = spec.atoms.map((a) => known[a] ?? '');
  return `${values.join('\0')}\0\x1e\n`;
}

function scriptHeadState(s: FakeStack, branch: string | null, oid: string | null): void {
  if (branch === null) s.spawner.on(['symbolic-ref']).exit(1);
  else s.spawner.on(['symbolic-ref']).stdout(`${branch}\n`);
  if (oid === null) s.spawner.on(['rev-parse']).exit(1);
  else s.spawner.on(['rev-parse']).stdout(`${oid}\n`);
}

describe('BranchCli', () => {
  it('creates with every option, then reads the ref back', async () => {
    const s = fakeStack();
    s.spawner.on(['branch']).exit(0);
    s.spawner.on(['checkout']).exit(0);
    s.spawner.on(['for-each-ref']).stdout(refRecord(s, 'refs/heads/topic', OID_A, 'commit', '*'));
    const r = await s.engine.branch.create(s.repo, {
      name: ref('refs/heads/topic'),
      startPoint: rev('origin/main'),
      force: true,
      track: true,
      checkout: true,
    });
    expect(r.ok && r.value).toMatchObject({ name: 'refs/heads/topic', oid: OID_A, isHead: true });
    const [branch, checkout, list] = s.argvs();
    expect(branch).toEqual([
      '--literal-pathspecs',
      'branch',
      '-f',
      '--track',
      '--end-of-options',
      'topic',
      'origin/main',
    ]);
    expect(checkout).toEqual(['--literal-pathspecs', 'checkout', '-q', 'topic', '--']);
    expect(list?.slice(0, 3)).toEqual([
      '--literal-pathspecs',
      'for-each-ref',
      expect.stringMatching(/^--format=/),
    ]);
    expect(list?.slice(-2)).toEqual(['--end-of-options', 'refs/heads/topic']);
  });

  it('passes --no-track for track: false and refuses names outside refs/heads/', async () => {
    const s = fakeStack();
    s.spawner.on(['branch']).exit(0);
    s.spawner.on(['for-each-ref']).stdout(refRecord(s, 'refs/heads/x', OID_A));
    await s.engine.branch.create(s.repo, { name: ref('refs/heads/x'), track: false });
    expect(s.argvs()[0]).toEqual([
      '--literal-pathspecs',
      'branch',
      '--no-track',
      '--end-of-options',
      'x',
    ]);
    for (const bad of ['refs/tags/x', 'refs/remotes/o/x', 'refs/heads-x/y']) {
      const r = await s.engine.branch.create(s.repo, { name: ref(bad) });
      expect(r.ok ? '' : r.error.code).toBe('InvalidArgument');
    }
  });

  it('returns NotFound when the ref vanished before it was read back', async () => {
    const s = fakeStack();
    s.spawner.on(['branch']).exit(0);
    s.spawner.on(['for-each-ref']).stdout(refRecord(s, 'refs/heads/xy', OID_A));
    const r = await s.engine.branch.create(s.repo, { name: ref('refs/heads/x') });
    expect(r.ok ? '' : r.error.code).toBe('NotFound');
  });

  it('maps git failures of create', async () => {
    const s = fakeStack();
    s.spawner.on(['branch']).stderr("fatal: a branch named 'x' already exists\n").exit(128);
    s.spawner
      .on(['branch'])
      .stderr("fatal: cannot force update the branch 'main' used by worktree at '/w'\n")
      .exit(128);
    const a = await s.engine.branch.create(s.repo, { name: ref('refs/heads/x') });
    const b = await s.engine.branch.create(s.repo, { name: ref('refs/heads/main'), force: true });
    expect(a.ok ? '' : a.error.details['reason']).toBe('alreadyExists');
    expect(b.ok ? '' : b.error.details['reason']).toBe('branchCheckedOut');
  });

  it('deletes with -d / -D and renames with -m / -M', async () => {
    const s = fakeStack();
    s.spawner.on(['branch']).exit(0).times(4);
    s.spawner
      .on(['for-each-ref'])
      .stdout(refRecord(s, 'refs/heads/b', OID_B))
      .times(2);
    await s.engine.branch.delete(s.repo, { name: ref('refs/heads/a') });
    await s.engine.branch.delete(s.repo, { name: ref('refs/heads/a'), force: true });
    await s.engine.branch.rename(s.repo, { from: ref('refs/heads/a'), to: ref('refs/heads/b') });
    await s.engine.branch.rename(s.repo, {
      from: ref('refs/heads/a'),
      to: ref('refs/heads/b'),
      force: true,
    });
    expect(s.argvs().filter((a) => a[1] === 'branch')).toEqual([
      ['--literal-pathspecs', 'branch', '-d', '--end-of-options', 'a'],
      ['--literal-pathspecs', 'branch', '-D', '--end-of-options', 'a'],
      ['--literal-pathspecs', 'branch', '-m', '--end-of-options', 'a', 'b'],
      ['--literal-pathspecs', 'branch', '-M', '--end-of-options', 'a', 'b'],
    ]);
    const bad = await s.engine.branch.rename(s.repo, {
      from: ref('refs/heads/a'),
      to: ref('refs/tags/b'),
    });
    expect(bad.ok ? '' : bad.error.code).toBe('InvalidArgument');
    const bad2 = await s.engine.branch.rename(s.repo, {
      from: ref('refs/tags/a'),
      to: ref('refs/heads/b'),
    });
    expect(bad2.ok ? '' : bad2.error.code).toBe('InvalidArgument');
    const bad3 = await s.engine.branch.delete(s.repo, { name: ref('refs/tags/a') });
    expect(bad3.ok ? '' : bad3.error.code).toBe('InvalidArgument');
  });

  it('maps delete failures', async () => {
    const s = fakeStack();
    s.spawner.on(['branch']).stderr("error: branch 'zz' not found.\n").exit(1);
    s.spawner.on(['branch']).stderr("error: the branch 'x' is not fully merged.\n").exit(1);
    s.spawner
      .on(['branch'])
      .stderr("error: Cannot delete branch 'main' checked out at '/w'\n")
      .exit(1);
    const codes: string[] = [];
    for (let i = 0; i < 3; i++) {
      const r = await s.engine.branch.delete(s.repo, { name: ref('refs/heads/x') });
      codes.push(r.ok ? 'ok' : `${r.error.code}:${reasonOf(r.error.details['reason'])}`);
    }
    expect(codes).toEqual([
      'NotFound:',
      'PreconditionFailed:notFullyMerged',
      'PreconditionFailed:branchCheckedOut',
    ]);
  });

  it('checks out a branch by short name and anything else as a revision', async () => {
    const s = fakeStack();
    s.spawner.on(['checkout']).exit(0).times(4);
    scriptHeadState(s, 'refs/heads/feature', OID_A);
    scriptHeadState(s, null, OID_A);
    scriptHeadState(s, 'refs/heads/new', OID_A);
    scriptHeadState(s, 'refs/heads/x', null);
    const b = s.engine.branch;
    const h1 = await b.checkout(s.repo, { target: ref('refs/heads/feature'), merge: true });
    const h2 = await b.checkout(s.repo, {
      target: ref('refs/heads/feature'),
      detach: true,
      force: true,
    });
    const h3 = await b.checkout(s.repo, {
      target: rev('v1.0'),
      createBranch: ref('refs/heads/new'),
    });
    const h4 = await b.checkout(s.repo, { target: ref('refs/remotes/origin/x') });
    expect(s.argvs().filter((a) => a[1] === 'checkout')).toEqual([
      ['--literal-pathspecs', 'checkout', '-q', '-m', 'feature', '--'],
      ['--literal-pathspecs', 'checkout', '-q', '-f', '--detach', 'refs/heads/feature', '--'],
      ['--literal-pathspecs', 'checkout', '-q', '-b', 'new', 'v1.0', '--'],
      ['--literal-pathspecs', 'checkout', '-q', 'refs/remotes/origin/x', '--'],
    ]);
    expect([h1, h2, h3, h4].map((h) => (h.ok ? h.value : null))).toEqual([
      { kind: 'branch', ref: 'refs/heads/feature', oid: OID_A },
      { kind: 'detached', oid: OID_A },
      { kind: 'branch', ref: 'refs/heads/new', oid: OID_A },
      { kind: 'unborn', ref: 'refs/heads/x' },
    ]);
  });

  it('refuses contradictory checkout options and a short name starting with "-"', async () => {
    const s = fakeStack();
    const b = s.engine.branch;
    const cases = [
      { target: ref('refs/heads/a'), force: true, merge: true },
      { target: ref('refs/heads/a'), detach: true, createBranch: ref('refs/heads/b') },
      { target: rev('HEAD'), createBranch: ref('refs/tags/b') },
      { target: ref('refs/heads/-rf') },
    ];
    for (const c of cases) {
      const r = await b.checkout(s.repo, c);
      expect(r.ok ? '' : r.error.code).toBe('InvalidArgument');
    }
    expect(s.spawner.calls).toHaveLength(0);
  });

  it('maps a blocked checkout to WouldOverwrite', async () => {
    const s = fakeStack();
    s.spawner
      .on(['checkout'])
      .stderr(
        'error: Your local changes to the following files would be overwritten by checkout:\n\ta\nPlease commit your changes or stash them before you switch branches.\nAborting\n',
      )
      .exit(1);
    const r = await s.engine.branch.checkout(s.repo, { target: ref('refs/heads/x') });
    expect(r.ok ? '' : r.error.code).toBe('WouldOverwrite');
  });

  it('sets and unsets the upstream; unsetting a missing upstream is a no-op', async () => {
    const s = fakeStack();
    s.spawner.on(['branch']).exit(0).times(2);
    s.spawner.on(['branch']).stderr("fatal: branch 'x' has no upstream information\n").exit(128);
    s.spawner.on(['branch']).stderr('fatal: something else\n').exit(128);
    const b = s.engine.branch;
    await b.setUpstream(s.repo, {
      branch: ref('refs/heads/x'),
      upstream: ref('refs/remotes/origin/x'),
    });
    await b.setUpstream(s.repo, { branch: ref('refs/heads/x'), upstream: null });
    const again = await b.setUpstream(s.repo, { branch: ref('refs/heads/x'), upstream: null });
    const other = await b.setUpstream(s.repo, { branch: ref('refs/heads/x'), upstream: null });
    expect(s.argvs().slice(0, 2)).toEqual([
      [
        '--literal-pathspecs',
        'branch',
        '--set-upstream-to=refs/remotes/origin/x',
        '--end-of-options',
        'x',
      ],
      ['--literal-pathspecs', 'branch', '--unset-upstream', '--end-of-options', 'x'],
    ]);
    expect(again.ok).toBe(true);
    expect(other.ok ? '' : other.error.code).toBe('GitFailed');
    const bad = await b.setUpstream(s.repo, { branch: ref('refs/tags/x'), upstream: null });
    expect(bad.ok ? '' : bad.error.code).toBe('InvalidArgument');
    s.spawner
      .on(['branch'])
      .stderr(
        "fatal: the requested upstream branch 'refs/remotes/origin/none' does not exist\nhint: \nhint: If you are planning on basing your work on an upstream\n",
      )
      .exit(128);
    const missing = await b.setUpstream(s.repo, {
      branch: ref('refs/heads/x'),
      upstream: ref('refs/remotes/origin/none'),
    });
    expect(
      missing.ok ? '' : `${missing.error.code}:${reasonOf(missing.error.details['reason'])}`,
    ).toBe('NotFound:upstreamMissing');
  });
});

describe('TagCli', () => {
  it('creates lightweight tags without stdin and annotated ones through stdin', async () => {
    const s = fakeStack();
    s.spawner.on(['tag']).exit(0).times(2);
    s.spawner
      .on(['for-each-ref'])
      .stdout(refRecord(s, 'refs/tags/v1', OID_A))
      .times(2);
    await s.engine.tag.create(s.repo, {
      name: ref('refs/tags/v1'),
      target: rev('HEAD~1'),
      force: true,
    });
    await s.engine.tag.create(s.repo, {
      name: ref('refs/tags/v1'),
      message: '# release\n',
      sign: false,
    });
    const tags = s.argvs().filter((a) => a[1] === 'tag');
    expect(tags).toEqual([
      ['--literal-pathspecs', 'tag', '-f', '--end-of-options', 'v1', 'HEAD~1'],
      [
        '--literal-pathspecs',
        'tag',
        '-a',
        '--no-sign',
        '--cleanup=whitespace',
        '-F',
        '-',
        '--end-of-options',
        'v1',
      ],
    ]);
    expect(s.stdinOf(2)).toBe('# release\n');
  });

  it('signs with -s, an empty message when none is given', async () => {
    const s = fakeStack();
    s.spawner.on(['tag']).exit(0);
    s.spawner.on(['for-each-ref']).stdout(refRecord(s, 'refs/tags/s', OID_A, 'tag'));
    const r = await s.engine.tag.create(s.repo, { name: ref('refs/tags/s'), sign: true });
    expect(r.ok).toBe(true);
    expect(s.argvs()[0]).toEqual([
      '--literal-pathspecs',
      'tag',
      '-s',
      '--cleanup=whitespace',
      '-F',
      '-',
      '--end-of-options',
      's',
    ]);
    expect(s.stdinOf(0)).toBe('');
  });

  it("uses tag.gpgSign with sign: 'default' and maps signing failures to AuthFailed", async () => {
    const s = fakeStack();
    s.spawner
      .on(['tag'])
      .stderr('error: gpg failed to sign the data\nerror: unable to sign the tag\n')
      .exit(128);
    const r = await s.engine.tag.create(s.repo, {
      name: ref('refs/tags/s'),
      message: 'm',
      sign: 'default',
    });
    expect(s.argvs()[0]?.slice(2, 4)).toEqual(['-a', '--cleanup=whitespace']);
    expect(r.ok ? '' : r.error.code).toBe('AuthFailed');
  });

  it('maps existing and missing tags; refuses NUL and other namespaces', async () => {
    const s = fakeStack();
    s.spawner.on(['tag']).stderr("fatal: tag 'v1' already exists\n").exit(128);
    s.spawner.on(['tag']).stderr("error: tag 'v9' not found.\n").exit(1);
    s.spawner.on(['tag']).exit(0);
    const exists = await s.engine.tag.create(s.repo, { name: ref('refs/tags/v1') });
    const missing = await s.engine.tag.delete(s.repo, ref('refs/tags/v9'));
    const ok = await s.engine.tag.delete(s.repo, ref('refs/tags/v2'));
    expect([exists, missing, ok].map((r) => (r.ok ? 'ok' : r.error.code))).toEqual([
      'PreconditionFailed',
      'NotFound',
      'ok',
    ]);
    expect(s.argvs()[2]).toEqual(['--literal-pathspecs', 'tag', '-d', '--end-of-options', 'v2']);
    const nul = await s.engine.tag.create(s.repo, { name: ref('refs/tags/x'), message: 'a\0b' });
    expect(nul.ok ? '' : nul.error.code).toBe('InvalidArgument');
    const ns = await s.engine.tag.delete(s.repo, ref('refs/heads/x'));
    expect(ns.ok ? '' : ns.error.code).toBe('InvalidArgument');
  });
});

function reasonOf(x: unknown): string {
  return typeof x === 'string' ? x : '';
}
