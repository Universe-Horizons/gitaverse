import { describe, expect, it } from 'vitest';

import {
  OID_A,
  OID_B,
  OID_256,
  bytes,
  expectParseError,
  feedChunks,
  nulTerminated,
  oneByteChunks,
  unwrap,
  utf8,
} from '../__fixtures__/bytes.js';

import { CatFileBatchParser } from './cat-file-batch-parser.js';
import { LsFilesParser } from './ls-files-parser.js';
import { LsTreeParser } from './ls-tree-parser.js';

describe('LsTreeParser', () => {
  const parse = (input: Uint8Array) => new LsTreeParser().parseAll(input);

  it('returns nothing for an empty tree', () => {
    expect(unwrap(parse(new Uint8Array(0)))).toEqual([]);
  });

  it('parses blobs, trees, submodules and symlinks with and without --long sizes', () => {
    const input = nulTerminated(
      `100644 blob ${OID_A}      12\tREADME.md`,
      `100755 blob ${OID_A}\trun.sh`,
      `040000 tree ${OID_B}       -\tsrc`,
      `160000 commit ${OID_B}       -\tvendor/lib`,
      `120000 blob ${OID_256} 7\tlink`,
    );
    expect(unwrap(parse(input))).toEqual([
      { path: 'README.md', mode: '100644', type: 'blob', oid: OID_A, size: 12 },
      { path: 'run.sh', mode: '100755', type: 'blob', oid: OID_A },
      { path: 'src', mode: '040000', type: 'tree', oid: OID_B },
      { path: 'vendor/lib', mode: '160000', type: 'commit', oid: OID_B },
      { path: 'link', mode: '120000', type: 'blob', oid: OID_256, size: 7 },
    ]);
  });

  it('keeps raw paths with TAB, LF and unicode', () => {
    const names = ['a\tb', 'line\nbreak', '日本語/ファイル.md'];
    const r = unwrap(parse(nulTerminated(...names.map((n) => `100644 blob ${OID_A}\t${n}`))));
    expect(r.map((e) => e.path)).toEqual(names);
  });

  it.each<[string, Uint8Array, RegExp]>([
    ['an entry without TAB', nulTerminated(`100644 blob ${OID_A} x`), /without a TAB/],
    ['a bad mode', nulTerminated(`10064 blob ${OID_A}\tx`), /malformed entry/],
    ['a bad type', nulTerminated(`100644 tag ${OID_A}\tx`), /malformed entry/],
    ['a bad path', nulTerminated(`100644 blob ${OID_A}\t../x`), /path/],
    ['unterminated output', utf8(`100644 blob ${OID_A}\tx`), /end with NUL/],
  ])('rejects %s', (_what, input, reason) => {
    expectParseError(parse(input), reason);
  });

  it('is chunk-invariant', () => {
    const input = nulTerminated(
      `100644 blob ${OID_A}      12\tä b`,
      `040000 tree ${OID_B}       -\tsrc`,
    );
    expect(unwrap(feedChunks(new LsTreeParser(), oneByteChunks(input)))).toEqual(
      unwrap(parse(input)),
    );
  });
});

describe('LsFilesParser', () => {
  it('parses plain paths and flags invalid UTF-8', () => {
    const r = unwrap(
      new LsFilesParser().parseAll(
        bytes(nulTerminated('a.txt', 'dir/b c', 'tab\tx'), 'bad', [0xff, 0]),
      ),
    );
    expect(r).toEqual([
      { path: 'a.txt', pathLossy: false },
      { path: 'dir/b c', pathLossy: false },
      { path: 'tab\tx', pathLossy: false },
      { path: 'bad�', pathLossy: true },
    ]);
  });

  it('parses --stage entries including conflict stages', () => {
    const r = unwrap(
      new LsFilesParser({ stage: true }).parseAll(
        nulTerminated(
          `100644 ${OID_A} 0\tclean.txt`,
          `100644 ${OID_A} 1\tconflict.txt`,
          `100644 ${OID_B} 2\tconflict.txt`,
          `100755 ${OID_256} 3\tconflict.txt`,
        ),
      ),
    );
    expect(r.map((e) => [e.path, e.mode, e.oid, e.stage])).toEqual([
      ['clean.txt', '100644', OID_A, 0],
      ['conflict.txt', '100644', OID_A, 1],
      ['conflict.txt', '100644', OID_B, 2],
      ['conflict.txt', '100755', OID_256, 3],
    ]);
  });

  it('returns nothing for empty output', () => {
    expect(unwrap(new LsFilesParser().parseAll(new Uint8Array(0)))).toEqual([]);
  });

  it.each<[string, boolean, Uint8Array, RegExp]>([
    ['a malformed --stage entry', true, nulTerminated(`100644 ${OID_A} 4\tx`), /--stage/],
    ['a --stage entry without TAB', true, nulTerminated(`100644 ${OID_A} 0 x`), /--stage/],
    ['an invalid path', false, nulTerminated('/abs'), /path/],
    ['unterminated output', false, utf8('x'), /end with NUL/],
  ])('rejects %s', (_what, stage, input, reason) => {
    expectParseError(new LsFilesParser({ stage }).parseAll(input), reason);
  });
});

describe('CatFileBatchParser', () => {
  const blob = utf8('line 1\nline 2\0binary\n');

  it('frames found, missing and ambiguous responses with binary content', () => {
    const input = bytes(
      `${OID_A} blob ${String(blob.length)}\n`,
      blob,
      '\n',
      'HEAD:nope missing\n',
      'deadbeef ambiguous\n',
      `${OID_B} blob 0\n`,
      '\n',
      `${OID_256} tree 3\n`,
      [1, 2, 3],
      '\n',
    );
    expect(unwrap(new CatFileBatchParser().parseAll(input))).toEqual([
      { kind: 'found', oid: OID_A, type: 'blob', size: blob.length, content: blob },
      { kind: 'missing', name: 'HEAD:nope' },
      { kind: 'ambiguous', name: 'deadbeef' },
      { kind: 'found', oid: OID_B, type: 'blob', size: 0, content: new Uint8Array(0) },
      { kind: 'found', oid: OID_256, type: 'tree', size: 3, content: Uint8Array.from([1, 2, 3]) },
    ]);
  });

  it('parses --batch-check headers without content', () => {
    const input = utf8(`${OID_A} commit 218\n${OID_B} tag 140\nname with space missing\n`);
    expect(unwrap(new CatFileBatchParser({ contents: false }).parseAll(input))).toEqual([
      { kind: 'found', oid: OID_A, type: 'commit', size: 218 },
      { kind: 'found', oid: OID_B, type: 'tag', size: 140 },
      { kind: 'missing', name: 'name with space' },
    ]);
  });

  it('caps content at maxContentBytes, consumes the rest and flags the record', () => {
    const input = bytes(
      `${OID_A} blob 10\n`,
      '0123456789',
      '\n',
      `${OID_B} blob 3\n`,
      'abc',
      '\n',
      `${OID_256} blob 4\n`,
      'wxyz',
      '\n',
    );
    const r = unwrap(new CatFileBatchParser({ maxContentBytes: 4 }).parseAll(input));
    expect(r).toEqual([
      { kind: 'found', oid: OID_A, type: 'blob', size: 10, content: utf8('0123'), truncated: true },
      { kind: 'found', oid: OID_B, type: 'blob', size: 3, content: utf8('abc') },
      { kind: 'found', oid: OID_256, type: 'blob', size: 4, content: utf8('wxyz') },
    ]);
    // A cap of 0 keeps nothing but still frames every response.
    const none = unwrap(new CatFileBatchParser({ maxContentBytes: 0 }).parseAll(input));
    expect(
      none.map((x) => (x.kind === 'found' ? [x.size, x.content?.length, x.truncated] : x)),
    ).toEqual([
      [10, 0, true],
      [3, 0, true],
      [4, 0, true],
    ]);
    // The cap does not change how the stream is framed, whatever the chunking.
    expect(
      unwrap(feedChunks(new CatFileBatchParser({ maxContentBytes: 4 }), oneByteChunks(input))),
    ).toEqual(r);
    expect(() => new CatFileBatchParser({ maxContentBytes: -1 })).toThrow(/maxContentBytes/);
  });

  it('emits a response as soon as its content is complete', () => {
    const p = new CatFileBatchParser();
    expect(p.push(utf8(`${OID_A} blob 4\nab`))).toEqual([]);
    const done = p.push(utf8('cd'));
    expect(done).toHaveLength(1);
    expect(p.push(utf8('\n'))).toEqual([]);
    expect(unwrap(p.end())).toEqual([]);
  });

  it('is chunk-invariant even when content contains LF', () => {
    const input = bytes(
      `${OID_A} blob ${String(blob.length)}\n`,
      blob,
      '\n',
      'x missing\n',
      `${OID_B} blob 1\n`,
      '\n',
      '\n',
    );
    expect(unwrap(feedChunks(new CatFileBatchParser(), oneByteChunks(input)))).toEqual(
      unwrap(new CatFileBatchParser().parseAll(input)),
    );
  });

  it.each<[string, Uint8Array, RegExp]>([
    ['an unknown header', utf8('what is this\n'), /unexpected response header/],
    ['an empty header', utf8('\n'), /unexpected response header/],
    ['a missing LF after the content', bytes(`${OID_A} blob 2\n`, 'abX'), /not followed by LF/],
    ['truncated content', bytes(`${OID_A} blob 10\n`, 'abc'), /ends inside a response/],
    ['a missing final LF', bytes(`${OID_A} blob 1\n`, 'a'), /ends inside a response/],
    ['an unterminated header', utf8(`${OID_A} blob`), /ends inside a response/],
  ])('rejects %s', (_what, input, reason) => {
    expectParseError(new CatFileBatchParser().parseAll(input), reason);
  });

  it('stops after an error', () => {
    const p = new CatFileBatchParser();
    p.push(utf8('bogus\n'));
    expect(p.error?.code).toBe('ParseError');
    expect(p.push(utf8(`${OID_A} blob 0\n\n`))).toEqual([]);
  });
});

describe('streaming parser lifecycle', () => {
  it('refuses push after end, a second end, and parseAll on a used parser', () => {
    const p = new LsFilesParser();
    p.push(utf8('a\0'));
    expect(() => p.parseAll(utf8('b\0'))).toThrow(/fresh parser/);
    unwrap(p.end());
    expect(() => p.push(utf8('c\0'))).toThrow(/after end/);
    expect(() => p.end()).toThrow(/twice/);
  });

  it('ignores empty chunks', () => {
    const p = new LsFilesParser();
    expect(p.push(new Uint8Array(0))).toEqual([]);
    expect(unwrap(p.end())).toEqual([]);
  });
});
