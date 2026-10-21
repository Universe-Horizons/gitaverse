import { parseTrailers, type Commit, type SignatureStatus } from '@git-averse/domain';
import { err, ok, type AppError, type Result } from '@git-averse/kernel';

import { parseError } from '../internal/errors.js';
import { FixedRecordReader } from '../internal/log-records.js';
import { makeSignature } from '../internal/signature.js';
import { StreamingParserBase } from '../internal/streaming.js';
import { decodeUtf8 } from '../internal/utf8.js';
import { oidListValue, oidValue } from '../internal/values.js';

/** Options of {@link CommitRecordParser}; must match the `FormatSpec.commitFull` call. */
export interface CommitRecordParserOptions {
  readonly signatures: boolean;
}

const PARSER = 'log commit';
const BASE_FIELDS = 13;
const SIGNATURE_FIELDS = 3;

/** `%G?` letters (git-log(1) "PRETTY FORMATS"). */
const signatureStates: Readonly<Record<string, SignatureStatus['state']>> = {
  G: 'good',
  B: 'bad',
  U: 'untrusted',
  X: 'expired',
  Y: 'expiredKey',
  R: 'revoked',
  E: 'missingKey',
  N: 'none',
};

/** Drops the newline(s) git appends to `%b`. */
function trimBody(body: string): string {
  let end = body.length;
  while (end > 0 && (body.charCodeAt(end - 1) === 0x0a || body.charCodeAt(end - 1) === 0x0d)) end--;
  return body.slice(0, end);
}

function toCommit(f: readonly string[], signatures: boolean, record: number): Result<Commit> {
  const [
    h = '',
    t = '',
    p = '',
    aN = '',
    aE = '',
    at = '',
    aI = '',
    cN = '',
    cE = '',
    ct = '',
    cI = '',
    s = '',
    b = '',
  ] = f;
  const oid = oidValue(PARSER, h, record);
  if (!oid.ok) return oid;
  const tree = oidValue(PARSER, t, record);
  if (!tree.ok) return tree;
  const parents = oidListValue(PARSER, p, record);
  if (!parents.ok) return parents;
  const author = makeSignature(aN, aE, at, aI);
  const committer = makeSignature(cN, cE, ct, cI);
  if (author === undefined || committer === undefined) {
    return err(
      parseError(PARSER, 'invalid author or committer date', {
        record,
        near: `${at} ${aI} ${ct} ${cI}`,
      }),
    );
  }
  const body = trimBody(b);
  const base = {
    oid: oid.value,
    tree: tree.value,
    parents: parents.value,
    author,
    committer,
    subject: s,
    body,
    trailers: parseTrailers(body).trailers,
  };
  if (!signatures) return ok(base);
  const [, , , , , , , , , , , , , g = '', signer = '', key = ''] = f;
  const state = signatureStates[g];
  if (state === undefined) {
    return err(parseError(PARSER, 'unknown signature status', { record, near: g }));
  }
  const signature: SignatureStatus = {
    state,
    ...(signer === '' ? {} : { signer }),
    ...(key === '' ? {} : { key }),
  };
  return ok({ ...base, signature });
}

/**
 * Parses full commit records: `git log -z --format=<FormatSpec.commitFull(caps, o).format>` or
 * `git show -s -z --format=...` (the details tier). Subjects follow `%s` (the first paragraph
 * joined into one line); `body` is `%b` without its trailing newlines; `trailers` come from the
 * final paragraph of the body. Signature fields (`%G?`, `%GS`, `%GK`) are read only when
 * `signatures` is true, which must match the format.
 *
 * @returns (from `end`/`parseAll`) Err with ParseError on a sentinel or field count mismatch,
 *   an invalid OID, an invalid date or an unknown `%G?` letter.
 */
export class CommitRecordParser extends StreamingParserBase<Commit> {
  readonly #signatures: boolean;
  readonly #reader: FixedRecordReader;

  constructor(opts: CommitRecordParserOptions) {
    super();
    this.#signatures = opts.signatures;
    this.#reader = new FixedRecordReader(
      PARSER,
      BASE_FIELDS + (opts.signatures ? SIGNATURE_FIELDS : 0),
    );
  }

  protected feed(chunk: Uint8Array): void {
    const e = this.#reader.push(chunk, (fields, index): AppError | undefined => {
      const r = toCommit(fields.map(decodeUtf8), this.#signatures, index);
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
