/** Chunkings of a byte string, to prove streaming parsers are chunk-safe. */

/** Seed of {@link chunkedVariants} when none is given. */
export const DEFAULT_CHUNK_SEED = 0x5eed;

const exhaustiveSplitLimit = 512;
const sampledSplits = 64;
const randomVariants = 24;
const fixedSizes = [2, 3, 7, 64, 4096] as const;

/** Deterministic 32-bit PRNG (mulberry32). Returns values in [0, 1). */
export function mulberry32(seed: number): () => number {
  let a = seed >>> 0;
  return () => {
    a = (a + 0x6d2b79f5) >>> 0;
    let t = a;
    t = Math.imul(t ^ (t >>> 15), t | 1);
    t ^= t + Math.imul(t ^ (t >>> 7), t | 61);
    return ((t ^ (t >>> 14)) >>> 0) / 4294967296;
  };
}

function cut(bytes: Uint8Array, points: readonly number[]): Uint8Array[] {
  const out: Uint8Array[] = [];
  let prev = 0;
  for (const p of points) {
    out.push(bytes.slice(prev, p));
    prev = p;
  }
  out.push(bytes.slice(prev));
  return out;
}

/**
 * Yields chunkings of `bytes`, each concatenating back to `bytes`:
 *
 * 1. the whole input as one chunk;
 * 2. one byte per chunk;
 * 3. every split into two chunks (inputs up to 512 bytes; 64 seeded split points beyond);
 * 4. empty chunks around and inside the input;
 * 5. fixed chunk sizes 2, 3, 7, 64 and 4096;
 * 6. 24 seeded random chunkings (sizes from 0 to a third of the input).
 *
 * An empty input also yields "no chunks at all". Chunks are copies.
 */
export function* chunkedVariants(
  bytes: Uint8Array,
  seed: number = DEFAULT_CHUNK_SEED,
): Iterable<readonly Uint8Array[]> {
  const n = bytes.length;
  yield [bytes.slice()];
  if (n === 0) {
    yield [];
    yield [new Uint8Array(0), new Uint8Array(0)];
    return;
  }
  yield cut(
    bytes,
    Array.from({ length: n - 1 }, (_, i) => i + 1),
  );
  const rand = mulberry32(seed);
  if (n <= exhaustiveSplitLimit) {
    for (let p = 1; p < n; p++) yield cut(bytes, [p]);
  } else {
    for (let i = 0; i < sampledSplits; i++) yield cut(bytes, [1 + Math.floor(rand() * (n - 1))]);
  }
  yield [new Uint8Array(0), bytes.slice(), new Uint8Array(0)];
  if (n > 1) {
    const mid = n >> 1;
    yield [bytes.slice(0, mid), new Uint8Array(0), bytes.slice(mid)];
  }
  for (const size of fixedSizes) {
    if (size >= n) continue;
    const points: number[] = [];
    for (let p = size; p < n; p += size) points.push(p);
    yield cut(bytes, points);
  }
  const maxChunk = Math.max(1, Math.floor(n / 3));
  for (let v = 0; v < randomVariants; v++) {
    const points: number[] = [];
    let p = 0;
    for (;;) {
      // Size 0 is allowed: consumers must tolerate empty chunks.
      p += Math.floor(rand() * (maxChunk + 1));
      if (p >= n) break;
      points.push(p);
    }
    yield cut(bytes, points);
  }
}
