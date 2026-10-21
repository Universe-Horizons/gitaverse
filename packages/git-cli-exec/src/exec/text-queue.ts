/** Small buffering helpers for process output. */
import { deferred, type Deferred } from '@git-averse/kernel';

/**
 * A single-consumer async queue of text chunks with a bounded backlog: when the consumer lags
 * by more than `maxChars`, the oldest chunks are dropped (stderr is diagnostic; the producer
 * must never block on it). Iteration ends after `end()` once the backlog is drained.
 */
export class TextQueue implements AsyncIterable<string> {
  readonly #items: string[] = [];
  readonly #waiters: Deferred<IteratorResult<string, undefined>>[] = [];
  readonly #maxChars: number;
  #chars = 0;
  #ended = false;
  #dropped = 0;

  constructor(maxChars: number) {
    this.#maxChars = maxChars;
  }

  /** Chunks dropped because the consumer lagged. */
  get dropped(): number {
    return this.#dropped;
  }

  push(text: string): void {
    if (this.#ended || text === '') return;
    const w = this.#waiters.shift();
    if (w !== undefined) {
      w.resolve({ done: false, value: text });
      return;
    }
    this.#items.push(text);
    this.#chars += text.length;
    while (this.#chars > this.#maxChars && this.#items.length > 1) {
      const old = this.#items.shift() ?? '';
      this.#chars -= old.length;
      this.#dropped++;
    }
  }

  end(): void {
    if (this.#ended) return;
    this.#ended = true;
    for (const w of this.#waiters.splice(0)) w.resolve({ done: true, value: undefined });
  }

  [Symbol.asyncIterator](): AsyncIterator<string, undefined> {
    return {
      next: () => {
        const item = this.#items.shift();
        if (item !== undefined) {
          this.#chars -= item.length;
          return Promise.resolve({ done: false, value: item });
        }
        if (this.#ended) return Promise.resolve({ done: true, value: undefined });
        const w = deferred<IteratorResult<string, undefined>>();
        this.#waiters.push(w);
        return w.promise;
      },
      return: () => {
        // The consumer stopped: discard the backlog; later pushes are ignored.
        this.#items.length = 0;
        this.#chars = 0;
        this.end();
        return Promise.resolve({ done: true, value: undefined });
      },
    };
  }
}

/** Keeps the last `max` UTF-16 code units of appended text. */
export class TextTail {
  #text = '';
  readonly #max: number;
  #truncated = false;

  constructor(max: number) {
    this.#max = max;
  }

  append(s: string): void {
    this.#text += s;
    if (this.#text.length > this.#max * 2) this.#trim();
  }

  #trim(): void {
    if (this.#text.length <= this.#max) return;
    let start = this.#text.length - this.#max;
    const c = this.#text.charCodeAt(start);
    if (c >= 0xdc00 && c <= 0xdfff) start++;
    this.#text = this.#text.slice(start);
    this.#truncated = true;
  }

  get truncated(): boolean {
    this.#trim();
    return this.#truncated;
  }

  get text(): string {
    this.#trim();
    return this.#text;
  }
}

/** Concatenates byte chunks. */
export function concatBytes(chunks: readonly Uint8Array[], total?: number): Uint8Array {
  const size = total ?? chunks.reduce((n, c) => n + c.length, 0);
  const out = new Uint8Array(size);
  let at = 0;
  for (const c of chunks) {
    const n = Math.min(c.length, size - at);
    out.set(n === c.length ? c : c.subarray(0, n), at);
    at += n;
    if (at >= size) break;
  }
  return out;
}
