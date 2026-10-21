import { describe, expect, it } from 'vitest';

import {
  OID_A,
  OID_B,
  OID_C,
  OID_D,
  bytes,
  expectParseError,
  feedChunks,
  oneByteChunks,
  unwrap,
} from '../__fixtures__/bytes.js';

import { CommitRecordParser } from './commit-record-parser.js';
import { FileHistoryParser } from './file-history-parser.js';
import { StashListParser } from './stash-list-parser.js';

const RS = '\x1e';
const record = (...fields: readonly (string | Uint8Array)[]): Uint8Array =>
  bytes(RS, ...fields.flatMap((f) => [f, [0]]));

interface CommitFields {
  h?: string;
  t?: string;
  p?: string;
  aN?: string;
  aE?: string;
  at?: string;
  aI?: string;
  cN?: string;
  cE?: string;
  ct?: string;
  cI?: string;
  s?: string;
  b?: string;
  sig?: readonly [string, string, string];
}

function commit(f: CommitFields = {}): Uint8Array {
  return record(
    f.h ?? OID_A,
    f.t ?? OID_D,
    f.p ?? '',
    f.aN ?? 'Ann',
    f.aE ?? 'ann@example.com',
    f.at ?? '1700000000',
    f.aI ?? '2023-11-14T22:13:20+01:00',
    f.cN ?? 'Cid',
    f.cE ?? 'cid@example.com',
    f.ct ?? '1700000100',
    f.cI ?? '2023-11-14T22:15:00-05:30',
    f.s ?? 'Subject',
    f.b ?? '',
    ...(f.sig ?? []),
  );
}

describe('CommitRecordParser', () => {
  const parse = (input: Uint8Array, signatures = false) =>
    new CommitRecordParser({ signatures }).parseAll(input);

  it('returns nothing for empty output', () => {
    expect(unwrap(parse(new Uint8Array(0)))).toEqual([]);
  });

  it('parses a root commit with signatures, dates and offsets', () => {
    expect(unwrap(parse(commit()))).toEqual([
      {
        oid: OID_A,
        tree: OID_D,
        parents: [],
        author: { name: 'Ann', email: 'ann@example.com', time: 1700000000, offsetMinutes: 60 },
        committer: { name: 'Cid', email: 'cid@example.com', time: 1700000100, offsetMinutes: -330 },
        subject: 'Subject',
        body: '',
        trailers: [],
      },
    ]);
  });

  it('parses merge and octopus parents', () => {
    const r = unwrap(
      parse(bytes(commit({ h: OID_D, p: `${OID_A} ${OID_B} ${OID_C}` }), commit({ p: OID_B }))),
    );
    expect(r.map((c) => c.parents)).toEqual([[OID_A, OID_B, OID_C], [OID_B]]);
  });

  it('trims the trailing newlines of %b and extracts trailers', () => {
    const [c] = unwrap(
      parse(
        commit({
          b: 'Body line\r\n\nSigned-off-by: A <a@x>\nReviewed-by: B <b@x>\n\n',
        }),
      ),
    );
    expect(c?.body).toBe('Body line\r\n\nSigned-off-by: A <a@x>\nReviewed-by: B <b@x>');
    expect(c?.trailers).toEqual([
      { token: 'Signed-off-by', value: 'A <a@x>' },
      { token: 'Reviewed-by', value: 'B <b@x>' },
    ]);
  });

  it('keeps unicode, tabs and the RS byte inside a body', () => {
    const [c] = unwrap(parse(commit({ s: 'Zoë ✓ 😀', b: 'a\tb\x1ec' })));
    expect(c?.subject).toBe('Zoë ✓ 😀');
    expect(c?.body).toBe('a\tb\x1ec');
  });

  it.each([
    ['G', 'good'],
    ['B', 'bad'],
    ['U', 'untrusted'],
    ['X', 'expired'],
    ['Y', 'expiredKey'],
    ['R', 'revoked'],
    ['E', 'missingKey'],
    ['N', 'none'],
  ])('maps %%G? %s to %s', (letter, state) => {
    const [c] = unwrap(parse(commit({ sig: [letter, 'Signer <s@x>', 'ABCDEF'] }), true));
    expect(c?.signature).toEqual({ state, signer: 'Signer <s@x>', key: 'ABCDEF' });
  });

  it('omits empty signer and key', () => {
    const [c] = unwrap(parse(commit({ sig: ['N', '', ''] }), true));
    expect(c?.signature).toEqual({ state: 'none' });
  });

  it('rejects an unknown %G? letter', () => {
    expectParseError(parse(commit({ sig: ['?', '', ''] }), true), /signature status/);
  });

  it('detects a signatures flag that does not match the format', () => {
    // 16 fields read as 13: the 14th field does not start with RS.
    expectParseError(parse(commit({ sig: ['N', '', ''] }), false), /RS sentinel/);
    // 13 fields read as 16: output ends inside a record.
    expectParseError(parse(commit(), true), /ends inside a record/);
  });

  it.each<[string, CommitFields, RegExp]>([
    ['oid', { h: 'nope' }, /object id/],
    ['tree', { t: 'nope' }, /object id/],
    ['parents', { p: `${OID_A} x` }, /object id/],
    ['author time', { at: 'x' }, /date/],
    ['author offset', { aI: 'yesterday' }, /date/],
    ['committer time', { ct: '' }, /date/],
    ['committer offset', { cI: '' }, /date/],
  ])('rejects an invalid %s', (_what, fields, reason) => {
    expectParseError(parse(commit(fields)), reason);
  });

  it('is chunk-invariant', () => {
    const input = bytes(commit({ s: 'é😀', b: 'x\n\nKey: v' }), commit({ h: OID_B, p: OID_A }));
    expect(
      unwrap(feedChunks(new CommitRecordParser({ signatures: false }), oneByteChunks(input))),
    ).toEqual(unwrap(parse(input)));
  });
});

describe('StashListParser', () => {
  const stash = (
    gd: string,
    parents: string,
    ct = '1700000000',
    msg = 'On main: wip',
    h = OID_D,
  ): Uint8Array => record(gd, h, parents, ct, msg);
  const parse = (input: Uint8Array) => new StashListParser().parseAll(input);

  it('returns nothing when there is no stash', () => {
    expect(unwrap(parse(new Uint8Array(0)))).toEqual([]);
  });

  it('parses entries with and without the untracked commit', () => {
    expect(
      unwrap(
        parse(
          bytes(
            stash('stash@{0}', `${OID_A} ${OID_B} ${OID_C}`, '5', 'On main: with untracked é'),
            stash('refs/stash@{12}', `${OID_A} ${OID_B}`),
          ),
        ),
      ),
    ).toEqual([
      {
        index: 0,
        oid: OID_D,
        baseOid: OID_A,
        indexOid: OID_B,
        untrackedOid: OID_C,
        message: 'On main: with untracked é',
        time: 5,
      },
      {
        index: 12,
        oid: OID_D,
        baseOid: OID_A,
        indexOid: OID_B,
        message: 'On main: wip',
        time: 1700000000,
      },
    ]);
  });

  it.each([
    ['an unexpected selector', stash('HEAD@{0}', `${OID_A} ${OID_B}`), /selector/],
    ['a single parent', stash('stash@{0}', OID_A), /two or three parents/],
    ['four parents', stash('stash@{0}', `${OID_A} ${OID_B} ${OID_C} ${OID_D}`), /two or three/],
    ['no parents', stash('stash@{0}', ''), /two or three/],
    ['a bad time', stash('stash@{0}', `${OID_A} ${OID_B}`, 'x'), /time/],
    ['a bad oid', stash('stash@{0}', `${OID_A} ${OID_B}`, '1', 'm', 'zz'), /object id/],
    ['a bad parent', stash('stash@{0}', `${OID_A} zz`), /object id/],
    ['a cut record', stash('stash@{0}', `${OID_A} ${OID_B}`).subarray(0, 50), /ends inside/],
  ])('rejects %s', (_what, input, reason) => {
    expectParseError(parse(input), reason);
  });

  it('is chunk-invariant', () => {
    const input = bytes(
      stash('stash@{0}', `${OID_A} ${OID_B}`, '1', 'ü'),
      stash('stash@{1}', `${OID_A} ${OID_C}`),
    );
    expect(unwrap(feedChunks(new StashListParser(), oneByteChunks(input)))).toEqual(
      unwrap(parse(input)),
    );
  });
});

describe('FileHistoryParser', () => {
  const header = (oid: string, parents = '', subject = 'msg'): Uint8Array =>
    record(
      oid,
      parents,
      'Ann',
      'ann@example.com',
      '1700000000',
      '2023-11-14T22:13:20+00:00',
      subject,
    );
  const entries = (...tokens: readonly string[]): Uint8Array =>
    bytes('\n', ...tokens.flatMap((t) => [t, [0]]));
  const parse = (input: Uint8Array) => new FileHistoryParser().parseAll(input);

  it('returns nothing for empty output', () => {
    expect(unwrap(parse(new Uint8Array(0)))).toEqual([]);
  });

  it('parses modifications, renames with scores and the add at the start', () => {
    const r = unwrap(
      parse(
        bytes(
          header(OID_C, OID_B, 'edit'),
          entries('M', 'new name.txt'),
          header(OID_B, OID_A, 'rename'),
          entries('R087', 'old.txt', 'new name.txt'),
          header(OID_A, '', 'add'),
          entries('A', 'old.txt'),
        ),
      ),
    );
    expect(r.map((e) => [e.commit.subject, e.status, e.path, e.previousPath])).toEqual([
      ['edit', 'M', 'new name.txt', undefined],
      ['rename', 'R', 'new name.txt', 'old.txt'],
      ['add', 'A', 'old.txt', undefined],
    ]);
    expect(r[1]?.commit).toEqual({
      oid: OID_B,
      parents: [OID_A],
      author: { name: 'Ann', email: 'ann@example.com', time: 1700000000, offsetMinutes: 0 },
      subject: 'rename',
    });
  });

  it('handles copies, deletions, type changes and several files per commit', () => {
    const r = unwrap(
      parse(
        bytes(
          header(OID_B, OID_A),
          entries('C100', 'a.txt', 'b.txt', 'D', 'c.txt', 'T', 'link', 'M', 'dir/with\nnewline'),
        ),
      ),
    );
    expect(r.map((e) => [e.status, e.path, e.previousPath])).toEqual([
      ['C', 'b.txt', 'a.txt'],
      ['D', 'c.txt', undefined],
      ['T', 'link', undefined],
      ['M', 'dir/with\nnewline', undefined],
    ]);
  });

  it('skips commits without name-status entries (merges)', () => {
    const r = unwrap(
      parse(bytes(header(OID_C, `${OID_A} ${OID_B}`), header(OID_B, OID_A), entries('A', 'x'))),
    );
    expect(r.map((e) => e.commit.oid)).toEqual([OID_B]);
  });

  it('accepts output without the LF separator and a trailing LF at the end', () => {
    const r = unwrap(parse(bytes(header(OID_A), 'A', [0], 'x', [0], '\n')));
    expect(r.map((e) => e.path)).toEqual(['x']);
  });

  it.each([
    ['text before the first record', bytes('A', [0], 'x', [0]), /RS sentinel/],
    ['an unmerged letter', bytes(header(OID_A), entries('U', 'x')), /name-status letter/],
    ['a bogus letter', bytes(header(OID_A), entries('Q', 'x')), /name-status letter/],
    ['a missing rename target', bytes(header(OID_A), entries('R100', 'x')), /ends inside/],
    ['a cut header', header(OID_A).subarray(0, 30), /ends inside/],
    ['an invalid path', bytes(header(OID_A), entries('M', '../x')), /path/],
    ['an invalid oid', record('zz', '', 'a', 'b', '1', '2023-01-01T00:00:00Z', 's'), /object id/],
    [
      'an invalid parent',
      record(OID_A, 'zz', 'a', 'b', '1', '2023-01-01T00:00:00Z', 's'),
      /object id/,
    ],
    ['an invalid date', record(OID_A, '', 'a', 'b', 'x', '2023-01-01T00:00:00Z', 's'), /date/],
  ])('rejects %s', (_what, input, reason) => {
    expectParseError(parse(input), reason);
  });

  it('is chunk-invariant', () => {
    const input = bytes(
      header(OID_B, OID_A, 'ré'),
      entries('R100', 'ä.txt', 'b c.txt'),
      header(OID_A, '', 'x'),
      entries('A', 'ä.txt'),
    );
    expect(unwrap(feedChunks(new FileHistoryParser(), oneByteChunks(input)))).toEqual(
      unwrap(parse(input)),
    );
  });
});
