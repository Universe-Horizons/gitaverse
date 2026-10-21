import type { AheadBehind, Ref, TagAnnotation } from '@git-averse/domain';
import { err, invariant, ok, type AppError, type Result } from '@git-averse/kernel';

import { forEachRefAtoms, type ForEachRefAtom } from '../format/format-spec.js';
import { DelimiterSplitter, LF, NUL, RS } from '../internal/bytes.js';
import { parseError } from '../internal/errors.js';
import { parseRawDate } from '../internal/signature.js';
import { StreamingParserBase } from '../internal/streaming.js';
import { decodeUtf8 } from '../internal/utf8.js';
import { oidValue, refNameValue } from '../internal/values.js';

const PARSER = 'for-each-ref';
const atomSet: ReadonlySet<string> = new Set(forEachRefAtoms);
const objectTypes: ReadonlySet<string> = new Set(['commit', 'tag', 'tree', 'blob']);
const trackPattern = /^(?:ahead (\d+))?(?:, )?(?:behind (\d+))?$/;
const aheadBehindPattern = /^(\d+) (\d+)$/;

type Fields = Partial<Record<ForEachRefAtom, string>>;

/** `%(upstream:track,nobracket)`: `ahead 1, behind 2`, `ahead 1`, `behind 2`, `gone` or empty. */
function parseTrack(text: string): (AheadBehind & { readonly gone?: boolean }) | undefined {
  if (text === 'gone') return { ahead: 0, behind: 0, gone: true };
  const m = trackPattern.exec(text);
  if (m === null) return undefined;
  if (text.startsWith(', ') || text.endsWith(', ')) return undefined;
  return { ahead: Number(m[1] ?? 0), behind: Number(m[2] ?? 0) };
}

/** `%(taggeremail)` includes the angle brackets. */
function stripBrackets(email: string): string {
  return email.startsWith('<') && email.endsWith('>') ? email.slice(1, -1) : email;
}

/** Drops the newline(s) git appends to `%(contents:body)`. */
function trimNewlines(s: string): string {
  let end = s.length;
  while (end > 0 && s.charCodeAt(end - 1) === LF) end--;
  return s.slice(0, end);
}

function toAnnotation(f: Fields, record: number): Result<TagAnnotation | undefined> {
  if (f['contents:subject'] === undefined) return ok(undefined);
  const subject = f['contents:subject'];
  const body = trimNewlines(f['contents:body'] ?? '');
  const name = f.taggername ?? '';
  const date = f['taggerdate:raw'] ?? '';
  if (date === '' && name === '') return ok({ subject, body });
  const when = parseRawDate(date);
  if (when === undefined)
    return err(parseError(PARSER, 'invalid tagger date', { record, near: date }));
  return ok({
    tagger: { name, email: stripBrackets(f.taggeremail ?? ''), ...when },
    subject,
    body,
  });
}

function toRef(f: Fields, record: number): Result<Ref> {
  const name = refNameValue(PARSER, f.refname ?? '', record);
  if (!name.ok) return name;
  const oid = oidValue(PARSER, f.objectname ?? '', record);
  if (!oid.ok) return oid;
  const type = f.objecttype ?? 'commit';
  if (!objectTypes.has(type))
    return err(parseError(PARSER, 'unknown object type', { record, near: type }));
  let ref: Ref = {
    name: name.value,
    oid: oid.value,
    // Checked against objectTypes above.
    objectType: type as Ref['objectType'],
    isHead: f.HEAD === '*',
  };
  const peeled = f['*objectname'] ?? '';
  if (peeled !== '') {
    const p = oidValue(PARSER, peeled, record);
    if (!p.ok) return p;
    ref = { ...ref, peeled: p.value };
  }
  const upstream = f.upstream ?? '';
  if (upstream !== '') {
    const u = refNameValue(PARSER, upstream, record);
    if (!u.ok) return u;
    const track = parseTrack(f['upstream:track,nobracket'] ?? '');
    if (track === undefined) {
      return err(
        parseError(PARSER, 'unexpected upstream tracking text', {
          record,
          near: f['upstream:track,nobracket'] ?? '',
        }),
      );
    }
    const remote = f['upstream:remotename'] ?? '';
    ref = {
      ...ref,
      upstream: u.value,
      ...(remote === '' ? {} : { upstreamRemote: remote }),
      track,
    };
  }
  const worktree = f.worktreepath ?? '';
  if (worktree !== '') ref = { ...ref, worktreePath: worktree };
  if (ref.objectType === 'tag') {
    const a = toAnnotation(f, record);
    if (!a.ok) return a;
    if (a.value !== undefined) ref = { ...ref, annotation: a.value };
  }
  const ab = f['ahead-behind:HEAD'];
  if (ab !== undefined && ab !== '') {
    const m = aheadBehindPattern.exec(ab);
    if (m === null)
      return err(parseError(PARSER, 'unexpected ahead-behind text', { record, near: ab }));
    ref = { ...ref, aheadBehindHead: { ahead: Number(m[1]), behind: Number(m[2]) } };
  }
  return ok(ref);
}

/**
 * Parses `git for-each-ref --format=<FormatSpec.forEachRef(caps, o).format>`. Pass the `atoms`
 * of the same FormatSpec call: each record is the atoms' values separated by NUL and ended by
 * `NUL RS LF`, so values may contain LF (`%(worktreepath)`, tag bodies).
 *
 * `annotation` is filled for tag objects when the annotation atoms were requested;
 * `aheadBehindHead` when `%(ahead-behind:HEAD)` was. `track` is set whenever an upstream is
 * configured (`gone: true` when it no longer exists).
 *
 * @returns (from `end`/`parseAll`) Err with ParseError on a framing mismatch (wrong field count,
 *   missing record terminator), an invalid ref name or OID, or unexpected tracking text.
 */
export class ForEachRefParser extends StreamingParserBase<Ref> {
  readonly #atoms: readonly ForEachRefAtom[];
  readonly #splitter = new DelimiterSplitter(NUL);
  #values: string[] = [];
  #records = 0;

  /** @param fields the atoms of the format, in order (FormatSpec.forEachRef(...).atoms). */
  constructor(fields: readonly string[]) {
    super();
    invariant(fields.length > 0, 'ForEachRefParser: at least one atom');
    invariant(
      fields.includes('refname') && fields.includes('objectname'),
      'ForEachRefParser: refname and objectname are required',
    );
    for (const a of fields) invariant(atomSet.has(a), `ForEachRefParser: unknown atom ${a}`);
    // Every entry was checked against the atom list above.
    this.#atoms = fields as readonly ForEachRefAtom[];
  }

  protected feed(chunk: Uint8Array): void {
    this.#splitter.push(chunk, (token) => {
      const e = this.#onToken(token);
      return e === undefined || this.fail(e);
    });
  }

  protected finish(): void {
    const rest = this.#splitter.rest();
    const terminated = rest.length === 2 && rest[0] === RS && rest[1] === LF;
    const clean =
      this.#values.length === 0 && (terminated || (rest.length === 0 && this.#records === 0));
    if (!clean) {
      this.fail(
        parseError(PARSER, 'output ends inside a record', { record: this.#records, near: rest }),
      );
    }
  }

  #onToken(token: Uint8Array): AppError | undefined {
    let value = token;
    if (this.#values.length === 0 && this.#records > 0) {
      // The previous record's `RS LF` terminator precedes this record's first value.
      if (token[0] !== RS || token[1] !== LF) {
        return parseError(PARSER, 'record terminator missing (field count mismatch)', {
          record: this.#records,
          near: token,
        });
      }
      value = token.subarray(2);
    } else if (token[0] === RS && token[1] === LF) {
      // A terminator where a value belongs: git produced fewer fields than the atoms.
      return parseError(PARSER, 'record terminator inside a record (field count mismatch)', {
        record: this.#records,
        near: token,
      });
    }
    this.#values.push(decodeUtf8(value));
    if (this.#values.length < this.#atoms.length) return undefined;
    const fields: Fields = {};
    this.#atoms.forEach((atom, i) => {
      fields[atom] = this.#values[i] ?? '';
    });
    this.#values = [];
    const ref = toRef(fields, this.#records);
    this.#records++;
    if (!ref.ok) return ref.error;
    this.emit(ref.value);
    return undefined;
  }
}
