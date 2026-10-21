/** Contract of `RefsPort` (cheap listing, lazy enrichment, stashes). */
import { expect, it } from 'vitest';

import { unsafeRefName } from '@git-averse/domain';
import type { RefsPort } from '@git-averse/ports';
import { defineContract } from '@git-averse/testing';

import {
  abortedSignal,
  allScenarios,
  errCode,
  hexLength,
  unwrapOk,
  type ReadSubject,
} from './__fixtures__/support.js';

const ref = unsafeRefName;

export const refsContract = defineContract<RefsPort, ReadSubject<RefsPort>>('RefsPort', (make) => {
  it.each(allScenarios)(
    '%s: well-formed refs, at most one HEAD, no internal refs',
    async (scenario) => {
      const { port, info } = await make(scenario);
      const refs = unwrapOk(await port.list(info));
      const names = refs.map((r) => r.name);
      expect(names.every((n) => !n.startsWith('refs/git-averse/'))).toBe(true);
      expect(new Set(names).size).toBe(names.length);
      expect(refs.filter((r) => r.isHead).length).toBeLessThanOrEqual(1);
      for (const r of refs) {
        expect(r.oid).toHaveLength(hexLength(info));
        if (r.objectType === 'tag') expect(r.peeled).toHaveLength(hexLength(info));
      }
      if (scenario === 'empty') expect(refs).toEqual([]);
      if (scenario === 'detached') expect(refs.some((r) => r.isHead)).toBe(false);
      const stashes = unwrapOk(await port.stashes(info));
      expect(stashes).toEqual([]);
    },
  );

  it('basic: branches with HEAD marker, filtered by pattern', async () => {
    const s = await make('basic');
    const refs = unwrapOk(await s.port.list(s.info, { patterns: ['refs/heads/'] }));
    expect(refs.map((r) => [r.name, r.oid, r.isHead, r.objectType])).toEqual([
      ['refs/heads/feature', s.oid('b'), false, 'commit'],
      ['refs/heads/main', s.oid('c'), true, 'commit'],
    ]);
    expect(unwrapOk(await s.port.list(s.info, { patterns: ['refs/tags/'] }))).toEqual([]);
    expect(
      unwrapOk(await s.port.list(s.info, { patterns: ['refs/heads/main'] })).map((r) => r.name),
    ).toEqual(['refs/heads/main']);
  });

  it('invalid patterns are InvalidArgument', async () => {
    const s = await make('basic');
    expect(errCode(await s.port.list(s.info, { patterns: ['--all'] }))).toBe('InvalidArgument');
    expect(errCode(await s.port.list(s.info, { patterns: ['refs/heads/\nx'] }))).toBe(
      'InvalidArgument',
    );
  });

  it('tracked-branch: upstream, remote name and ahead/behind tracking', async () => {
    const s = await make('tracked-branch');
    const refs = unwrapOk(await s.port.list(s.info));
    const main = refs.find((r) => r.name === 'refs/heads/main');
    expect(main?.upstream).toBe('refs/remotes/origin/main');
    expect(main?.upstreamRemote).toBe('origin');
    expect(main?.track).toEqual({ ahead: 1, behind: 0 });
    expect(refs.find((r) => r.name === 'refs/remotes/origin/main')?.oid).toBe(s.oid('b'));
    expect(refs.find((r) => r.name === 'refs/heads/feature')?.upstream).toBeUndefined();
  });

  it('worktrees: the branch checked out elsewhere carries its worktree path', async () => {
    const s = await make('worktrees');
    const refs = unwrapOk(await s.port.list(s.info, { patterns: ['refs/heads/'] }));
    const feature = refs.find((r) => r.name === 'refs/heads/feature');
    expect(feature?.worktreePath).toMatch(/wt-1$/);
    expect(refs.find((r) => r.name === 'refs/heads/main')?.worktreePath).toBe(
      s.info.worktree ?? '',
    );
  });

  it('bare: annotated tag with peeled commit; annotation is enriched lazily', async () => {
    const s = await make('bare');
    const listed = unwrapOk(await s.port.list(s.info, { patterns: ['refs/tags/'] }));
    expect(listed).toHaveLength(1);
    const tag = listed[0];
    expect(tag?.objectType).toBe('tag');
    expect(tag?.peeled).toBe(s.oid('b'));
    expect(tag?.annotation).toBeUndefined();
    const [enriched] = unwrapOk(
      await s.port.enrich(s.info, [ref('refs/tags/v1.0.0')], ['annotation']),
    );
    expect(enriched?.annotation?.subject).toBe('release');
    expect(enriched?.annotation?.tagger?.name).toBe('Fixture User');
  });

  it('enrich: ahead/behind HEAD, input order, missing refs omitted', async () => {
    const s = await make('basic');
    const enriched = unwrapOk(
      await s.port.enrich(
        s.info,
        [ref('refs/heads/main'), ref('refs/heads/gone'), ref('refs/heads/feature')],
        ['aheadBehindHead'],
      ),
    );
    expect(enriched.map((r) => [r.name, r.aheadBehindHead])).toEqual([
      ['refs/heads/main', { ahead: 0, behind: 0 }],
      ['refs/heads/feature', { ahead: 0, behind: 1 }],
    ]);
    expect(unwrapOk(await s.port.enrich(s.info, [], ['aheadBehindHead']))).toEqual([]);
  });

  it('enrich: divergent branches count both sides', async () => {
    const s = await make('octopus');
    const enriched = unwrapOk(
      await s.port.enrich(s.info, [ref('refs/heads/b1')], ['aheadBehindHead', 'annotation']),
    );
    // b1 is merged into HEAD (the octopus merge): nothing ahead, merge + m + b2 + b3 behind.
    expect(enriched[0]?.aheadBehindHead).toEqual({ ahead: 0, behind: 4 });
    const orphan = await make('orphan');
    const [main] = unwrapOk(
      await orphan.port.enrich(orphan.info, [ref('refs/heads/main')], ['aheadBehindHead']),
    );
    expect(main?.aheadBehindHead).toEqual({ ahead: 1, behind: 1 });
  });

  it('large-tags: 120 tags listed; lightweight and annotated alternate', async () => {
    const s = await make('large-tags');
    const tags = unwrapOk(await s.port.list(s.info, { patterns: ['refs/tags/'] }));
    expect(tags).toHaveLength(120);
    expect(tags.filter((t) => t.objectType === 'tag')).toHaveLength(60);
    expect(tags.every((t) => (t.peeled ?? t.oid) === s.oid('c'))).toBe(true);
    const enriched = unwrapOk(
      await s.port.enrich(
        s.info,
        tags.map((t) => t.name),
        ['annotation', 'aheadBehindHead'],
      ),
    );
    expect(enriched).toHaveLength(120);
    expect(enriched.filter((t) => t.annotation !== undefined)).toHaveLength(60);
    expect(enriched.every((t) => t.aheadBehindHead?.ahead === 0)).toBe(true);
  });

  it('enrich of an unborn HEAD leaves ahead/behind absent', async () => {
    const s = await make('empty');
    expect(
      unwrapOk(await s.port.enrich(s.info, [ref('refs/heads/main')], ['aheadBehindHead'])),
    ).toEqual([]);
  });

  it('an aborted signal is Cancelled', async () => {
    const s = await make('basic');
    const signal = abortedSignal();
    expect(errCode(await s.port.list(s.info, {}, { signal }))).toBe('Cancelled');
    expect(
      errCode(await s.port.enrich(s.info, [ref('refs/heads/main')], ['annotation'], { signal })),
    ).toBe('Cancelled');
    expect(errCode(await s.port.stashes(s.info, { signal }))).toBe('Cancelled');
  });
});
