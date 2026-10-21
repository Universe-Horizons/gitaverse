/** Diffs between two in-memory file sets, shaped like `git diff` reports them. */
import {
  sniffBinary,
  type DiffOptions,
  type DiffStatus,
  type FileDiff,
  type FileDiffSummary,
} from '@git-averse/domain';
import { assertNever } from '@git-averse/kernel';

import { bytesEqual, decodeLossy } from '../internal/bytes.js';
import { buildHunks, diffTexts, renderHunks } from '../internal/line-diff.js';

import { scenarioPath } from './scenario-data.js';

/** One file of a side. */
export interface SideFile {
  readonly content: Uint8Array;
  readonly mode: string;
}

/** A complete file set (a tree, the index or the worktree). */
export type Side = ReadonlyMap<string, SideFile>;

/** One changed path, before rendering. */
export interface FileChange {
  readonly summary: FileDiffSummary;
  readonly old: SideFile | undefined;
  readonly new: SideFile | undefined;
}

function whitespaceKey(mode: DiffOptions['ignoreWhitespace']): (l: string) => string {
  switch (mode) {
    case 'all':
      return (l) => l.replace(/\s+/g, '');
    case 'change':
      return (l) => l.replace(/\s+/g, ' ').trimEnd();
    case 'eol':
      return (l) => l.trimEnd();
    case 'none':
    case undefined:
      return (l) => l;
    default:
      return assertNever(mode);
  }
}

function isBinary(f: SideFile | undefined): boolean {
  return f !== undefined && sniffBinary(f.content);
}

/** Line counts of a text change (`git diff --numstat`). */
function lineStats(
  old: SideFile | undefined,
  next: SideFile | undefined,
  opts: DiffOptions,
): { readonly additions: number; readonly deletions: number } {
  const lines = diffTexts(
    old === undefined ? '' : decodeLossy(old.content),
    next === undefined ? '' : decodeLossy(next.content),
    whitespaceKey(opts.ignoreWhitespace),
  );
  let additions = 0;
  let deletions = 0;
  for (const l of lines) {
    if (l.kind === 'add') additions++;
    else if (l.kind === 'del') deletions++;
  }
  return { additions, deletions };
}

function summaryOf(
  path: string,
  status: DiffStatus,
  old: SideFile | undefined,
  next: SideFile | undefined,
  opts: DiffOptions,
  origPath?: string,
): FileDiffSummary {
  const binary = isBinary(old) || isBinary(next);
  return {
    path: scenarioPath(path),
    ...(origPath === undefined ? {} : { origPath: scenarioPath(origPath), similarity: 100 }),
    status,
    binary,
    ...(binary ? {} : lineStats(old, next, opts)),
    ...(old === undefined ? {} : { modeOld: old.mode }),
    ...(next === undefined ? {} : { modeNew: next.mode }),
    ...((old?.mode ?? next?.mode) === '160000' ? { submodule: true } : {}),
  };
}

function isSymlink(f: SideFile): boolean {
  return f.mode === '120000';
}

/**
 * Changes from `oldSide` to `newSide`, sorted by path. With `renames` (git's default) an added
 * file whose content equals a deleted file's is reported as a rename (`R`, similarity 100);
 * `copies` and inexact renames are not detected.
 */
export function compareSides(
  oldSide: Side,
  newSide: Side,
  opts: DiffOptions,
): readonly FileChange[] {
  const deleted: string[] = [];
  const added: string[] = [];
  const changes: FileChange[] = [];
  const paths = [...new Set([...oldSide.keys(), ...newSide.keys()])].sort();
  for (const path of paths) {
    const a = oldSide.get(path);
    const b = newSide.get(path);
    if (a !== undefined && b !== undefined) {
      if (bytesEqual(a.content, b.content) && a.mode === b.mode) continue;
      const status: DiffStatus = isSymlink(a) !== isSymlink(b) ? 'T' : 'M';
      changes.push({ summary: summaryOf(path, status, a, b, opts), old: a, new: b });
    } else if (a !== undefined) {
      deleted.push(path);
    } else if (b !== undefined) {
      added.push(path);
    }
  }
  const renamedFrom = new Set<string>();
  for (const path of added) {
    const b = newSide.get(path);
    if (b === undefined) continue;
    const source =
      opts.renames === false
        ? undefined
        : deleted.find((d) => {
            const a = oldSide.get(d);
            return !renamedFrom.has(d) && a !== undefined && bytesEqual(a.content, b.content);
          });
    if (source !== undefined) {
      renamedFrom.add(source);
      const a = oldSide.get(source);
      changes.push({ summary: summaryOf(path, 'R', a, b, opts, source), old: a, new: b });
    } else {
      changes.push({ summary: summaryOf(path, 'A', undefined, b, opts), old: undefined, new: b });
    }
  }
  for (const path of deleted) {
    if (renamedFrom.has(path)) continue;
    const a = oldSide.get(path);
    changes.push({ summary: summaryOf(path, 'D', a, undefined, opts), old: a, new: undefined });
  }
  return changes.sort((x, y) =>
    x.summary.path < y.summary.path ? -1 : x.summary.path > y.summary.path ? 1 : 0,
  );
}

function eolOf(text: string): FileDiff['eol'] {
  const crlf = (text.match(/\r\n/g) ?? []).length;
  const lf = (text.match(/\n/g) ?? []).length - crlf;
  if (crlf > 0 && lf > 0) return 'mixed';
  return crlf > 0 ? 'crlf' : 'lf';
}

function endsWithoutNewline(f: SideFile | undefined): boolean {
  if (f === undefined || f.content.length === 0) return false;
  return f.content[f.content.length - 1] !== 0x0a;
}

/** The full file diff of one change, with hunks cut after `opts.maxBytes` of rendered text. */
export function fileDiffOf(change: FileChange, opts: DiffOptions): FileDiff {
  const { summary } = change;
  const noNewlineAtEof = {
    old: !summary.binary && endsWithoutNewline(change.old),
    new: !summary.binary && endsWithoutNewline(change.new),
  };
  const newText = change.new === undefined ? '' : decodeLossy(change.new.content);
  const oldText = change.old === undefined ? '' : decodeLossy(change.old.content);
  const eol = eolOf(change.new === undefined ? oldText : newText);
  if (summary.binary) return { ...summary, hunks: [], eol, truncated: false, noNewlineAtEof };
  const all = buildHunks(
    diffTexts(oldText, newText, whitespaceKey(opts.ignoreWhitespace)),
    opts.context ?? 3,
  );
  let hunks = all;
  let truncated = false;
  if (opts.maxBytes !== undefined) {
    let used = 0;
    const kept = [];
    for (const h of all) {
      used += renderHunks([h]).length;
      if (used > opts.maxBytes) {
        truncated = true;
        break;
      }
      kept.push(h);
    }
    hunks = kept;
  }
  return { ...summary, hunks, eol, truncated, noNewlineAtEof };
}
