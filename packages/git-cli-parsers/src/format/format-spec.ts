/**
 * FormatSpec (Builder pattern): the one place that produces `--format` strings for the parsers
 * of this package, so format and parser can never drift apart.
 *
 * Log-style records (graph, full commit, stash list, file history) are used with `-z`: every
 * record starts with the `RS` (0x1e) sentinel and consists of exactly `fields` NUL-terminated
 * fields. Parsers count fields and check the sentinel at every record start, so a field count
 * mismatch is a ParseError and can never silently shift fields between records.
 * `for-each-ref` records end with `%00%1e` (git adds `\n`), so `%(worktreepath)` may contain LF.
 */
import type { GitVersion } from './git-version.js';

/** The capability facts the formats depend on (a subset of ports' `GitCapabilities`). */
export interface FormatCapabilities {
  readonly version: GitVersion;
  /** `%(ahead-behind:<ref>)` in `for-each-ref` (git 2.41+). */
  readonly aheadBehindFormat: boolean;
}

/** A format string and the number of fields per record it produces. */
export interface RecordFormat {
  readonly format: string;
  readonly fields: number;
}

/** Expensive `for-each-ref` fields (same union as ports' `RefEnrichField`). */
export type RefEnrichName = 'annotation' | 'aheadBehindHead';

/** `for-each-ref` atoms understood by {@link ForEachRefParser}. */
export const forEachRefAtoms = [
  'refname',
  'objectname',
  'objecttype',
  '*objectname',
  'HEAD',
  'upstream',
  'upstream:remotename',
  'upstream:track,nobracket',
  'worktreepath',
  'taggername',
  'taggeremail',
  'taggerdate:raw',
  'contents:subject',
  'contents:body',
  'ahead-behind:HEAD',
] as const;
export type ForEachRefAtom = (typeof forEachRefAtoms)[number];

/** A `for-each-ref` format plus the atoms it requests, in order (pass them to the parser). */
export interface RefRecordFormat extends RecordFormat {
  readonly atoms: readonly ForEachRefAtom[];
}

const baseRefAtoms: readonly ForEachRefAtom[] = [
  'refname',
  'objectname',
  'objecttype',
  '*objectname',
  'HEAD',
  'upstream',
  'upstream:remotename',
  'upstream:track,nobracket',
  'worktreepath',
];

const annotationAtoms: readonly ForEachRefAtom[] = [
  'taggername',
  'taggeremail',
  'taggerdate:raw',
  'contents:subject',
  'contents:body',
];

/** Joins log placeholders into a sentinel-framed `-z` record. */
function logRecord(placeholders: readonly string[]): RecordFormat {
  return { format: `%x1e${placeholders.join('%x00')}`, fields: placeholders.length };
}

/** Graph tier columns (architecture.md §7): `%H %P %at %aN %aE %s`. */
const graphPlaceholders = ['%H', '%P', '%at', '%aN', '%aE', '%s'] as const;

const commitPlaceholders = [
  '%H',
  '%T',
  '%P',
  '%aN',
  '%aE',
  '%at',
  '%aI',
  '%cN',
  '%cE',
  '%ct',
  '%cI',
  '%s',
  '%b',
] as const;
// %G? %GS %GK make git run gpg/ssh verification, so they are opt-in.
const signaturePlaceholders = ['%G?', '%GS', '%GK'] as const;

/** Stash entries (`git stash list -z --format=...`): selector, commit, parents, time, subject. */
const stashPlaceholders = ['%gd', '%H', '%P', '%ct', '%gs'] as const;

/** File history records, followed by `--name-status -z` entries. */
const fileHistoryPlaceholders = ['%H', '%P', '%aN', '%aE', '%at', '%aI', '%s'] as const;

/** The FormatSpec builder's shape (implementations may ignore capabilities they do not need). */
export interface FormatSpecBuilder {
  /** The record sentinel byte (ASCII RS) that starts every log record. */
  readonly RS: 0x1e;
  /**
   * `git log -z --format=<format>` for the graph tier, parsed by `GraphRecordParser`. The same
   * 6 fields for every supported git version (2.39+).
   */
  graph(caps: FormatCapabilities): RecordFormat;
  /**
   * `git log -z --no-walk --format=<format>` / `git show -s -z --format=<format>` for full
   * commit details, parsed by `CommitRecordParser` with the same `signatures` flag.
   */
  commitFull(caps: FormatCapabilities, o: { readonly signatures: boolean }): RecordFormat;
  /**
   * `git for-each-ref --format=<format>` for the cheap refs pass, plus the atoms of the
   * requested enrichments (pass `atoms` to `ForEachRefParser`). `aheadBehindHead` adds
   * `%(ahead-behind:HEAD)` only when the git version supports it (2.41+); otherwise the engine
   * computes it with `rev-list`.
   */
  forEachRef(
    caps: FormatCapabilities,
    o?: { readonly enrich?: readonly RefEnrichName[] },
  ): RefRecordFormat;
  /** `git stash list -z --format=<format>`, parsed by `StashListParser`. */
  stashList(): RecordFormat;
  /**
   * `git log -z --name-status --format=<format> [--follow] -- <path>`, parsed by
   * `FileHistoryParser`.
   */
  fileHistory(caps: FormatCapabilities): RecordFormat;
}

/** The format builder (see {@link FormatSpecBuilder}). */
export const FormatSpec: FormatSpecBuilder = {
  RS: 0x1e,
  graph: () => logRecord(graphPlaceholders),
  commitFull: (_caps, o) =>
    logRecord(
      o.signatures ? [...commitPlaceholders, ...signaturePlaceholders] : commitPlaceholders,
    ),
  forEachRef(caps, o = {}) {
    const atoms: ForEachRefAtom[] = [...baseRefAtoms];
    const enrich = o.enrich ?? [];
    if (enrich.includes('annotation')) atoms.push(...annotationAtoms);
    // %(ahead-behind:) needs git 2.41.
    if (enrich.includes('aheadBehindHead') && caps.aheadBehindFormat) {
      atoms.push('ahead-behind:HEAD');
    }
    const format = `${atoms.map((a) => `%(${a})`).join('%00')}%00%1e`;
    return { format, fields: atoms.length, atoms };
  },
  stashList: () => logRecord(stashPlaceholders),
  fileHistory: () => logRecord(fileHistoryPlaceholders),
};
