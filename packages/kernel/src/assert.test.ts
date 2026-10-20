import { describe, expect, it } from 'vitest';

import { assertNever, invariant } from './assert.js';

describe('invariant', () => {
  it('passes for truthy conditions and narrows', () => {
    const value: string | undefined = 'x';
    invariant(value, 'value is set');
    expect(value.length).toBe(1);
    expect(() => {
      invariant(1, 'one');
    }).not.toThrow();
  });

  it.each([false, 0, '', null, undefined, Number.NaN])('throws for falsy %s', (cond) => {
    expect(() => {
      invariant(cond, 'must hold');
    }).toThrow('Invariant failed: must hold');
  });
});

describe('assertNever', () => {
  type Shape = 'a' | 'b';
  const handle = (s: Shape): number => {
    switch (s) {
      case 'a':
        return 1;
      case 'b':
        return 2;
      default:
        return assertNever(s);
    }
  };

  it('is unreachable for exhaustive switches', () => {
    expect(handle('a') + handle('b')).toBe(3);
  });

  it('throws with a description of strings, objects, primitives and circular objects', () => {
    // Deliberately bypasses the type system to reach the defect path.
    expect(() => handle('c' as Shape)).toThrow('Unreachable: unexpected value "c"');
    // Values below are forced past the never type to exercise describe().
    expect(() => assertNever({ k: 1 } as never)).toThrow('{"k":1}');
    expect(() => assertNever(42 as never)).toThrow('unexpected value 42');
    const circular: Record<string, unknown> = {};
    circular['self'] = circular;
    expect(() => assertNever(circular as never)).toThrow('unexpected value [object]');
  });
});
