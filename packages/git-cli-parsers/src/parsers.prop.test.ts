/**
 * Property tests (P) for the parsers: render/parse round trips, chunk invariance (any chunking,
 * including 1-byte chunks and splits inside multi-byte UTF-8), field-count mismatches that must
 * fail instead of misaligning, C-quoting identities and the streaming UTF-8 decoder.
 */
import * as fc from 'fast-check';
import { describe, expect, it } from 'vitest';

import {
  conflictKinds,
  type ConflictKind,
  type Ref,
  type StatusCode,
  type StatusEntry,
} from '@git-averse/domain';
import type { Result } from '@git-averse/kernel';

import { bytes, feedChunks, splitAt, unwrap, utf8 } from './__fixtures__/bytes.js';
import { batchRows, type GraphRow } from './__fixtures__/views.js';
import { isValidUtf8 } from './internal/utf8.js';

import {
  CatFileBatchParser,
  CommitRecordParser,
  FileHistoryParser,
  ForEachRefParser,
  FormatSpec,
  GraphRecordParser,
  LsFilesParser,
  LsTreeParser,
  StashListParser,
  StatusV2Parser,
  UnifiedDiffParser,
  Utf8StreamDecoder,
  cquotePath,
  unquoteCPath,
  type StreamingParser,
} from './index.js';

// ---------------------------------------------------------------------------------------------
// Arbitraries

const hexOid = (len: 40 | 64 = 40): fc.Arbitrary<string> =>
  fc
    .uint8Array({ minLength: len / 2, maxLength: len / 2 })
    .map((b) => Array.from(b, (x) => x.toString(16).padStart(2, '0')).join(''));

/** Path characters including the troublesome ones (space, TAB, LF, quotes, backslash, unicode). */
const pathChar = fc.constantFrom(
  'a',
  'b',
  'Z',
  '0',
  '-',
  '.',
  ' ',
  '\t',
  '\n',
  '"',
  '\\',
  '#',
  '[',
  'é',
  '日',
  '😀',
);

const segment = fc
  .string({ unit: pathChar, minLength: 1, maxLength: 6 })
  .filter((s) => s !== '.' && s !== '..');

const relPath = fc.array(segment, { minLength: 1, maxLength: 3 }).map((s) => s.join('/'));

/** Text without NUL (names, subjects, messages). */
const text = (maxLength = 12): fc.Arbitrary<string> =>
  fc.string({ unit: 'binary', maxLength }).map((s) => s.replaceAll('\0', ''));

const refSegment = fc.stringMatching(/^[a-z0-9][a-z0-9-]{0,7}$/);

/** Arbitrary chunking of a byte array (cut points), always including some 1-byte pieces. */
const cuts = (maxLength: number): fc.Arbitrary<number[]> =>
  fc.uniqueArray(fc.nat({ max: Math.max(1, maxLength) }), { maxLength: 40 });

function parseChunked<T>(
  make: () => StreamingParser<T>,
  input: Uint8Array,
  at: readonly number[],
): Result<T[]> {
  return feedChunks(make(), splitAt(input, at));
}

function oneShot<T>(make: () => StreamingParser<T>, input: Uint8Array): Result<T[]> {
  return feedChunks(make(), [input]);
}

// ---------------------------------------------------------------------------------------------
// Graph records

const graphRow = (oidLen: 40 | 64): fc.Arbitrary<GraphRow> =>
  fc
    .record({
      oid: hexOid(oidLen),
      parents: fc.array(hexOid(oidLen), { maxLength: 4 }),
      time: fc.nat({ max: 4_000_000_000 }),
      name: text(),
      email: text(),
      subject: text(20),
    })
    .map((r) => ({ ...r, isMerge: r.parents.length >= 2 }));

function renderGraph(rows: readonly GraphRow[]): Uint8Array {
  return bytes(
    ...rows.map((r) =>
      bytes(
        '\x1e',
        r.oid,
        [0],
        r.parents.join(' '),
        [0],
        String(r.time),
        [0],
        r.name,
        [0],
        r.email,
        [0],
        r.subject,
        [0],
      ),
    ),
  );
}

describe('GraphRecordParser properties', () => {
  it('parse(render(rows)) == rows for sha1 and sha256, any batch size', () => {
    fc.assert(
      fc.property(
        fc
          .constantFrom<40 | 64>(40, 64)
          .chain((len) =>
            fc.tuple(
              fc.constant(len),
              fc.array(graphRow(len), { maxLength: 12 }),
              fc.integer({ min: 1, max: 5 }),
            ),
          ),
        ([len, rows, batchSize]) => {
          const oidLen = len === 40 ? 20 : 32;
          const batches = unwrap(
            new GraphRecordParser({ oidLen, batchSize }).parseAll(renderGraph(rows)),
          );
          expect(batchRows(batches)).toEqual(rows);
          expect(batches.every((b) => b.count <= batchSize)).toBe(true);
        },
      ),
    );
  });

  it('is chunk-invariant', () => {
    fc.assert(
      fc.property(
        fc.array(graphRow(40), { maxLength: 6 }).chain((rows) => {
          const input = renderGraph(rows);
          return fc.tuple(fc.constant(input), cuts(input.length));
        }),
        ([input, at]) => {
          const make = () => new GraphRecordParser({ oidLen: 20, batchSize: 2 });
          expect(batchRows(unwrap(parseChunked(make, input, at)))).toEqual(
            batchRows(unwrap(oneShot(make, input))),
          );
        },
      ),
    );
  });
});

// ---------------------------------------------------------------------------------------------
// Field count mismatches

/** The valid fields of one graph record (`FormatSpec.graph`). */
const graphFields: fc.Arbitrary<string[]> = graphRow(40).map((r) => [
  r.oid,
  r.parents.join(' '),
  String(r.time),
  r.name,
  r.email,
  r.subject,
]);

/** The valid fields of one full commit record (`FormatSpec.commitFull`). */
const commitFields = (signatures: boolean): fc.Arbitrary<string[]> =>
  fc
    .tuple(
      hexOid(),
      hexOid(),
      fc.array(hexOid(), { maxLength: 3 }),
      text(),
      text(),
      fc.nat(),
      text(15),
      text(30),
    )
    .map(([h, t, p, n, e, time, s, b]) => [
      h,
      t,
      p.join(' '),
      n,
      e,
      String(time),
      '2024-01-01T00:00:00+02:00',
      n,
      e,
      String(time),
      '2024-01-01T00:00:00-03:30',
      s,
      b,
      ...(signatures ? ['G', 'Signer <s@x>', 'KEYID'] : []),
    ]);

/** The valid fields of one stash record (`FormatSpec.stashList`). */
const stashFields: fc.Arbitrary<string[]> = fc
  .tuple(
    fc.nat({ max: 99 }),
    hexOid(),
    fc.array(hexOid(), { minLength: 2, maxLength: 3 }),
    fc.nat(),
    text(),
  )
  .map(([i, h, p, t, m]) => [`stash@{${String(i)}}`, h, p.join(' '), String(t), m]);

/** Sentinel-framed `-z` records: `RS field NUL ... field NUL` each. */
const renderLog = (records: readonly (readonly string[])[]): Uint8Array =>
  bytes(...records.map((f) => bytes('\x1e', ...f.flatMap((x) => [x, [0]]))));

/** `records` with one field removed from, or `extra` inserted into, the record `which` at `at`. */
function mutateFields(
  records: readonly (readonly string[])[],
  which: number,
  at: number,
  remove: boolean,
): string[][] {
  const out = records.map((r) => [...r]);
  const target = out[which % out.length] ?? [];
  if (remove) target.splice(at % target.length, 1);
  else target.splice(at % (target.length + 1), 0, 'extra');
  return out;
}

describe('field-count mismatch is a ParseError, never a misalignment', () => {
  const parsers: readonly [string, fc.Arbitrary<string[]>, () => StreamingParser<unknown>][] = [
    // One batch per record so the output length equals the record count.
    ['graph', graphFields, () => new GraphRecordParser({ oidLen: 20, batchSize: 1 })],
    ['commit', commitFields(false), () => new CommitRecordParser({ signatures: false })],
    ['commit+signatures', commitFields(true), () => new CommitRecordParser({ signatures: true })],
    ['stash', stashFields, () => new StashListParser()],
  ];

  for (const [name, fields, make] of parsers) {
    it(`${name}: valid records parse; removing or adding one field anywhere fails`, () => {
      fc.assert(
        fc.property(
          fc.array(fields, { minLength: 1, maxLength: 4 }),
          fc.nat(),
          fc.nat(),
          fc.boolean(),
          (records, which, at, remove) => {
            expect(unwrap(oneShot(make, renderLog(records)))).toHaveLength(records.length);
            const mutated = renderLog(mutateFields(records, which, at, remove));
            expect(oneShot(make, mutated).ok).toBe(false);
          },
        ),
      );
    });
  }

  it('for-each-ref: valid records parse; a record with one field more or less fails', () => {
    const atoms = FormatSpec.forEachRef(caps43).atoms;
    const render = (records: readonly (readonly string[])[]): Uint8Array =>
      bytes(...records.map((v) => bytes(...v.flatMap((x) => [x, [0]]), '\x1e\n')));
    fc.assert(
      fc.property(
        fc.array(fc.tuple(refSegment, hexOid()), { minLength: 1, maxLength: 4 }),
        fc.nat(),
        fc.nat(),
        fc.boolean(),
        (refs, which, at, remove) => {
          const records = refs.map(([n, oid]) =>
            atoms.map((a) =>
              a === 'refname'
                ? `refs/heads/${n}`
                : a === 'objectname'
                  ? oid
                  : a === 'objecttype'
                    ? 'commit'
                    : a === 'HEAD'
                      ? ' '
                      : '',
            ),
          );
          const make = () => new ForEachRefParser(atoms);
          expect(unwrap(oneShot(make, render(records)))).toHaveLength(records.length);
          expect(oneShot(make, render(mutateFields(records, which, at, remove))).ok).toBe(false);
        },
      ),
    );
  });
});

// ---------------------------------------------------------------------------------------------
// Status porcelain v2

const caps43 = {
  version: { major: 2, minor: 43, patch: 0, raw: '2.43.0' },
  aheadBehindFormat: true,
};

const mode = fc.constantFrom('000000', '100644', '100755', '120000', '160000');
const ordinaryCode = fc.constantFrom<StatusCode>('.', 'M', 'T', 'A', 'D', 'R', 'C');
const submoduleField = fc.oneof(
  fc.constant('N...'),
  fc
    .tuple(fc.boolean(), fc.boolean(), fc.boolean())
    .map(([c, m, u]) => `S${c ? 'C' : '.'}${m ? 'M' : '.'}${u ? 'U' : '.'}`),
);

const conflictXY: Readonly<Record<ConflictKind, string>> = {
  bothDeleted: 'DD',
  addedByUs: 'AU',
  deletedByThem: 'UD',
  addedByThem: 'UA',
  deletedByUs: 'DU',
  bothAdded: 'AA',
  bothModified: 'UU',
};

interface RenderedEntry {
  readonly tokens: readonly string[];
  readonly entry: StatusEntry;
}

function subOf(field: string): StatusEntry['submodule'] {
  if (field === 'N...') return undefined;
  return {
    commitChanged: field[1] === 'C',
    trackedChanges: field[2] === 'M',
    untrackedChanges: field[3] === 'U',
  };
}

// Paths come out of the parser normalised; the generator only produces normal paths.
const asPath = (p: string): StatusEntry['path'] => p as StatusEntry['path'];

const statusEntry: fc.Arbitrary<RenderedEntry> = fc.oneof(
  fc
    .record({
      x: ordinaryCode,
      y: ordinaryCode,
      sub: submoduleField,
      m: fc.tuple(mode, mode, mode),
      h: fc.tuple(hexOid(), hexOid()),
      path: relPath,
    })
    .map(({ x, y, sub, m, h, path }) => {
      const s = subOf(sub);
      return {
        tokens: [`1 ${x}${y} ${sub} ${m.join(' ')} ${h.join(' ')} ${path}`],
        entry: {
          path: asPath(path),
          index: x,
          worktree: y,
          modes: { head: m[0], index: m[1], worktree: m[2] },
          pathLossy: false,
          ...(s === undefined ? {} : { submodule: s }),
        },
      };
    }),
  fc
    .record({
      x: fc.constantFrom<StatusCode>('R', 'C'),
      y: ordinaryCode,
      score: fc.nat({ max: 100 }),
      h: hexOid(),
      path: relPath,
      orig: relPath,
    })
    .map(({ x, y, score, h, path, orig }) => ({
      tokens: [`2 ${x}${y} N... 100644 100644 100644 ${h} ${h} ${x}${String(score)} ${path}`, orig],
      entry: {
        path: asPath(path),
        origPath: asPath(orig),
        index: x,
        worktree: y,
        modes: { head: '100644', index: '100644', worktree: '100644' },
        pathLossy: false,
      },
    })),
  fc
    .record({
      kind: fc.constantFrom(...conflictKinds),
      m: fc.tuple(mode, mode, mode, mode),
      h: fc.tuple(hexOid(), hexOid(), hexOid()),
      path: relPath,
    })
    .map(({ kind, m, h, path }) => {
      const xy = conflictXY[kind];
      return {
        tokens: [`u ${xy} N... ${m.join(' ')} ${h.join(' ')} ${path}`],
        entry: {
          path: asPath(path),
          // The pair is one of the seven conflict pairs, all made of status letters.
          index: xy[0] as StatusCode,
          worktree: xy[1] as StatusCode,
          modes: { head: m[1], index: m[2], worktree: m[3] },
          conflict: kind,
          pathLossy: false,
        },
      };
    }),
  fc.record({ c: fc.constantFrom<'?' | '!'>('?', '!'), path: relPath }).map(({ c, path }) => ({
    tokens: [`${c} ${path}`],
    entry: {
      path: asPath(path),
      index: c,
      worktree: c,
      modes: { head: '000000', index: '000000', worktree: '000000' },
      pathLossy: false,
    },
  })),
);

describe('StatusV2Parser properties', () => {
  it('parse(render(status)) == status', () => {
    fc.assert(
      fc.property(
        fc.record({
          head: fc.oneof(
            fc.record({ kind: fc.constant('branch' as const), name: refSegment, oid: hexOid() }),
            fc.record({ kind: fc.constant('detached' as const), oid: hexOid() }),
            fc.record({ kind: fc.constant('unborn' as const), name: refSegment }),
          ),
          upstream: fc.option(fc.record({ name: refSegment, ahead: fc.nat(), behind: fc.nat() }), {
            nil: undefined,
          }),
          stash: fc.option(fc.nat(), { nil: undefined }),
          entries: fc.array(statusEntry, { maxLength: 8 }),
        }),
        ({ head, upstream, stash, entries }) => {
          const headers =
            head.kind === 'branch'
              ? [`# branch.oid ${head.oid}`, `# branch.head ${head.name}`]
              : head.kind === 'detached'
                ? [`# branch.oid ${head.oid}`, '# branch.head (detached)']
                : ['# branch.oid (initial)', `# branch.head ${head.name}`];
          if (upstream !== undefined) {
            headers.push(
              `# branch.upstream origin/${upstream.name}`,
              `# branch.ab +${String(upstream.ahead)} -${String(upstream.behind)}`,
            );
          }
          if (stash !== undefined) headers.push(`# stash ${String(stash)}`);
          const input = bytes(
            ...[...headers, ...entries.flatMap((e) => e.tokens)].flatMap((t) => [t, [0]]),
          );
          const r = unwrap(
            new StatusV2Parser().parseAll(input, { untrackedMode: 'all', remotes: ['origin'] }),
          );
          expect(r.entries).toEqual(entries.map((e) => e.entry));
          expect(r.head).toEqual(
            head.kind === 'branch'
              ? { kind: 'branch', ref: `refs/heads/${head.name}`, oid: head.oid }
              : head.kind === 'detached'
                ? { kind: 'detached', oid: head.oid }
                : { kind: 'unborn', ref: `refs/heads/${head.name}` },
          );
          expect(r.upstream).toEqual(
            upstream === undefined
              ? undefined
              : {
                  ref: `refs/remotes/origin/${upstream.name}`,
                  ahead: upstream.ahead,
                  behind: upstream.behind,
                },
          );
          expect(r.stashCount).toBe(stash);
        },
      ),
    );
  });
});

// ---------------------------------------------------------------------------------------------
// for-each-ref

interface RefCase {
  readonly values: Partial<Record<string, string>>;
  readonly ref: Ref;
}

const signature = fc.record({
  name: text(8),
  email: fc.stringMatching(/^[a-z]{1,5}@[a-z]{1,5}$/),
  time: fc.nat({ max: 4_000_000_000 }),
  offsetMinutes: fc.integer({ min: -720, max: 840 }),
});

function rawDate(time: number, offset: number): string {
  const sign = offset < 0 ? '-' : '+';
  const abs = Math.abs(offset);
  return `${String(time)} ${sign}${String(Math.floor(abs / 60)).padStart(2, '0')}${String(abs % 60).padStart(2, '0')}`;
}

const refCase: fc.Arbitrary<RefCase> = fc
  .record({
    kind: fc.constantFrom('heads', 'remotes/origin', 'tags'),
    name: refSegment,
    oid: hexOid(),
    peeled: hexOid(),
    annotated: fc.boolean(),
    isHead: fc.boolean(),
    upstream: fc.option(
      fc.record({
        name: refSegment,
        ahead: fc.nat({ max: 50 }),
        behind: fc.nat({ max: 50 }),
        gone: fc.boolean(),
      }),
      { nil: undefined },
    ),
    worktree: fc.option(
      fc.array(segment, { minLength: 1, maxLength: 3 }).map((s) => `/${s.join('/')}`),
      { nil: undefined },
    ),
    tagger: fc.option(signature, { nil: undefined }),
    subject: text(10).map((s) => s.replaceAll('\n', ' ')),
    body: text(20).map((s) => s.replace(/\n+$/, '')),
    aheadBehind: fc.tuple(fc.nat({ max: 99 }), fc.nat({ max: 99 })),
  })
  .map((g) => {
    const tag = g.kind === 'tags' && g.annotated;
    const values: Record<string, string> = {
      refname: `refs/${g.kind}/${g.name}`,
      objectname: g.oid,
      objecttype: tag ? 'tag' : 'commit',
      '*objectname': tag ? g.peeled : '',
      HEAD: g.isHead ? '*' : ' ',
      'contents:subject': g.subject,
      'contents:body': g.body === '' ? '' : `${g.body}\n`,
      'ahead-behind:HEAD': `${String(g.aheadBehind[0])} ${String(g.aheadBehind[1])}`,
    };
    let ref: Ref = {
      // Built from a valid prefix and a [a-z0-9-] segment.
      name: values['refname'] as Ref['name'],
      oid: g.oid as Ref['oid'],
      objectType: tag ? 'tag' : 'commit',
      isHead: g.isHead,
      ...(tag ? { peeled: g.peeled as Ref['oid'] } : {}),
    };
    if (g.upstream !== undefined && g.kind === 'heads') {
      const u = g.upstream;
      const track = u.gone
        ? 'gone'
        : [
            u.ahead > 0 ? `ahead ${String(u.ahead)}` : '',
            u.behind > 0 ? `behind ${String(u.behind)}` : '',
          ]
            .filter((s) => s !== '')
            .join(', ');
      values['upstream'] = `refs/remotes/origin/${u.name}`;
      values['upstream:remotename'] = 'origin';
      values['upstream:track,nobracket'] = track;
      ref = {
        ...ref,
        upstream: values['upstream'] as Ref['name'],
        upstreamRemote: 'origin',
        track: u.gone ? { ahead: 0, behind: 0, gone: true } : { ahead: u.ahead, behind: u.behind },
      };
    }
    if (g.worktree !== undefined) {
      values['worktreepath'] = g.worktree;
      ref = { ...ref, worktreePath: g.worktree };
    }
    if (tag) {
      if (g.tagger !== undefined) {
        values['taggername'] = g.tagger.name;
        values['taggeremail'] = `<${g.tagger.email}>`;
        values['taggerdate:raw'] = rawDate(g.tagger.time, g.tagger.offsetMinutes);
      }
      ref = {
        ...ref,
        annotation: {
          ...(g.tagger === undefined ? {} : { tagger: g.tagger }),
          subject: g.subject,
          body: g.body,
        },
      };
    }
    ref = { ...ref, aheadBehindHead: { ahead: g.aheadBehind[0], behind: g.aheadBehind[1] } };
    return { values, ref };
  });

describe('ForEachRefParser properties', () => {
  const atoms = FormatSpec.forEachRef(caps43, { enrich: ['annotation', 'aheadBehindHead'] }).atoms;
  const render = (cases: readonly RefCase[]) =>
    bytes(...cases.map((c) => bytes(...atoms.flatMap((a) => [c.values[a] ?? '', [0]]), '\x1e\n')));

  it('parse(render(refs)) == refs', () => {
    fc.assert(
      fc.property(fc.array(refCase, { maxLength: 6 }), (cases) => {
        expect(unwrap(new ForEachRefParser(atoms).parseAll(render(cases)))).toEqual(
          cases.map((c) => c.ref),
        );
      }),
    );
  });

  it('is chunk-invariant', () => {
    fc.assert(
      fc.property(
        fc.array(refCase, { maxLength: 4 }).chain((cases) => {
          const input = render(cases);
          return fc.tuple(fc.constant(input), cuts(input.length));
        }),
        ([input, at]) => {
          const make = () => new ForEachRefParser(atoms);
          expect(parseChunked(make, input, at)).toEqual(oneShot(make, input));
        },
      ),
    );
  });
});

// ---------------------------------------------------------------------------------------------
// Chunk invariance of the other streaming parsers

const commitRecord = commitFields(false).map((f) => renderLog([f]));

const stashRecord = stashFields.map((f) => renderLog([f]));

const historyRecord = fc
  .tuple(
    hexOid(),
    text(),
    fc.array(fc.tuple(fc.constantFrom('A', 'M', 'D', 'T', 'R090', 'C100'), relPath, relPath), {
      maxLength: 3,
    }),
  )
  .map(([h, s, changes]) =>
    bytes(
      '\x1e',
      ...[h, '', 'N', 'n@x', '1', '2024-01-01T00:00:00Z', s].flatMap((x) => [x, [0]]),
      '\n',
      ...changes.flatMap(([st, a, b]) =>
        st.length > 1 ? [st, [0], a, [0], b, [0]] : [st, [0], a, [0]],
      ),
    ),
  );

const lsTreeRecord = fc
  .tuple(fc.constantFrom('100644 blob', '040000 tree', '160000 commit'), hexOid(), relPath)
  .map(([mt, oid, p]) => bytes(`${mt} ${oid}\t${p}`, [0]));

const lsFilesRecord = relPath.map((p) => bytes(p, [0]));

const catFileRecord = fc.oneof(
  fc
    .tuple(hexOid(), fc.uint8Array({ maxLength: 30 }))
    .map(([oid, content]) => bytes(`${oid} blob ${String(content.length)}\n`, content, '\n')),
  fc.stringMatching(/^[a-z:]{1,8}$/).map((n) => utf8(`${n} missing\n`)),
);

const diffFile = fc
  .tuple(
    relPath.filter(
      (p) => !p.includes('\n') && !p.includes('\t') && !p.includes('"') && !p.includes('\\'),
    ),
    fc.array(
      fc.tuple(
        fc.constantFrom(' ', '+', '-'),
        text(10).map((s) => s.replaceAll('\n', '')),
        fc.boolean(),
      ),
      { minLength: 1, maxLength: 8 },
    ),
  )
  .map(([path, lines]) => {
    const oldLines = lines.filter(([k]) => k !== '+').length;
    const newLines = lines.filter(([k]) => k !== '-').length;
    return bytes(
      `diff --git a/${path} b/${path}\nindex 1111111..2222222 100644\n--- a/${path}\n+++ b/${path}\n`,
      `@@ -1,${String(oldLines)} +1,${String(newLines)} @@\n`,
      ...lines.map(([k, t, crlf]) => `${k}${t}${crlf ? '\r' : ''}\n`),
    );
  });

describe('every streaming parser is chunk-invariant', () => {
  const cases: readonly [string, fc.Arbitrary<Uint8Array>, () => StreamingParser<unknown>][] = [
    ['CommitRecordParser', commitRecord, () => new CommitRecordParser({ signatures: false })],
    ['StashListParser', stashRecord, () => new StashListParser()],
    ['FileHistoryParser', historyRecord, () => new FileHistoryParser()],
    ['LsTreeParser', lsTreeRecord, () => new LsTreeParser()],
    ['LsFilesParser', lsFilesRecord, () => new LsFilesParser()],
    ['CatFileBatchParser', catFileRecord, () => new CatFileBatchParser()],
    ['UnifiedDiffParser', diffFile, () => new UnifiedDiffParser()],
  ];

  for (const [name, record, make] of cases) {
    it(`${name}: any chunking == one chunk (and the generated input parses)`, () => {
      fc.assert(
        fc.property(
          fc.array(record, { maxLength: 5 }).chain((records) => {
            const input = bytes(...records);
            return fc.tuple(fc.constant(input), cuts(input.length));
          }),
          ([input, at]) => {
            const whole = oneShot(make, input);
            expect(whole.ok).toBe(true);
            expect(parseChunked(make, input, at)).toEqual(whole);
          },
        ),
      );
    });

    it(`${name}: 1-byte chunks == one chunk`, () => {
      fc.assert(
        fc.property(fc.array(record, { maxLength: 3 }), (records) => {
          const input = bytes(...records);
          const every = Array.from({ length: input.length }, (_, i) => i);
          expect(parseChunked(make, input, every)).toEqual(oneShot(make, input));
        }),
        { numRuns: 30 },
      );
    });
  }

  it('UnifiedDiffParser: lines round-trip (CR kept, marker stripped)', () => {
    fc.assert(
      fc.property(fc.array(diffFile, { minLength: 1, maxLength: 3 }), (files) => {
        const parsed = unwrap(oneShot(() => new UnifiedDiffParser(), bytes(...files)));
        expect(parsed).toHaveLength(files.length);
        for (const f of parsed) {
          const h = f.hunks[0];
          expect(h?.lines.filter((l) => l.kind !== 'add').length).toBe(h?.header.oldLines);
          expect(h?.lines.filter((l) => l.kind !== 'del').length).toBe(h?.header.newLines);
        }
      }),
    );
  });
});

// ---------------------------------------------------------------------------------------------
// C-quoting and UTF-8 decoding

/** git's quote_c_style with core.quotepath=true: every byte >= 0x80 as an octal escape. */
function quoteBytesLikeGit(b: Uint8Array): Uint8Array {
  const letters: Record<number, string> = {
    7: 'a',
    8: 'b',
    9: 't',
    10: 'n',
    11: 'v',
    12: 'f',
    13: 'r',
    34: '"',
    92: '\\',
  };
  let out = '"';
  for (const c of b) {
    const l = letters[c];
    if (l !== undefined) out += `\\${l}`;
    else if (c < 0x20 || c >= 0x7f) out += `\\${c.toString(8).padStart(3, '0')}`;
    else out += String.fromCharCode(c);
  }
  return utf8(`${out}"`);
}

describe('C-quoting properties', () => {
  it('unquoteCPath(cquotePath(p)) == p for every string', () => {
    fc.assert(
      fc.property(fc.string({ unit: 'binary', maxLength: 40 }), (p) => {
        expect(unquoteCPath(utf8(cquotePath(p)))).toEqual({ path: p, lossy: false });
      }),
    );
  });

  it('unquoteCPath recovers arbitrary bytes from git-style quoting; lossy iff not UTF-8', () => {
    fc.assert(
      fc.property(
        fc.uint8Array({ maxLength: 40 }).filter((b) => !b.includes(0)),
        (b) => {
          const r = unquoteCPath(quoteBytesLikeGit(b));
          expect(r.path).toBe(new TextDecoder('utf-8', { ignoreBOM: true }).decode(b));
          expect(r.lossy).toBe(!isValidUtf8(b));
        },
      ),
    );
  });

  it('cquotePath output never contains raw control characters and is quoted iff needed', () => {
    fc.assert(
      fc.property(fc.string({ unit: 'binary', maxLength: 30 }), (p) => {
        const q = cquotePath(p);
        // eslint-disable-next-line no-control-regex
        expect(/[\x00-\x1f\x7f]/.test(q)).toBe(false);
        // eslint-disable-next-line no-control-regex
        expect(q.startsWith('"')).toBe(/[\x00-\x1f\x7f"\\]/.test(p));
      }),
    );
  });
});

describe('Utf8StreamDecoder properties', () => {
  it('equals a one-shot TextDecoder for any bytes and any chunking', () => {
    fc.assert(
      fc.property(
        fc
          .oneof(
            fc.uint8Array({ maxLength: 60 }),
            fc.string({ unit: 'binary', maxLength: 30 }).map(utf8),
          )
          .chain((b) => fc.tuple(fc.constant(b), cuts(b.length))),
        ([b, at]) => {
          const d = new Utf8StreamDecoder();
          const chunks = splitAt(b, at);
          let s = '';
          chunks.forEach((c, i) => {
            s += d.decode(c, i === chunks.length - 1);
          });
          expect(s).toBe(new TextDecoder('utf-8', { ignoreBOM: true }).decode(b));
        },
      ),
    );
  });
});
