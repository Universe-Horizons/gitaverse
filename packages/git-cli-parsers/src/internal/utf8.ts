/**
 * UTF-8 decoding helpers. git output is decoded exactly once, here, with an explicit encoding
 * (coding-standards §4). Invalid sequences become U+FFFD; callers that must report it use
 * {@link decodeUtf8Checked}.
 */

// ignoreBOM: true keeps a leading U+FEFF of file content or a path instead of silently dropping it.
const lenient = new TextDecoder('utf-8', { fatal: false, ignoreBOM: true });
const encoder = new TextEncoder();

const ASCII_FAST_PATH_MAX = 256;

/**
 * Decodes UTF-8 leniently (invalid sequences become U+FFFD). Short pure-ASCII input (the common
 * case for OIDs, names and subjects) skips the TextDecoder call.
 */
export function decodeUtf8(bytes: Uint8Array): string {
  const n = bytes.length;
  if (n === 0) return '';
  if (n <= ASCII_FAST_PATH_MAX) {
    let ascii = true;
    for (let i = 0; i < n; i++) {
      if ((bytes[i] ?? 0) >= 0x80) {
        ascii = false;
        break;
      }
    }
    if (ascii) {
      // A Uint8Array is an array-like of numbers, which is all fromCharCode.apply needs.
      return String.fromCharCode.apply(null, bytes as unknown as number[]);
    }
  }
  return lenient.decode(bytes);
}

/**
 * True when `bytes` is well-formed UTF-8 (RFC 3629: no overlong forms, no surrogates, nothing
 * above U+10FFFF).
 */
export function isValidUtf8(bytes: Uint8Array): boolean {
  const n = bytes.length;
  let i = 0;
  while (i < n) {
    const b0 = bytes[i] ?? 0;
    if (b0 < 0x80) {
      i += 1;
      continue;
    }
    let need: number;
    let lo = 0x80;
    let hi = 0xbf;
    if (b0 >= 0xc2 && b0 <= 0xdf) need = 1;
    else if (b0 >= 0xe0 && b0 <= 0xef) {
      need = 2;
      if (b0 === 0xe0) lo = 0xa0;
      if (b0 === 0xed) hi = 0x9f;
    } else if (b0 >= 0xf0 && b0 <= 0xf4) {
      need = 3;
      if (b0 === 0xf0) lo = 0x90;
      if (b0 === 0xf4) hi = 0x8f;
    } else return false;
    // Continuation bytes i+1 .. i+need must exist.
    if (i + need >= n) return false;
    const b1 = bytes[i + 1] ?? 0;
    if (b1 < lo || b1 > hi) return false;
    for (let k = 2; k <= need; k++) {
      const b = bytes[i + k] ?? 0;
      if (b < 0x80 || b > 0xbf) return false;
    }
    i += need + 1;
  }
  return true;
}

/** Decodes UTF-8 and reports whether any byte sequence had to be replaced. */
export function decodeUtf8Checked(bytes: Uint8Array): { text: string; lossy: boolean } {
  return { text: decodeUtf8(bytes), lossy: !isValidUtf8(bytes) };
}

/** Encodes a string as UTF-8 (lone surrogates become U+FFFD). */
export function encodeUtf8(text: string): Uint8Array {
  return encoder.encode(text);
}
