import type { ColumnarBatch } from '@git-averse/domain';
import { invariant } from '@git-averse/kernel';

import { DelimiterSplitter, NUL, RS, SP, decodeHexInto, parseDecimal } from '../internal/bytes.js';
import { parseError } from '../internal/errors.js';
import { StreamingParserBase } from '../internal/streaming.js';
import { decodeUtf8 } from '../internal/utf8.js';

/** Options of {@link GraphRecordParser}. */
export interface GraphRecordParserOptions {
  /** Raw OID length of the repository: 20 (sha1) or 32 (sha256). */
  readonly oidLen: 20 | 32;
  /** Commits per emitted batch (default 2048). */
  readonly batchSize?: number;
  /**
   * Keep only the first parent of each commit (a `--first-parent` walk); `isMerge` still
   * reports the full parent count.
   */
  readonly firstParent?: boolean;
}

const DEFAULT_BATCH = 2048;
const PARSER = 'log graph';

/** Growable column storage for one batch. */
class BatchBuilder {
  readonly #oidLen: 20 | 32;
  readonly #cap: number;
  oids: Uint8Array;
  parentOffsets: Uint32Array;
  parentOids: Uint8Array;
  parentCount = 0;
  authorTimes: Float64Array;
  authorNames: string[] = [];
  authorEmails: string[] = [];
  subjects: string[] = [];
  isMerge: Uint8Array;
  count = 0;

  constructor(oidLen: 20 | 32, cap: number) {
    this.#oidLen = oidLen;
    this.#cap = cap;
    this.oids = new Uint8Array(cap * oidLen);
    this.parentOffsets = new Uint32Array(cap + 1);
    this.parentOids = new Uint8Array(cap * oidLen * 2);
    this.authorTimes = new Float64Array(cap);
    this.isMerge = new Uint8Array(cap);
  }

  get full(): boolean {
    return this.count === this.#cap;
  }

  /** Makes room for `n` more parents. */
  reserveParents(n: number): void {
    const need = (this.parentCount + n) * this.#oidLen;
    if (need <= this.parentOids.length) return;
    const grown = new Uint8Array(Math.max(need, this.parentOids.length * 2));
    grown.set(this.parentOids);
    this.parentOids = grown;
  }

  build(): ColumnarBatch {
    const n = this.count;
    const len = this.#oidLen;
    const exact = n === this.#cap;
    return {
      count: n,
      oidLen: len,
      oids: exact ? this.oids : this.oids.slice(0, n * len),
      parentOffsets: exact ? this.parentOffsets : this.parentOffsets.slice(0, n + 1),
      parentOids: this.parentOids.slice(0, this.parentCount * len),
      authorTimes: exact ? this.authorTimes : this.authorTimes.slice(0, n),
      authorNames: this.authorNames,
      authorEmails: this.authorEmails,
      subjects: this.subjects,
      isMerge: exact ? this.isMerge : this.isMerge.slice(0, n),
    };
  }
}

/**
 * Parses `git log -z --format=<FormatSpec.graph().format>` into columnar batches for the commit
 * graph store (graph tier: oid, parents, author time/name/email, subject).
 *
 * Byte-level: OIDs are decoded from hex straight into the batch, numbers are parsed from bytes
 * and only names, e-mails and subjects become strings (invalid UTF-8 becomes U+FFFD). A batch is
 * emitted every `batchSize` commits; `end()` emits the last, shorter batch. Memory stays bounded
 * by one batch plus one partial field, whatever the input size.
 *
 * Failures (`end()` / `parseAll` return Err with ParseError): a record that does not start with
 * the RS sentinel or has the wrong field count, an OID of the wrong length or with non-hex
 * characters, a non-numeric time, or input that ends inside a record.
 */
export class GraphRecordParser extends StreamingParserBase<ColumnarBatch> {
  readonly #oidLen: 20 | 32;
  readonly #hexLen: number;
  readonly #batchSize: number;
  readonly #firstParent: boolean;
  readonly #splitter = new DelimiterSplitter(NUL);
  #batch: BatchBuilder;
  #field = 0;
  #records = 0;

  constructor(opts: GraphRecordParserOptions) {
    super();
    // Untyped callers could pass another length; the type alone does not guarantee it.
    invariant([20, 32].includes(opts.oidLen), 'GraphRecordParser: oidLen must be 20 or 32');
    const size = opts.batchSize ?? DEFAULT_BATCH;
    invariant(
      Number.isInteger(size) && size > 0,
      'GraphRecordParser: batchSize must be a positive integer',
    );
    this.#oidLen = opts.oidLen;
    this.#hexLen = opts.oidLen * 2;
    this.#batchSize = size;
    this.#firstParent = opts.firstParent === true;
    this.#batch = new BatchBuilder(this.#oidLen, size);
  }

  protected feed(chunk: Uint8Array): void {
    this.#splitter.push(chunk, (token) => this.#onField(token));
  }

  protected finish(): void {
    if (this.#field !== 0 || this.#splitter.pendingLength > 0) {
      this.fail(parseError(PARSER, 'output ends inside a record', { record: this.#records }));
      return;
    }
    if (this.#batch.count > 0) this.emit(this.#batch.build());
  }

  #onField(token: Uint8Array): boolean {
    const b = this.#batch;
    const k = b.count;
    switch (this.#field) {
      case 0: {
        if (token[0] !== RS) return this.#bad('record does not start with the RS sentinel', token);
        if (token.length - 1 !== this.#hexLen)
          return this.#bad('commit id has the wrong length', token);
        if (!decodeHexInto(token, 1, this.#oidLen, b.oids, k * this.#oidLen)) {
          return this.#bad('commit id is not hexadecimal', token);
        }
        break;
      }
      case 1: {
        if (!this.#parents(token, b, k)) return false;
        break;
      }
      case 2: {
        const t = parseDecimal(token);
        if (t < 0) return this.#bad('author time is not a number', token);
        b.authorTimes[k] = t;
        break;
      }
      case 3:
        b.authorNames.push(decodeUtf8(token));
        break;
      case 4:
        b.authorEmails.push(decodeUtf8(token));
        break;
      default: {
        b.subjects.push(decodeUtf8(token));
        b.count = k + 1;
        b.parentOffsets[k + 1] = b.parentCount;
        this.#records++;
        this.#field = 0;
        if (b.full) {
          this.emit(b.build());
          this.#batch = new BatchBuilder(this.#oidLen, this.#batchSize);
        }
        return true;
      }
    }
    this.#field++;
    return true;
  }

  #parents(token: Uint8Array, b: BatchBuilder, k: number): boolean {
    const n = token.length;
    if (n === 0) {
      b.isMerge[k] = 0;
      return true;
    }
    const step = this.#hexLen + 1;
    // Exactly `count` ids of hexLen characters separated by single spaces.
    if ((n + 1) % step !== 0) return this.#bad('parent list is malformed', token);
    const count = (n + 1) / step;
    for (let j = 1; j < count; j++) {
      if (token[j * step - 1] !== SP) return this.#bad('parent list is malformed', token);
    }
    const keep = this.#firstParent ? 1 : count;
    b.reserveParents(keep);
    for (let j = 0; j < keep; j++) {
      if (
        !decodeHexInto(token, j * step, this.#oidLen, b.parentOids, b.parentCount * this.#oidLen)
      ) {
        return this.#bad('parent id is not hexadecimal', token);
      }
      b.parentCount++;
    }
    b.isMerge[k] = count >= 2 ? 1 : 0;
    return true;
  }

  #bad(reason: string, near: Uint8Array): false {
    return this.fail(parseError(PARSER, reason, { record: this.#records, near }));
  }
}
