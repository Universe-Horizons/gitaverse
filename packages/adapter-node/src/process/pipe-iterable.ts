/**
 * A single-consumer, back-pressured async iterable over a child's stdout or stderr pipe.
 */
import type { Readable } from 'node:stream';

import { deferred, invariant, type Deferred } from '@git-averse/kernel';

/**
 * Buffers at most about `highWaterMark` bytes: once the queue reaches it the pipe is paused (the
 * child then blocks on its next write) until the consumer drains below the mark.
 *
 * The pipe is read from construction, so nothing is lost before iteration starts. A pipe error
 * ends the iteration (the exit status reports the failure). When the consumer stops early
 * (`break`), the rest of the output is discarded so the child does not block forever.
 */
export class PipeIterable implements AsyncIterable<Uint8Array> {
  readonly #stream: Readable;
  readonly #highWaterMark: number;
  readonly #queue: Uint8Array[] = [];
  #queuedBytes = 0;
  #peakBytes = 0;
  #ended = false;
  #discarding = false;
  #iterated = false;
  #waiter: Deferred<undefined> | undefined;

  constructor(stream: Readable, highWaterMark: number) {
    this.#stream = stream;
    this.#highWaterMark = Math.max(1, highWaterMark);
    stream.on('data', (chunk: Uint8Array | string) => {
      if (this.#discarding) return;
      const bytes =
        typeof chunk === 'string'
          ? new TextEncoder().encode(chunk)
          : new Uint8Array(chunk.buffer, chunk.byteOffset, chunk.byteLength);
      this.#queue.push(bytes);
      this.#queuedBytes += bytes.byteLength;
      if (this.#queuedBytes > this.#peakBytes) this.#peakBytes = this.#queuedBytes;
      if (this.#queuedBytes >= this.#highWaterMark) stream.pause();
      this.#wake();
    });
    const finish = (): void => {
      this.#ended = true;
      this.#wake();
    };
    stream.once('end', finish);
    stream.once('close', finish);
    // Pipe errors (EPIPE, ECONNRESET) end the stream; the process exit carries the outcome.
    stream.on('error', finish);
  }

  /** Bytes currently buffered and not yet consumed. */
  get bufferedBytes(): number {
    return this.#queuedBytes;
  }

  /** Largest number of bytes buffered at once (diagnostics and back-pressure tests). */
  get peakBufferedBytes(): number {
    return this.#peakBytes;
  }

  [Symbol.asyncIterator](): AsyncIterator<Uint8Array> {
    invariant(!this.#iterated, 'process output streams have a single consumer');
    this.#iterated = true;
    return {
      next: () => this.#next(),
      return: () => {
        this.#discard();
        return Promise.resolve({ done: true, value: undefined });
      },
    };
  }

  async #next(): Promise<IteratorResult<Uint8Array>> {
    for (;;) {
      const chunk = this.#queue.shift();
      if (chunk !== undefined) {
        this.#queuedBytes -= chunk.byteLength;
        if (this.#queuedBytes < this.#highWaterMark && !this.#ended) this.#stream.resume();
        return { done: false, value: chunk };
      }
      if (this.#ended) return { done: true, value: undefined };
      this.#waiter = deferred<undefined>();
      if (this.#stream.isPaused()) this.#stream.resume();
      await this.#waiter.promise;
    }
  }

  #wake(): void {
    const w = this.#waiter;
    this.#waiter = undefined;
    w?.resolve(undefined);
  }

  #discard(): void {
    this.#discarding = true;
    this.#queue.length = 0;
    this.#queuedBytes = 0;
    if (!this.#ended) this.#stream.resume();
  }
}
