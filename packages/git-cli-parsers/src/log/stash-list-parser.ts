import type { StashRef } from '@git-averse/domain';
import { err, ok, type AppError, type Result } from '@git-averse/kernel';

import { parseError } from '../internal/errors.js';
import { FixedRecordReader } from '../internal/log-records.js';
import { parseUnixSeconds } from '../internal/signature.js';
import { StreamingParserBase } from '../internal/streaming.js';
import { decodeUtf8 } from '../internal/utf8.js';
import { oidListValue, oidValue } from '../internal/values.js';

const PARSER = 'stash list';
const FIELDS = 5;
const selector = /^(?:refs\/)?stash@\{(\d{1,9})\}$/;

function toStash(f: readonly string[], record: number): Result<StashRef> {
  const [gd = '', h = '', p = '', ct = '', gs = ''] = f;
  const m = selector.exec(gd);
  if (m === null)
    return err(parseError(PARSER, 'unexpected reflog selector', { record, near: gd }));
  const oid = oidValue(PARSER, h, record);
  if (!oid.ok) return oid;
  const parents = oidListValue(PARSER, p, record);
  if (!parents.ok) return parents;
  const [baseOid, indexOid, untrackedOid] = parents.value;
  if (baseOid === undefined || indexOid === undefined || parents.value.length > 3) {
    return err(parseError(PARSER, 'a stash commit has two or three parents', { record, near: p }));
  }
  const time = parseUnixSeconds(ct);
  if (time === undefined)
    return err(parseError(PARSER, 'invalid commit time', { record, near: ct }));
  return ok({
    index: Number(m[1]),
    oid: oid.value,
    baseOid,
    indexOid,
    ...(untrackedOid === undefined ? {} : { untrackedOid }),
    message: gs,
    time,
  });
}

/**
 * Parses `git stash list -z --format=<FormatSpec.stashList().format>` into stash entries,
 * `stash@{0}` first. `baseOid`/`indexOid`/`untrackedOid` are the stash commit's parents (HEAD
 * at stash time, the index commit and, with `-u`, the untracked-files commit); `message` is the
 * reflog subject (`On main: wip`, `WIP on main: ...`); `time` is the stash commit time.
 *
 * @returns (from `end`/`parseAll`) Err with ParseError on a framing mismatch, an unexpected
 *   selector, a parent count other than 2 or 3, or an invalid OID or time.
 */
export class StashListParser extends StreamingParserBase<StashRef> {
  readonly #reader = new FixedRecordReader(PARSER, FIELDS);

  protected feed(chunk: Uint8Array): void {
    const e = this.#reader.push(chunk, (fields, index): AppError | undefined => {
      const r = toStash(fields.map(decodeUtf8), index);
      if (!r.ok) return r.error;
      this.emit(r.value);
      return undefined;
    });
    if (e !== undefined) this.fail(e);
  }

  protected finish(): void {
    const e = this.#reader.end();
    if (e !== undefined) this.fail(e);
  }
}
