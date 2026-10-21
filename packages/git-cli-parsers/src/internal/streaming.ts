import { err, invariant, ok, type AppError, type Result } from '@git-averse/kernel';

/**
 * A chunk-safe, incremental parser (Streaming iterator pattern).
 *
 * Feed stdout chunks with `push`, which returns the records completed by that chunk; `end`
 * flushes the rest and reports the outcome. The output does not depend on how the input is
 * chunked (property-tested with 1-byte chunks and splits inside multi-byte UTF-8 sequences).
 * After a parse error `push` returns no more records and `end` returns `Err(ParseError)`;
 * records returned before the error remain valid (the stream completes with `partial`).
 * Cancellation is the caller's: stop pushing and drop the parser.
 */
export interface StreamingParser<T> {
  push(chunk: Uint8Array): readonly T[];
  end(): Result<readonly T[]>;
}

/** Shared state machine of every streaming parser: latched error, single use, parseAll. */
export abstract class StreamingParserBase<T> implements StreamingParser<T> {
  #error: AppError | undefined;
  #started = false;
  #ended = false;
  #out: T[] = [];

  /** The first parse error, once one occurred (callers may stop feeding early). */
  get error(): AppError | undefined {
    return this.#error;
  }

  push(chunk: Uint8Array): readonly T[] {
    invariant(!this.#ended, 'StreamingParser.push after end()');
    this.#started = true;
    if (this.#error !== undefined || chunk.length === 0) return [];
    this.feed(chunk);
    return this.#drain();
  }

  end(): Result<readonly T[]> {
    invariant(!this.#ended, 'StreamingParser.end called twice');
    this.#started = true;
    this.#ended = true;
    if (this.#error === undefined) this.finish();
    if (this.#error !== undefined) return err(this.#error);
    return ok(this.#drain());
  }

  /**
   * Parses a complete output in one call. Must be called on a fresh parser.
   *
   * @returns every record, or Err with ParseError when the output does not match the grammar.
   */
  parseAll(bytes: Uint8Array): Result<T[]> {
    invariant(!this.#started, 'parseAll must be called on a fresh parser');
    const records: T[] = [...this.push(bytes)];
    const tail = this.end();
    if (!tail.ok) return tail;
    records.push(...tail.value);
    return ok(records);
  }

  /** Consumes one chunk; calls {@link emit} for complete records and {@link fail} on errors. */
  protected abstract feed(chunk: Uint8Array): void;

  /** Called once at end of input (when no error occurred). */
  protected abstract finish(): void;

  protected emit(record: T): void {
    this.#out.push(record);
  }

  /** Latches `e` (the first error wins) and returns false, for use as a splitter callback. */
  protected fail(e: AppError): false {
    this.#error ??= e;
    return false;
  }

  protected get failed(): boolean {
    return this.#error !== undefined;
  }

  #drain(): T[] {
    const out = this.#out;
    this.#out = [];
    return out;
  }
}
