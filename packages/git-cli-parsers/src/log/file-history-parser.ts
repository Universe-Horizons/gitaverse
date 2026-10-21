import type { CommitSummary, FileHistoryEntry, RepoRelativePath } from '@git-averse/domain';
import { err, ok, type AppError, type Result } from '@git-averse/kernel';

import { DelimiterSplitter, LF, NUL, RS } from '../internal/bytes.js';
import { parseError } from '../internal/errors.js';
import { makeSignature } from '../internal/signature.js';
import { StreamingParserBase } from '../internal/streaming.js';
import { decodeUtf8 } from '../internal/utf8.js';
import { oidListValue, oidValue, relPathValue } from '../internal/values.js';

const PARSER = 'log file history';
const FIELDS = 7;

type HistoryStatus = FileHistoryEntry['status'];
const statusPattern = /^([AMDTRC])(\d{0,3})$/;

function toSummary(f: readonly string[], record: number): Result<CommitSummary> {
  const [h = '', p = '', aN = '', aE = '', at = '', aI = '', s = ''] = f;
  const oid = oidValue(PARSER, h, record);
  if (!oid.ok) return oid;
  const parents = oidListValue(PARSER, p, record);
  if (!parents.ok) return parents;
  const author = makeSignature(aN, aE, at, aI);
  if (author === undefined)
    return err(parseError(PARSER, 'invalid author date', { record, near: `${at} ${aI}` }));
  return ok({ oid: oid.value, parents: parents.value, author, subject: s });
}

/** Strips the LF git writes between the format record and the `--name-status` entries. */
function stripLeadingLf(token: Uint8Array): Uint8Array {
  let i = 0;
  while (i < token.length && token[i] === LF) i++;
  return i === 0 ? token : token.subarray(i);
}

/**
 * Parses `git log -z --name-status --format=<FormatSpec.fileHistory(caps).format> [--follow]
 * -- <path>` into one entry per changed file of each commit (normally one, with the file's name
 * at that commit; renames and copies carry `previousPath`). Commits without a name-status entry
 * (merges without `-m`) produce no entry.
 *
 * @returns (from `end`/`parseAll`) Err with ParseError on a framing mismatch, an unknown status
 *   letter (`U`, `X`), a missing path, or invalid OIDs, dates or paths.
 */
export class FileHistoryParser extends StreamingParserBase<FileHistoryEntry> {
  readonly #splitter = new DelimiterSplitter(NUL);
  #fields: string[] = [];
  /** The commit whose name-status entries are being read. */
  #commit: CommitSummary | undefined;
  #status: { readonly status: HistoryStatus; readonly paths: number } | undefined;
  #paths: RepoRelativePath[] = [];
  #records = 0;

  protected feed(chunk: Uint8Array): void {
    this.#splitter.push(chunk, (token) => {
      const e = this.#onToken(token);
      return e === undefined || this.fail(e);
    });
  }

  protected finish(): void {
    const pending = this.#splitter.rest();
    if (
      stripLeadingLf(pending).length > 0 ||
      this.#fields.length > 0 ||
      this.#status !== undefined
    ) {
      this.fail(
        parseError(PARSER, 'output ends inside a record', { record: this.#records, near: pending }),
      );
    }
  }

  #onToken(raw: Uint8Array): AppError | undefined {
    if (this.#fields.length > 0) return this.#onField(raw);
    if (this.#status !== undefined) return this.#onPath(raw);
    const token = stripLeadingLf(raw);
    if (token[0] === RS) {
      this.#commit = undefined;
      return this.#onField(token.subarray(1));
    }
    if (this.#commit === undefined) {
      return parseError(PARSER, 'record does not start with the RS sentinel', {
        record: this.#records,
        near: raw,
      });
    }
    if (token.length === 0) return undefined;
    const text = decodeUtf8(token);
    const m = statusPattern.exec(text);
    const letter = m?.[1];
    if (letter === undefined) {
      return parseError(PARSER, 'unexpected name-status letter', {
        record: this.#records,
        near: text,
      });
    }
    // The pattern admits only the six letters of FileHistoryEntry['status'].
    const status = letter as HistoryStatus;
    this.#status = { status, paths: status === 'R' || status === 'C' ? 2 : 1 };
    return undefined;
  }

  #onField(token: Uint8Array): AppError | undefined {
    this.#fields.push(decodeUtf8(token));
    if (this.#fields.length < FIELDS) return undefined;
    const summary = toSummary(this.#fields, this.#records);
    this.#fields = [];
    this.#records++;
    if (!summary.ok) return summary.error;
    this.#commit = summary.value;
    return undefined;
  }

  #onPath(token: Uint8Array): AppError | undefined {
    const status = this.#status;
    const commit = this.#commit;
    if (status === undefined || commit === undefined) return undefined;
    const path = relPathValue(PARSER, decodeUtf8(token), this.#records - 1);
    if (!path.ok) return path.error;
    this.#paths.push(path.value);
    if (this.#paths.length < status.paths) return undefined;
    const [first, second] = this.#paths;
    this.#paths = [];
    this.#status = undefined;
    if (first === undefined) return undefined;
    this.emit(
      second === undefined
        ? { commit, path: first, status: status.status }
        : { commit, path: second, previousPath: first, status: status.status },
    );
    return undefined;
  }
}
