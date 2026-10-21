import type { DiffLine, FileDiff, Hunk, HunkHeader } from '../model/index.js';

import { lineName, quoteName } from './quote.js';

/** What a file section of a patch does to the file as a whole. */
export type FileChange =
  | { readonly kind: 'modify'; readonly path: string; readonly modes?: ModeChange }
  | { readonly kind: 'create'; readonly path: string; readonly mode: string }
  | { readonly kind: 'delete'; readonly path: string; readonly mode: string }
  | {
      readonly kind: 'rename' | 'copy';
      readonly from: string;
      readonly to: string;
      readonly similarity?: number;
      readonly modes?: ModeChange;
    };

/** Octal file modes of the `old mode`/`new mode` header lines. */
export interface ModeChange {
  readonly old: string;
  readonly new: string;
}

const NO_NEWLINE = '\\ No newline at end of file';
const DEV_NULL = '/dev/null';
const DEFAULT_MODE = '100644';

function range(start: number, count: number): string {
  return count === 1 ? String(start) : `${String(start)},${String(count)}`;
}

/** `@@ -a,b +c,d @@ section`, with a count of 1 omitted as git does. */
export function renderHunkHeader(h: HunkHeader): string {
  const section = h.section === undefined || h.section === '' ? '' : ` ${h.section}`;
  return `@@ -${range(h.oldStart, h.oldLines)} +${range(h.newStart, h.newLines)} @@${section}`;
}

function marker(line: DiffLine): string {
  switch (line.kind) {
    case 'context':
      return ' ';
    case 'add':
      return '+';
    case 'del':
      return '-';
  }
}

function paths(change: FileChange): { readonly a: string | null; readonly b: string | null } {
  switch (change.kind) {
    case 'modify':
      return { a: change.path, b: change.path };
    case 'create':
      return { a: null, b: change.path };
    case 'delete':
      return { a: change.path, b: null };
    case 'rename':
    case 'copy':
      return { a: change.from, b: change.to };
  }
}

/**
 * Builder for patch text. Lines are collected in an array and joined once, so building a patch
 * is linear in its size. Every line, including the last, ends with `\n`; `DiffLine.text` is
 * written byte for byte, so a CR of a CRLF line (kept in `text`) survives.
 */
export class PatchWriter {
  private readonly out: string[] = [];

  /** Writes the extended git header of one file. */
  fileHeader(change: FileChange): this {
    const { a, b } = paths(change);
    const left = a ?? b ?? '';
    const right = b ?? a ?? '';
    this.out.push(`diff --git ${quoteName(`a/${left}`)} ${quoteName(`b/${right}`)}`);
    switch (change.kind) {
      case 'modify':
        this.modes(change.modes);
        break;
      case 'create':
        this.out.push(`new file mode ${change.mode}`);
        break;
      case 'delete':
        this.out.push(`deleted file mode ${change.mode}`);
        break;
      case 'rename':
      case 'copy':
        this.modes(change.modes);
        if (change.similarity !== undefined) {
          this.out.push(`similarity index ${String(change.similarity)}%`);
        }
        this.out.push(`${change.kind} from ${quoteName(change.from)}`);
        this.out.push(`${change.kind} to ${quoteName(change.to)}`);
        break;
    }
    return this;
  }

  private modes(modes: ModeChange | undefined): void {
    if (modes === undefined) return;
    this.out.push(`old mode ${modes.old}`, `new mode ${modes.new}`);
  }

  /** Writes the `---`/`+++` lines; git omits them when a file section has no hunks. */
  fileNames(change: FileChange): this {
    const { a, b } = paths(change);
    this.out.push(`--- ${a === null ? DEV_NULL : lineName(`a/${a}`)}`);
    this.out.push(`+++ ${b === null ? DEV_NULL : lineName(`b/${b}`)}`);
    return this;
  }

  /** Writes `Binary files ... differ`, what `git diff` prints without `--binary`. */
  binaryNotice(change: FileChange): this {
    const { a, b } = paths(change);
    const left = a === null ? DEV_NULL : quoteName(`a/${a}`);
    const right = b === null ? DEV_NULL : quoteName(`b/${b}`);
    this.out.push(`Binary files ${left} and ${right} differ`);
    return this;
  }

  /** Writes one hunk: header, body and `\ No newline at end of file` markers. */
  hunk(h: Hunk): this {
    this.out.push(renderHunkHeader(h.header));
    for (const line of h.lines) {
      this.out.push(marker(line) + line.text);
      if (line.noNewline === true) this.out.push(NO_NEWLINE);
    }
    return this;
  }

  /** Writes a whole file section. */
  file(change: FileChange, hunks: readonly Hunk[]): this {
    this.fileHeader(change);
    if (hunks.length > 0) this.fileNames(change);
    for (const h of hunks) this.hunk(h);
    return this;
  }

  /** The patch text. */
  build(): string {
    return this.out.length === 0 ? '' : `${this.out.join('\n')}\n`;
  }
}

function modeChange(f: FileDiff): ModeChange | undefined {
  if (f.modeOld === undefined || f.modeNew === undefined || f.modeOld === f.modeNew) {
    return undefined;
  }
  return { old: f.modeOld, new: f.modeNew };
}

/** The file-level change a file diff describes (`T`, `U` and `X` are rendered as `modify`). */
export function fileChangeOf(f: FileDiff, opts: { readonly modes: boolean }): FileChange {
  const modes = opts.modes ? modeChange(f) : undefined;
  switch (f.status) {
    case 'A':
      return { kind: 'create', path: f.path, mode: f.modeNew ?? DEFAULT_MODE };
    case 'D':
      return { kind: 'delete', path: f.path, mode: f.modeOld ?? DEFAULT_MODE };
    case 'R':
    case 'C':
      if (f.origPath !== undefined) {
        return {
          kind: f.status === 'R' ? 'rename' : 'copy',
          from: f.origPath,
          to: f.path,
          ...(f.similarity === undefined ? {} : { similarity: f.similarity }),
          ...(modes === undefined ? {} : { modes }),
        };
      }
      break;
    case 'M':
    case 'T':
    case 'U':
    case 'X':
      break;
  }
  return { kind: 'modify', path: f.path, ...(modes === undefined ? {} : { modes }) };
}

/**
 * Renders a file diff as a git patch: extended header (modes, new/deleted file, similarity,
 * rename/copy), `---`/`+++` names and hunks exactly as stored. Names are C-quoted when git
 * would quote them. A binary file renders as git's `Binary files ... differ` notice, which
 * `git apply` cannot apply.
 */
export function renderFileDiff(f: FileDiff): string {
  const change = fileChangeOf(f, { modes: true });
  const w = new PatchWriter();
  if (f.binary) return w.fileHeader(change).binaryNotice(change).build();
  return w.file(change, f.hunks).build();
}
