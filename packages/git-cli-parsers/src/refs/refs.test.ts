import { describe, expect, it } from 'vitest';

import {
  OID_A,
  OID_B,
  bytes,
  expectParseError,
  feedChunks,
  oneByteChunks,
  unwrap,
  utf8,
} from '../__fixtures__/bytes.js';
import { FormatSpec, type ForEachRefAtom } from '../format/format-spec.js';

import { CheckRefFormatParser } from './check-ref-format-parser.js';
import { ForEachRefParser } from './for-each-ref-parser.js';

const caps = {
  version: { major: 2, minor: 43, patch: 0, raw: '2.43.0' },
  aheadBehindFormat: true,
};
const base = FormatSpec.forEachRef(caps).atoms;
const enriched = FormatSpec.forEachRef(caps, { enrich: ['annotation', 'aheadBehindHead'] }).atoms;

/** One for-each-ref record for `atoms`, values defaulting to empty. */
function ref(
  values: Partial<Record<ForEachRefAtom, string>>,
  atoms: readonly ForEachRefAtom[] = base,
): Uint8Array {
  return bytes(...atoms.flatMap((a) => [values[a] ?? '', [0]]), '\x1e\n');
}

const branch = (name: string, extra: Partial<Record<ForEachRefAtom, string>> = {}) =>
  ref({ refname: name, objectname: OID_A, objecttype: 'commit', HEAD: ' ', ...extra });

describe('ForEachRefParser', () => {
  const parse = (input: Uint8Array, atoms: readonly string[] = base) =>
    new ForEachRefParser(atoms).parseAll(input);

  it('returns nothing for a repository without refs', () => {
    expect(unwrap(parse(new Uint8Array(0)))).toEqual([]);
  });

  it('parses branches, HEAD and worktree paths with LF', () => {
    expect(
      unwrap(
        parse(
          bytes(
            branch('refs/heads/main', { HEAD: '*', worktreepath: '/repo/with\nnewline' }),
            branch('refs/heads/feature'),
          ),
        ),
      ),
    ).toEqual([
      {
        name: 'refs/heads/main',
        oid: OID_A,
        objectType: 'commit',
        isHead: true,
        worktreePath: '/repo/with\nnewline',
      },
      { name: 'refs/heads/feature', oid: OID_A, objectType: 'commit', isHead: false },
    ]);
  });

  it.each([
    ['ahead 3, behind 2', { ahead: 3, behind: 2 }],
    ['ahead 1', { ahead: 1, behind: 0 }],
    ['behind 7', { ahead: 0, behind: 7 }],
    ['', { ahead: 0, behind: 0 }],
    ['gone', { ahead: 0, behind: 0, gone: true }],
  ])('parses upstream tracking %j', (track, expected) => {
    const [r] = unwrap(
      parse(
        branch('refs/heads/main', {
          upstream: 'refs/remotes/origin/main',
          'upstream:remotename': 'origin',
          'upstream:track,nobracket': track,
        }),
      ),
    );
    expect(r?.upstream).toBe('refs/remotes/origin/main');
    expect(r?.upstreamRemote).toBe('origin');
    expect(r?.track).toEqual(expected);
  });

  it('omits upstreamRemote for a local upstream', () => {
    const [r] = unwrap(parse(branch('refs/heads/x', { upstream: 'refs/heads/main' })));
    expect(r?.upstreamRemote).toBeUndefined();
    expect(r?.track).toEqual({ ahead: 0, behind: 0 });
  });

  it.each(['ahead x', ', behind 1', 'ahead 1, ', 'sideways'])(
    'rejects tracking text %j',
    (track) => {
      expectParseError(
        parse(
          branch('refs/heads/main', {
            upstream: 'refs/heads/x',
            'upstream:track,nobracket': track,
          }),
        ),
        /tracking text/,
      );
    },
  );

  it('parses annotated tags with tagger, peeled id and body', () => {
    const [tag, light, noTagger] = unwrap(
      parse(
        bytes(
          ref(
            {
              refname: 'refs/tags/v1',
              objectname: OID_B,
              objecttype: 'tag',
              '*objectname': OID_A,
              HEAD: ' ',
              taggername: 'Zoë',
              taggeremail: '<zoe@example.com>',
              'taggerdate:raw': '1700000000 -0130',
              'contents:subject': 'Release 1',
              'contents:body': 'Notes\nline 2\n\n',
              'ahead-behind:HEAD': '0 4',
            },
            enriched,
          ),
          ref(
            {
              refname: 'refs/tags/light',
              objectname: OID_A,
              objecttype: 'commit',
              'contents:subject': 'commit subject',
              'ahead-behind:HEAD': '2 0',
            },
            enriched,
          ),
          ref(
            {
              refname: 'refs/tags/old',
              objectname: OID_B,
              objecttype: 'tag',
              '*objectname': OID_A,
              'contents:subject': 'no tagger',
            },
            enriched,
          ),
        ),
        enriched,
      ),
    );
    expect(tag).toEqual({
      name: 'refs/tags/v1',
      oid: OID_B,
      objectType: 'tag',
      peeled: OID_A,
      isHead: false,
      annotation: {
        tagger: { name: 'Zoë', email: 'zoe@example.com', time: 1700000000, offsetMinutes: -90 },
        subject: 'Release 1',
        body: 'Notes\nline 2',
      },
      aheadBehindHead: { ahead: 0, behind: 4 },
    });
    // Lightweight tags point at commits: no annotation.
    expect(light?.annotation).toBeUndefined();
    expect(light?.aheadBehindHead).toEqual({ ahead: 2, behind: 0 });
    expect(noTagger?.annotation).toEqual({ subject: 'no tagger', body: '' });
  });

  it('keeps a tagger email without brackets as is', () => {
    const [t] = unwrap(
      parse(
        ref(
          {
            refname: 'refs/tags/t',
            objectname: OID_B,
            objecttype: 'tag',
            taggername: 'A',
            taggeremail: 'plain@x',
            'taggerdate:raw': '1 +0000',
            'contents:subject': 's',
          },
          enriched,
        ),
        enriched,
      ),
    );
    expect(t?.annotation?.tagger?.email).toBe('plain@x');
  });

  it('works with a minimal atom list (no objecttype: commit assumed)', () => {
    const atoms = ['refname', 'objectname'];
    expect(unwrap(parse(bytes('refs/heads/x', [0], OID_A, [0], '\x1e\n'), atoms))).toEqual([
      { name: 'refs/heads/x', oid: OID_A, objectType: 'commit', isHead: false },
    ]);
  });

  it.each<[string, Uint8Array, RegExp]>([
    ['an invalid ref name', branch('refs/heads/a..b'), /ref name/],
    ['an invalid oid', ref({ refname: 'refs/heads/x', objectname: 'zz' }), /object id/],
    [
      'an unknown object type',
      ref({ refname: 'refs/heads/x', objectname: OID_A, objecttype: 'blobby' }),
      /object type/,
    ],
    [
      'an invalid peeled id',
      ref({ refname: 'refs/tags/x', objectname: OID_A, objecttype: 'tag', '*objectname': 'zz' }),
      /object id/,
    ],
    ['an invalid upstream', branch('refs/heads/x', { upstream: 'bad..up' }), /ref name/],
    ['a missing terminator', bytes(branch('refs/heads/x').subarray(0, -2)), /ends inside/],
    ['an unterminated last record', branch('refs/heads/x').subarray(0, -1), /ends inside/],
    ['too few fields at the end', bytes('refs/heads/x', [0], OID_A, [0], '\x1e\n'), /ends inside/],
    [
      'too few fields',
      bytes('refs/heads/x', [0], OID_A, [0], '\x1e\n', branch('refs/heads/y')),
      /terminator inside/,
    ],
    [
      'too many fields',
      bytes(branch('refs/heads/x').subarray(0, -2), 'extra', [0], '\x1e\n', branch('refs/heads/y')),
      /terminator missing/,
    ],
  ])('rejects %s', (_what, input, reason) => {
    expectParseError(parse(input), reason);
  });

  it('rejects invalid annotation and ahead-behind values', () => {
    const tag = (values: Partial<Record<ForEachRefAtom, string>>) =>
      parse(
        ref(
          {
            refname: 'refs/tags/t',
            objectname: OID_B,
            objecttype: 'tag',
            'contents:subject': 's',
            ...values,
          },
          enriched,
        ),
        enriched,
      );
    expectParseError(tag({ taggername: 'A', 'taggerdate:raw': 'yesterday' }), /tagger date/);
    expectParseError(tag({ 'ahead-behind:HEAD': 'x y' }), /ahead-behind/);
  });

  it('is chunk-invariant', () => {
    const input = bytes(
      branch('refs/heads/main', { HEAD: '*', worktreepath: '/w/ä\nb' }),
      branch('refs/heads/ü'),
    );
    expect(unwrap(feedChunks(new ForEachRefParser(base), oneByteChunks(input)))).toEqual(
      unwrap(parse(input)),
    );
  });

  it('rejects invalid atom lists (programmer errors)', () => {
    expect(() => new ForEachRefParser([])).toThrow(/at least one/);
    expect(() => new ForEachRefParser(['refname'])).toThrow(/required/);
    expect(() => new ForEachRefParser(['refname', 'objectname', 'bogus'])).toThrow(/unknown atom/);
  });
});

describe('CheckRefFormatParser', () => {
  const p = new CheckRefFormatParser();

  it('returns the normalised name', () => {
    expect(unwrap(p.parseAll(utf8('refs/heads/feature/x\n')))).toBe('refs/heads/feature/x');
    expect(unwrap(p.parseAll(utf8('refs/heads/x')))).toBe('refs/heads/x');
  });

  it.each(['', '\n', 'a\nb\n', 'refs/heads/a..b\n'])('rejects %j', (text) => {
    expectParseError(p.parseAll(utf8(text)));
  });
});
