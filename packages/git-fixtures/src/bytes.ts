/** Deterministic pseudo-random bytes (xorshift32), so large fixture files never change between runs. */
export function deterministicBytes(size: number, seed = 0x9e3779b9): Uint8Array {
  if (!Number.isInteger(size) || size < 0) {
    throw new RangeError(`size must be a non-negative integer, got ${String(size)}`);
  }
  const out = new Uint8Array(size);
  let x = (seed | 0) === 0 ? 0x9e3779b9 : seed | 0;
  for (let i = 0; i < size; i += 4) {
    x ^= x << 13;
    x ^= x >>> 17;
    x ^= x << 5;
    for (let k = 0; k < 4 && i + k < size; k++) out[i + k] = (x >>> (k * 8)) & 0xff;
  }
  return out;
}

/** 32-bit FNV-1a hash of a string, used to derive per-path seeds. */
export function hashString(s: string): number {
  let h = 0x811c9dc5;
  for (let i = 0; i < s.length; i++) {
    h ^= s.charCodeAt(i);
    h = Math.imul(h, 0x01000193);
  }
  return h >>> 0;
}

/** Converts every LF or CRLF line ending to CRLF. */
export function toCrlf(s: string): string {
  return s.replace(/\r?\n/g, '\r\n');
}

/** Small seeded generator (mulberry32) returning floats in [0, 1). */
export function seededRandom(seed: number): () => number {
  let a = seed >>> 0;
  return () => {
    a = (a + 0x6d2b79f5) >>> 0;
    let t = a;
    t = Math.imul(t ^ (t >>> 15), t | 1);
    t ^= t + Math.imul(t ^ (t >>> 7), t | 61);
    return ((t ^ (t >>> 14)) >>> 0) / 4294967296;
  };
}
