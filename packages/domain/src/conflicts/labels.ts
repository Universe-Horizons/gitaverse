import type { ConflictFile } from './types.js';

/**
 * What a marker label names. Git writes `HEAD` (merge, ours), a branch or other ref name (merge,
 * theirs), `<abbrev> (<subject>)` (rebase, cherry-pick, revert), `parent of <abbrev> (<subject>)`
 * (their base), a bare abbreviated id (diff3 base of a merge), free text (`merged common
 * ancestors`, `Updated upstream`, `Stashed changes`), each optionally followed by `:<path>` when
 * the sides disagree on the file name (renames).
 */
export type SideLabelKind = 'none' | 'head' | 'ref' | 'commit' | 'parent-of' | 'other';

/** A parsed marker label. */
export interface SideLabel {
  readonly kind: SideLabelKind;
  /** The label exactly as written after the marker; absent for `none`. */
  readonly raw?: string;
  /** `HEAD` or the ref name (`head`, `ref`). */
  readonly ref?: string;
  /** Abbreviated object id (`commit`, `parent-of`). */
  readonly commit?: string;
  /** Commit subject shown in parentheses (`commit`, `parent-of`), when present. */
  readonly subject?: string;
  /** File path suffix (`:<path>`), when present. */
  readonly path?: string;
  /**
   * Text to show for the side: the branch hint when given, else the label without its path
   * suffix. Absent when nothing is known (the caller shows its own "Current"/"Incoming").
   */
  readonly display?: string;
}

/** Side labels of a file; `base` is present only when some region has a base section. */
export interface SideLabels {
  readonly ours: SideLabel;
  readonly base?: SideLabel;
  readonly theirs: SideLabel;
}

/** Caller knowledge that improves labels (e.g. from the operation state). */
export interface SideLabelHints {
  /** Branch checked out ("current"); shown for the ours side instead of `HEAD`. */
  readonly oursBranch?: string;
  /** Branch or commit being merged in ("incoming"); shown for the theirs side. */
  readonly theirsBranch?: string;
  /** Known file paths, to strip a `:<path>` suffix exactly even when a subject holds `:`. */
  readonly paths?: readonly string[];
}

const commitPattern = /^(parent of )?([0-9a-f]{4,64}) \((.*)\)(?::(.+))?$/s;
const abbrevPattern = /^[0-9a-f]{7,64}$/;
// Ref names cannot contain whitespace or ':' (git check-ref-format), so the first ':' starts
// the path suffix.
const refPattern = /^([^\s:]+)(?::(.+))?$/s;

function stripKnownPath(raw: string, paths: readonly string[]): { body: string; path?: string } {
  const sorted = [...paths].sort((a, b) => b.length - a.length);
  for (const p of sorted) {
    const suffix = `:${p}`;
    if (p !== '' && raw.length > suffix.length && raw.endsWith(suffix)) {
      return { body: raw.slice(0, -suffix.length), path: p };
    }
  }
  return { body: raw };
}

/**
 * Parses one marker label (see {@link SideLabelKind}). Pure and total: unknown shapes are
 * `other` with the label as `display`.
 */
export function parseSideLabel(raw: string | undefined, paths: readonly string[] = []): SideLabel {
  if (raw === undefined) return { kind: 'none' };
  const known = stripKnownPath(raw, paths);
  const commit = commitPattern.exec(known.body);
  if (commit !== null) {
    const [, parentOf, oid = '', subject = '', suffix] = commit;
    const path = known.path ?? suffix;
    const display = suffix === undefined ? known.body : known.body.slice(0, -(suffix.length + 1));
    return {
      kind: parentOf === undefined ? 'commit' : 'parent-of',
      raw,
      commit: oid,
      subject,
      ...(path === undefined ? {} : { path }),
      display,
    };
  }
  const ref = refPattern.exec(known.body);
  if (ref !== null) {
    const [, name = '', suffix] = ref;
    const path = known.path ?? suffix;
    const base = { raw, ...(path === undefined ? {} : { path }), display: name };
    if (name === 'HEAD') return { kind: 'head', ref: name, ...base };
    if (abbrevPattern.test(name)) return { kind: 'commit', commit: name, ...base };
    return { kind: 'ref', ref: name, ...base };
  }
  return {
    kind: 'other',
    raw,
    ...(known.path === undefined ? {} : { path: known.path }),
    ...(known.body === '' ? {} : { display: known.body }),
  };
}

function withDisplay(label: SideLabel, display: string | undefined): SideLabel {
  return display === undefined || display === '' ? label : { ...label, display };
}

/**
 * Labels for the sides of a conflicted file, from the first region that carries each label
 * (git writes the same labels on every region of a file), improved by `hints`: the ours side
 * shows `oursBranch` and the theirs side `theirsBranch` when given (F-091 "sides labelled by
 * branch name").
 */
export function sideLabels(f: ConflictFile, hints: SideLabelHints = {}): SideLabels {
  const paths = hints.paths ?? [];
  const ours = f.chunks.find((c) => c.labels.ours !== undefined)?.labels.ours;
  const theirs = f.chunks.find((c) => c.labels.theirs !== undefined)?.labels.theirs;
  const withBase = f.chunks.filter((c) => c.base !== undefined);
  const base = withBase.find((c) => c.labels.base !== undefined)?.labels.base;
  return {
    ours: withDisplay(parseSideLabel(ours, paths), hints.oursBranch),
    ...(withBase.length > 0 ? { base: parseSideLabel(base, paths) } : {}),
    theirs: withDisplay(parseSideLabel(theirs, paths), hints.theirsBranch),
  };
}
