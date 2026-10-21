/**
 * A fast, non-cryptographic 64-bit fingerprint of a byte buffer. The undo steps use it to notice
 * that a file changed since a save (compare-and-swap); it guards against accidents, not against
 * an adversary, and the application layer has no hashing port.
 */

const hex8 = (n: number): string => (n >>> 0).toString(16).padStart(8, '0');

/** `<length>:<fnv1a><murmur-style>` of `bytes` (deterministic, platform independent). */
export function fingerprint(bytes: Uint8Array): string {
  let a = 0x811c9dc5;
  let b = 0x9747b28c;
  for (const v of bytes) {
    a = Math.imul(a ^ v, 0x01000193);
    b = Math.imul(b ^ v, 0x5bd1e995);
    b ^= b >>> 13;
  }
  b = Math.imul(b ^ bytes.length, 0x85ebca6b);
  b ^= b >>> 16;
  return `${bytes.length.toString(16)}:${hex8(a)}${hex8(b)}`;
}
