import { describe, expect, it } from 'vitest';

import { CommitGraphStore, LaneLayout } from '@git-averse/domain';
import { FakeClock } from '@git-averse/testing';
import { dagToCommits } from '@git-averse/testing/arb';

import { batchOf } from './__fixtures__/harness.js';
import { DomainGraphLayout } from './domain-graph-layout.js';

function store(parents: number[][]): CommitGraphStore {
  const s = new CommitGraphStore({ oidLen: 20 });
  s.append(batchOf(dagToCommits({ parents })));
  return s;
}

describe('DomainGraphLayout', () => {
  it('lays out like the domain LaneLayout, incrementally', async () => {
    const parents = [[], [0], [0], [1, 2], [3], [2]];
    const st = store(parents);
    const clock = new FakeClock();
    const port = new DomainGraphLayout(st, { compact: true }, clock);
    expect(port.length).toBe(0);
    const part = await port.extend(st, 0, 3, { compact: true });
    expect(part.ok && part.value.lane.length).toBe(3);
    const full = await port.extend(st, 3, st.length, { compact: true });
    const direct = await new LaneLayout(st, { compact: true }, clock).extend(0, st.length);
    if (!full.ok || !direct.ok) throw new Error('layout failed');
    expect([...full.value.lane]).toEqual([...direct.value.lane]);
    expect([...full.value.edges]).toEqual([...direct.value.edges]);
    expect(port.length).toBe(st.length);
  });

  it('refuses another store and bad windows; honours cancellation', async () => {
    const a = store([[], [0]]);
    const b = store([[], [0]]);
    const port = DomainGraphLayout.factory(new FakeClock())(a, { compact: false });
    expect(await port.extend(b, 0, 1, { compact: false })).toMatchObject({
      ok: false,
      error: { code: 'InvalidArgument' },
    });
    expect(await port.extend(a, 0, 5, { compact: false })).toMatchObject({
      ok: false,
      error: { code: 'InvalidArgument' },
    });
    const c = new AbortController();
    c.abort();
    expect(await port.extend(a, 0, 2, { compact: false }, { signal: c.signal })).toMatchObject({
      ok: false,
      error: { code: 'Cancelled' },
    });
  });
});
