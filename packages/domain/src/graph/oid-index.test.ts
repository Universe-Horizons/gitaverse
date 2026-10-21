import { describe, expect, it } from 'vitest';

import { oidBytesFor } from './__fixtures__/dag.js';
import { NO_ROW, hexOf, nextPow2, u16, u32 } from './typed.js';

import { AuthorTable, OidIndex, type OidKeySource } from './index.js';

/** Keys that share their first 8 bytes (the hashed part): every one lands in the same chain. */
function collidingKeys(n: number, oidLen: 20 | 32): Uint8Array[] {
  return Array.from({ length: n }, (_, i) => {
    const k = new Uint8Array(oidLen).fill(0xab);
    k[oidLen - 1] = i & 0xff;
    k[oidLen - 2] = i >> 8;
    return k;
  });
}

describe('OidIndex (standalone keys)', () => {
  it('finds inserted keys and reports misses as -1', () => {
    const idx = new OidIndex(20);
    const keys = ['a', 'b', 'c'].map((n) => oidBytesFor(n));
    keys.forEach((k, i) => {
      idx.insert(k, 0, i * 10);
    });
    keys.forEach((k, i) => {
      expect(idx.find(k, 0)).toBe(i * 10);
    });
    expect(idx.find(oidBytesFor('zzz'), 0)).toBe(-1);
    expect(idx.size).toBe(3);
  });

  it('reads keys at an offset inside a larger buffer', () => {
    const buf = new Uint8Array(3 * 32);
    buf.set(oidBytesFor('x', 32), 32);
    const idx = new OidIndex(32, 4);
    idx.insert(buf, 32, 7);
    expect(idx.find(oidBytesFor('x', 32), 0)).toBe(7);
    expect(idx.find(buf, 32)).toBe(7);
    expect(idx.find(buf, 0)).toBe(-1);
    expect(idx.find(buf, 80)).toBe(-1); // key would run past the end
    expect(idx.find(buf, -1)).toBe(-1);
  });

  it('handles keys whose hashed prefix collides', () => {
    for (const len of [20, 32] as const) {
      const idx = new OidIndex(len);
      const keys = collidingKeys(300, len);
      keys.forEach((k, i) => {
        idx.insert(k, 0, i);
      });
      keys.forEach((k, i) => {
        expect(idx.find(k, 0)).toBe(i);
      });
      const absent = collidingKeys(301, len)[300];
      expect(absent && idx.find(absent, 0)).toBe(-1);
    }
    // 300 keys on one probe chain: quadratic work, slow under mutation-testing instrumentation.
  }, 30_000);

  it('grows the table and keeps every key', () => {
    const idx = new OidIndex(20, 0);
    expect(idx.slotCount).toBe(16);
    const keys = Array.from({ length: 5000 }, (_, i) => oidBytesFor(`k${i}`));
    keys.forEach((k, i) => {
      idx.insert(k, 0, i);
    });
    expect(idx.slotCount).toBeGreaterThanOrEqual(5000 / 0.8);
    expect(idx.slotCount & (idx.slotCount - 1)).toBe(0);
    keys.forEach((k, i) => {
      expect(idx.find(k, 0)).toBe(i);
    });
    expect(idx.bytes).toBeGreaterThan(5000 * 20);
  });

  it('sizes the table from the capacity hint so that it does not grow', () => {
    const idx = new OidIndex(20, 1000);
    const slots = idx.slotCount;
    for (let i = 0; i < 1000; i += 1) idx.insert(oidBytesFor(`k${i}`), 0, i);
    expect(idx.slotCount).toBe(slots);
  });

  it('replaces the value of a key inserted twice', () => {
    const idx = new OidIndex(20);
    const k = oidBytesFor('dup');
    idx.insert(k, 0, 1);
    idx.insert(k, 0, 2);
    expect(idx.find(k, 0)).toBe(2);
    expect(idx.size).toBe(1);
  });

  it('shifts all values with offsetValues', () => {
    const idx = new OidIndex(20);
    const keys = ['a', 'b'].map((n) => oidBytesFor(n));
    keys.forEach((k, i) => {
      idx.insert(k, 0, i);
    });
    idx.offsetValues(0);
    idx.offsetValues(5);
    expect(keys.map((k) => idx.find(k, 0))).toEqual([5, 6]);
  });

  it('rejects bad arguments as defects', () => {
    expect(() => new OidIndex(16 as 20)).toThrow();
    expect(() => new OidIndex(20, -1)).toThrow();
    const idx = new OidIndex(20);
    expect(() => {
      idx.insert(new Uint8Array(19), 0, 1);
    }).toThrow();
    expect(() => {
      idx.insert(oidBytesFor('a'), 0, -1);
    }).toThrow();
    expect(() => {
      idx.insert(oidBytesFor('a'), 0, 0xffffffff);
    }).toThrow();
  });
});

describe('OidIndex (borrowed keys)', () => {
  it('reads keys from the owner and follows a replaced buffer', () => {
    let buf = new Uint8Array(2 * 20);
    const source: OidKeySource = { keyBytes: () => buf, keyOffset: (v) => v * 20 };
    const idx = new OidIndex(20, 2, source);
    buf.set(oidBytesFor('r0'), 0);
    idx.insert(buf, 0, 0);
    buf.set(oidBytesFor('r1'), 20);
    idx.insert(buf, 20, 1);
    const bigger = new Uint8Array(100 * 20);
    bigger.set(buf);
    buf = bigger;
    for (let i = 2; i < 100; i += 1) {
      buf.set(oidBytesFor(`r${i}`), i * 20);
      idx.insert(buf, i * 20, i);
    }
    for (let i = 0; i < 100; i += 1) expect(idx.find(oidBytesFor(`r${i}`), 0)).toBe(i);
    // Only the slot table is owned.
    expect(idx.bytes).toBe(idx.slotCount * 4);
  });

  it('offsetValues after the owner moved its rows', () => {
    const buf = new Uint8Array(4 * 20);
    const source: OidKeySource = { keyBytes: () => buf, keyOffset: (v) => v * 20 };
    const idx = new OidIndex(20, 4, source);
    buf.set(oidBytesFor('a'), 0);
    idx.insert(buf, 0, 0);
    buf.copyWithin(40, 0, 20);
    idx.offsetValues(2);
    expect(idx.find(oidBytesFor('a'), 0)).toBe(2);
    buf.set(oidBytesFor('a'), 40);
    idx.insert(buf, 40, 2);
    expect(idx.size).toBe(1);
  });
});

describe('AuthorTable', () => {
  it('interns each (name, email) pair once and returns the same identity object', () => {
    const t = new AuthorTable();
    const a = t.intern('Ada', 'ada@x');
    expect(t.intern('Ada', 'ada@x')).toBe(a);
    const b = t.intern('Ada', 'ada@y');
    const c = t.intern('', '');
    expect([a, b, c]).toEqual([0, 1, 2]);
    expect(t.size).toBe(3);
    expect(t.get(b)).toEqual({ name: 'Ada', email: 'ada@y' });
    expect(t.get(a)).toBe(t.get(a));
    expect(Object.isFrozen(t.get(a))).toBe(true);
    // A name containing what looks like a separator does not collide.
    expect(t.intern('x\0y', 'z')).not.toBe(t.intern('x', 'y\0z'));
  });

  it('treats an unknown id as a defect', () => {
    expect(() => new AuthorTable().get(0)).toThrow(/unknown author/);
  });
});

describe('typed-array helpers', () => {
  it('read in bounds and fall back out of bounds', () => {
    expect(u32(new Uint32Array([7]), 0)).toBe(7);
    expect(u32(new Uint32Array(0), 3)).toBe(NO_ROW);
    expect(u16(new Uint16Array([9]), 0)).toBe(9);
    expect(u16(new Uint8Array(0), 1)).toBe(0);
    expect(nextPow2(17, 16)).toBe(32);
    expect(nextPow2(3, 16)).toBe(16);
    expect(hexOf(new Uint8Array([0, 15, 255]), 0, 3)).toBe('000fff');
    expect(hexOf(new Uint8Array([1]), 0, 2)).toBe('0100');
  });
});
