import { describe, expect, it } from 'vitest';

import { noopMetrics } from './metrics.js';

describe('noopMetrics', () => {
  it('returns inert instruments', () => {
    const c = noopMetrics.counter('spawns', { repo: 'r' });
    const h = noopMetrics.histogram('lock.hold.ms');
    expect(() => {
      c.inc();
      c.inc(5);
      h.observe(1.5);
    }).not.toThrow();
    expect(noopMetrics.counter('other')).toBe(c);
    expect(Object.isFrozen(noopMetrics)).toBe(true);
  });
});
