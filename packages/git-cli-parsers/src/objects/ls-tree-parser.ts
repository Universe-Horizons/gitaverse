import type { TreeEntry } from '@git-averse/domain';
import { err, ok, type Result } from '@git-averse/kernel';

import { DelimiterSplitter, NUL, TAB } from '../internal/bytes.js';
import { parseError } from '../internal/errors.js';
import { StreamingParserBase } from '../internal/streaming.js';
import { decodeUtf8 } from '../internal/utf8.js';
import { oidValue, relPathValue } from '../internal/values.js';

const PARSER = 'ls-tree';
const meta = /^([0-7]{6}) (blob|tree|commit) ([0-9a-f]{40}|[0-9a-f]{64})(?: +(-|\d+))?$/;

function toEntry(token: Uint8Array, record: number): Result<TreeEntry> {
  const tab = token.indexOf(TAB);
  if (tab < 0) return err(parseError(PARSER, 'entry without a TAB', { record, near: token }));
  const head = decodeUtf8(token.subarray(0, tab));
  const m = meta.exec(head);
  if (m === null) return err(parseError(PARSER, 'malformed entry', { record, near: head }));
  const [, mode = '', type = '', oidText = '', size] = m;
  const oid = oidValue(PARSER, oidText, record);
  if (!oid.ok) return oid;
  const path = relPathValue(PARSER, decodeUtf8(token.subarray(tab + 1)), record);
  if (!path.ok) return path;
  return ok({
    path: path.value,
    mode,
    // The pattern admits only these three object types.
    type: type as TreeEntry['type'],
    oid: oid.value,
    ...(size === undefined || size === '-' ? {} : { size: Number(size) }),
  });
}

/**
 * Parses `git ls-tree -z [--long] <tree-ish> [-- <path>]` (`mode SP type SP oid [SP size] TAB
 * path NUL`; `--long` pads the size and prints `-` for trees and submodules). Paths are
 * relative to the repository root unless the engine passes `--full-name`/`--full-tree`
 * otherwise; they are raw bytes (never quoted with `-z`).
 *
 * @returns (from `end`/`parseAll`) Err with ParseError for a malformed entry or unterminated
 *   output.
 */
export class LsTreeParser extends StreamingParserBase<TreeEntry> {
  readonly #splitter = new DelimiterSplitter(NUL);
  #records = 0;

  protected feed(chunk: Uint8Array): void {
    this.#splitter.push(chunk, (token) => {
      const r = toEntry(token, this.#records++);
      if (!r.ok) return this.fail(r.error);
      this.emit(r.value);
      return true;
    });
  }

  protected finish(): void {
    if (this.#splitter.pendingLength > 0) {
      this.fail(
        parseError(PARSER, 'output does not end with NUL', {
          record: this.#records,
          near: this.#splitter.rest(),
        }),
      );
    }
  }
}
