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
  utf8,
} from '../__fixtures__/bytes.js';
import { batchRows } from '../__fixtures__/views.js';

import { GraphRecordParser } from './graph-record-parser.js';

function record(
  oid: string,
  parents: readonly string[],
  time: string | number = 1700000000,
  name: string | Uint8Array = 'Ann',
  email = 'ann@example.com',
  subject: string | Uint8Array = 'subject',
): Uint8Array {
  return bytes(
    '\x1e',
    oid,
    [0],
    parents.join(' '),
    [0],
    String(time),
    [0],
    name,
    [0],
    email,
    [0],
    subject,
    [0],
  );
}

function rows(
  input: Uint8Array,
  opts: ConstructorParameters<typeof GraphRecordParser>[0] = { oidLen: 20 },
) {
  return batchRows(unwrap(new GraphRecordParser(opts).parseAll(input)));
}

describe('GraphRecordParser', () => {
  it('returns no batch for empty output', () => {
    expect(unwrap(new GraphRecordParser({ oidLen: 20 }).parseAll(new Uint8Array(0)))).toEqual([]);
  });

  it('parses root, linear, merge and octopus commits', () => {
    const input = bytes(
      record(OID_D, [OID_A, OID_B, OID_C], 4, 'Oct', 'o@x', 'octopus'),
      record(OID_C, [OID_A, OID_B], 3, 'Mer', 'm@x', 'merge'),
      record(OID_B, [OID_A], 2),
      record(OID_A, [], 1, 'Root', 'r@x', 'root'),
    );
    expect(rows(input)).toEqual([
      {
        oid: OID_D,
        parents: [OID_A, OID_B, OID_C],
        time: 4,
        name: 'Oct',
        email: 'o@x',
        subject: 'octopus',
        isMerge: true,
      },
      {
        oid: OID_C,
        parents: [OID_A, OID_B],
        time: 3,
        name: 'Mer',
        email: 'm@x',
        subject: 'merge',
        isMerge: true,
      },
      {
        oid: OID_B,
        parents: [OID_A],
        time: 2,
        name: 'Ann',
        email: 'ann@example.com',
        subject: 'subject',
        isMerge: false,
      },
      {
        oid: OID_A,
        parents: [],
        time: 1,
        name: 'Root',
        email: 'r@x',
        subject: 'root',
        isMerge: false,
      },
    ]);
  });

  it('builds exact columnar arrays', () => {
    const [batch] = unwrap(
      new GraphRecordParser({ oidLen: 20 }).parseAll(
        bytes(record(OID_C, [OID_A, OID_B]), record(OID_A, [])),
      ),
    );
    expect(batch?.count).toBe(2);
    expect(batch?.oidLen).toBe(20);
    expect(batch?.oids.length).toBe(40);
    expect(Array.from(batch?.parentOffsets ?? [])).toEqual([0, 2, 2]);
    expect(batch?.parentOids.length).toBe(40);
    expect(Array.from(batch?.isMerge ?? [])).toEqual([1, 0]);
    expect(Array.from(batch?.authorTimes ?? [])).toEqual([1700000000, 1700000000]);
  });

  it('accepts upper case hex', () => {
    expect(rows(record(OID_A.toUpperCase(), [OID_B.toUpperCase()]))[0]?.oid).toBe(OID_A);
  });

  it('parses sha256 ids with oidLen 32', () => {
    const a = 'e'.repeat(64);
    const b = 'f'.repeat(64);
    const r = rows(bytes(record(a, [b]), record(b, [])), { oidLen: 32 });
    expect(r.map((x) => [x.oid, x.parents])).toEqual([
      [a, [b]],
      [b, []],
    ]);
  });

  it('emits a batch every batchSize commits and the rest at end()', () => {
    const p = new GraphRecordParser({ oidLen: 20, batchSize: 2 });
    const input = bytes(record(OID_A, []), record(OID_B, []), record(OID_C, []));
    const first = p.push(input);
    expect(first.map((b) => b.count)).toEqual([2]);
    // A full batch hands over its arrays without copying.
    expect(first[0]?.oids.length).toBe(40);
    const tail = unwrap(p.end());
    expect(tail.map((b) => b.count)).toEqual([1]);
    expect(batchRows([...first, ...tail]).map((r) => r.oid)).toEqual([OID_A, OID_B, OID_C]);
  });

  it('grows the parent column for many-parent merges', () => {
    const parents = Array.from({ length: 9 }, (_, i) => String(i).repeat(40));
    expect(rows(bytes(record(OID_A, parents), record(OID_B, parents)))[1]?.parents).toEqual(
      parents,
    );
  });

  it('keeps only the first parent with firstParent but still reports merges', () => {
    const r = rows(record(OID_C, [OID_A, OID_B]), { oidLen: 20, firstParent: true });
    expect(r[0]?.parents).toEqual([OID_A]);
    expect(r[0]?.isMerge).toBe(true);
  });

  it('decodes unicode names and subjects; invalid UTF-8 becomes U+FFFD', () => {
    const r = rows(
      bytes(
        record(OID_A, [], 1, 'Zoë', 'z@x', 'Fix ✓ 😀'),
        record(OID_B, [], 1, bytes('Bad', [0xff]), 'b@x', bytes([0xc3])),
      ),
    );
    expect(r.map((x) => [x.name, x.subject])).toEqual([
      ['Zoë', 'Fix ✓ 😀'],
      ['Bad�', '�'],
    ]);
  });

  it('is chunk-invariant down to 1-byte chunks (including inside UTF-8)', () => {
    const input = bytes(
      record(OID_C, [OID_A, OID_B], 3, 'Zoë', 'z@x', 'merge ✓'),
      record(OID_A, [], 1, '日本', 'j@x', '😀'),
    );
    const expected = rows(input);
    const chunked = unwrap(
      feedChunks(new GraphRecordParser({ oidLen: 20, batchSize: 1 }), oneByteChunks(input)),
    );
    expect(batchRows(chunked)).toEqual(expected);
  });

  describe('failures', () => {
    const parse = (input: Uint8Array, oidLen: 20 | 32 = 20) =>
      new GraphRecordParser({ oidLen }).parseAll(input);

    it('rejects a record without the RS sentinel', () => {
      const d = expectParseError(parse(utf8(`${OID_A}\0\0`)), /RS sentinel/);
      expect(d['record']).toBe(0);
    });

    it('rejects a wrong field count (too many fields) without misaligning', () => {
      const extra = bytes(record(OID_A, []).subarray(0, -1), [0], 'extra', [0], record(OID_B, []));
      const d = expectParseError(parse(extra), /RS sentinel/);
      expect(d['record']).toBe(1);
    });

    it('rejects a wrong field count (too few fields)', () => {
      expectParseError(
        parse(bytes('\x1e', OID_A, [0], '', [0], '1', [0], 'n', [0], 'e', [0])),
        /ends inside a record/,
      );
    });

    it('rejects truncated output', () => {
      expectParseError(parse(record(OID_A, []).subarray(0, 30)), /ends inside a record/);
    });

    it('rejects ids of the wrong length or not hex', () => {
      expectParseError(parse(record(OID_A, []), 32), /wrong length/);
      expectParseError(parse(record('g'.repeat(40), [])), /not hexadecimal/);
      expectParseError(parse(record(OID_A, ['g'.repeat(40)])), /parent id is not hexadecimal/);
      expectParseError(parse(record(OID_A, [OID_B.slice(1)])), /parent list is malformed/);
      expectParseError(parse(record(OID_A, [`${OID_B}x${OID_C}`])), /parent list is malformed/);
      expectParseError(parse(record(OID_A, [`${OID_B}  ${OID_C.slice(1)}`])), /parent/);
    });

    it('rejects a non-numeric time', () => {
      expectParseError(parse(record(OID_A, [], 'soon')), /author time/);
      expectParseError(parse(record(OID_A, [], '')), /author time/);
    });

    it('returns records parsed before the error from push and then stops', () => {
      const p = new GraphRecordParser({ oidLen: 20, batchSize: 1 });
      const out = p.push(bytes(record(OID_A, []), utf8('garbage\0')));
      expect(out.map((b) => b.count)).toEqual([1]);
      expect(p.error?.code).toBe('ParseError');
      expect(p.push(record(OID_B, []))).toEqual([]);
      expect(p.end().ok).toBe(false);
    });
  });

  it('rejects invalid options (programmer errors)', () => {
    // @ts-expect-error oidLen must be 20 or 32
    expect(() => new GraphRecordParser({ oidLen: 16 })).toThrow(/oidLen/);
    expect(() => new GraphRecordParser({ oidLen: 20, batchSize: 0 })).toThrow(/batchSize/);
    expect(() => new GraphRecordParser({ oidLen: 20, batchSize: 1.5 })).toThrow(/batchSize/);
  });
});
