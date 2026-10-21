/** Chunk-safe reading of lines and exact byte counts from an async byte iterator. */
import { concatBytes } from '../exec/text-queue.js';

const LF = 0x0a;

/**
 * Buffers chunks from `source` and serves `readLine()` / `readExact(n)`. A single consumer at
 * a time; `undefined` means the source ended before the request could be satisfied.
 */
export class ByteReader {
  readonly #source: AsyncIterator<Uint8Array>;
  #chunks: Uint8Array[] = [];
  #buffered = 0;
  #ended = false;

  constructor(source: AsyncIterable<Uint8Array>) {
    this.#source = source[Symbol.asyncIterator]();
  }

  /** Bytes currently buffered. */
  get buffered(): number {
    return this.#buffered;
  }

  async #fill(): Promise<boolean> {
    if (this.#ended) return false;
    const next = await this.#source.next();
    if (next.done === true) {
      this.#ended = true;
      return false;
    }
    if (next.value.length > 0) {
      this.#chunks.push(next.value);
      this.#buffered += next.value.length;
    }
    return true;
  }

  #take(n: number): Uint8Array {
    const out = concatBytes(this.#chunks, n);
    let left = n;
    while (left > 0) {
      const c = this.#chunks[0];
      if (c === undefined) break;
      if (c.length <= left) {
        this.#chunks.shift();
        left -= c.length;
      } else {
        this.#chunks[0] = c.subarray(left);
        left = 0;
      }
    }
    this.#buffered -= n;
    return out;
  }

  #indexOfLf(): number {
    let offset = 0;
    for (const c of this.#chunks) {
      const i = c.indexOf(LF);
      if (i >= 0) return offset + i;
      offset += c.length;
    }
    return -1;
  }

  /** The next line without its LF, or `undefined` at end of input (a partial line is dropped). */
  async readLine(maxBytes = 64 * 1024): Promise<Uint8Array | undefined> {
    for (;;) {
      const at = this.#indexOfLf();
      if (at >= 0) {
        const line = this.#take(at + 1);
        return line.subarray(0, at);
      }
      if (this.#buffered > maxBytes) return undefined;
      if (!(await this.#fill())) return undefined;
    }
  }

  /** Exactly `n` bytes, or `undefined` when the input ends first. */
  async readExact(n: number): Promise<Uint8Array | undefined> {
    while (this.#buffered < n) {
      if (!(await this.#fill())) return undefined;
    }
    return this.#take(n);
  }

  /** Stops reading the source. */
  async close(): Promise<void> {
    this.#chunks = [];
    this.#buffered = 0;
    this.#ended = true;
    await this.#source.return?.();
  }
}
