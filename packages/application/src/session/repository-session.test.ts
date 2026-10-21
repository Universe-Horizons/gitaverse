import { describe, expect, it } from 'vitest';

import { makeHarness } from './__fixtures__/harness.js';
import { SessionImpl } from './repository-session.js';

describe('SessionImpl', () => {
  it('requires the refresh scheduler to be attached exactly once', async () => {
    const h = await makeHarness();
    const bare = new SessionImpl({
      id: h.session.id,
      info: h.info,
      engine: h.engine,
      lock: h.lock,
      caches: h.caches,
      generations: h.generations,
      logger: h.logger,
      onDispose: () => Promise.resolve(),
    });
    expect(() => bare.refresh).toThrow(/not attached/);
    expect(bare.visibility).toBe('visible');
    expect(() => {
      h.session.attachRefresh(h.refresh);
    }).toThrow(/attached twice/);
  });

  it('emits visibility changes once per change', async () => {
    const h = await makeHarness();
    h.session.setVisibility('visible');
    h.session.setVisibility('hidden');
    h.session.setVisibility('hidden');
    h.session.setVisibility('background');
    expect(h.events.filter((e) => e.type === 'repo.visibilityChanged').map((e) => e.event)).toEqual(
      [{ visibility: 'hidden' }, { visibility: 'background' }],
    );
  });

  it('a throwing visibility listener is logged and the change still applies', async () => {
    const h = await makeHarness();
    h.session.events.on('repo.visibilityChanged', () => {
      throw new Error('listener defect');
    });
    h.session.setVisibility('hidden');
    expect(h.session.visibility).toBe('hidden');
    expect(h.logger.messages('error')).toContain('visibility listener threw');
  });

  it('dispose stops refresh, runs the hook, empties caches, disposes the engine; idempotent', async () => {
    const h = await makeHarness();
    h.caches.details.set('a'.repeat(40) as never, {} as never);
    const first = h.session.dispose();
    const second = h.session.dispose();
    expect(second).toBe(first);
    await first;
    expect(h.session.disposed).toBe(true);
    expect(h.disposeHooks()).toBe(1);
    expect(h.engine.disposed()).toBe(1);
    expect(h.caches.details.size).toBe(0);
    expect(h.session.events.size).toBe(0);
    h.refresh.notify([{ area: 'worktree' }]);
    await h.clock.advance(5000);
    expect(h.changed()).toEqual([]);
  });

  it('dispose survives a failing hook and a rejecting engine', async () => {
    const h = await makeHarness();
    const session = new SessionImpl({
      id: h.session.id,
      info: h.info,
      engine: { ...h.engine, dispose: () => Promise.reject(new Error('engine defect')) },
      lock: h.lock,
      caches: h.caches,
      generations: h.generations,
      logger: h.logger,
      onDispose: () => Promise.reject(new Error('hook defect')),
    });
    await session.dispose();
    expect(h.logger.messages('error')).toEqual(
      expect.arrayContaining(['session dispose hook failed', 'engine dispose rejected']),
    );
  });
});
