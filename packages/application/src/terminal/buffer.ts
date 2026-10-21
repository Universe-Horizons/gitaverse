/** Bounded replay buffer for terminal output. */

/**
 * Keeps the most recent output up to `cap` UTF-16 code units. Older output is dropped from the
 * front, never splitting a surrogate pair.
 */
export class OutputBuffer {
  readonly #cap: number;
  #chunks: string[] = [];
  /** Index of the first live chunk; dropped chunks are compacted lazily (no O(n) shift each). */
  #head = 0;
  #size = 0;
  #total = 0;
  #truncated = false;

  constructor(cap: number) {
    this.#cap = Math.max(0, Math.floor(cap));
  }

  /** Characters held. */
  get size(): number {
    return this.#size;
  }

  /** Characters appended over the buffer's lifetime. */
  get total(): number {
    return this.#total;
  }

  get truncated(): boolean {
    return this.#truncated;
  }

  append(chunk: string): void {
    if (chunk.length === 0) return;
    this.#total += chunk.length;
    this.#chunks.push(chunk);
    this.#size += chunk.length;
    this.#trim();
  }

  snapshot(): string {
    this.#compact(true);
    return this.#chunks[0] ?? '';
  }

  /** Drops consumed slots; with `join`, also merges the live chunks into one. */
  #compact(join: boolean): void {
    if (join) {
      const live = this.#chunks.length - this.#head;
      this.#chunks = live === 0 ? [] : [this.#chunks.slice(this.#head).join('')];
      this.#head = 0;
    } else if (this.#head > 1024 && this.#head * 2 > this.#chunks.length) {
      this.#chunks = this.#chunks.slice(this.#head);
      this.#head = 0;
    }
  }

  #trim(): void {
    let excess = this.#size - this.#cap;
    if (excess <= 0) return;
    this.#truncated = true;
    while (excess > 0 && this.#head < this.#chunks.length) {
      const first = this.#chunks[this.#head] ?? '';
      if (first.length <= excess) {
        this.#chunks[this.#head] = '';
        this.#head++;
        this.#size -= first.length;
        excess -= first.length;
        continue;
      }
      let cut = excess;
      const c = first.charCodeAt(cut);
      // Do not start the buffer in the middle of a surrogate pair.
      if (c >= 0xdc00 && c <= 0xdfff) cut++;
      this.#chunks[this.#head] = first.slice(cut);
      this.#size -= cut;
      excess = 0;
    }
    this.#compact(false);
  }
}
