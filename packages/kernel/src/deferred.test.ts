import { describe, expect, it } from 'vitest';

import { deferred } from './deferred.js';

describe('deferred', () => {
  it('resolves', async () => {
    const d = deferred<number>();
    d.resolve(1);
    d.resolve(2);
    expect(await d.promise).toBe(1);
  });

  it('rejects', async () => {
    const d = deferred<number>();
    d.reject(new Error('no'));
    await expect(d.promise).rejects.toThrow('no');
  });
});
