import { describe, expect, it } from 'vitest';

import {
  OID_A,
  controllableStack,
  drain,
  expectErr,
  fakeStack,
  tail,
  unwrap,
} from './__fixtures__/fake-stack.js';
import { parsePushPorcelain } from './push.js';
import type { PushOptions } from './types.js';

const enc = new TextEncoder();

async function pushArgs(opts: PushOptions): Promise<string[]> {
  const s = fakeStack();
  s.spawner.on(['push']).stdout('To /srv/r.git\nDone\n').exit(0);
  unwrap(await s.remote.push(s.repo, opts).result);
  return s.argvs()[0] ?? [];
}

const head = ['--literal-pathspecs', 'push', '--porcelain'];

describe('parsePushPorcelain', () => {
  it('parses every flag, deletions, reasons and CRLF; skips To/Done/junk', () => {
    const out = [
      'To https://example.com/r.git',
      '=\trefs/heads/main:refs/heads/main\t[up to date]',
      ' \trefs/heads/a:refs/heads/a\t1111111..2222222',
      '+\trefs/heads/b:refs/heads/b\t1111111...2222222 (forced update)',
      '-\t:refs/heads/gone\t[deleted]',
      '*\tHEAD:refs/tags/v1\t[new tag]\r',
      '!\trefs/heads/c:refs/heads/c\t[rejected] (stale info)',
      '!\trefs/heads/d:refs/heads/d\t[rejected] (non-fast-forward)',
      '!\trefs/heads/e:refs/heads/e\t[rejected] (fetch first)',
      '!\trefs/tags/v0:refs/tags/v0\t[rejected] (already exists)',
      '!\trefs/heads/f:refs/heads/f\t[remote rejected] (pre-receive hook declined)',
      '!\trefs/heads/g:refs/heads/g\t[rejected] (something new)',
      '!\trefs/heads/h:refs/heads/h\t[remote failure]',
      '?\tjunk',
      '!no-tab',
      '!\tnocolon\tx',
      '!\tonlyone',
      'Done',
    ].join('\n');
    expect(parsePushPorcelain(enc.encode(out))).toEqual([
      {
        src: 'refs/heads/main',
        dst: 'refs/heads/main',
        status: 'upToDate',
        summary: '[up to date]',
      },
      {
        src: 'refs/heads/a',
        dst: 'refs/heads/a',
        status: 'fastForward',
        summary: '1111111..2222222',
      },
      {
        src: 'refs/heads/b',
        dst: 'refs/heads/b',
        status: 'forced',
        summary: '1111111...2222222 (forced update)',
        reason: 'forced update',
      },
      { src: null, dst: 'refs/heads/gone', status: 'deleted', summary: '[deleted]' },
      { src: 'HEAD', dst: 'refs/tags/v1', status: 'created', summary: '[new tag]' },
      {
        src: 'refs/heads/c',
        dst: 'refs/heads/c',
        status: 'rejected',
        summary: '[rejected] (stale info)',
        reason: 'stale info',
        rejection: 'staleInfo',
      },
      {
        src: 'refs/heads/d',
        dst: 'refs/heads/d',
        status: 'rejected',
        summary: '[rejected] (non-fast-forward)',
        reason: 'non-fast-forward',
        rejection: 'nonFastForward',
      },
      {
        src: 'refs/heads/e',
        dst: 'refs/heads/e',
        status: 'rejected',
        summary: '[rejected] (fetch first)',
        reason: 'fetch first',
        rejection: 'fetchFirst',
      },
      {
        src: 'refs/tags/v0',
        dst: 'refs/tags/v0',
        status: 'rejected',
        summary: '[rejected] (already exists)',
        reason: 'already exists',
        rejection: 'alreadyExists',
      },
      {
        src: 'refs/heads/f',
        dst: 'refs/heads/f',
        status: 'rejected',
        summary: '[remote rejected] (pre-receive hook declined)',
        reason: 'pre-receive hook declined',
        rejection: 'remoteRejected',
      },
      {
        src: 'refs/heads/g',
        dst: 'refs/heads/g',
        status: 'rejected',
        summary: '[rejected] (something new)',
        reason: 'something new',
        rejection: 'other',
      },
      {
        src: 'refs/heads/h',
        dst: 'refs/heads/h',
        status: 'rejected',
        summary: '[remote failure]',
        rejection: 'remoteRejected',
      },
    ]);
  });
});

describe('push argv', () => {
  it('plain push of refspecs', async () => {
    expect(
      await pushArgs({ remote: 'origin', refspecs: ['main', 'HEAD:refs/heads/topic'] }),
    ).toEqual([
      ...head,
      '--progress',
      '--end-of-options',
      'origin',
      'main',
      'HEAD:refs/heads/topic',
    ]);
  });

  it('lease (tracking), set-upstream, tags, follow-tags, atomic, no-verify', async () => {
    expect(
      await pushArgs({
        remote: 'origin',
        refspecs: ['main'],
        forceWithLease: true,
        forceIfIncludes: true,
        setUpstream: true,
        tags: true,
        followTags: true,
        atomic: true,
        noVerify: true,
      }),
    ).toEqual([
      ...head,
      '--force-with-lease',
      '--force-if-includes',
      '--set-upstream',
      '--tags',
      '--follow-tags',
      '--atomic',
      '--no-verify',
      '--progress',
      '--end-of-options',
      'origin',
      'main',
    ]);
  });

  it('explicit leases: expected oid, must-not-exist, tracking ref', async () => {
    expect(
      await pushArgs({
        remote: 'origin',
        refspecs: ['main', 'new', 'x'],
        forceWithLease: [
          { ref: 'refs/heads/main', expect: OID_A },
          { ref: 'new', expect: null },
          { ref: 'x' },
        ],
      }),
    ).toEqual([
      ...head,
      `--force-with-lease=refs/heads/main:${OID_A}`,
      '--force-with-lease=new:',
      '--force-with-lease=x',
      '--progress',
      '--end-of-options',
      'origin',
      'main',
      'new',
      'x',
    ]);
  });

  it('delete of remote branches and tags; no refspecs pushes per push.default', async () => {
    expect(
      await pushArgs({
        remote: 'origin',
        refspecs: ['refs/heads/old', 'refs/tags/v0'],
        delete: true,
      }),
    ).toEqual([
      ...head,
      '--delete',
      '--progress',
      '--end-of-options',
      'origin',
      'refs/heads/old',
      'refs/tags/v0',
    ]);
    expect(await pushArgs({ remote: 'origin', refspecs: [] })).toEqual([
      ...head,
      '--progress',
      '--end-of-options',
      'origin',
    ]);
    expect(await pushArgs({ remote: 'origin', refspecs: [], tags: true })).toContain('--tags');
  });

  it('refuses invalid input without spawning', async () => {
    const s = fakeStack();
    const bad: PushOptions[] = [
      { remote: '-o', refspecs: ['main'] },
      { remote: 'origin', refspecs: ['-x'] },
      { remote: 'origin', refspecs: ['a b'] },
      { remote: 'origin', refspecs: ['main'], forceWithLease: [] },
      {
        remote: 'origin',
        refspecs: ['main'],
        forceWithLease: [{ ref: 'main', expect: 'nothex' as never }],
      },
      { remote: 'origin', refspecs: ['main'], forceWithLease: [{ ref: '-main' }] },
      { remote: 'origin', refspecs: ['main'], forceIfIncludes: true },
      { remote: 'origin', refspecs: [], delete: true },
      { remote: 'origin', refspecs: ['x'], delete: true, tags: true },
      { remote: 'origin', refspecs: ['a:b'], delete: true },
    ];
    for (const opts of bad) expectErr(await s.remote.push(s.repo, opts).result, 'InvalidArgument');
    expect(s.spawner.calls).toHaveLength(0);
  });
});

describe('push outcomes', () => {
  it('success returns every ref update and streams progress', async () => {
    const s = fakeStack();
    s.spawner
      .on(['push'])
      .stderr(
        'Enumerating objects: 4, done.\nWriting objects: 100% (3/3), 267 bytes | 267.00 KiB/s, done.\n',
      )
      .stdout('To /srv/r.git\n*\trefs/heads/topic:refs/heads/topic\t[new branch]\nDone\n')
      .exit(0);
    const { result, events } = await drain(
      s.remote.push(s.repo, { remote: 'origin', refspecs: ['topic'] }),
    );
    expect(unwrap(result).updates).toEqual([
      {
        src: 'refs/heads/topic',
        dst: 'refs/heads/topic',
        status: 'created',
        summary: '[new branch]',
      },
    ]);
    expect(events.map((e) => (e.kind === 'progress' ? e.phase : 'msg'))).toEqual([
      'enumerating',
      'writing',
    ]);
  });

  it('a stale lease is StaleInfo (via the classifier) with every update in the details', async () => {
    const s = fakeStack();
    s.spawner
      .on(['push'])
      .stderr("error: failed to push some refs to '/srv/r.git'\n")
      .stdout(
        'To /srv/r.git\n!\trefs/heads/main:refs/heads/main\t[rejected] (stale info)\n*\trefs/heads/x:refs/heads/x\t[new branch]\nDone\n',
      )
      .exit(1);
    const e = expectErr(
      await s.remote.push(s.repo, {
        remote: 'origin',
        refspecs: ['main', 'x'],
        forceWithLease: true,
      }).result,
      'StaleInfo',
    );
    expect(e.details['matcher']).toBe('staleInfo');
    expect(e.details['rejected']).toEqual(['refs/heads/main']);
    expect(e.details['partial']).toBe(true);
    expect(e.details['updates']).toHaveLength(2);
  });

  it('non-fast-forward, fetch first and declined hooks are classified', async () => {
    const cases: [string, string][] = [
      ['[rejected] (non-fast-forward)', 'NonFastForward'],
      ['[rejected] (fetch first)', 'NonFastForward'],
      ['[remote rejected] (pre-receive hook declined)', 'HookRejected'],
      ['[rejected] (something else)', 'GitFailed'],
    ];
    for (const [summary, code] of cases) {
      const s = fakeStack();
      s.spawner
        .on(['push'])
        .stdout(`To x\n!\trefs/heads/main:refs/heads/main\t${summary}\nDone\n`)
        .exit(1);
      const e = expectErr(
        await s.remote.push(s.repo, { remote: 'origin', refspecs: ['main'] }).result,
        code as never,
      );
      expect(e.details['partial']).toBe(false);
    }
  });

  it('a protected branch message from the remote is HookRejected', async () => {
    const s = fakeStack();
    s.spawner
      .on(['push'])
      .stderr('remote: error: GH006: Protected branch update failed for refs/heads/main.\n')
      .stdout(
        'To x\n!\trefs/heads/main:refs/heads/main\t[remote rejected] (protected branch hook declined)\nDone\n',
      )
      .exit(1);
    const e = expectErr(
      await s.remote.push(s.repo, { remote: 'origin', refspecs: ['main'] }).result,
      'HookRejected',
    );
    expect(e.details['reason']).toBe('protectedBranch');
  });

  it('exit 1 without a porcelain rejection goes through the classifier (e.g. no matching refspec)', async () => {
    const s = fakeStack();
    s.spawner
      .on(['push'])
      .stderr(
        "error: src refspec nope does not match any\nerror: failed to push some refs to 'x'\n",
      )
      .exit(1);
    const e = expectErr(
      await s.remote.push(s.repo, { remote: 'origin', refspecs: ['nope'] }).result,
      'GitFailed',
    );
    expect(e.details['updates']).toEqual([]);
  });

  it('fatal errors (exit 128) are classified by the executor: auth, unknown remote', async () => {
    const s = fakeStack();
    s.spawner
      .on(['push'])
      .stderr(
        "fatal: could not read Username for 'https://example.com': terminal prompts disabled\n",
      )
      .exit(128);
    s.spawner
      .on(['push'])
      .stderr(
        "fatal: 'nope' does not appear to be a git repository\nfatal: Could not read from remote repository.\n",
      )
      .exit(128);
    expectErr(
      await s.remote.push(s.repo, { remote: 'origin', refspecs: ['main'] }).result,
      'AuthFailed',
    );
    expectErr(
      await s.remote.push(s.repo, { remote: 'nope', refspecs: ['main'] }).result,
      'NotFound',
    );
  });

  it('cancel kills a running push and cleans new tracking-ref locks', async () => {
    const s = controllableStack();
    const op = s.remote.push(s.repo, { remote: 'origin', refspecs: ['main'], setUpstream: true });
    const proc = await s.spawner.next();
    expect(tail(proc.spec.args)).toContain('push');
    await s.clock.advance(1);
    s.fs.seed({
      '/work/my repo/.git/config.lock': '',
      '/work/my repo/.git/refs/remotes/origin/main.lock': '',
    });
    op.cancel();
    expect(await proc.killed).toBe('tree');
    expectErr(await op.result, 'Cancelled');
    expect(await s.fs.exists('/work/my repo/.git/config.lock')).toBe(false);
    expect(await s.fs.exists('/work/my repo/.git/refs/remotes/origin/main.lock')).toBe(false);
  });
});
