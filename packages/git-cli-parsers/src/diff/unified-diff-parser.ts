import type {
  DiffLine,
  DiffStatus,
  FileDiff,
  Hunk,
  HunkHeader,
  RepoRelativePath,
} from '@git-averse/domain';
import { invariant, type AppError, type Result } from '@git-averse/kernel';

import {
  BACKSLASH,
  CR,
  DQUOTE,
  DelimiterSplitter,
  LF,
  SP,
  TAB,
  startsWithAscii,
} from '../internal/bytes.js';
import { parseError } from '../internal/errors.js';
import { StreamingParserBase } from '../internal/streaming.js';
import { decodeUtf8 } from '../internal/utf8.js';
import { relPathValue } from '../internal/values.js';
import { quotedLength, unquoteCPath } from '../text/c-quote.js';

/** Options of {@link UnifiedDiffParser}. */
export interface UnifiedDiffParserOptions {
  /**
   * Keep at most this many bytes of hunk content per file; beyond it the file is `truncated`,
   * only the complete hunks read so far are kept, and `additions`/`deletions` still count every
   * line. Default: unlimited.
   */
  readonly maxBytesPerFile?: number;
}

const PARSER = 'unified diff';
const SUBMODULE_MODE = '160000';
const hunkHeader = /^@@ -(\d+)(?:,(\d+))? \+(\d+)(?:,(\d+))? @@(?: (.*))?$/;
const indexLine = /^index [0-9a-f]+\.\.[0-9a-f]+(?: ([0-7]{6}))?$/;
const scoreLine = /^(?:dis)?similarity index (\d{1,3})%$/;
const modeValue = /^[0-7]{6}$/;

/** Mutable state of the file diff being read. */
class FileState {
  aPath: string | undefined;
  bPath: string | undefined;
  gitA: string | undefined;
  gitB: string | undefined;
  renameFrom: string | undefined;
  renameTo: string | undefined;
  copyFrom: string | undefined;
  copyTo: string | undefined;
  oldMode: string | undefined;
  newMode: string | undefined;
  indexMode: string | undefined;
  isNew = false;
  isDeleted = false;
  binary = false;
  similarity: number | undefined;
  additions = 0;
  deletions = 0;
  bytes = 0;
  truncated = false;
  crLines = 0;
  lfLines = 0;
  noNewlineOld = false;
  noNewlineNew = false;
  readonly hunks: Hunk[] = [];
  /** The hunk being read. */
  header: HunkHeader | undefined;
  lines: DiffLine[] = [];
  /** The lines of the last complete hunk (for a trailing `\ No newline`). */
  prevLines: DiffLine[] | undefined;
  oldLeft = 0;
  newLeft = 0;
  oldNo = 0;
  newNo = 0;
  /** In `GIT binary patch` data: skip until the next file. */
  skipping = false;
  /** Seen `---`/`+++`/Binary: no more extended headers. */
  inBody = false;
}

/** Strips `a/`/`b/` and the TAB git appends to names containing spaces; `undefined` for /dev/null. */
function sidePath(bytes: Uint8Array, prefix: 'a/' | 'b/'): string | undefined {
  let end = bytes.length;
  if (end > 0 && bytes[end - 1] === TAB) end--;
  const name = unquoteCPath(bytes.subarray(0, end)).path;
  if (name === '/dev/null') return undefined;
  return name.startsWith(prefix) ? name.slice(2) : name;
}

/** The two names of a `diff --git <a> <b>` line (best effort; other headers take precedence). */
function gitLinePaths(rest: Uint8Array): { a?: string; b?: string } {
  if (rest[0] === DQUOTE) {
    const n = quotedLength(rest);
    if (n < 0 || rest[n] !== SP) return {};
    return pair(unquoteCPath(rest.subarray(0, n)).path, unquoteCPath(rest.subarray(n + 1)).path);
  }
  if (rest[rest.length - 1] === DQUOTE) {
    // Unquoted old name, quoted new name: split before the last ` "b/`.
    const at = lastIndexOfAscii(rest, ' "b/');
    if (at < 0) return {};
    return pair(decodeUtf8(rest.subarray(0, at)), unquoteCPath(rest.subarray(at + 1)).path);
  }
  const text = decodeUtf8(rest);
  // Same name on both sides: "a/X b/X".
  const half = (text.length - 1) / 2;
  if (
    Number.isInteger(half) &&
    text.slice(2, half) === text.slice(half + 3) &&
    text[half] === ' '
  ) {
    return pair(text.slice(0, half), text.slice(half + 1));
  }
  const at = text.indexOf(' b/');
  if (at < 0 || text.includes(' b/', at + 1)) return {};
  return pair(text.slice(0, at), text.slice(at + 1));
}

function lastIndexOfAscii(b: Uint8Array, needle: string): number {
  for (let i = b.length - needle.length; i >= 0; i--) {
    if (startsWithAscii(b, needle, i)) return i;
  }
  return -1;
}

function pair(a: string, b: string): { a?: string; b?: string } {
  return {
    ...(a.startsWith('a/') ? { a: a.slice(2) } : {}),
    ...(b.startsWith('b/') ? { b: b.slice(2) } : {}),
  };
}

function fileType(mode: string | undefined): string | undefined {
  return mode?.slice(0, 3);
}

/**
 * Streams `git diff -p` output (also `diff-tree -p --no-commit-id`, `show --format= -p`) as one
 * {@link FileDiff} per `diff --git` section, emitted when the next section starts (and at end).
 *
 * Handles extended headers (modes, new/deleted file, rename/copy with similarity, index),
 * `---`/`+++` with `/dev/null`, C-quoted paths (`unquoteCPath`) and the TAB git appends to
 * names with spaces, `Binary files ... differ` and `GIT binary patch` sections (binary, no
 * hunks), submodule entries (mode 160000, `Subproject commit` lines), and `\ No newline at end
 * of file` on either side. Expects git's default `a/`/`b/` prefixes (the engine passes
 * `--src-prefix=a/ --dst-prefix=b/`) and `--no-color`.
 *
 * Line text excludes the `+`/`-`/space marker and the LF; a CR of a CRLF line ending is kept in
 * `text`, so a patch rebuilt from the lines is byte-exact, and `eol` summarises the file
 * (`crlf` when every terminated line ends with CR, `mixed` when only some do).
 *
 * Status: `A` new, `D` deleted, `R`/`C` rename/copy, `T` file type change (e.g. 100644 to
 * 120000), else `M`. The `* Unmerged path <p>` lines that `diff --cached` prints for conflicted
 * paths become `U` entries without hunks (the raw parser reports the same `U` status).
 *
 * @returns (from `end`/`parseAll`) Err with ParseError for text outside a file section, combined
 *   (`diff --cc`) output, malformed hunk headers, or hunks whose line counts do not match.
 */
export class UnifiedDiffParser extends StreamingParserBase<FileDiff> {
  readonly #max: number;
  readonly #splitter = new DelimiterSplitter(LF);
  #file: FileState | undefined;
  #line = 0;

  constructor(opts: UnifiedDiffParserOptions = {}) {
    super();
    const max = opts.maxBytesPerFile ?? Number.POSITIVE_INFINITY;
    invariant(max >= 0, 'UnifiedDiffParser: maxBytesPerFile must not be negative');
    this.#max = max;
  }

  protected feed(chunk: Uint8Array): void {
    this.#splitter.push(chunk, (line) => {
      const e = this.#onLine(line);
      this.#line++;
      return e === undefined || this.fail(e);
    });
  }

  protected finish(): void {
    const rest = this.#splitter.rest();
    if (rest.length > 0) {
      const e = this.#onLine(rest);
      if (e !== undefined) {
        this.fail(e);
        return;
      }
    }
    const e = this.#close();
    if (e !== undefined) this.fail(e);
  }

  #bad(reason: string, near?: Uint8Array | string): AppError {
    return parseError(
      PARSER,
      reason,
      near === undefined ? { record: this.#line } : { record: this.#line, near },
    );
  }

  #onLine(line: Uint8Array): AppError | undefined {
    if (startsWithAscii(line, 'diff --git ')) {
      const e = this.#close();
      if (e !== undefined) return e;
      const f = new FileState();
      const names = gitLinePaths(line.subarray(11));
      f.gitA = names.a;
      f.gitB = names.b;
      this.#file = f;
      return undefined;
    }
    if (startsWithAscii(line, 'diff --cc ') || startsWithAscii(line, 'diff --combined ')) {
      return this.#bad('combined diff output is not supported', line);
    }
    if (startsWithAscii(line, '* Unmerged path ')) {
      // `diff --cached` / `diff-index` during a conflict: the path is printed raw, with no patch.
      const e = this.#close();
      if (e !== undefined) return e;
      return this.#unmerged(line.subarray(16));
    }
    const f = this.#file;
    if (f === undefined) return this.#bad('text before the first diff --git line', line);
    if (f.skipping) return undefined;
    if (f.header !== undefined) return this.#hunkLine(f, line);
    const c = line[0];
    if (c === 0x40 && startsWithAscii(line, '@@ ')) return this.#startHunk(f, line);
    if (c === BACKSLASH) return this.#noNewline(f, line);
    if (f.inBody) return this.#bad('unexpected line between hunks', line);
    return this.#extended(f, line);
  }

  #extended(f: FileState, line: Uint8Array): AppError | undefined {
    if (startsWithAscii(line, '--- ')) {
      f.aPath = sidePath(line.subarray(4), 'a/');
      return undefined;
    }
    if (startsWithAscii(line, '+++ ')) {
      f.bPath = sidePath(line.subarray(4), 'b/');
      f.inBody = true;
      return undefined;
    }
    if (startsWithAscii(line, 'Binary files ') || startsWithAscii(line, 'GIT binary patch')) {
      f.binary = true;
      f.inBody = true;
      f.skipping = startsWithAscii(line, 'GIT binary patch');
      return undefined;
    }
    const text = decodeUtf8(line);
    const sp = text.indexOf(' ');
    const value = (prefixLength: number): string => unquoteCPath(line.subarray(prefixLength)).path;
    if (text.startsWith('old mode ')) f.oldMode = text.slice(9);
    else if (text.startsWith('new mode ')) f.newMode = text.slice(9);
    else if (text.startsWith('deleted file mode ')) {
      f.isDeleted = true;
      f.oldMode = text.slice(18);
    } else if (text.startsWith('new file mode ')) {
      f.isNew = true;
      f.newMode = text.slice(14);
    } else if (text.startsWith('rename from ')) f.renameFrom = value(12);
    else if (text.startsWith('rename to ')) f.renameTo = value(10);
    else if (text.startsWith('copy from ')) f.copyFrom = value(10);
    else if (text.startsWith('copy to ')) f.copyTo = value(8);
    else if (text.startsWith('similarity index ') || text.startsWith('dissimilarity index ')) {
      const m = scoreLine.exec(text);
      if (m === null) return this.#bad('malformed similarity line', text);
      if (text.startsWith('similarity')) f.similarity = Number(m[1]);
    } else if (text.startsWith('index ')) {
      const m = indexLine.exec(text);
      if (m === null) return this.#bad('malformed index line', text);
      if (m[1] !== undefined) f.indexMode = m[1];
    } else {
      return this.#bad(`unknown extended header ${sp < 0 ? text : text.slice(0, sp)}`, text);
    }
    for (const mode of [f.oldMode, f.newMode]) {
      if (mode !== undefined && !modeValue.test(mode)) return this.#bad('invalid file mode', text);
    }
    return undefined;
  }

  #startHunk(f: FileState, line: Uint8Array): AppError | undefined {
    const text = decodeUtf8(line);
    const m = hunkHeader.exec(text);
    if (m === null) return this.#bad('malformed hunk header', text);
    const [, os = '', ol, ns = '', nl, section] = m;
    const header: HunkHeader = {
      oldStart: Number(os),
      oldLines: ol === undefined ? 1 : Number(ol),
      newStart: Number(ns),
      newLines: nl === undefined ? 1 : Number(nl),
      ...(section === undefined || section === '' ? {} : { section }),
    };
    f.inBody = true;
    f.header = header;
    f.lines = [];
    f.oldLeft = header.oldLines;
    f.newLeft = header.newLines;
    f.oldNo = header.oldStart;
    f.newNo = header.newStart;
    if (f.oldLeft === 0 && f.newLeft === 0) this.#endHunk(f);
    return undefined;
  }

  #hunkLine(f: FileState, line: Uint8Array): AppError | undefined {
    const marker = line[0];
    if (marker === BACKSLASH) return this.#noNewline(f, line);
    let kind: DiffLine['kind'];
    if (marker === SP || line.length === 0) kind = 'context';
    else if (marker === 0x2b) kind = 'add';
    else if (marker === 0x2d) kind = 'del';
    else return this.#bad('hunk is shorter than its header says', line);
    if ((kind !== 'add' && f.oldLeft === 0) || (kind !== 'del' && f.newLeft === 0)) {
      return this.#bad('hunk line exceeds the header counts', line);
    }
    const content = line.length === 0 ? line : line.subarray(1);
    if (content.length > 0 && content[content.length - 1] === CR) f.crLines++;
    else f.lfLines++;
    if (kind === 'add') f.additions++;
    if (kind === 'del') f.deletions++;
    if (!f.truncated) {
      f.bytes += line.length + 1;
      if (f.bytes > this.#max) f.truncated = true;
    }
    const oldNo = f.oldNo;
    const newNo = f.newNo;
    if (kind !== 'add') {
      f.oldLeft--;
      f.oldNo++;
    }
    if (kind !== 'del') {
      f.newLeft--;
      f.newNo++;
    }
    if (!f.truncated) {
      const text = decodeUtf8(content);
      f.lines.push(
        kind === 'context'
          ? { kind, text, oldNo, newNo }
          : kind === 'add'
            ? { kind, text, newNo }
            : { kind, text, oldNo },
      );
    }
    if (f.oldLeft === 0 && f.newLeft === 0) this.#endHunk(f);
    return undefined;
  }

  #endHunk(f: FileState): void {
    if (!f.truncated && f.header !== undefined) f.hunks.push({ header: f.header, lines: f.lines });
    f.prevLines = f.lines;
    f.header = undefined;
    f.lines = [];
  }

  /** `\ No newline at end of file` refers to the line before it. */
  #noNewline(f: FileState, line: Uint8Array): AppError | undefined {
    // Beyond the byte cap the line the marker refers to was not kept: nothing to annotate.
    if (f.truncated) return undefined;
    const lines = f.header !== undefined ? f.lines : f.prevLines;
    const last = lines?.[lines.length - 1];
    if (lines === undefined || last === undefined) {
      return this.#bad('"\\ No newline" without a preceding line', line);
    }
    if (last.noNewline === true) return this.#bad('duplicate "\\ No newline" marker', line);
    lines[lines.length - 1] = { ...last, noNewline: true };
    // The terminator counted for this line does not exist.
    if (last.text.endsWith('\r')) f.crLines--;
    else f.lfLines--;
    if (last.kind !== 'add') f.noNewlineOld = true;
    if (last.kind !== 'del') f.noNewlineNew = true;
    return undefined;
  }

  /** A conflicted path (`* Unmerged path <p>`): a `U` entry without hunks. */
  #unmerged(name: Uint8Array): AppError | undefined {
    const path = relPathValue(PARSER, decodeUtf8(name), this.#line);
    if (!path.ok) return path.error;
    this.emit({
      path: path.value,
      status: 'U',
      binary: false,
      hunks: [],
      eol: 'lf',
      truncated: false,
      noNewlineAtEof: { old: false, new: false },
    });
    return undefined;
  }

  #close(): AppError | undefined {
    const f = this.#file;
    if (f === undefined) return undefined;
    this.#file = undefined;
    if (f.header !== undefined) return this.#bad('output ends inside a hunk');
    const r = this.#build(f);
    if (!r.ok) return r.error;
    this.emit(r.value);
    return undefined;
  }

  #build(f: FileState): Result<FileDiff> {
    const oldName = f.renameFrom ?? f.copyFrom ?? f.aPath ?? f.gitA;
    const newName = f.renameTo ?? f.copyTo ?? f.bPath ?? f.gitB;
    const name = f.isDeleted ? (oldName ?? newName) : (newName ?? oldName);
    if (name === undefined)
      return { ok: false, error: this.#bad('cannot determine the file name') };
    const path = relPathValue(PARSER, name, this.#line);
    if (!path.ok) return path;
    let origPath: RepoRelativePath | undefined;
    const isRename = f.renameFrom !== undefined || f.renameTo !== undefined;
    const isCopy = f.copyFrom !== undefined || f.copyTo !== undefined;
    if ((isRename || isCopy) && oldName !== undefined) {
      const o = relPathValue(PARSER, oldName, this.#line);
      if (!o.ok) return o;
      origPath = o.value;
    }
    const modeOld = f.oldMode ?? (f.isNew ? undefined : f.indexMode);
    const modeNew = f.newMode ?? (f.isDeleted ? undefined : f.indexMode);
    let status: DiffStatus;
    if (f.isNew) status = 'A';
    else if (f.isDeleted) status = 'D';
    else if (isRename) status = 'R';
    else if (isCopy) status = 'C';
    else if (
      modeOld !== undefined &&
      modeNew !== undefined &&
      fileType(modeOld) !== fileType(modeNew)
    )
      status = 'T';
    else status = 'M';
    const terminated = f.crLines + f.lfLines;
    const eol: FileDiff['eol'] =
      f.crLines === 0 ? 'lf' : f.crLines === terminated ? 'crlf' : 'mixed';
    return {
      ok: true,
      value: {
        path: path.value,
        ...(origPath === undefined ? {} : { origPath }),
        status,
        ...(f.similarity !== undefined && (isRename || isCopy) ? { similarity: f.similarity } : {}),
        ...(f.binary ? {} : { additions: f.additions, deletions: f.deletions }),
        binary: f.binary,
        ...(modeOld === undefined ? {} : { modeOld }),
        ...(modeNew === undefined ? {} : { modeNew }),
        ...(modeOld === SUBMODULE_MODE || modeNew === SUBMODULE_MODE ? { submodule: true } : {}),
        hunks: f.hunks,
        eol,
        truncated: f.truncated,
        noNewlineAtEof: { old: f.noNewlineOld, new: f.noNewlineNew },
      },
    };
  }
}
