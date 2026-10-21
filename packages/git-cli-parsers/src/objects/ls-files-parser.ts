import type { Oid, RepoRelativePath } from '@git-averse/domain';
import { err, ok, type Result } from '@git-averse/kernel';

import { DelimiterSplitter, NUL, TAB } from '../internal/bytes.js';
import { parseError } from '../internal/errors.js';
import { StreamingParserBase } from '../internal/streaming.js';
import { decodeUtf8, decodeUtf8Checked } from '../internal/utf8.js';
import { oidValue, relPathValue } from '../internal/values.js';

const PARSER = 'ls-files';
const stagePattern = /^([0-7]{6}) ([0-9a-f]{40}|[0-9a-f]{64}) ([0-3])$/;

/** One `git ls-files` entry; `mode`, `oid` and `stage` are present with `--stage`. */
export interface LsFilesEntry {
  readonly path: RepoRelativePath;
  /** The path was not valid UTF-8 and was decoded lossily. */
  readonly pathLossy: boolean;
  readonly mode?: string;
  readonly oid?: Oid;
  /** 0 for a merged entry, 1-3 for the base/ours/theirs stages of a conflict. */
  readonly stage?: 0 | 1 | 2 | 3;
}

function toEntry(token: Uint8Array, staged: boolean, record: number): Result<LsFilesEntry> {
  let pathBytes = token;
  let extra: Omit<LsFilesEntry, 'path' | 'pathLossy'> = {};
  if (staged) {
    const tab = token.indexOf(TAB);
    const head = tab < 0 ? '' : decodeUtf8(token.subarray(0, tab));
    const m = stagePattern.exec(head);
    if (m === null)
      return err(parseError(PARSER, 'malformed --stage entry', { record, near: token }));
    const [, mode = '', oidText = '', stage = '0'] = m;
    const oid = oidValue(PARSER, oidText, record);
    if (!oid.ok) return oid;
    // The pattern admits only the digits 0-3.
    extra = { mode, oid: oid.value, stage: Number(stage) as 0 | 1 | 2 | 3 };
    pathBytes = token.subarray(tab + 1);
  }
  const d = decodeUtf8Checked(pathBytes);
  const path = relPathValue(PARSER, d.text, record);
  if (!path.ok) return path;
  return ok({ path: path.value, pathLossy: d.lossy, ...extra });
}

/**
 * Parses `git ls-files -z` (one raw path per NUL-terminated entry) or, with `stage: true`,
 * `git ls-files -z --stage` (`mode SP oid SP stage TAB path`). Unmerged paths appear once per
 * stage.
 *
 * @returns (from `end`/`parseAll`) Err with ParseError for a malformed entry or unterminated
 *   output.
 */
export class LsFilesParser extends StreamingParserBase<LsFilesEntry> {
  readonly #staged: boolean;
  readonly #splitter = new DelimiterSplitter(NUL);
  #records = 0;

  constructor(opts: { readonly stage?: boolean } = {}) {
    super();
    this.#staged = opts.stage === true;
  }

  protected feed(chunk: Uint8Array): void {
    this.#splitter.push(chunk, (token) => {
      const r = toEntry(token, this.#staged, this.#records++);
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
