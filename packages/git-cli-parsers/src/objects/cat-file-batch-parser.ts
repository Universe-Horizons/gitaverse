import type { Oid } from '@git-averse/domain';
import { invariant } from '@git-averse/kernel';

import { DelimiterSplitter, LF } from '../internal/bytes.js';
import { parseError } from '../internal/errors.js';
import { StreamingParserBase } from '../internal/streaming.js';
import { decodeUtf8 } from '../internal/utf8.js';
import { oidValue } from '../internal/values.js';

/** One response of `git cat-file --batch`, `--batch-check` or `--batch-command`. */
export type CatFileRecord =
  | {
      readonly kind: 'found';
      readonly oid: Oid;
      readonly type: 'blob' | 'tree' | 'commit' | 'tag';
      /** The full object size, even when `content` was truncated. */
      readonly size: number;
      /** The object's bytes (`size` long unless `truncated`); absent in `--batch-check` / `info` mode. */
      readonly content?: Uint8Array;
      /** `content` holds only the first `maxContentBytes` bytes of the object. */
      readonly truncated?: boolean;
    }
  | { readonly kind: 'missing'; readonly name: string }
  | { readonly kind: 'ambiguous'; readonly name: string };

/** Options of {@link CatFileBatchParser}. */
export interface CatFileBatchParserOptions {
  /** Responses carry object content (`--batch`, `contents`); default true. */
  readonly contents?: boolean;
  /**
   * Keep at most this many content bytes per object (default: unlimited). A larger object is
   * consumed to the end but its record carries only the first `maxContentBytes` bytes and
   * `truncated: true`, so memory stays bounded whatever git sends (`Blob.truncated`).
   */
  readonly maxContentBytes?: number;
}

const PARSER = 'cat-file batch';
const foundHeader = /^([0-9a-f]{40}|[0-9a-f]{64}) (blob|tree|commit|tag) (\d{1,15})$/;
const otherHeader = /^(.*) (missing|ambiguous)$/s;

/**
 * Frames the stdout of a `git cat-file --batch` / `--batch-check` / `--batch-command` process
 * (default format) into one record per request, chunk-safely: a header line `<oid> <type>
 * <size>`, then (with contents) exactly `size` bytes and a LF; or `<name> missing` / `<name>
 * ambiguous`. Content is copied into an exactly sized array as it arrives (capped by
 * `maxContentBytes`); binary content with any bytes (LF, NUL) is fine.
 *
 * @returns (from `end`/`parseAll`) Err with ParseError for an unknown header, a missing LF after
 *   the content, or input that ends inside a response.
 */
export class CatFileBatchParser extends StreamingParserBase<CatFileRecord> {
  readonly #contents: boolean;
  readonly #max: number;
  #header = new DelimiterSplitter(LF);
  /** The response whose content is being read; `buf` holds the first `keep` of `size` bytes. */
  #pending:
    | {
        oid: Oid;
        type: 'blob' | 'tree' | 'commit' | 'tag';
        size: number;
        keep: number;
        buf: Uint8Array;
        got: number;
      }
    | undefined;
  #needLf = false;
  #records = 0;

  constructor(opts: CatFileBatchParserOptions = {}) {
    super();
    this.#contents = opts.contents ?? true;
    const max = opts.maxContentBytes ?? Number.POSITIVE_INFINITY;
    invariant(max >= 0, 'CatFileBatchParser: maxContentBytes must not be negative');
    this.#max = max;
  }

  protected feed(chunk: Uint8Array): void {
    let at = 0;
    while (at < chunk.length && !this.failed) {
      const p = this.#pending;
      if (p !== undefined) {
        const take = Math.min(p.size - p.got, chunk.length - at);
        const kept = Math.min(take, Math.max(0, p.keep - p.got));
        if (kept > 0) p.buf.set(chunk.subarray(at, at + kept), p.got);
        p.got += take;
        at += take;
        if (p.got === p.size) {
          this.#pending = undefined;
          this.#needLf = true;
          this.emit({
            kind: 'found',
            oid: p.oid,
            type: p.type,
            size: p.size,
            content: p.buf,
            ...(p.keep < p.size ? { truncated: true } : {}),
          });
        }
        continue;
      }
      if (this.#needLf) {
        if (chunk[at] !== LF) {
          this.fail(
            parseError(PARSER, 'object content is not followed by LF', { record: this.#records }),
          );
          return;
        }
        this.#needLf = false;
        at++;
        continue;
      }
      // Header mode: hand the splitter bytes up to and including the first LF only, because
      // content bytes after it must not be split.
      const lf = chunk.indexOf(LF, at);
      const end = lf < 0 ? chunk.length : lf + 1;
      this.#header.push(chunk.subarray(at, end), (line) => {
        this.#onHeader(line);
        return true;
      });
      at = end;
    }
  }

  protected finish(): void {
    if (this.#pending !== undefined || this.#needLf || this.#header.pendingLength > 0) {
      this.fail(parseError(PARSER, 'output ends inside a response', { record: this.#records }));
    }
  }

  #onHeader(line: Uint8Array): void {
    const text = decodeUtf8(line);
    const record = this.#records++;
    const m = foundHeader.exec(text);
    if (m !== null) {
      const [, oidText = '', type = 'blob', size = '0'] = m;
      const oid = oidValue(PARSER, oidText, record);
      invariant(oid.ok, 'the header pattern only admits valid object ids');
      // The pattern admits only these four types.
      const t = type as 'blob' | 'tree' | 'commit' | 'tag';
      const n = Number(size);
      if (!this.#contents) {
        this.emit({ kind: 'found', oid: oid.value, type: t, size: n });
        return;
      }
      if (n === 0) {
        this.#needLf = true;
        this.emit({ kind: 'found', oid: oid.value, type: t, size: 0, content: new Uint8Array(0) });
        return;
      }
      const keep = Math.min(n, this.#max);
      this.#pending = { oid: oid.value, type: t, size: n, keep, buf: new Uint8Array(keep), got: 0 };
      return;
    }
    const o = otherHeader.exec(text);
    const name = o?.[1];
    if (o !== null && name !== undefined && name !== '') {
      this.emit(o[2] === 'missing' ? { kind: 'missing', name } : { kind: 'ambiguous', name });
      return;
    }
    this.fail(parseError(PARSER, 'unexpected response header', { record, near: text }));
  }
}
