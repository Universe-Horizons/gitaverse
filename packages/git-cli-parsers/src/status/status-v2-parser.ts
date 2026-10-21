import {
  statusCodes,
  type ConflictKind,
  type HeadState,
  type RefName,
  type StatusCode,
  type StatusEntry,
  type StatusModes,
  type SubmoduleStatus,
  type WorkingTreeStatus,
} from '@git-averse/domain';
import { err, ok, type AppError, type Result } from '@git-averse/kernel';

import { NUL, SP, splitBytes } from '../internal/bytes.js';
import { parseError } from '../internal/errors.js';
import { decodeUtf8, decodeUtf8Checked } from '../internal/utf8.js';
import { oidValue, refNameValue, relPathValue } from '../internal/values.js';

const PARSER = 'status porcelain v2';

/** Options of {@link StatusV2Parser.parseAll}. */
export interface StatusV2Options {
  /** The `--untracked-files` mode the command ran with (echoed in the result). */
  readonly untrackedMode: WorkingTreeStatus['untrackedMode'];
  /** Keep at most this many entries and report `truncated` (default: unlimited). */
  readonly maxEntries?: number;
  /**
   * Remote names, used to tell a remote-tracking upstream (`origin/main`) from a local one
   * (`feature/x`) in `# branch.upstream`. Without them a name containing `/` is taken as
   * remote-tracking.
   */
  readonly remotes?: readonly string[];
}

/** The status without the operation state (which {@link OperationStateReader} provides). */
export type StatusV2Result = Omit<WorkingTreeStatus, 'operation'>;

const codeSet: ReadonlySet<string> = new Set(statusCodes);
const modePattern = /^[0-7]{6}$/;
const scorePattern = /^[RC]\d{1,3}$/;
const abPattern = /^\+(\d+) -(\d+)$/;

/** Unmerged `XY` pairs (git-status(1), "Short Format"). */
const conflicts: Readonly<Record<string, ConflictKind>> = {
  DD: 'bothDeleted',
  AU: 'addedByUs',
  UD: 'deletedByThem',
  UA: 'addedByThem',
  DU: 'deletedByUs',
  AA: 'bothAdded',
  UU: 'bothModified',
};

const noModes: StatusModes = { head: '000000', index: '000000', worktree: '000000' };

/** Splits off the first `n` space-separated fields of `token`; the rest (a path) may contain spaces. */
function splitFields(
  token: Uint8Array,
  n: number,
): { fields: string[]; rest: Uint8Array } | undefined {
  const fields: string[] = [];
  let start = 0;
  for (let k = 0; k < n; k++) {
    const sp = token.indexOf(SP, start);
    if (sp < 0) return undefined;
    fields.push(decodeUtf8(token.subarray(start, sp)));
    start = sp + 1;
  }
  return { fields, rest: token.subarray(start) };
}

interface Headers {
  oid?: string;
  head?: string;
  upstream?: string;
  ab?: { ahead: number; behind: number };
  stash?: number;
}

class Run {
  readonly entries: StatusEntry[] = [];
  readonly headers: Headers = {};
  truncated = false;
  readonly #max: number;
  constructor(max: number) {
    this.#max = max;
  }

  add(entry: StatusEntry): void {
    if (this.entries.length >= this.#max) {
      this.truncated = true;
      return;
    }
    this.entries.push(entry);
  }
}

function bad(reason: string, record: number, near?: Uint8Array | string): Failure {
  return err(parseError(PARSER, reason, near === undefined ? { record } : { record, near }));
}
type Failure = Result<never>;

function statusPair(xy: string, record: number): Result<[StatusCode, StatusCode]> {
  const x = xy[0] ?? '';
  const y = xy[1] ?? '';
  if (xy.length !== 2 || !codeSet.has(x) || !codeSet.has(y))
    return bad('unknown XY status', record, xy);
  // Both letters were checked against statusCodes.
  return ok([x as StatusCode, y as StatusCode]);
}

function submoduleField(sub: string, record: number): Result<SubmoduleStatus | undefined> {
  if (sub === 'N...') return ok(undefined);
  if (sub.length !== 4 || !sub.startsWith('S')) return bad('unknown submodule field', record, sub);
  const [, c, m, u] = sub;
  if ((c !== 'C' && c !== '.') || (m !== 'M' && m !== '.') || (u !== 'U' && u !== '.')) {
    return bad('unknown submodule field', record, sub);
  }
  return ok({ commitChanged: c === 'C', trackedChanges: m === 'M', untrackedChanges: u === 'U' });
}

function modesOf(
  head: string,
  index: string,
  worktree: string,
  record: number,
): Result<StatusModes> {
  if (!modePattern.test(head) || !modePattern.test(index) || !modePattern.test(worktree)) {
    return bad('invalid file mode', record, `${head} ${index} ${worktree}`);
  }
  return ok({ head, index, worktree });
}

function checkOids(oids: readonly string[], record: number): AppError | undefined {
  for (const o of oids) {
    const r = oidValue(PARSER, o, record);
    if (!r.ok) return r.error;
  }
  return undefined;
}

function pathOf(
  bytes: Uint8Array,
  record: number,
): Result<{ path: StatusEntry['path']; lossy: boolean }> {
  const d = decodeUtf8Checked(bytes);
  const p = relPathValue(PARSER, d.text, record);
  if (!p.ok) return p;
  return ok({ path: p.value, lossy: d.lossy });
}

/** `1 XY sub mH mI mW hH hI path` and `2 XY sub mH mI mW hH hI Xscore path` (+ origPath token). */
function changedEntry(
  token: Uint8Array,
  renamed: boolean,
  orig: Uint8Array | undefined,
  record: number,
): Result<StatusEntry> {
  const parts = splitFields(token, renamed ? 9 : 8);
  if (parts === undefined) return bad('too few fields', record, token);
  const [, xy = '', sub = '', mH = '', mI = '', mW = '', hH = '', hI = '', score = ''] =
    parts.fields;
  const pair = statusPair(xy, record);
  if (!pair.ok) return pair;
  const submodule = submoduleField(sub, record);
  if (!submodule.ok) return submodule;
  const modes = modesOf(mH, mI, mW, record);
  if (!modes.ok) return modes;
  const oidErr = checkOids([hH, hI], record);
  if (oidErr !== undefined) return err(oidErr);
  if (renamed && !scorePattern.test(score)) return bad('invalid rename score', record, score);
  const path = pathOf(parts.rest, record);
  if (!path.ok) return path;
  let entry: StatusEntry = {
    path: path.value.path,
    index: pair.value[0],
    worktree: pair.value[1],
    modes: modes.value,
    pathLossy: path.value.lossy,
    ...(submodule.value === undefined ? {} : { submodule: submodule.value }),
  };
  if (renamed) {
    if (orig === undefined) return bad('rename without original path', record);
    const o = pathOf(orig, record);
    if (!o.ok) return o;
    entry = { ...entry, origPath: o.value.path, pathLossy: path.value.lossy || o.value.lossy };
  }
  return ok(entry);
}

/** `u XY sub m1 m2 m3 mW h1 h2 h3 path`. */
function unmergedEntry(token: Uint8Array, record: number): Result<StatusEntry> {
  const parts = splitFields(token, 10);
  if (parts === undefined) return bad('too few fields', record, token);
  const [, xy = '', sub = '', m1 = '', m2 = '', m3 = '', mW = '', h1 = '', h2 = '', h3 = ''] =
    parts.fields;
  const pair = statusPair(xy, record);
  if (!pair.ok) return pair;
  const conflict = conflicts[xy];
  if (conflict === undefined) return bad('not an unmerged XY pair', record, xy);
  const submodule = submoduleField(sub, record);
  if (!submodule.ok) return submodule;
  if (!modePattern.test(m1)) return bad('invalid file mode', record, m1);
  // StatusModes has three slots: HEAD = stage 2 (ours), index = stage 3 (theirs), worktree.
  const modes = modesOf(m2, m3, mW, record);
  if (!modes.ok) return modes;
  const oidErr = checkOids([h1, h2, h3], record);
  if (oidErr !== undefined) return err(oidErr);
  const path = pathOf(parts.rest, record);
  if (!path.ok) return path;
  return ok({
    path: path.value.path,
    index: pair.value[0],
    worktree: pair.value[1],
    modes: modes.value,
    conflict,
    pathLossy: path.value.lossy,
    ...(submodule.value === undefined ? {} : { submodule: submodule.value }),
  });
}

function header(text: string, h: Headers, record: number): AppError | undefined {
  const sp = text.indexOf(' ', 2);
  const key = sp < 0 ? text.slice(2) : text.slice(2, sp);
  const value = sp < 0 ? '' : text.slice(sp + 1);
  switch (key) {
    case 'branch.oid':
      h.oid = value;
      return undefined;
    case 'branch.head':
      h.head = value;
      return undefined;
    case 'branch.upstream':
      h.upstream = value;
      return undefined;
    case 'branch.ab': {
      const m = abPattern.exec(value);
      if (m === null) return parseError(PARSER, 'invalid branch.ab header', { record, near: text });
      h.ab = { ahead: Number(m[1]), behind: Number(m[2]) };
      return undefined;
    }
    case 'stash': {
      if (!/^\d+$/.test(value))
        return parseError(PARSER, 'invalid stash header', { record, near: text });
      h.stash = Number(value);
      return undefined;
    }
    default:
      // Headers added by newer git versions are ignored (forward compatible).
      return undefined;
  }
}

function headOf(h: Headers): Result<HeadState> {
  if (h.oid === undefined || h.head === undefined) {
    return err(parseError(PARSER, 'missing branch headers (run with --branch)'));
  }
  if (h.head === '(detached)') {
    const oid = oidValue(PARSER, h.oid);
    if (!oid.ok) return oid;
    return ok({ kind: 'detached', oid: oid.value });
  }
  const ref = refNameValue(PARSER, `refs/heads/${h.head}`);
  if (!ref.ok) return ref;
  if (h.oid === '(initial)') return ok({ kind: 'unborn', ref: ref.value });
  const oid = oidValue(PARSER, h.oid);
  if (!oid.ok) return oid;
  return ok({ kind: 'branch', ref: ref.value, oid: oid.value });
}

function upstreamRef(short: string, remotes: readonly string[] | undefined): Result<RefName> {
  const isRemote =
    remotes === undefined ? short.includes('/') : remotes.some((r) => short.startsWith(`${r}/`));
  return refNameValue(PARSER, isRemote ? `refs/remotes/${short}` : `refs/heads/${short}`);
}

/**
 * Parses `git status --porcelain=v2 -z --branch [--show-stash] --untracked-files=<mode>
 * [--ignored]` (Interpreter-lite over the porcelain v2 grammar).
 *
 * Entries keep git's order. Paths are raw bytes in `-z` mode (never quoted); invalid UTF-8 is
 * decoded with U+FFFD and flagged by `pathLossy`. For unmerged (`u`) entries `modes.head` is
 * stage 2 (ours) and `modes.index` stage 3 (theirs); for `?`/`!` entries both codes are `?`/`!`
 * and the modes are `000000`. `upstream` is present when git reports ahead/behind counts (it
 * is omitted for a gone upstream). Unknown `#` headers are ignored.
 *
 * @returns Err with ParseError for an unknown entry kind, a malformed field, a missing
 *   rename source, or missing `# branch.*` headers.
 */
export class StatusV2Parser {
  parseAll(bytes: Uint8Array, opts: StatusV2Options): Result<StatusV2Result> {
    const tokens = splitBytes(bytes, NUL);
    const run = new Run(opts.maxEntries ?? Number.POSITIVE_INFINITY);
    for (let i = 0; i < tokens.length; i++) {
      const token = tokens[i] ?? new Uint8Array(0);
      if (token.length === 0) return bad('empty entry', i);
      if (token[1] !== SP) return bad('unknown entry', i, token);
      const kind = token[0] ?? 0;
      let entry: Result<StatusEntry>;
      switch (kind) {
        case 0x23: {
          // '#'
          const e = header(decodeUtf8(token), run.headers, i);
          if (e !== undefined) return err(e);
          continue;
        }
        case 0x31: // '1'
          entry = changedEntry(token, false, undefined, i);
          break;
        case 0x32: // '2'
          i++;
          entry = changedEntry(token, true, tokens[i], i - 1);
          break;
        case 0x75: // 'u'
          entry = unmergedEntry(token, i);
          break;
        case 0x3f: // '?'
        case 0x21: {
          // '!'
          const p = pathOf(token.subarray(2), i);
          if (!p.ok) return p;
          const code: StatusCode = kind === 0x3f ? '?' : '!';
          entry = ok({
            path: p.value.path,
            index: code,
            worktree: code,
            modes: noModes,
            pathLossy: p.value.lossy,
          });
          break;
        }
        default:
          return bad('unknown entry kind', i, token);
      }
      if (!entry.ok) return entry;
      run.add(entry.value);
    }
    const head = headOf(run.headers);
    if (!head.ok) return head;
    let result: StatusV2Result = {
      head: head.value,
      entries: run.entries,
      untrackedMode: opts.untrackedMode,
      truncated: run.truncated,
    };
    const h = run.headers;
    if (h.upstream !== undefined && h.ab !== undefined) {
      const ref = upstreamRef(h.upstream, opts.remotes);
      if (!ref.ok) return ref;
      result = { ...result, upstream: { ref: ref.value, ahead: h.ab.ahead, behind: h.ab.behind } };
    }
    if (h.stash !== undefined) result = { ...result, stashCount: h.stash };
    return ok(result);
  }
}
