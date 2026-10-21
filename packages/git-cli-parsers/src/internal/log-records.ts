import type { AppError } from '@git-averse/kernel';

import { DelimiterSplitter, NUL, RS } from './bytes.js';
import { parseError } from './errors.js';

/**
 * Reads sentinel-framed `-z` log records of a fixed field count (FormatSpec log formats): each
 * record is `RS field1 NUL field2 NUL ... fieldN NUL`. The first field of every record must start
 * with RS, so a wrong field count is detected at the next record (or at end of input) and is
 * never silently realigned.
 */
export class FixedRecordReader {
  readonly #parser: string;
  readonly #count: number;
  readonly #splitter = new DelimiterSplitter(NUL);
  #fields: Uint8Array[] = [];
  #records = 0;

  constructor(parser: string, fieldCount: number) {
    this.#parser = parser;
    this.#count = fieldCount;
  }

  /** Records completed so far. */
  get records(): number {
    return this.#records;
  }

  /**
   * Feeds a chunk; `onRecord` receives the fields of each complete record (the sentinel removed,
   * bytes copied) and returns an error to stop. Returns the first error.
   */
  push(
    chunk: Uint8Array,
    onRecord: (fields: readonly Uint8Array[], index: number) => AppError | undefined,
  ): AppError | undefined {
    let failure: AppError | undefined;
    this.#splitter.push(chunk, (token) => {
      if (this.#fields.length === 0) {
        if (token[0] !== RS) {
          failure = parseError(this.#parser, 'record does not start with the RS sentinel', {
            record: this.#records,
            near: token,
          });
          return false;
        }
        this.#fields.push(token.slice(1));
      } else {
        this.#fields.push(token.slice());
      }
      if (this.#fields.length < this.#count) return true;
      const fields = this.#fields;
      this.#fields = [];
      failure = onRecord(fields, this.#records);
      this.#records++;
      return failure === undefined;
    });
    return failure;
  }

  /** Checks that the input ended on a record boundary. */
  end(): AppError | undefined {
    if (this.#fields.length > 0 || this.#splitter.pendingLength > 0) {
      return parseError(this.#parser, 'output ends inside a record (field count mismatch)', {
        record: this.#records,
        near: this.#splitter.rest(),
      });
    }
    return undefined;
  }
}
