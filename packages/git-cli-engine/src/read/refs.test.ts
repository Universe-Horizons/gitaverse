import { afterEach, describe, expect, it } from 'vitest';

import { unsafeRefName, type RefName } from '@git-averse/domain';
import { FormatSpec } from '@git-averse/git-cli-parsers';

import {
  errCode,
  fakeInstallation,
  fakeRepo,
  unitEngine,
  unwrap,
  type UnitEngine,
} from './__fixtures__/helpers.js';

const A = 'a'.repeat(40);
const B = 'b'.repeat(40);
const T = '7'.repeat(40);
const ref = unsafeRefName;

interface RecordInit {
  readonly name: string;
  readonly oid?: string;
  readonly type?: string;
  readonly peeled?: string;
  readonly head?: boolean;
  readonly upstream?: string;
  readonly remote?: string;
  readonly track?: string;
  readonly worktree?: string;
  readonly annotation?: readonly [string, string, string, string, string];
  readonly aheadBehind?: string;
}

/** One `for-each-ref` record for the given enrichment. */
function record(r: RecordInit, o: { annotation?: boolean; aheadBehind?: boolean } = {}): string {
  const values = [
    r.name,
    r.oid ?? A,
    r.type ?? 'commit',
    r.peeled ?? '',
    r.head === true ? '*' : ' ',
    r.upstream ?? '',
    r.remote ?? '',
    r.track ?? '',
    r.worktree ?? '',
  ];
  if (o.annotation === true) values.push(...(r.annotation ?? ['', '', '', '', '']));
  if (o.aheadBehind === true) values.push(r.aheadBehind ?? '');
  return `${values.join('\0')}\0\x1e\n`;
}

const caps = fakeInstallation().capabilities;
const baseFormat = FormatSpec.forEachRef(caps).format;

describe('RefsCli', () => {
  let u: UnitEngine;
  afterEach(async () => {
    await u.engine.dispose();
  });

  describe('list', () => {
    it('one for-each-ref with the base atoms; patterns after --end-of-options', async () => {
      u = unitEngine();
      u.spawner.on(['for-each-ref']).stdout([
        record({
          name: 'refs/heads/main',
          head: true,
          upstream: 'refs/remotes/origin/main',
          remote: 'origin',
          track: 'ahead 1, behind 2',
          worktree: '/repo',
        }),
        record({ name: 'refs/tags/v1', oid: T, type: 'tag', peeled: A }),
      ]);
      const refs = unwrap(
        await u.engine.refs.list(fakeRepo(), { patterns: ['refs/heads/', 'refs/tags/'] }),
      );
      expect(u.args(0)).toEqual([
        'for-each-ref',
        `--format=${baseFormat}`,
        '--end-of-options',
        'refs/heads/',
        'refs/tags/',
      ]);
      expect(refs).toEqual([
        {
          name: 'refs/heads/main',
          oid: A,
          objectType: 'commit',
          isHead: true,
          upstream: 'refs/remotes/origin/main',
          upstreamRemote: 'origin',
          track: { ahead: 1, behind: 2 },
          worktreePath: '/repo',
        },
        { name: 'refs/tags/v1', oid: T, objectType: 'tag', isHead: false, peeled: A },
      ]);
    });

    it('never returns refs/git-averse/*', async () => {
      u = unitEngine();
      u.spawner
        .on(['for-each-ref'])
        .stdout([
          record({ name: 'refs/git-averse/undo' }),
          record({ name: 'refs/git-averse/undo/1' }),
          record({ name: 'refs/heads/main' }),
        ]);
      const refs = unwrap(await u.engine.refs.list(fakeRepo()));
      expect(refs.map((r) => r.name)).toEqual(['refs/heads/main']);
      expect(u.args(0)).toEqual(['for-each-ref', `--format=${baseFormat}`]);
    });

    it('patterns starting with "-" or holding control characters are refused before spawning', async () => {
      u = unitEngine();
      for (const p of ['--contains=HEAD', 'refs/\theads', 'refs/\nx', '']) {
        expect(errCode(await u.engine.refs.list(fakeRepo(), { patterns: [p] }))).toBe(
          'InvalidArgument',
        );
      }
      expect(u.spawner.calls).toHaveLength(0);
    });

    it('git failures are classified and malformed output is ParseError', async () => {
      u = unitEngine();
      u.spawner
        .on(['for-each-ref'])
        .stderr('fatal: not a git repository (or any of the parent directories): .git\n')
        .exit(128);
      expect(errCode(await u.engine.refs.list(fakeRepo()))).toBe('NotARepository');
      u.spawner.on(['for-each-ref']).stdout('refs/heads/x\0only two\0\x1e\n');
      expect(errCode(await u.engine.refs.list(fakeRepo()))).toBe('ParseError');
    });
  });

  describe('enrich', () => {
    it('with %(ahead-behind:HEAD) (git 2.41+): one for-each-ref, input order, missing omitted', async () => {
      u = unitEngine({ version: '2.43.0' });
      u.spawner.on(['rev-parse']).stdout(`${A}\n`);
      u.spawner
        .on(['for-each-ref'])
        .stdout([
          record({ name: 'refs/heads/feature', aheadBehind: '0 1' }, { aheadBehind: true }),
          record(
            { name: 'refs/heads/main', head: true, aheadBehind: '0 0' },
            { aheadBehind: true },
          ),
        ]);
      const refs = unwrap(
        await u.engine.refs.enrich(
          fakeRepo(),
          [ref('refs/heads/main'), ref('refs/heads/gone'), ref('refs/heads/feature')],
          ['aheadBehindHead'],
        ),
      );
      expect(refs.map((r) => [r.name, r.aheadBehindHead])).toEqual([
        ['refs/heads/main', { ahead: 0, behind: 0 }],
        ['refs/heads/feature', { ahead: 0, behind: 1 }],
      ]);
      const format = FormatSpec.forEachRef(caps, { enrich: ['aheadBehindHead'] }).format;
      expect(u.args(0)).toEqual([
        'rev-parse',
        '--verify',
        '-q',
        '--end-of-options',
        'HEAD^{commit}',
      ]);
      expect(u.args(1)).toEqual([
        'for-each-ref',
        `--format=${format}`,
        '--end-of-options',
        'refs/heads/main',
        'refs/heads/gone',
        'refs/heads/feature',
      ]);
      expect(u.spawner.calls).toHaveLength(2);
    });

    it('without the format (git 2.39, or forced off): lazy rev-list counts at background priority', async () => {
      for (const o of [
        { version: '2.39.0' },
        { capabilitiesOverride: { aheadBehindFormat: false } },
      ]) {
        u = unitEngine(o);
        expect(u.engine.capabilities.aheadBehindFormat).toBe(false);
        u.spawner.on(['rev-parse']).stdout(`${A}\n`);
        u.spawner
          .on(['for-each-ref'])
          .stdout([
            record({ name: 'refs/heads/a' }),
            record({ name: 'refs/heads/b', oid: B }),
            record({ name: 'refs/tags/tree', oid: T, type: 'tree' }),
          ]);
        u.spawner
          .on([
            'rev-list',
            '--left-right',
            '--count',
            '--end-of-options',
            'refs/heads/a^{commit}...HEAD',
          ])
          .stdout('3\t4\n');
        u.spawner
          .on([
            'rev-list',
            '--left-right',
            '--count',
            '--end-of-options',
            'refs/heads/b^{commit}...HEAD',
          ])
          .stdout('0\t0\n');
        u.spawner
          .on([
            'rev-list',
            '--left-right',
            '--count',
            '--end-of-options',
            'refs/tags/tree^{commit}...HEAD',
          ])
          .stderr("fatal: bad revision 'refs/tags/tree^{commit}...HEAD'\n")
          .exit(128);
        const refs = unwrap(
          await u.engine.refs.enrich(
            fakeRepo(),
            [ref('refs/heads/b'), ref('refs/heads/a'), ref('refs/tags/tree')],
            ['aheadBehindHead'],
          ),
        );
        expect(refs.map((r) => [r.name, r.aheadBehindHead])).toEqual([
          ['refs/heads/b', { ahead: 0, behind: 0 }],
          ['refs/heads/a', { ahead: 3, behind: 4 }],
          ['refs/tags/tree', undefined],
        ]);
        const format = FormatSpec.forEachRef(caps, { enrich: [] }).format;
        expect(u.args(1)[1]).toBe(`--format=${format}`);
        u.spawner.verifyAllConsumed();
        await u.engine.dispose();
      }
      u = unitEngine();
    });

    it('the fallback runs at most 4 counts at once and propagates cancellation', async () => {
      u = unitEngine({ version: '2.40.0' });
      u.spawner.on(['rev-parse']).stdout(`${A}\n`);
      const names = Array.from({ length: 6 }, (_, i) => `refs/heads/b${String(i)}`);
      u.spawner.on(['for-each-ref']).stdout(names.map((n) => record({ name: n })));
      u.spawner.on(['rev-list']).stdout('1\t1\n').hang().persist();
      const ac = new AbortController();
      const pending = u.engine.refs.enrich(
        fakeRepo(),
        names.map((n) => ref(n)),
        ['aheadBehindHead'],
        { signal: ac.signal },
      );
      await new Promise((r) => setImmediate(r));
      await new Promise((r) => setImmediate(r));
      const running = u.spawner.calls.filter((c) => c.args.includes('rev-list'));
      expect(running.length).toBeLessThanOrEqual(4);
      expect(running.length).toBeGreaterThan(0);
      ac.abort();
      expect(errCode(await pending)).toBe('Cancelled');
    });

    it('an unborn HEAD skips ahead/behind; annotation adds the tag atoms', async () => {
      u = unitEngine();
      u.spawner.on(['rev-parse']).exit(1);
      u.spawner.on(['for-each-ref']).stdout(
        record(
          {
            name: 'refs/tags/v1',
            oid: T,
            type: 'tag',
            peeled: A,
            annotation: ['Tagger', '<t@example.com>', '1700000000 +0100', 'release', 'notes\n'],
          },
          { annotation: true },
        ),
      );
      const [tag] = unwrap(
        await u.engine.refs.enrich(
          fakeRepo(),
          [ref('refs/tags/v1')],
          ['annotation', 'aheadBehindHead'],
        ),
      );
      expect(tag?.aheadBehindHead).toBeUndefined();
      expect(tag?.annotation).toEqual({
        tagger: { name: 'Tagger', email: 't@example.com', time: 1700000000, offsetMinutes: 60 },
        subject: 'release',
        body: 'notes',
      });
      expect(u.args(1)[1]).toBe(
        `--format=${FormatSpec.forEachRef(caps, { enrich: ['annotation'] }).format}`,
      );
    });

    it('many refs are listed without patterns and filtered; internal refs are dropped', async () => {
      u = unitEngine();
      const names: RefName[] = Array.from({ length: 250 }, (_, i) =>
        ref(`refs/tags/t${String(i)}`),
      );
      u.spawner
        .on(['for-each-ref'])
        .stdout([
          ...names.map((n) => record({ name: n }, { annotation: true })),
          record({ name: 'refs/git-averse/undo' }, { annotation: true }),
        ]);
      const refs = unwrap(
        await u.engine.refs.enrich(
          fakeRepo(),
          [...names, ref('refs/git-averse/undo')],
          ['annotation'],
        ),
      );
      expect(refs).toHaveLength(250);
      expect(u.args(0)).toEqual([
        'for-each-ref',
        `--format=${FormatSpec.forEachRef(caps, { enrich: ['annotation'] }).format}`,
      ]);
      expect(
        unwrap(
          await u.engine.refs.enrich(fakeRepo(), [ref('refs/git-averse/undo')], ['annotation']),
        ),
      ).toEqual([]);
      expect(u.spawner.calls).toHaveLength(1);
    });

    it('unknown fields and invalid names are InvalidArgument', async () => {
      u = unitEngine();
      expect(
        errCode(await u.engine.refs.enrich(fakeRepo(), [ref('refs/heads/a')], ['bogus' as never])),
      ).toBe('InvalidArgument');
      expect(
        errCode(await u.engine.refs.enrich(fakeRepo(), ['-x' as RefName], ['annotation'])),
      ).toBe('InvalidArgument');
      const ac = new AbortController();
      ac.abort();
      expect(
        errCode(
          await u.engine.refs.enrich(fakeRepo(), [ref('refs/heads/a')], [], { signal: ac.signal }),
        ),
      ).toBe('Cancelled');
      expect(u.spawner.calls).toHaveLength(0);
    });
  });

  describe('stashes', () => {
    it('stash list -z with the stash format; bare repositories have none', async () => {
      u = unitEngine();
      const S = '5'.repeat(40);
      u.spawner
        .on(['stash', 'list'])
        .stdout(`\x1estash@{0}\0${S}\0${A} ${B}\x001700000000\0On main: wip\0`);
      const stashes = unwrap(await u.engine.refs.stashes(fakeRepo()));
      expect(stashes).toEqual([
        { index: 0, oid: S, baseOid: A, indexOid: B, message: 'On main: wip', time: 1700000000 },
      ]);
      expect(u.args(0)).toEqual([
        'stash',
        'list',
        '-z',
        `--format=${FormatSpec.stashList().format}`,
      ]);
      expect(unwrap(await u.engine.refs.stashes(fakeRepo({ bare: true })))).toEqual([]);
      expect(u.spawner.calls).toHaveLength(1);
    });
  });
});
