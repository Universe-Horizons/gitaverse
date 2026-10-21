/**
 * Arbitraries for `git status --porcelain=v2 --branch [--show-stash] [-z]` output, each with the
 * records a correct parser must produce (git-status(1), "Porcelain Format Version 2").
 *
 * Expectation conventions (what the arbitraries assume of a parser):
 * - `StatusEntry.path` is the path decoded as UTF-8 (U+FFFD for invalid bytes, `pathLossy`);
 * - unmerged entries map `m1`/`m2`/`mW` to `modes.head`/`modes.index`/`modes.worktree`;
 * - untracked and ignored entries have `index === worktree === '?'` (or `'!'`) and `000000` modes;
 * - `# branch.upstream <u>` becomes `upstream.ref = refs/remotes/<u>` (always with `branch.ab`).
 */
import * as fc from 'fast-check';

import {
  conflictKinds,
  type ConflictKind,
  type HeadState,
  type ObjectFormat,
  type RefName,
  type RepoRelativePath,
  type StatusCode,
  type StatusEntry,
  type StatusModes,
  type SubmoduleStatus,
  type WorkingTreeStatus,
} from '@git-averse/domain';
import { assertNever } from '@git-averse/kernel';

import { concatBytes, decodeStrict, decodeLossy, utf8 } from '../internal/bytes.js';

import { arbRepoRelativePath, cquotePath } from './paths.js';
import { arbOid, arbRefFragment } from './primitives.js';

/** Kinds of porcelain-v2 entry lines. */
export type PorcelainV2Kind = 'ordinary' | 'renamed' | 'unmerged' | 'untracked' | 'ignored';

/** One generated entry: the raw fields git prints and the record a parser must produce. */
export interface PorcelainV2Record {
  readonly kind: PorcelainV2Kind;
  /** `XY` (two status letters); `??` / `!!` for untracked / ignored. */
  readonly xy: string;
  /** `N...` or `S<c><m><u>`; absent for untracked/ignored. */
  readonly sub?: string;
  /** Octal modes in print order (`mH mI mW`, or `m1 m2 m3 mW` for unmerged). */
  readonly modes: readonly string[];
  /** Object ids in print order (`hH hI`, or `h1 h2 h3`). */
  readonly oids: readonly string[];
  /** `R<score>` / `C<score>` of renamed entries. */
  readonly score?: string;
  readonly path: Uint8Array;
  readonly origPath?: Uint8Array;
  readonly entry: StatusEntry;
}

const conflictCodes: Readonly<Record<ConflictKind, string>> = {
  bothDeleted: 'DD',
  addedByUs: 'AU',
  deletedByThem: 'UD',
  addedByThem: 'UA',
  deletedByUs: 'DU',
  bothAdded: 'AA',
  bothModified: 'UU',
};

const fileModes = ['100644', '100755', '120000'] as const;

function asPath(bytes: Uint8Array): { readonly path: RepoRelativePath; readonly lossy: boolean } {
  const strict = decodeStrict(bytes);
  // Generated paths never contain NUL, '.'/'..' segments or empty segments; lossy decoding keeps that.
  return { path: (strict ?? decodeLossy(bytes)) as RepoRelativePath, lossy: strict === undefined };
}

const arbPathBytes = (unicode: boolean): fc.Arbitrary<Uint8Array> =>
  unicode
    ? fc.oneof(
        arbRepoRelativePath().map((p) => utf8(p)),
        arbRepoRelativePath({ allowInvalidUtf8: true }),
      )
    : arbRepoRelativePath().map((p) => utf8(p));

const arbSub: fc.Arbitrary<{ readonly text: string; readonly status?: SubmoduleStatus }> = fc.oneof(
  { weight: 4, arbitrary: fc.constant({ text: 'N...' }) },
  {
    weight: 1,
    arbitrary: fc.tuple(fc.boolean(), fc.boolean(), fc.boolean()).map(([c, m, u]) => ({
      text: `S${c ? 'C' : '.'}${m ? 'M' : '.'}${u ? 'U' : '.'}`,
      status: { commitChanged: c, trackedChanges: m, untrackedChanges: u },
    })),
  },
);

/** Options of the status arbitraries. */
export interface StatusArbOptions {
  readonly objectFormat?: ObjectFormat;
  /** Include paths with invalid UTF-8 (default true). */
  readonly invalidUtf8?: boolean;
}

function code(c: string): StatusCode {
  // Callers pass letters from the porcelain alphabet only.
  return c as StatusCode;
}

/** One porcelain-v2 entry of any kind. */
export function arbPorcelainV2Entry(o: StatusArbOptions = {}): fc.Arbitrary<PorcelainV2Record> {
  const format = o.objectFormat ?? 'sha1';
  const zero = '0'.repeat(format === 'sha1' ? 40 : 64);
  const oid = arbOid(format);
  const path = arbPathBytes(o.invalidUtf8 !== false);

  const ordinary = fc
    .record({
      x: fc.constantFrom('.', 'M', 'T', 'A', 'D'),
      y: fc.constantFrom('.', 'M', 'T', 'D'),
      sub: arbSub,
      mode: fc.constantFrom(...fileModes),
      hH: oid,
      hI: oid,
      path,
    })
    .filter((r) => !(r.x === '.' && r.y === '.') && !(r.x === 'D' && r.y !== '.'))
    .map((r): PorcelainV2Record => {
      const mode = r.sub.status === undefined ? r.mode : '160000';
      const mH = r.x === 'A' ? '000000' : mode;
      const mI = r.x === 'D' ? '000000' : mode;
      const mW = r.x === 'D' || r.y === 'D' ? '000000' : mode;
      const hH = r.x === 'A' ? zero : r.hH;
      // An unchanged index column means the index holds HEAD's blob.
      const hI = r.x === 'D' ? zero : r.x === '.' ? hH : r.hI;
      const p = asPath(r.path);
      return {
        kind: 'ordinary',
        xy: `${r.x}${r.y}`,
        sub: r.sub.text,
        modes: [mH, mI, mW],
        oids: [hH, hI],
        path: r.path,
        entry: entryOf(
          p,
          code(r.x),
          code(r.y),
          { head: mH, index: mI, worktree: mW },
          r.sub.status,
        ),
      };
    });

  const renamed = fc
    .record({
      x: fc.constantFrom('R', 'C'),
      y: fc.constantFrom('.', 'M', 'T', 'D'),
      score: fc.integer({ min: 0, max: 100 }),
      mode: fc.constantFrom(...fileModes),
      hH: oid,
      hI: oid,
      path,
      orig: path,
    })
    .filter((r) => !bytesSame(r.path, r.orig))
    .map((r): PorcelainV2Record => {
      const mW = r.y === 'D' ? '000000' : r.mode;
      const p = asPath(r.path);
      const op = asPath(r.orig);
      const entry = entryOf(p, code(r.x), code(r.y), { head: r.mode, index: r.mode, worktree: mW });
      return {
        kind: 'renamed',
        xy: `${r.x}${r.y}`,
        sub: 'N...',
        modes: [r.mode, r.mode, mW],
        oids: [r.hH, r.hI],
        score: `${r.x}${String(r.score)}`,
        path: r.path,
        origPath: r.orig,
        entry: { ...entry, origPath: op.path, pathLossy: p.lossy || op.lossy },
      };
    });

  const unmerged = fc
    .record({
      kind: fc.constantFrom(...conflictKinds),
      mode: fc.constantFrom(...fileModes),
      h1: oid,
      h2: oid,
      h3: oid,
      path,
    })
    .map((r): PorcelainV2Record => {
      const xy = conflictCodes[r.kind];
      // Stage 1 is missing for "added" conflicts, stage 2/3 for "deleted by us/them".
      const m1 = xy === 'AU' || xy === 'UA' || xy === 'AA' ? '000000' : r.mode;
      const m2 = xy === 'DU' || xy === 'DD' ? '000000' : r.mode;
      const m3 = xy === 'UD' || xy === 'DD' ? '000000' : r.mode;
      const mW = xy === 'DD' ? '000000' : r.mode;
      const p = asPath(r.path);
      const e = entryOf(p, code(xy.charAt(0)), code(xy.charAt(1)), {
        head: m1,
        index: m2,
        worktree: mW,
      });
      return {
        kind: 'unmerged',
        xy,
        sub: 'N...',
        modes: [m1, m2, m3, mW],
        oids: [
          m1 === '000000' ? zero : r.h1,
          m2 === '000000' ? zero : r.h2,
          m3 === '000000' ? zero : r.h3,
        ],
        path: r.path,
        entry: { ...e, conflict: r.kind },
      };
    });

  const other = (kind: 'untracked' | 'ignored', mark: '?' | '!'): fc.Arbitrary<PorcelainV2Record> =>
    path.map((bytes): PorcelainV2Record => {
      const p = asPath(bytes);
      const none = { head: '000000', index: '000000', worktree: '000000' };
      return {
        kind,
        xy: `${mark}${mark}`,
        modes: [],
        oids: [],
        path: bytes,
        entry: entryOf(p, mark, mark, none),
      };
    });

  return fc.oneof(
    { weight: 4, arbitrary: ordinary },
    { weight: 2, arbitrary: renamed },
    { weight: 2, arbitrary: unmerged },
    { weight: 2, arbitrary: other('untracked', '?') },
    { weight: 1, arbitrary: other('ignored', '!') },
  );
}

function bytesSame(a: Uint8Array, b: Uint8Array): boolean {
  return a.length === b.length && a.every((x, i) => x === b[i]);
}

function entryOf(
  p: { readonly path: RepoRelativePath; readonly lossy: boolean },
  index: StatusCode,
  worktree: StatusCode,
  modes: StatusModes,
  submodule?: SubmoduleStatus,
): StatusEntry {
  return {
    path: p.path,
    index,
    worktree,
    ...(submodule === undefined ? {} : { submodule }),
    modes,
    pathLossy: p.lossy,
  };
}

/**
 * Renders one entry. With `nul` (`-z`) paths are raw and a rename's paths are separated by NUL;
 * otherwise paths are C-quoted when needed and separated by TAB. The terminator is included.
 */
export function renderPorcelainV2Entry(r: PorcelainV2Record, nul: boolean): Uint8Array {
  const term = new Uint8Array([nul ? 0 : 0x0a]);
  const pathBytes = (b: Uint8Array): Uint8Array => (nul ? b : utf8(cquotePath(b)));
  const head = (s: string): Uint8Array => utf8(s);
  switch (r.kind) {
    case 'ordinary':
      return concatBytes([
        head(`1 ${r.xy} ${r.sub ?? 'N...'} ${r.modes.join(' ')} ${r.oids.join(' ')} `),
        pathBytes(r.path),
        term,
      ]);
    case 'renamed':
      return concatBytes([
        head(
          `2 ${r.xy} ${r.sub ?? 'N...'} ${r.modes.join(' ')} ${r.oids.join(' ')} ${r.score ?? 'R100'} `,
        ),
        pathBytes(r.path),
        new Uint8Array([nul ? 0 : 0x09]),
        pathBytes(r.origPath ?? new Uint8Array(0)),
        term,
      ]);
    case 'unmerged':
      return concatBytes([
        head(`u ${r.xy} ${r.sub ?? 'N...'} ${r.modes.join(' ')} ${r.oids.join(' ')} `),
        pathBytes(r.path),
        term,
      ]);
    case 'untracked':
      return concatBytes([head('? '), pathBytes(r.path), term]);
    case 'ignored':
      return concatBytes([head('! '), pathBytes(r.path), term]);
    default:
      return assertNever(r.kind);
  }
}

/** The header-derived part of a status a parser must produce. */
export type StatusV2Expectation = Pick<WorkingTreeStatus, 'head' | 'entries'> &
  Partial<Pick<WorkingTreeStatus, 'upstream' | 'stashCount'>>;

/** A complete generated status output. */
export interface StatusV2Output {
  readonly bytes: Uint8Array;
  /** Rendered with `-z`. */
  readonly nul: boolean;
  readonly headers: readonly string[];
  readonly records: readonly PorcelainV2Record[];
  readonly expected: StatusV2Expectation;
}

/** Options of {@link arbStatusV2Output}. */
export interface StatusV2OutputOptions extends StatusArbOptions {
  /** Force `-z` (true) or line mode (false); random when absent. */
  readonly nul?: boolean;
  readonly maxEntries?: number;
}

function compareBytes(a: Uint8Array, b: Uint8Array): number {
  const n = Math.min(a.length, b.length);
  for (let i = 0; i < n; i++) {
    const d = (a[i] ?? 0) - (b[i] ?? 0);
    if (d !== 0) return d;
  }
  return a.length - b.length;
}

/**
 * Full `--porcelain=v2 --branch --show-stash` outputs: headers (born, unborn `(initial)` and
 * detached HEADs, optional upstream with `branch.ab`, optional `# stash`), then changed entries
 * sorted by path, untracked, and ignored entries. Paths are unique.
 */
export function arbStatusV2Output(o: StatusV2OutputOptions = {}): fc.Arbitrary<StatusV2Output> {
  const format = o.objectFormat ?? 'sha1';
  const head = fc.oneof(
    fc.record({ kind: fc.constant('branch' as const), name: arbRefFragment, oid: arbOid(format) }),
    fc.record({ kind: fc.constant('unborn' as const), name: arbRefFragment }),
    fc.record({ kind: fc.constant('detached' as const), oid: arbOid(format) }),
  );
  const upstream = fc.option(
    fc.record({ name: arbRefFragment, ahead: fc.nat({ max: 50 }), behind: fc.nat({ max: 50 }) }),
    { nil: undefined },
  );
  return fc
    .record({
      head,
      upstream,
      stash: fc.option(fc.integer({ min: 1, max: 30 }), { nil: undefined }),
      records: fc.uniqueArray(arbPorcelainV2Entry(o), {
        maxLength: o.maxEntries ?? 12,
        selector: (r) => Array.from(r.path).join(','),
      }),
      nul: o.nul === undefined ? fc.boolean() : fc.constant(o.nul),
    })
    .map((g): StatusV2Output => {
      const headers: string[] = [];
      let headState: HeadState;
      // Generated names are valid components, so `refs/heads/<name>` is a valid RefName.
      const branchRef = (name: string): RefName => `refs/heads/${name}` as RefName;
      if (g.head.kind === 'branch') {
        headers.push(`# branch.oid ${g.head.oid}`, `# branch.head ${g.head.name}`);
        headState = { kind: 'branch', ref: branchRef(g.head.name), oid: g.head.oid };
      } else if (g.head.kind === 'unborn') {
        headers.push('# branch.oid (initial)', `# branch.head ${g.head.name}`);
        headState = { kind: 'unborn', ref: branchRef(g.head.name) };
      } else {
        headers.push(`# branch.oid ${g.head.oid}`, '# branch.head (detached)');
        headState = { kind: 'detached', oid: g.head.oid };
      }
      const up = g.head.kind === 'detached' ? undefined : g.upstream;
      if (up !== undefined) {
        headers.push(
          `# branch.upstream origin/${up.name}`,
          `# branch.ab +${String(up.ahead)} -${String(up.behind)}`,
        );
      }
      if (g.stash !== undefined) headers.push(`# stash ${String(g.stash)}`);
      const rank = (k: PorcelainV2Kind): number =>
        k === 'untracked' ? 1 : k === 'ignored' ? 2 : 0;
      const records = g.records
        .slice()
        .sort((a, b) => rank(a.kind) - rank(b.kind) || compareBytes(a.path, b.path));
      const term = g.nul ? '\0' : '\n';
      const bytes = concatBytes([
        utf8(headers.map((h) => `${h}${term}`).join('')),
        ...records.map((r) => renderPorcelainV2Entry(r, g.nul)),
      ]);
      const expected: StatusV2Expectation = {
        head: headState,
        entries: records.map((r) => r.entry),
        ...(up === undefined
          ? {}
          : {
              upstream: {
                // origin/<valid component> under refs/remotes/ is a valid RefName.
                ref: `refs/remotes/origin/${up.name}` as RefName,
                ahead: up.ahead,
                behind: up.behind,
              },
            }),
        ...(g.stash === undefined ? {} : { stashCount: g.stash }),
      };
      return { bytes, nul: g.nul, headers, records, expected };
    });
}
