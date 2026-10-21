/**
 * Byte constants and chunk-safe delimiter splitting shared by every parser.
 *
 * Parsers never decode a whole stdout buffer: they scan `Uint8Array` chunks for a delimiter
 * byte and decode only the fields they need (architecture.md §9.6).
 */

export const NUL = 0x00;
export const TAB = 0x09;
export const LF = 0x0a;
export const CR = 0x0d;
export const SP = 0x20;
export const RS = 0x1e;
export const DQUOTE = 0x22;
export const BACKSLASH = 0x5c;

/** An empty, shared byte array (never written to). */
export const EMPTY_BYTES = new Uint8Array(0);

/** Concatenates byte arrays into a fresh array. */
export function concatBytes(parts: readonly Uint8Array[]): Uint8Array {
  let total = 0;
  for (const p of parts) total += p.length;
  const out = new Uint8Array(total);
  let at = 0;
  for (const p of parts) {
    out.set(p, at);
    at += p.length;
  }
  return out;
}

/**
 * Splits a byte stream at a delimiter byte, across chunk boundaries.
 *
 * Each complete token (the bytes before a delimiter, delimiter excluded) is passed to `onToken`.
 * A token is a view that is valid only during the callback: copy (or decode) what you keep. Bytes
 * after the last delimiter stay pending until more input arrives; {@link rest} returns them.
 * Pending bytes are kept as a list of pieces so that many tiny chunks cost O(n), not O(n^2).
 */
export class DelimiterSplitter {
  readonly #delimiter: number;
  #pieces: Uint8Array[] = [];
  #pendingLength = 0;

  constructor(delimiter: number) {
    this.#delimiter = delimiter;
  }

  /** Bytes buffered after the last delimiter. */
  get pendingLength(): number {
    return this.#pendingLength;
  }

  /**
   * Feeds `chunk`; calls `onToken` for every completed token in order. When `onToken` returns
   * `false` splitting stops and the remaining input of this chunk is discarded (used after a
   * parse error).
   */
  push(chunk: Uint8Array, onToken: (token: Uint8Array) => boolean): void {
    const d = this.#delimiter;
    let start = 0;
    let i = chunk.indexOf(d, start);
    while (i >= 0) {
      let token: Uint8Array;
      if (this.#pendingLength > 0) {
        this.#pieces.push(chunk.subarray(start, i));
        token = concatBytes(this.#pieces);
        this.#pieces = [];
        this.#pendingLength = 0;
      } else {
        token = chunk.subarray(start, i);
      }
      if (!onToken(token)) return;
      start = i + 1;
      i = chunk.indexOf(d, start);
    }
    if (start < chunk.length) {
      // Copy: the caller may reuse its chunk buffer after push() returns.
      const tail = chunk.slice(start);
      this.#pieces.push(tail);
      this.#pendingLength += tail.length;
    }
  }

  /** Returns and clears the bytes after the last delimiter (the unterminated final token). */
  rest(): Uint8Array {
    const out =
      this.#pieces.length === 1 ? (this.#pieces[0] ?? EMPTY_BYTES) : concatBytes(this.#pieces);
    this.#pieces = [];
    this.#pendingLength = 0;
    return out;
  }
}

/** Splits a complete buffer at `delimiter`; a trailing delimiter does not produce an empty token. */
export function splitBytes(bytes: Uint8Array, delimiter: number): Uint8Array[] {
  const out: Uint8Array[] = [];
  let start = 0;
  let i = bytes.indexOf(delimiter, start);
  while (i >= 0) {
    out.push(bytes.subarray(start, i));
    start = i + 1;
    i = bytes.indexOf(delimiter, start);
  }
  if (start < bytes.length) out.push(bytes.subarray(start));
  return out;
}

/** True when `bytes` starts with the ASCII text `prefix`. */
export function startsWithAscii(bytes: Uint8Array, prefix: string, offset = 0): boolean {
  if (bytes.length - offset < prefix.length) return false;
  for (let i = 0; i < prefix.length; i++) {
    if (bytes[offset + i] !== prefix.charCodeAt(i)) return false;
  }
  return true;
}

/** Parses an unsigned decimal integer of `bytes[from, to)`; `-1` when empty or not all digits. */
export function parseDecimal(bytes: Uint8Array, from = 0, to = bytes.length): number {
  if (to <= from || to - from > 15) return -1;
  let n = 0;
  for (let i = from; i < to; i++) {
    const c = bytes[i] ?? 0;
    if (c < 0x30 || c > 0x39) return -1;
    n = n * 10 + (c - 0x30);
  }
  return n;
}

/** Value of a lower or upper case hex digit, or `-1`. */
export function hexValue(c: number): number {
  if (c >= 0x30 && c <= 0x39) return c - 0x30;
  const lower = c | 0x20;
  if (lower >= 0x61 && lower <= 0x66) return lower - 0x57;
  return -1;
}

/**
 * Decodes `2 * out.length` hex digits of `src` starting at `from` into `out[at...]`.
 *
 * @returns false when a character is not a hex digit (nothing meaningful is written then).
 */
export function decodeHexInto(
  src: Uint8Array,
  from: number,
  byteCount: number,
  out: Uint8Array,
  at: number,
): boolean {
  for (let k = 0; k < byteCount; k++) {
    const hi = hexValue(src[from + 2 * k] ?? 0);
    const lo = hexValue(src[from + 2 * k + 1] ?? 0);
    if (hi < 0 || lo < 0) return false;
    out[at + k] = (hi << 4) | lo;
  }
  return true;
}
