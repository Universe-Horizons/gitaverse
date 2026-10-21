/**
 * A single-consumer async byte stream fed by a test: the stdout/stderr of fake processes.
 * Chunks are buffered without limit (tests decide how much they push).
 */
import { deferred, type Deferred } from '@git-averse/kernel';

/** Push side and iterable side of one pipe. */
export class ByteChannel implements AsyncIterable<Uint8Array> {
  readonly #queue: Uint8Array[] = [];
  #waiter: Deferred<IteratorResult<Uint8Array, undefined>> | undefined;
  #ended = false;
  #iterated = false;
  /** The consumer stopped reading (`break`); later pushes are dropped. */
  #abandoned = false;

  /** Delivers `chunk` (copied) to the consumer. Ignored after {@link end}. */
  push(chunk: Uint8Array): void {
    if (this.#ended || this.#abandoned) return;
    const copy = chunk.slice();
    const w = this.#waiter;
    if (w !== undefined) {
      this.#waiter = undefined;
      w.resolve({ done: false, value: copy });
      return;
    }
    this.#queue.push(copy);
  }

  /** Closes the pipe: the consumer sees the buffered chunks, then the end. Idempotent. */
  end(): void {
    if (this.#ended) return;
    this.#ended = true;
    const w = this.#waiter;
    if (w !== undefined && this.#queue.length === 0) {
      this.#waiter = undefined;
      w.resolve({ done: true, value: undefined });
    }
  }

  [Symbol.asyncIterator](): AsyncIterator<Uint8Array, undefined> {
    if (this.#iterated) throw new Error('ByteChannel: a process stream can be iterated only once');
    this.#iterated = true;
    return {
      next: () => {
        const chunk = this.#queue.shift();
        if (chunk !== undefined) return Promise.resolve({ done: false, value: chunk });
        if (this.#ended || this.#abandoned) {
          return Promise.resolve({ done: true, value: undefined });
        }
        const w = deferred<IteratorResult<Uint8Array, undefined>>();
        this.#waiter = w;
        return w.promise;
      },
      return: () => {
        this.#abandoned = true;
        this.#queue.length = 0;
        const w = this.#waiter;
        this.#waiter = undefined;
        w?.resolve({ done: true, value: undefined });
        return Promise.resolve({ done: true, value: undefined });
      },
    };
  }
}
