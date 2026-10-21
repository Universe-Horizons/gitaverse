/**
 * `BlamePorcelainParser`: an incremental parser of `git blame --porcelain` output.
 *
 * Grammar (one entry per run of lines attributed to the same commit and original position):
 *
 * ```
 * <oid> <orig-line> <final-line> <num-lines>      first line of an entry
 * [author ... committer ... summary ... previous <oid> <path> | boundary | filename <path>]
 * \t<content>
 * <oid> <orig-line+1> <final-line+1>               the entry's further lines, one header each
 * \t<content>
 * ```
 *
 * The commit headers appear only the first time a commit is shown (a later entry of a commit
 * that touched several paths repeats `filename`). Hunks are emitted as soon as their last line
 * has been read, so output does not depend on how the input is chunked.
 */
import type { Oid, RepoRelativePath, Signature } from '@git-averse/domain';
import { parseOid, parseRepoRelativePath } from '@git-averse/domain';
import { unquoteCPath } from '@git-averse/git-cli-parsers';
import type { StreamingParser } from '@git-averse/git-cli-parsers';
import { AppError, err, invariant, ok, type Result } from '@git-averse/kernel';

import type { BlameHunk } from './types.js';

const PARSER = 'blame porcelain';
const LF = 0x0a;
const TAB = 0x09;
const EXCERPT_MAX = 80;

const headerPattern = /^([0-9a-f]{40}|[0-9a-f]{64}) (\d+) (\d+)(?: (\d+))?$/;
const tzPattern = /^([+-])(\d{2})(\d{2})$/;
const timePattern = /^\d{1,15}$/;

/** Decoder that keeps a leading BOM: a BOM at the start of a line is content, not a marker. */
const decoder = new TextDecoder('utf-8', { fatal: false, ignoreBOM: true });
const encoder = new TextEncoder();

interface PartialPerson {
  name?: string;
  email?: string;
  time?: number;
  offsetMinutes?: number;
}

interface CommitMeta {
  author: PartialPerson;
  committer: PartialPerson;
  summary: string;
  previous: { oid: Oid; path: RepoRelativePath } | undefined;
  boundary: boolean;
  filename: RepoRelativePath | undefined;
}

interface Group {
  readonly oid: Oid;
  readonly meta: CommitMeta;
  readonly finalStart: number;
  readonly origStart: number;
  readonly count: number;
  readonly lines: string[];
  /** A `filename` header inside this entry (a commit that touched several paths). */
  path: RepoRelativePath | undefined;
  /** A `previous` header inside this entry (git prints it with `filename`, per path). */
  previous: { oid: Oid; path: RepoRelativePath } | undefined;
  /** The validated commit header, set with the entry's first line. */
  resolved: { author: Signature; committer: Signature; path: RepoRelativePath } | undefined;
  /** True between a header line and its content line. */
  awaitingContent: boolean;
}

function parseError(reason: string, record: number, near: string): AppError {
  const excerpt = near.length > EXCERPT_MAX ? `${near.slice(0, EXCERPT_MAX)}...` : near;
  return AppError.create({
    code: 'ParseError',
    message: {
      key: 'error.parse.gitOutput',
      fallback: 'Unexpected output from git ({parser}): {reason}.',
      params: { parser: PARSER, reason },
    },
    details: { parser: PARSER, reason, record, near: excerpt },
  });
}

function concat(parts: readonly Uint8Array[], last: Uint8Array): Uint8Array {
  let n = last.length;
  for (const p of parts) n += p.length;
  const out = new Uint8Array(n);
  let at = 0;
  for (const p of parts) {
    out.set(p, at);
    at += p.length;
  }
  out.set(last, at);
  return out;
}

function parseTz(text: string): number | undefined {
  const m = tzPattern.exec(text);
  if (m === null) return undefined;
  const minutes = Number(m[2]) * 60 + Number(m[3]);
  return m[1] === '-' ? -minutes : minutes;
}

function stripAngles(mail: string): string {
  return mail.startsWith('<') && mail.endsWith('>') ? mail.slice(1, -1) : mail;
}

function pathFromHeader(value: string): Result<RepoRelativePath> {
  // git C-quotes unusual file names in `filename`/`previous` headers.
  const text = value.startsWith('"') ? unquoteCPath(encoder.encode(value)).path : value;
  return parseRepoRelativePath(text);
}

function person(p: PartialPerson): Signature | undefined {
  const { name, email, time, offsetMinutes } = p;
  if (name === undefined || email === undefined || time === undefined) return undefined;
  if (offsetMinutes === undefined) return undefined;
  return { name, email, time, offsetMinutes };
}

/**
 * Parses `git blame --porcelain` into one {@link BlameHunk} per entry.
 *
 * After a parse error `push` returns nothing more and `end` returns `Err(ParseError)`; hunks
 * returned before the error stay valid. `end` also fails when the output is truncated inside
 * an entry or a line (a killed git is never mistaken for a short file).
 */
export class BlamePorcelainParser implements StreamingParser<BlameHunk> {
  #pending: Uint8Array[] = [];
  #error: AppError | undefined;
  #ended = false;
  #started = false;
  #line = 0;
  #group: Group | undefined;
  readonly #commits = new Map<Oid, CommitMeta>();
  #out: BlameHunk[] = [];

  /** The first parse error, once one occurred (callers may stop feeding early). */
  get error(): AppError | undefined {
    return this.#error;
  }

  push(chunk: Uint8Array): readonly BlameHunk[] {
    invariant(!this.#ended, 'StreamingParser.push after end()');
    this.#started = true;
    if (this.#error !== undefined || chunk.length === 0) return [];
    let start = 0;
    for (;;) {
      const lf = chunk.indexOf(LF, start);
      if (lf < 0) {
        // Copy: the caller may reuse its buffer.
        if (start < chunk.length) this.#pending.push(chunk.slice(start));
        break;
      }
      const tail = chunk.subarray(start, lf);
      const bytes = this.#pending.length === 0 ? tail : concat(this.#pending, tail);
      this.#pending = [];
      this.#onLine(bytes);
      if (this.#hasFailed()) break;
      start = lf + 1;
    }
    return this.#drain();
  }

  end(): Result<readonly BlameHunk[]> {
    invariant(!this.#ended, 'StreamingParser.end called twice');
    this.#started = true;
    this.#ended = true;
    if (this.#error === undefined) {
      if (this.#pending.length > 0) {
        this.#fail('output ends inside a line', '');
      } else if (this.#group !== undefined) {
        this.#fail('output ends inside an entry', this.#group.oid);
      }
    }
    if (this.#error !== undefined) return err(this.#error);
    return ok(this.#drain());
  }

  /** Parses a complete output in one call; must be called on a fresh parser. */
  parseAll(bytes: Uint8Array): Result<BlameHunk[]> {
    invariant(!this.#started, 'parseAll must be called on a fresh parser');
    const hunks: BlameHunk[] = [...this.push(bytes)];
    const tail = this.end();
    if (!tail.ok) return tail;
    hunks.push(...tail.value);
    return ok(hunks);
  }

  /** Read through a call: TypeScript cannot see `#onLine` latching the error. */
  #hasFailed(): boolean {
    return this.#error !== undefined;
  }

  #drain(): BlameHunk[] {
    const out = this.#out;
    this.#out = [];
    return out;
  }

  #fail(reason: string, near: string): void {
    this.#error ??= parseError(reason, this.#line, near);
  }

  #onLine(bytes: Uint8Array): void {
    this.#line++;
    const g = this.#group;
    if (g?.awaitingContent === true) {
      if (bytes[0] === TAB) this.#onContent(g, decoder.decode(bytes.subarray(1)));
      else this.#onMeta(g, decoder.decode(bytes));
      return;
    }
    this.#onHeader(g, decoder.decode(bytes));
  }

  #onHeader(g: Group | undefined, line: string): void {
    const m = headerPattern.exec(line);
    if (m === null) {
      this.#fail('malformed entry header', line);
      return;
    }
    const [, oidText = '', origText = '', finalText = '', countText] = m;
    // The pattern guarantees 40 or 64 lower-case hex digits: the Oid invariant.
    const oid = oidText as Oid;
    const orig = Number(origText);
    const final = Number(finalText);
    if (!Number.isSafeInteger(orig) || !Number.isSafeInteger(final) || orig < 1 || final < 1) {
      this.#fail('invalid line number', line);
      return;
    }
    if (countText === undefined) {
      // A further line of the current entry.
      if (g?.oid !== oid) {
        this.#fail('line header without an entry', line);
      } else if (orig !== g.origStart + g.lines.length || final !== g.finalStart + g.lines.length) {
        this.#fail('line numbers are not consecutive', line);
      } else {
        g.awaitingContent = true;
      }
      return;
    }
    if (g !== undefined) {
      this.#fail('entry ended before its last line', line);
      return;
    }
    const count = Number(countText);
    if (!Number.isSafeInteger(count) || count < 1) {
      this.#fail('invalid line count', line);
      return;
    }
    let meta = this.#commits.get(oid);
    if (meta === undefined) {
      meta = {
        author: {},
        committer: {},
        summary: '',
        previous: undefined,
        boundary: false,
        filename: undefined,
      };
      this.#commits.set(oid, meta);
    }
    this.#group = {
      oid,
      meta,
      finalStart: final,
      origStart: orig,
      count,
      lines: [],
      path: undefined,
      previous: undefined,
      resolved: undefined,
      awaitingContent: true,
    };
  }

  #onMeta(g: Group, line: string): void {
    if (g.lines.length > 0) {
      this.#fail('commit header after the first line of an entry', line);
      return;
    }
    const sp = line.indexOf(' ');
    const key = sp < 0 ? line : line.slice(0, sp);
    const value = sp < 0 ? '' : line.slice(sp + 1);
    const m = g.meta;
    switch (key) {
      case 'author':
        m.author.name = value;
        return;
      case 'committer':
        m.committer.name = value;
        return;
      case 'author-mail':
        m.author.email = stripAngles(value);
        return;
      case 'committer-mail':
        m.committer.email = stripAngles(value);
        return;
      case 'author-time':
      case 'committer-time': {
        if (!timePattern.test(value)) {
          this.#fail('invalid date', line);
          return;
        }
        (key === 'author-time' ? m.author : m.committer).time = Number(value);
        return;
      }
      case 'author-tz':
      case 'committer-tz': {
        const tz = parseTz(value);
        if (tz === undefined) {
          this.#fail('invalid time zone', line);
          return;
        }
        (key === 'author-tz' ? m.author : m.committer).offsetMinutes = tz;
        return;
      }
      case 'summary':
        m.summary = value;
        return;
      case 'boundary':
        m.boundary = true;
        return;
      case 'previous': {
        const parts = /^([0-9a-f]{40}|[0-9a-f]{64}) (.+)$/s.exec(value);
        const oid = parts === null ? undefined : parseOid(parts[1] ?? '');
        const path = parts === null ? undefined : pathFromHeader(parts[2] ?? '');
        if (!(oid?.ok === true && path?.ok === true)) {
          this.#fail('invalid previous', line);
          return;
        }
        g.previous = { oid: oid.value, path: path.value };
        m.previous = g.previous;
        return;
      }
      case 'filename': {
        const path = pathFromHeader(value);
        if (!path.ok) {
          this.#fail('invalid file name', line);
          return;
        }
        // git prints `previous` (when there is one) and `filename` together for each path of a
        // commit: a `filename` without `previous` means this path has no parent version, even
        // if another path of the same commit had one.
        m.filename = path.value;
        m.previous = g.previous;
        g.path = path.value;
        return;
      }
      default:
        // `ignored`, `unblamable` and headers of newer git versions carry nothing we model.
        return;
    }
  }

  #onContent(g: Group, text: string): void {
    if (g.resolved === undefined) {
      const author = person(g.meta.author);
      const committer = person(g.meta.committer);
      const path = g.path ?? g.meta.filename;
      if (author === undefined || committer === undefined) {
        this.#fail('entry without commit header', g.oid);
        return;
      }
      if (path === undefined) {
        this.#fail('entry without file name', g.oid);
        return;
      }
      g.resolved = { author, committer, path };
    }
    g.lines.push(text);
    g.awaitingContent = false;
    if (g.lines.length < g.count) return;
    const m = g.meta;
    this.#group = undefined;
    this.#out.push({
      oid: g.oid,
      finalStart: g.finalStart,
      lineCount: g.count,
      origStart: g.origStart,
      ...g.resolved,
      summary: m.summary,
      ...(m.previous === undefined ? {} : { previous: m.previous }),
      boundary: m.boundary,
      lines: g.lines,
    });
  }
}
