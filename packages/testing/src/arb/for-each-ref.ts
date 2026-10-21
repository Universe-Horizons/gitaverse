/**
 * Arbitrary `git for-each-ref` output for a configurable field list, with the `Ref` records a
 * parser must produce. `aheadBehindHead` and `annotation` are never part of the cheap pass.
 */
import * as fc from 'fast-check';

import type { Oid, Ref, RefName } from '@git-averse/domain';
import { assertNever } from '@git-averse/kernel';

import { utf8 } from '../internal/bytes.js';

import { arbOid, arbRefFragment, arbRefName } from './primitives.js';

/** Format atoms the arbitrary can render (git-for-each-ref(1) FIELD NAMES). */
export const forEachRefFields = [
  'refname',
  'objectname',
  'objecttype',
  '*objectname',
  'HEAD',
  'upstream',
  'upstream:remotename',
  'upstream:track',
  'worktreepath',
] as const;

/** One format atom. */
export type ForEachRefField = (typeof forEachRefFields)[number];

/** How records are framed: `--format=%(a)<fieldSep>%(b)...` and git's newline after each. */
export interface ForEachRefSpec {
  readonly fields: readonly ForEachRefField[];
  /** Separator between fields (default `%00`, i.e. NUL). */
  readonly fieldSep: string;
  /** Terminator after each record (git always prints a newline). */
  readonly recordSep: string;
}

/** Every field, NUL-separated, newline-terminated. */
export const defaultForEachRefSpec: ForEachRefSpec = Object.freeze({
  fields: forEachRefFields,
  fieldSep: '\0',
  recordSep: '\n',
});

/** Generated output plus the expected refs in output order. */
export interface ForEachRefOutput {
  readonly bytes: Uint8Array;
  readonly spec: ForEachRefSpec;
  readonly refs: readonly Ref[];
}

function trackText(t: Ref['track']): string {
  if (t === undefined) return '';
  if (t.gone === true) return '[gone]';
  const parts: string[] = [];
  if (t.ahead > 0) parts.push(`ahead ${String(t.ahead)}`);
  if (t.behind > 0) parts.push(`behind ${String(t.behind)}`);
  return parts.length === 0 ? '' : `[${parts.join(', ')}]`;
}

function field(r: Ref, f: ForEachRefField): string {
  switch (f) {
    case 'refname':
      return r.name;
    case 'objectname':
      return r.oid;
    case 'objecttype':
      return r.objectType;
    case '*objectname':
      return r.peeled ?? '';
    case 'HEAD':
      return r.isHead ? '*' : ' ';
    case 'upstream':
      return r.upstream ?? '';
    case 'upstream:remotename':
      return r.upstreamRemote ?? '';
    case 'upstream:track':
      return trackText(r.track);
    case 'worktreepath':
      return r.worktreePath ?? '';
    default:
      return assertNever(f);
  }
}

/** Renders refs in the given framing. */
export function renderForEachRef(
  refs: readonly Ref[],
  spec: ForEachRefSpec = defaultForEachRefSpec,
): Uint8Array {
  return utf8(
    refs
      .map((r) => spec.fields.map((f) => field(r, f)).join(spec.fieldSep) + spec.recordSep)
      .join(''),
  );
}

/**
 * Keeps only what `spec` can express: fields not rendered are dropped from the expectation,
 * and a track with ahead = behind = 0 renders as empty (git prints nothing), so it is dropped.
 */
function expectationOf(r: Ref, spec: ForEachRefSpec): Ref {
  const has = (f: ForEachRefField): boolean => spec.fields.includes(f);
  const trackShown = has('upstream:track') && r.track !== undefined && trackText(r.track) !== '';
  return {
    name: r.name,
    oid: r.oid,
    objectType: r.objectType,
    isHead: has('HEAD') && r.isHead,
    ...(has('*objectname') && r.peeled !== undefined ? { peeled: r.peeled } : {}),
    ...(has('upstream') && r.upstream !== undefined ? { upstream: r.upstream } : {}),
    ...(has('upstream:remotename') && r.upstreamRemote !== undefined
      ? { upstreamRemote: r.upstreamRemote }
      : {}),
    ...(trackShown ? { track: r.track } : {}),
    ...(has('worktreepath') && r.worktreePath !== undefined
      ? { worktreePath: r.worktreePath }
      : {}),
  };
}

const arbRef: fc.Arbitrary<Ref> = fc
  .record({
    name: arbRefName,
    oid: arbOid('sha1'),
    tag: fc.option(arbOid('sha1'), { nil: undefined }),
    upstream: fc.option(
      fc.record({
        remote: fc.constantFrom('origin', 'upstream'),
        branch: arbRefFragment,
        track: fc.oneof(
          fc.record({ ahead: fc.nat({ max: 99 }), behind: fc.nat({ max: 99 }) }),
          fc.constant({ ahead: 0, behind: 0, gone: true }),
        ),
      }),
      { nil: undefined },
    ),
    worktree: fc.option(fc.constantFrom('/repo', '/work trees/wt 1', 'C:\\Users\\dev\\wt'), {
      nil: undefined,
    }),
  })
  .map(({ name, oid, tag, upstream, worktree }): Ref => {
    const isBranch = name.startsWith('refs/heads/');
    const isTag = name.startsWith('refs/tags/');
    const peeled: Oid | undefined = isTag ? tag : undefined;
    return {
      name,
      oid,
      objectType: peeled === undefined ? 'commit' : 'tag',
      ...(peeled === undefined ? {} : { peeled }),
      isHead: false,
      ...(isBranch && upstream !== undefined
        ? {
            // `refs/remotes/<remote>/<valid component>` is a valid RefName.
            upstream: `refs/remotes/${upstream.remote}/${upstream.branch}` as RefName,
            upstreamRemote: upstream.remote,
            track: upstream.track,
          }
        : {}),
      ...(isBranch && worktree !== undefined ? { worktreePath: worktree } : {}),
    };
  });

/**
 * Outputs of up to `maxRefs` refs (unique names, sorted by name as `for-each-ref` sorts them),
 * at most one of them HEAD, rendered with `spec` (default {@link defaultForEachRefSpec}).
 */
export function arbForEachRefOutput(
  o: { readonly spec?: ForEachRefSpec; readonly maxRefs?: number } = {},
): fc.Arbitrary<ForEachRefOutput> {
  const spec = o.spec ?? defaultForEachRefSpec;
  return fc
    .tuple(
      fc.uniqueArray(arbRef, { maxLength: o.maxRefs ?? 10, selector: (r) => r.name }),
      fc.nat(),
    )
    .map(([refs, headPick]): ForEachRefOutput => {
      const sorted = refs.slice().sort((a, b) => (a.name < b.name ? -1 : a.name > b.name ? 1 : 0));
      const branches = sorted.filter((r) => r.name.startsWith('refs/heads/'));
      const head = branches.length === 0 ? undefined : branches[headPick % branches.length];
      const final = sorted.map((r) => (r === head ? { ...r, isHead: true } : r));
      return {
        bytes: renderForEachRef(final, spec),
        spec,
        refs: final.map((r) => expectationOf(r, spec)),
      };
    });
}
