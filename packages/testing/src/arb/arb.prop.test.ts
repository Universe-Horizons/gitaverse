/**
 * Properties of the arbitraries themselves: every generated value is valid and its expectation
 * matches its bytes. The status and for-each-ref outputs are checked with small reference
 * decoders written here from git's documentation (this package may not import the production
 * parsers; `git-cli-parsers` checks its own parsers against these arbitraries).
 */
import * as fc from 'fast-check';
import { describe, expect, it } from 'vitest';

import {
  changeAreas,
  parseRefName,
  parseRepoRelativePath,
  type ConflictKind,
  type Ref,
  type RefName,
  type StatusEntry,
  type WorkingTreeStatus,
} from '@git-averse/domain';

import { bytesEqual, concatBytes, decodeLossy, decodeStrict, utf8 } from '../internal/bytes.js';
import { CommitIndex } from '../read-model/commit-index.js';

import {
  arb,
  arbBranchName,
  arbModelCommand,
  arbSimplePath,
  cquotePath,
  dagOid,
  dagToCommits,
  needsCQuote,
  renderForEachRef,
  type ForEachRefSpec,
  type StatusV2Expectation,
} from './index.js';

// --- reference decoders --------------------------------------------------------------------

const unescape: Readonly<Record<string, number>> = {
  a: 0x07,
  b: 0x08,
  t: 0x09,
  n: 0x0a,
  v: 0x0b,
  f: 0x0c,
  r: 0x0d,
  '"': 0x22,
  '\\': 0x5c,
};

/** Inverse of git's `quote_c_style`: the raw bytes of a possibly quoted path. */
function cunquote(text: string): Uint8Array {
  if (!text.startsWith('"')) return utf8(text);
  expect(text.endsWith('"') && text.length >= 2).toBe(true);
  const body = text.slice(1, -1);
  const out: number[] = [];
  for (let i = 0; i < body.length; i++) {
    const ch = body.charAt(i);
    if (ch !== '\\') {
      out.push(...utf8(ch));
      continue;
    }
    const next = body.charAt(i + 1);
    const simple = unescape[next];
    if (simple !== undefined) {
      out.push(simple);
      i++;
    } else {
      expect(/^[0-3][0-7]{2}$/.test(body.slice(i + 1, i + 4))).toBe(true);
      out.push(Number.parseInt(body.slice(i + 1, i + 4), 8));
      i += 3;
    }
  }
  return new Uint8Array(out);
}

function splitBytes(bytes: Uint8Array, sep: number): Uint8Array[] {
  const out: Uint8Array[] = [];
  let start = 0;
  for (let i = 0; i < bytes.length; i++) {
    if (bytes[i] === sep) {
      out.push(bytes.subarray(start, i));
      start = i + 1;
    }
  }
  out.push(bytes.subarray(start));
  return out;
}

/** Splits `rec` (bytes) after the `n`-th space: the first n fields and the remainder. */
function fieldsThenRest(rec: Uint8Array, n: number): { fields: string[]; rest: Uint8Array } {
  const fields: string[] = [];
  let start = 0;
  for (let i = 0; i < rec.length && fields.length < n; i++) {
    if (rec[i] === 0x20) {
      fields.push(decodeLossy(rec.subarray(start, i)));
      start = i + 1;
    }
  }
  return { fields, rest: rec.subarray(start) };
}

const conflictByXy: Readonly<Record<string, ConflictKind>> = {
  DD: 'bothDeleted',
  AU: 'addedByUs',
  UD: 'deletedByThem',
  UA: 'addedByThem',
  DU: 'deletedByUs',
  AA: 'bothAdded',
  UU: 'bothModified',
};

/** A reference reading of `git status --porcelain=v2 --branch --show-stash [-z]`. */
function decodeStatusV2(bytes: Uint8Array, nul: boolean): StatusV2Expectation {
  const records = splitBytes(bytes, nul ? 0 : 0x0a);
  expect(records.pop()?.length).toBe(0);
  const pathOf = (raw: Uint8Array): { path: string; lossy: boolean } => {
    const b = nul ? raw : cunquote(decodeStrict(raw) ?? '');
    const strict = decodeStrict(b);
    return { path: strict ?? decodeLossy(b), lossy: strict === undefined };
  };
  let head: WorkingTreeStatus['head'] = { kind: 'unborn' };
  let oid: string | undefined;
  let branch: string | undefined;
  let upstream: string | undefined;
  let ab: { ahead: number; behind: number } | undefined;
  let stash: number | undefined;
  const entries: StatusEntry[] = [];
  for (let i = 0; i < records.length; i++) {
    const rec = records[i] ?? new Uint8Array();
    const kind = String.fromCharCode(rec[0] ?? 0);
    if (kind === '#') {
      const line = decodeLossy(rec);
      const [, key, value = ''] = /^# (\S+) (.*)$/.exec(line) ?? [];
      if (key === 'branch.oid') oid = value;
      else if (key === 'branch.head') branch = value;
      else if (key === 'branch.upstream') upstream = value;
      else if (key === 'branch.ab') {
        const m = /^\+(\d+) -(\d+)$/.exec(value);
        ab = { ahead: Number(m?.[1]), behind: Number(m?.[2]) };
      } else if (key === 'stash') stash = Number(value);
      continue;
    }
    const entry = (
      fields: readonly string[],
      p: { path: string; lossy: boolean },
      modes: StatusEntry['modes'],
    ): StatusEntry => {
      const xy = fields[1] ?? '';
      const sub = fields[2] ?? 'N...';
      return {
        // The decoded path is what the expectation holds; it is compared, not trusted.
        path: p.path as StatusEntry['path'],
        // The letters come from git's porcelain alphabet.
        index: xy.charAt(0) as StatusEntry['index'],
        // The letters come from git's porcelain alphabet.
        worktree: xy.charAt(1) as StatusEntry['worktree'],
        ...(sub.startsWith('S')
          ? {
              submodule: {
                commitChanged: sub.charAt(1) === 'C',
                trackedChanges: sub.charAt(2) === 'M',
                untrackedChanges: sub.charAt(3) === 'U',
              },
            }
          : {}),
        modes,
        pathLossy: p.lossy,
      };
    };
    if (kind === '1') {
      const { fields, rest } = fieldsThenRest(rec, 8);
      entries.push(
        entry(fields, pathOf(rest), {
          head: fields[3] ?? '',
          index: fields[4] ?? '',
          worktree: fields[5] ?? '',
        }),
      );
    } else if (kind === '2') {
      const { fields, rest } = fieldsThenRest(rec, 9);
      let pathBytes: Uint8Array;
      let origBytes: Uint8Array;
      if (nul) {
        pathBytes = rest;
        origBytes = records[++i] ?? new Uint8Array();
      } else {
        const parts = splitBytes(rest, 0x09);
        expect(parts).toHaveLength(2);
        pathBytes = parts[0] ?? new Uint8Array();
        origBytes = parts[1] ?? new Uint8Array();
      }
      const p = pathOf(pathBytes);
      const o = pathOf(origBytes);
      const e = entry(fields, p, {
        head: fields[3] ?? '',
        index: fields[4] ?? '',
        worktree: fields[5] ?? '',
      });
      expect(/^[RC]\d+$/.test(fields[8] ?? '')).toBe(true);
      // Decoded the same way as `path`.
      entries.push({
        ...e,
        origPath: o.path as StatusEntry['path'],
        pathLossy: p.lossy || o.lossy,
      });
    } else if (kind === 'u') {
      const { fields, rest } = fieldsThenRest(rec, 10);
      const e = entry(fields, pathOf(rest), {
        head: fields[3] ?? '',
        index: fields[4] ?? '',
        worktree: fields[6] ?? '',
      });
      const conflict = conflictByXy[fields[1] ?? ''];
      expect(conflict).toBeDefined();
      entries.push({ ...e, ...(conflict === undefined ? {} : { conflict }) });
    } else if (kind === '?' || kind === '!') {
      const p = pathOf(rec.subarray(2));
      entries.push(
        entry(['', `${kind}${kind}`], p, { head: '000000', index: '000000', worktree: '000000' }),
      );
    } else {
      throw new Error(`unknown record ${JSON.stringify(decodeLossy(rec))}`);
    }
  }
  // Names in headers are valid ref components; the expectation compares them.
  const ref = (name: string): RefName => `refs/heads/${name}` as RefName;
  if (branch === '(detached)')
    head = { kind: 'detached', ...(oid === undefined ? {} : { oid: oid as never }) };
  else if (oid === '(initial)') head = { kind: 'unborn', ref: ref(branch ?? '') };
  else
    head = {
      kind: 'branch',
      ref: ref(branch ?? ''),
      ...(oid === undefined ? {} : { oid: oid as never }),
    };
  return {
    head,
    entries,
    ...(upstream === undefined || ab === undefined
      ? {}
      : // `origin/<component>` under refs/remotes/ is what the expectation holds.
        { upstream: { ref: `refs/remotes/${upstream}` as RefName, ...ab } }),
    ...(stash === undefined ? {} : { stashCount: stash }),
  };
}

/** A reference reading of `for-each-ref` output framed by `spec`. */
function decodeForEachRef(bytes: Uint8Array, spec: ForEachRefSpec): Ref[] {
  const text = new TextDecoder().decode(bytes);
  if (text === '') return [];
  expect(text.endsWith(spec.recordSep)).toBe(true);
  return text
    .slice(0, -spec.recordSep.length)
    .split(spec.recordSep)
    .map((line) => {
      const values = line.split(spec.fieldSep);
      expect(values).toHaveLength(spec.fields.length);
      const get = (f: ForEachRefSpec['fields'][number]): string | undefined => {
        const i = spec.fields.indexOf(f);
        return i < 0 ? undefined : values[i];
      };
      const nonEmpty = (s: string | undefined): string | undefined => (s === '' ? undefined : s);
      const track = nonEmpty(get('upstream:track'));
      const peeled = nonEmpty(get('*objectname'));
      const upstream = nonEmpty(get('upstream'));
      const remote = nonEmpty(get('upstream:remotename'));
      const wt = nonEmpty(get('worktreepath'));
      const parsedTrack =
        track === undefined
          ? undefined
          : track === '[gone]'
            ? { ahead: 0, behind: 0, gone: true }
            : {
                ahead: Number(/ahead (\d+)/.exec(track)?.[1] ?? 0),
                behind: Number(/behind (\d+)/.exec(track)?.[1] ?? 0),
              };
      // Values come from the generated refs and are compared with them.
      return {
        name: get('refname') as RefName,
        oid: get('objectname') as Ref['oid'],
        objectType: get('objecttype') as Ref['objectType'],
        isHead: get('HEAD') === '*',
        ...(peeled === undefined ? {} : { peeled: peeled as Ref['oid'] }),
        ...(upstream === undefined ? {} : { upstream: upstream as RefName }),
        ...(remote === undefined ? {} : { upstreamRemote: remote }),
        ...(parsedTrack === undefined ? {} : { track: parsedTrack }),
        ...(wt === undefined ? {} : { worktreePath: wt }),
      };
    });
}

// --- properties ----------------------------------------------------------------------------

describe('arb primitives', () => {
  it('arb.oid yields lower-case hex of the format length', () => {
    fc.assert(
      fc.property(arb.oid('sha1'), arb.oid('sha256'), arb.oid('any'), arb.oid(), (a, b, c, d) => {
        expect(a).toMatch(/^[0-9a-f]{40}$/);
        expect(b).toMatch(/^[0-9a-f]{64}$/);
        expect(c).toMatch(/^([0-9a-f]{40}|[0-9a-f]{64})$/);
        expect(d).toHaveLength(40);
      }),
    );
  });

  it('arb.refName passes parseRefName', () => {
    fc.assert(
      fc.property(arb.refName, (name) => {
        const r = parseRefName(name);
        expect(r.ok, name).toBe(true);
        expect(name.startsWith('refs/')).toBe(true);
      }),
      { numRuns: 500 },
    );
  });

  it('arb.refFragment is one valid component that never starts with "-"', () => {
    fc.assert(
      fc.property(arb.refFragment, (c) => {
        expect(c).not.toContain('/');
        expect(c.startsWith('-')).toBe(false);
        expect(parseRefName(`refs/heads/${c}`).ok).toBe(true);
      }),
      { numRuns: 300 },
    );
  });

  it('arbBranchName yields refs/heads/ names', () => {
    fc.assert(
      fc.property(arbBranchName, (n) => {
        expect(n.startsWith('refs/heads/')).toBe(true);
        expect(parseRefName(n).ok).toBe(true);
      }),
    );
  });

  it('arb.generations has every change area', () => {
    fc.assert(
      fc.property(arb.generations(5), (g) => {
        expect(Object.keys(g).sort()).toEqual([...changeAreas].sort());
        for (const v of Object.values(g)) {
          expect(v).toBeGreaterThanOrEqual(0);
          expect(v).toBeLessThanOrEqual(5);
        }
      }),
    );
  });
});

describe('arb paths and cquote', () => {
  it('arb.repoRelativePath passes parseRepoRelativePath unchanged', () => {
    fc.assert(
      fc.property(arb.repoRelativePath(), (p) => {
        expect(p).not.toContain('\0');
        const r = parseRepoRelativePath(p);
        expect(r.ok ? r.value : undefined).toBe(p);
      }),
      { numRuns: 300 },
    );
  });

  it('arb.repoRelativePath with invalid UTF-8 round-trips through cquote', () => {
    let sawInvalid = false;
    fc.assert(
      fc.property(arb.repoRelativePath({ allowInvalidUtf8: true }), (bytes) => {
        expect(bytes.includes(0)).toBe(false);
        if (decodeStrict(bytes) === undefined) sawInvalid = true;
        const quoted = cquotePath(bytes);
        expect(quoted.startsWith('"')).toBe(needsCQuote(bytes));
        expect(bytesEqual(cunquote(quoted), bytes)).toBe(true);
      }),
      { numRuns: 500 },
    );
    expect(sawInvalid).toBe(true);
  });

  it('cquote round-trips text paths with every special character', () => {
    fc.assert(
      fc.property(arb.repoRelativePath({ maxDepth: 6 }), (p) => {
        expect(new TextDecoder().decode(cunquote(cquotePath(p)))).toBe(p);
      }),
      { numRuns: 300 },
    );
  });

  it('cquote matches git for known cases', () => {
    expect(cquotePath('plain/path.txt')).toBe('plain/path.txt');
    expect(cquotePath('with space.txt')).toBe('with space.txt');
    expect(cquotePath('tab\there')).toBe('"tab\\there"');
    expect(cquotePath('nl\nq"b\\')).toBe('"nl\\nq\\"b\\\\"');
    expect(cquotePath('é')).toBe('"\\303\\251"');
    expect(cquotePath(new Uint8Array([0x61, 0x01, 0x7f, 0xff]))).toBe('"a\\001\\177\\377"');
    expect(cquotePath('\u0007\b\v\f\r')).toBe('"\\a\\b\\v\\f\\r"');
  });

  it('arbSimplePath is plain ASCII', () => {
    fc.assert(
      fc.property(arbSimplePath, (p) => {
        expect(p).toMatch(/^[a-z0-9_-]+(\/[a-z0-9_-]+)*$/);
        expect(needsCQuote(utf8(p))).toBe(false);
      }),
    );
  });
});

describe('arb status', () => {
  it('arb.statusV2Output decodes to its expectation (line and -z modes)', () => {
    fc.assert(
      fc.property(arb.statusV2Output(), (out) => {
        expect(decodeStatusV2(out.bytes, out.nul)).toEqual(out.expected);
      }),
      { numRuns: 300 },
    );
  });

  it('arb.statusV2Output with sha256, forced modes and no invalid UTF-8', () => {
    fc.assert(
      fc.property(
        arb.statusV2Output({
          objectFormat: 'sha256',
          nul: true,
          invalidUtf8: false,
          maxEntries: 4,
        }),
        arb.statusV2Output({ nul: false }),
        (z, lines) => {
          expect(z.nul).toBe(true);
          expect(lines.nul).toBe(false);
          expect(z.expected.entries.length).toBeLessThanOrEqual(4);
          expect(z.expected.entries.every((e) => !e.pathLossy)).toBe(true);
          expect(decodeStatusV2(z.bytes, true)).toEqual(z.expected);
          expect(decodeStatusV2(lines.bytes, false)).toEqual(lines.expected);
        },
      ),
    );
  });

  it('an unchanged index column carries the HEAD blob id, as git prints it', () => {
    fc.assert(
      fc.property(arb.porcelainV2Entry(), (r) => {
        if (r.kind === 'ordinary' && r.xy.startsWith('.')) expect(r.oids[1]).toBe(r.oids[0]);
        if (r.kind === 'ordinary' && r.xy.startsWith('A')) expect(r.oids[0]).toMatch(/^0+$/);
        if (r.kind === 'ordinary' && r.xy.startsWith('D')) expect(r.oids[1]).toMatch(/^0+$/);
      }),
      { numRuns: 300 },
    );
  });

  it('entries are sorted (changed, untracked, ignored) with unique paths', () => {
    fc.assert(
      fc.property(arb.statusV2Output(), (out) => {
        const rank = (k: string): number => (k === 'untracked' ? 1 : k === 'ignored' ? 2 : 0);
        const ranks = out.records.map((r) => rank(r.kind));
        expect(ranks).toEqual(ranks.slice().sort((a, b) => a - b));
        const keys = out.records.map((r) => Array.from(r.path).join(','));
        expect(new Set(keys).size).toBe(keys.length);
      }),
    );
  });

  it('arb.porcelainV2Entry produces consistent modes and oids', () => {
    fc.assert(
      fc.property(arb.porcelainV2Entry(), (r) => {
        if (r.kind === 'unmerged') {
          expect(r.modes).toHaveLength(4);
          expect(r.oids).toHaveLength(3);
          expect(r.entry.conflict).toBeDefined();
        } else if (r.kind === 'untracked' || r.kind === 'ignored') {
          expect(r.modes).toEqual([]);
        } else {
          expect(r.modes).toHaveLength(3);
          expect(r.oids).toHaveLength(2);
        }
        if (r.kind === 'renamed') expect(r.entry.origPath).toBeDefined();
      }),
    );
  });

  it('every kind of entry is generated', () => {
    const kinds = new Set<string>();
    fc.assert(
      fc.property(arb.porcelainV2Entry(), (r) => {
        kinds.add(r.kind);
      }),
      { numRuns: 300 },
    );
    expect(kinds).toEqual(new Set(['ordinary', 'renamed', 'unmerged', 'untracked', 'ignored']));
  });
});

describe('arb for-each-ref', () => {
  it('arb.forEachRefOutput decodes to its refs (default framing)', () => {
    fc.assert(
      fc.property(arb.forEachRefOutput(), (out) => {
        expect(decodeForEachRef(out.bytes, out.spec)).toEqual(out.refs);
        expect(out.refs.filter((r) => r.isHead).length).toBeLessThanOrEqual(1);
        const names = out.refs.map((r) => r.name);
        expect(names).toEqual(names.slice().sort());
      }),
      { numRuns: 200 },
    );
  });

  it('a partial field list drops what it cannot express', () => {
    const spec: ForEachRefSpec = {
      fields: ['refname', 'objectname', 'objecttype', 'upstream:track'],
      fieldSep: '\u001f',
      recordSep: '\n',
    };
    fc.assert(
      fc.property(arb.forEachRefOutput({ spec, maxRefs: 5 }), (out) => {
        expect(decodeForEachRef(out.bytes, spec)).toEqual(out.refs);
        expect(out.refs.every((r) => r.upstream === undefined && r.peeled === undefined)).toBe(
          true,
        );
      }),
    );
  });

  it('renderForEachRef renders nothing for no refs', () => {
    expect(renderForEachRef([])).toEqual(new Uint8Array(0));
  });
});

describe('arb.commitDag', () => {
  it('is acyclic with valid, distinct parent indices', () => {
    fc.assert(
      fc.property(arb.commitDag({ maxCommits: 40, octopus: true, crissCross: true }), (dag) => {
        expect(dag.parents[0]).toEqual([]);
        dag.parents.forEach((ps, i) => {
          for (const p of ps) {
            expect(Number.isInteger(p)).toBe(true);
            expect(p).toBeGreaterThanOrEqual(0);
            expect(p).toBeLessThan(i);
          }
          expect(new Set(ps).size).toBe(ps.length);
        });
      }),
      { numRuns: 300 },
    );
  });

  it('respects maxCommits (crissCross adds four commits) and multipleRoots', () => {
    fc.assert(
      fc.property(fc.integer({ min: 1, max: 20 }), fc.boolean(), (max, roots) => {
        fc.assert(
          fc.property(arb.commitDag({ maxCommits: max, multipleRoots: roots }), (dag) => {
            expect(dag.parents.length).toBeLessThanOrEqual(max);
            expect(dag.parents.length).toBeGreaterThanOrEqual(1);
            if (!roots) expect(dag.parents.slice(1).every((ps) => ps.length > 0)).toBe(true);
          }),
          { numRuns: 10 },
        );
      }),
      { numRuns: 20 },
    );
  });

  it('octopus and criss-cross shapes are generated', () => {
    let octopus = false;
    fc.assert(
      fc.property(arb.commitDag({ octopus: true, crissCross: true }), (dag) => {
        if (dag.parents.some((ps) => ps.length > 2)) octopus = true;
        const n = dag.parents.length;
        // The last two commits are merges of the same two parents in swapped order.
        expect(dag.parents[n - 2]).toEqual([n - 4, n - 3]);
        expect(dag.parents[n - 1]).toEqual([n - 3, n - 4]);
      }),
      { numRuns: 200 },
    );
    expect(octopus).toBe(true);
  });

  it('dagToCommits lists children before parents with matching ids', () => {
    fc.assert(
      fc.property(
        arb.commitDag(),
        fc.constantFrom('sha1' as const, 'sha256' as const),
        (dag, f) => {
          const commits = dagToCommits(dag, f);
          expect(commits).toHaveLength(dag.parents.length);
          const pos = new Map(commits.map((c, i) => [c.oid, i]));
          for (const c of commits) {
            for (const p of c.parents)
              expect(pos.get(p) ?? -1).toBeGreaterThan(pos.get(c.oid) ?? -1);
          }
          const index = new CommitIndex(commits);
          const tips = commits.map((c) => c.oid);
          expect(index.walk(tips, [], 'topo')).toHaveLength(commits.length);
          expect(dagOid(0, f)).toHaveLength(f === 'sha1' ? 40 : 64);
        },
      ),
    );
  });
});

describe('arb diffs', () => {
  it('arb.unifiedDiff: hunk line counts match the body and headers match the text', () => {
    fc.assert(
      fc.property(arb.unifiedDiff(), (d) => {
        expect(d.oldText).not.toBe(d.newText);
        let adds = 0;
        let dels = 0;
        for (const h of d.file.hunks) {
          const oldLines = h.lines.filter((l) => l.kind !== 'add').length;
          const newLines = h.lines.filter((l) => l.kind !== 'del').length;
          expect(h.header.oldLines).toBe(oldLines);
          expect(h.header.newLines).toBe(newLines);
          adds += h.lines.filter((l) => l.kind === 'add').length;
          dels += h.lines.filter((l) => l.kind === 'del').length;
        }
        expect(d.file.additions).toBe(adds);
        expect(d.file.deletions).toBe(dels);
        expect(d.text.startsWith(`diff --git a/${d.path} b/${d.path}\n`)).toBe(true);
        expect((d.text.match(/^@@ /gm) ?? []).length).toBe(d.file.hunks.length);
      }),
      { numRuns: 300 },
    );
  });

  it('arb.unifiedDiff: applying the hunks to the old text gives the new text', () => {
    fc.assert(
      fc.property(arb.unifiedDiff({ context: 1 }), (d) => {
        const old = d.oldText === '' ? [] : d.oldText.replace(/\n$/, '').split('\n');
        const out: string[] = [];
        let at = 0;
        for (const h of d.file.hunks) {
          const start = h.header.oldLines === 0 ? h.header.oldStart : h.header.oldStart - 1;
          while (at < start) out.push(old[at++] ?? '');
          for (const l of h.lines) {
            if (l.kind === 'context') {
              expect(l.text).toBe(old[at]);
              out.push(l.text);
              at++;
            } else if (l.kind === 'del') {
              expect(l.text).toBe(old[at]);
              at++;
            } else out.push(l.text);
          }
        }
        while (at < old.length) out.push(old[at++] ?? '');
        const expected = d.newText === '' ? [] : d.newText.replace(/\n$/, '').split('\n');
        expect(out).toEqual(expected);
      }),
      { numRuns: 300 },
    );
  });

  it('arb.unifiedDiff covers additions, deletions, missing final newlines and CRLF lines', () => {
    const seen = new Set<string>();
    fc.assert(
      fc.property(arb.unifiedDiff(), (d) => {
        seen.add(d.file.status);
        if (d.file.noNewlineAtEof.old || d.file.noNewlineAtEof.new) seen.add('noeol');
        if (d.file.eol !== 'lf') seen.add('cr');
      }),
      { numRuns: 400 },
    );
    expect(seen).toEqual(new Set(['A', 'D', 'M', 'noeol', 'cr']));
  });

  it('arb.hunkSelection selects only existing hunks and changed lines', () => {
    fc.assert(
      fc.property(
        arb.unifiedDiff().chain((d) => fc.tuple(fc.constant(d), arb.hunkSelection(d.file))),
        ([d, sel]) => {
          expect(sel.path).toBe(d.path);
          const indices = sel.hunks.map((h) => h.index);
          expect(new Set(indices).size).toBe(indices.length);
          for (const h of sel.hunks) {
            const hunk = d.file.hunks[h.index];
            expect(hunk).toBeDefined();
            for (const i of h.lines ?? []) expect(hunk?.lines[i]?.kind).not.toBe('context');
          }
        },
      ),
    );
  });
});

describe('arb misc', () => {
  it('arb.chunking concatenates back to the bytes', () => {
    fc.assert(
      fc.property(
        fc.uint8Array({ maxLength: 200 }).chain((b) => fc.tuple(fc.constant(b), arb.chunking(b))),
        ([bytes, chunks]) => {
          expect(bytesEqual(concatBytes(chunks), bytes)).toBe(true);
        },
      ),
    );
  });

  it('arb.commandSequence yields well-formed commands', () => {
    fc.assert(
      fc.property(arb.commandSequence(10), (cmds) => {
        expect(cmds.length).toBeLessThanOrEqual(10);
        for (const c of cmds) {
          expect(typeof c.type).toBe('string');
          if (c.type === 'reset') expect([1, 2]).toContain(c.steps);
          if (c.type === 'commit' || c.type === 'stage') {
            expect(Object.keys(c.files).length).toBeGreaterThan(0);
          }
        }
      }),
    );
    const types = new Set<string>();
    fc.assert(
      fc.property(arbModelCommand, (c) => {
        types.add(c.type);
      }),
      { numRuns: 500 },
    );
    expect(types.size).toBe(12);
  });

  it('arb.watcherEvents paths lie under their roots (POSIX and Windows)', () => {
    fc.assert(
      fc.property(
        arb.watcherEvents({ gitDir: 'C:\\r\\.git\\', worktree: 'C:\\r', maxEvents: 5 }),
        arb.watcherEvents(),
        (win, posix) => {
          expect(win.length).toBeLessThanOrEqual(5);
          for (const e of win) {
            const root = e.target === 'gitDir' ? 'C:\\r\\.git\\' : 'C:\\r\\';
            for (const p of e.paths) expect(p.startsWith(root)).toBe(true);
            if (e.target === 'gitDir') for (const p of e.paths) expect(p).not.toContain('/');
            if (e.overflow) expect(e.paths).toEqual([]);
          }
          for (const e of posix) {
            const root = e.target === 'gitDir' ? '/repo/.git/' : '/repo/';
            for (const p of e.paths) expect(p.startsWith(root)).toBe(true);
          }
        },
      ),
    );
  });
});
