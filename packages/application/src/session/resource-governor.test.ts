import { describe, expect, it } from 'vitest';

import { unsafeRepoId } from '@git-averse/domain';
import { EventBus } from '@git-averse/kernel';
import { FakeClock } from '@git-averse/testing';

import type { RepoEventMap, SessionVisibility } from './repository-session.js';
import { ResourceGovernor, visibilityWeights, type GovernedSession } from './resource-governor.js';

/** A minimal governed session (visibility with events), as the registry's sessions behave. */
function fakeSession(id: string, visibility: SessionVisibility = 'visible') {
  const events = new EventBus<RepoEventMap>();
  let v = visibility;
  const session = {
    id: unsafeRepoId(id),
    events,
    get visibility() {
      return v;
    },
    setVisibility(next: SessionVisibility) {
      if (next === v) return;
      v = next;
      events.emit('repo.visibilityChanged', { visibility: next });
    },
  } satisfies GovernedSession;
  return session;
}

function make(totalBytes = 1200, maxCatFileProcesses = 3) {
  const clock = new FakeClock();
  const governor = new ResourceGovernor(
    { totalBytes, maxCatFileProcesses, backgroundAfterMs: 60_000 },
    clock,
  );
  return { clock, governor };
}

describe('ResourceGovernor', () => {
  describe('byte budget', () => {
    it('splits the budget by visibility weight', () => {
      const { governor } = make(1100);
      const a = fakeSession('a');
      const b = fakeSession('b', 'hidden');
      const c = fakeSession('c', 'background');
      governor.register(a);
      governor.register(b);
      governor.register(c);
      // Weights 8 : 2 : 1 of 1100 bytes.
      expect(governor.budgetFor('a').limit).toBe(800);
      expect(governor.budgetFor('b').limit).toBe(200);
      expect(governor.budgetFor('c').limit).toBe(100);
    });

    it('redistributes bytes when visibility changes', () => {
      const { governor } = make(1000);
      const a = fakeSession('a');
      const b = fakeSession('b');
      governor.register(a);
      governor.register(b);
      expect(governor.budgetFor('a').limit).toBe(500);
      a.setVisibility('hidden');
      expect(governor.budgetFor('a').limit).toBe(200);
      expect(governor.budgetFor('b').limit).toBe(800);
      b.setVisibility('hidden');
      a.setVisibility('visible');
      expect(governor.budgetFor('a').limit).toBe(800);
      expect(governor.budgetFor('b').limit).toBe(200);
    });

    it('shrinking a slice evicts from the caches attached to it', () => {
      const { governor } = make(1000);
      const a = fakeSession('a');
      const b = fakeSession('b');
      governor.register(a);
      governor.register(b);
      const slice = governor.budgetFor('a');
      const held = { bytes: 0 };
      slice.attach({
        get bytes() {
          return held.bytes;
        },
        evict: () => {
          if (held.bytes === 0) return false;
          slice.free(held.bytes);
          held.bytes = 0;
          return true;
        },
      });
      expect(slice.acquire(400)).toBe(true);
      held.bytes = 400;
      a.setVisibility('hidden');
      expect(slice.used).toBeLessThanOrEqual(slice.limit);
      expect(held.bytes).toBe(0);
    });

    it('releasing a session gives its bytes to the others', () => {
      const { governor } = make(1000);
      const a = fakeSession('a');
      const b = fakeSession('b');
      const ra = governor.register(a);
      governor.register(b);
      ra.release();
      ra.release();
      expect(governor.budgetFor('b').limit).toBe(1000);
      expect(governor.stats.sessions.map((s) => s.id)).toEqual(['b']);
      // Visibility changes of a released session are no longer tracked.
      a.setVisibility('hidden');
      expect(governor.budgetFor('b').limit).toBe(1000);
    });

    it('budgetFor before register creates a visible-weight slice', () => {
      const { governor } = make(900);
      const slice = governor.budgetFor('early');
      expect(slice.weight).toBe(visibilityWeights.visible);
      expect(slice.limit).toBe(900);
      expect(governor.budgetFor('early')).toBe(slice);
    });

    it('registering the same session again keeps one subscription', () => {
      const { governor } = make(1000);
      const a = fakeSession('a');
      governor.register(a);
      governor.register(a);
      expect(a.events.listenerCount('repo.visibilityChanged')).toBe(1);
    });
  });

  describe('background demotion', () => {
    it('demotes a session hidden for backgroundAfterMs', async () => {
      const { governor, clock } = make();
      const a = fakeSession('a');
      governor.register(a);
      a.setVisibility('hidden');
      await clock.advance(59_999);
      expect(a.visibility).toBe('hidden');
      await clock.advance(1);
      expect(a.visibility).toBe('background');
      expect(governor.budgetFor('a').weight).toBe(visibilityWeights.background);
    });

    it('showing the session again cancels the demotion', async () => {
      const { governor, clock } = make();
      const a = fakeSession('a', 'hidden');
      governor.register(a);
      await clock.advance(30_000);
      a.setVisibility('visible');
      await clock.advance(60_000);
      expect(a.visibility).toBe('visible');
    });

    it('release cancels the demotion timer', async () => {
      const { governor, clock } = make();
      const a = fakeSession('a', 'hidden');
      governor.register(a).release();
      await clock.advance(120_000);
      expect(a.visibility).toBe('hidden');
      expect(clock.pendingTimers).toBe(0);
    });
  });

  describe('cat-file processes', () => {
    it('caps the processes across sessions', () => {
      const { governor } = make(1000, 2);
      governor.register(fakeSession('a'));
      governor.register(fakeSession('b'));
      const t1 = governor.tryAcquireCatFile('a');
      const t2 = governor.tryAcquireCatFile('b');
      expect(t1).not.toBeNull();
      expect(t2).not.toBeNull();
      expect(governor.tryAcquireCatFile('a')).toBeNull();
      expect(governor.stats.catFile).toEqual({ inUse: 2, max: 2 });
      t1?.release();
      t1?.release();
      expect(governor.stats.catFile.inUse).toBe(1);
      expect(governor.tryAcquireCatFile('a')).not.toBeNull();
    });

    it('a background session gets at most one', () => {
      const { governor } = make(1000, 4);
      governor.register(fakeSession('bg', 'background'));
      expect(governor.tryAcquireCatFile('bg')).not.toBeNull();
      expect(governor.tryAcquireCatFile('bg')).toBeNull();
    });

    it('releasing a session returns its tokens; late token releases are no-ops', () => {
      const { governor } = make(1000, 2);
      const r = governor.register(fakeSession('a'));
      const t = governor.tryAcquireCatFile('a');
      governor.tryAcquireCatFile('a');
      r.release();
      expect(governor.stats.catFile.inUse).toBe(0);
      t?.release();
      expect(governor.stats.catFile.inUse).toBe(0);
    });

    it('a zero cap hands out nothing', () => {
      const { governor } = make(1000, 0);
      expect(governor.tryAcquireCatFile('a')).toBeNull();
    });

    it('rejects an invalid cap (a configuration defect)', () => {
      expect(
        () =>
          new ResourceGovernor(
            { totalBytes: 1, maxCatFileProcesses: 1.5, backgroundAfterMs: 0 },
            new FakeClock(),
          ),
      ).toThrow(/maxCatFileProcesses/);
    });
  });

  it('reports stats per session', () => {
    const { governor } = make(1000, 2);
    governor.register(fakeSession('a'));
    governor.tryAcquireCatFile('a');
    expect(governor.stats).toEqual({
      totalBytes: 1000,
      usedBytes: 0,
      catFile: { inUse: 1, max: 2 },
      sessions: [
        {
          id: 'a',
          visibility: 'visible',
          weight: 8,
          limitBytes: 1000,
          usedBytes: 0,
          catFileInUse: 1,
        },
      ],
    });
  });
});
