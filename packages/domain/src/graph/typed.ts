/**
 * Internal typed-array helpers of the graph engine (not re-exported).
 *
 * `noUncheckedIndexedAccess` types `a[i]` as `number | undefined`; these readers keep the hot
 * loops free of scattered `?? 0` fallbacks. Every caller guarantees `0 <= i < a.length`, so the
 * fallback is never taken in practice.
 */

/** Sentinel for "no row": a parent that is not loaded, an unresolved target. */
export const NO_ROW = 0xffffffff;

/** `a[i]` of a `Uint32Array`, with `i` in bounds. */
export function u32(a: Uint32Array, i: number): number {
  return a[i] ?? NO_ROW;
}

/** `a[i]` of a `Uint16Array` or `Uint8Array`, with `i` in bounds. */
export function u16(a: Uint16Array | Uint8Array, i: number): number {
  return a[i] ?? 0;
}

/** Smallest power of two that is `>= n` (and at least `min`). */
export function nextPow2(n: number, min: number): number {
  let p = min;
  while (p < n) p *= 2;
  return p;
}

/** A copy of `a` with room for `capacity` elements (`capacity >= a.length`). */
export function grownU32(a: Uint32Array, capacity: number): Uint32Array {
  const out = new Uint32Array(capacity);
  out.set(a);
  return out;
}

/** A copy of `a` with room for `capacity` elements (`capacity >= a.length`). */
export function grownU16(a: Uint16Array, capacity: number): Uint16Array {
  const out = new Uint16Array(capacity);
  out.set(a);
  return out;
}

/** A copy of `a` with room for `capacity` elements (`capacity >= a.length`). */
export function grownU8(a: Uint8Array, capacity: number): Uint8Array {
  const out = new Uint8Array(capacity);
  out.set(a);
  return out;
}

/** Lower case hex of `len` bytes of `bytes` starting at `offset`. */
export function hexOf(bytes: Uint8Array, offset: number, len: number): string {
  let s = '';
  for (let i = offset; i < offset + len; i += 1) {
    const b = bytes[i] ?? 0;
    s += (b < 16 ? '0' : '') + b.toString(16);
  }
  return s;
}
