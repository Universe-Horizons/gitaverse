import { describe, expect, it } from 'vitest';

import { parseColons, unescapeColons } from './colons.js';

const FPR = 'A'.repeat(24) + '0123456789ABCDEF';

function sec(extra: { validity?: string; caps?: string; expires?: string } = {}): string {
  return `sec:${extra.validity ?? 'u'}:255:22:0123456789ABCDEF:1700000000:${extra.expires ?? ''}::u:::${extra.caps ?? 'scESC'}:::+::ed25519:::0:`;
}
const fpr = (f = FPR): string => `fpr:::::::::${f}:`;
const uid = (text: string, validity = 'u'): string =>
  `uid:${validity}::::1700000000::HASH::${text}::::::::::0:`;
const ssb = (validity: string, caps: string): string =>
  `ssb:${validity}:255:18:FFFF000011112222:1700000001::::::${caps}:::+::cv25519::`;

const parse = (...lines: string[]) => {
  const r = parseColons(lines.join('\n'));
  if (!r.ok) throw new Error(`unexpected Err ${r.error.code}`);
  return r.value;
};

describe('parseColons', () => {
  it('returns an empty list for empty and blank input', () => {
    expect(parse()).toEqual([]);
    expect(parse('', '', '')).toEqual([]);
    expect(parseColons('   \n')).toEqual({ ok: true, value: [] });
  });

  it('parses sec/fpr/uid into a GpgKey', () => {
    const [k] = parse(sec(), fpr(), 'grp:::::::::GRIP:', uid('Ann <ann@example.org>'));
    expect(k).toEqual({
      keyId: '0123456789ABCDEF',
      fingerprint: FPR,
      userIds: ['Ann <ann@example.org>'],
      algorithm: 'ed25519',
      created: 1700000000,
      canSign: true,
      validity: 'valid',
    });
    expect(k).not.toHaveProperty('expires');
  });

  it('keeps several uids in gpg order', () => {
    const [k] = parse(
      sec(),
      fpr(),
      uid('One <1@x.org>'),
      uid('Two <2@x.org>'),
      uid('Three <3@x.org>'),
    );
    expect(k?.userIds).toEqual(['One <1@x.org>', 'Two <2@x.org>', 'Three <3@x.org>']);
  });

  it('drops revoked uids unless every uid is revoked', () => {
    const [a] = parse(sec(), fpr(), uid('Old <o@x.org>', 'r'), uid('New <n@x.org>'));
    expect(a?.userIds).toEqual(['New <n@x.org>']);
    const [b] = parse(sec({ validity: 'r' }), fpr(), uid('Only <o@x.org>', 'r'));
    expect(b?.userIds).toEqual(['Only <o@x.org>']);
    expect(b?.validity).toBe('revoked');
  });

  it('reports expiry, expired and revoked validity from gpg flags', () => {
    const [e, r, n] = parse(
      sec({ validity: 'e', expires: '1700001000' }),
      fpr(),
      sec({ validity: 'r' }),
      fpr(),
      sec({ expires: '1900000000' }),
      fpr(),
    );
    expect(e).toMatchObject({ validity: 'expired', expires: 1700001000 });
    expect(r?.validity).toBe('revoked');
    expect(n).toMatchObject({ validity: 'valid', expires: 1900000000 });
  });

  it.each([
    ['u', 'valid'],
    ['f', 'valid'],
    ['m', 'valid'],
    ['n', 'valid'],
    ['-', 'unknown'],
    ['q', 'unknown'],
    ['o', 'unknown'],
    ['', 'unknown'],
    ['e', 'expired'],
    ['r', 'revoked'],
    ['i', 'invalid'],
    ['d', 'invalid'],
  ])('maps validity flag %j to %s', (flag, expected) => {
    expect(parse(sec({ validity: flag }), fpr())[0]?.validity).toBe(expected);
  });

  it('canSign: primary capability', () => {
    expect(parse(sec({ caps: 'sc' }), fpr())[0]?.canSign).toBe(true);
    expect(parse(sec({ caps: 'c' }), fpr())[0]?.canSign).toBe(false);
  });

  it('canSign: uppercase summary capabilities of the primary do not count', () => {
    expect(parse(sec({ caps: 'cSC' }), fpr())[0]?.canSign).toBe(false);
  });

  it('canSign: a usable signing subkey counts; revoked, expired and invalid ones do not', () => {
    const base = [sec({ caps: 'c' }), fpr()];
    expect(parse(...base, ssb('u', 's'), fpr('B'.repeat(40)))[0]?.canSign).toBe(true);
    expect(parse(...base, ssb('u', 'e'), fpr('B'.repeat(40)))[0]?.canSign).toBe(false);
    for (const v of ['r', 'e', 'i']) {
      expect(parse(...base, ssb(v, 's'), fpr('B'.repeat(40)))[0]?.canSign).toBe(false);
    }
  });

  it('uses the primary fingerprint, not a subkey fingerprint', () => {
    const [k] = parse(sec(), fpr(FPR), uid('A <a@x.org>'), ssb('u', 's'), fpr('C'.repeat(40)));
    expect(k?.fingerprint).toBe(FPR);
  });

  it('upper-cases ids and fingerprints', () => {
    const [k] = parse(
      'sec:u:255:22:abcdef0123456789:1700000000:::u:::sc:::+::ed25519:::0:',
      fpr('abcdef'.repeat(6) + 'abcd'),
    );
    expect(k?.keyId).toBe('ABCDEF0123456789');
    expect(k?.fingerprint).toBe(('ABCDEF'.repeat(6) + 'ABCD').toUpperCase());
  });

  it('handles several keys and ignores unrelated records', () => {
    const keys = parse(
      'tru::1:1700000000:0:3:1:5',
      sec(),
      fpr(),
      uid('One <1@x.org>'),
      'pub:u:255:22:1111222233334444:1700000000:::u:::scESC:::::ed25519:::0:',
      fpr('D'.repeat(40)),
      uid('Public <p@x.org>'),
      sec(),
      fpr('E'.repeat(40)),
      uid('Two <2@x.org>'),
      'cfg:version:2.4.4',
    );
    expect(keys.map((k) => k.fingerprint)).toEqual([FPR, 'E'.repeat(40)]);
    expect(keys.map((k) => k.userIds)).toEqual([['One <1@x.org>'], ['Two <2@x.org>']]);
  });

  it('accepts CRLF line ends and a missing final newline', () => {
    const text = [sec(), fpr(), uid('Win <w@x.org>')].join('\r\n') + '\r\n';
    expect(parseColons(text)).toEqual(parseColons(text.replace(/\r\n/g, '\n')));
    expect(parseColons(text.trimEnd())).toEqual(parseColons(text.replace(/\r\n/g, '\n')));
  });

  it('decodes escaped colons and unicode in uids', () => {
    const [k] = parse(sec(), fpr(), uid('Colon\\x3a Name \\x5c Ünï <c@x.org>'));
    expect(k?.userIds).toEqual(['Colon: Name \\ Ünï <c@x.org>']);
  });

  it('maps algorithms', () => {
    // Field 17 is the curve: build lines with explicit positions.
    const line = (id: string, len: string, curve: string): string => {
      const f = [
        'sec',
        'u',
        len,
        id,
        '0123456789ABCDEF',
        '1700000000',
        '',
        '',
        'u',
        '',
        '',
        'sc',
        '',
        '',
        '+',
        '',
        curve,
      ];
      return f.join(':');
    };
    const a = (id: string, len: string, curve = ''): string | undefined =>
      parse(line(id, len, curve), fpr())[0]?.algorithm;
    expect(a('1', '4096')).toBe('rsa4096');
    expect(a('3', '2048')).toBe('rsa2048');
    expect(a('17', '3072')).toBe('dsa3072');
    expect(a('16', '2048')).toBe('elgamal2048');
    expect(a('22', '255', 'Ed25519')).toBe('ed25519');
    expect(a('22', '255')).toBe('eddsa');
    expect(a('19', '256', 'nistp256')).toBe('nistp256');
    expect(a('19', '256')).toBe('ecdsa');
    expect(a('18', '255', 'cv25519')).toBe('cv25519');
    expect(a('18', '255')).toBe('ecdh');
    expect(a('99', '0')).toBe('algo99');
    expect(a('1', '0')).toBe('rsa');
  });

  it('accepts the ISO creation time of old gpg versions', () => {
    const [k] = parse(
      'sec:u:255:22:0123456789ABCDEF:20230102T030405:20240102T030405::u:::sc:::+::ed25519:::0:',
      fpr(),
    );
    expect(k?.created).toBe(Date.UTC(2023, 0, 2, 3, 4, 5) / 1000);
    expect(k?.expires).toBe(Date.UTC(2024, 0, 2, 3, 4, 5) / 1000);
  });

  it('treats an unparsable expiry as no expiry', () => {
    const [k] = parse(
      'sec:u:255:22:0123456789ABCDEF:1700000000:garbage::u:::sc:::+::ed25519:::0:',
      fpr(),
    );
    expect(k).not.toHaveProperty('expires');
  });

  it('fails with ParseError on a malformed sec record', () => {
    for (const bad of [
      'sec:u:255:22:ZZ:1700000000',
      'sec:u:255:22::1700000000',
      'sec:u:255:22:0123456789ABCDEF:notatime',
      'sec',
    ]) {
      const r = parseColons(`${bad}\n${fpr()}\n`);
      expect(r.ok).toBe(false);
      if (!r.ok) expect(r.error.code).toBe('ParseError');
    }
  });

  it('fails with ParseError for a key without fingerprint', () => {
    for (const text of [sec(), `${sec()}\n${sec()}\n${fpr()}`, `${sec()}\nfpr:::::::::XYZ:\n`]) {
      const r = parseColons(text);
      expect(r.ok).toBe(false);
      if (!r.ok) expect(r.error.code).toBe('ParseError');
    }
  });

  it('ignores records before the first sec and orphan uid/ssb/fpr records', () => {
    expect(parse(uid('x'), ssb('u', 's'), fpr())).toEqual([]);
  });

  it('parses a large listing completely and in order', () => {
    const lines: string[] = [];
    for (let i = 0; i < 5000; i++)
      lines.push(
        sec(),
        fpr(),
        uid(`User ${String(i)} <u${String(i)}@x.org>`),
        ssb('u', 's'),
        fpr('F'.repeat(40)),
      );
    const keys = parse(...lines);
    expect(keys).toHaveLength(5000);
    expect(keys[4999]?.userIds).toEqual(['User 4999 <u4999@x.org>']);
    expect(keys.every((k) => k.fingerprint === FPR && k.canSign)).toBe(true);
  });
});

describe('unescapeColons', () => {
  it('returns plain text unchanged', () => {
    expect(unescapeColons('plain')).toBe('plain');
    expect(unescapeColons('')).toBe('');
  });

  it('decodes hex escapes, including multi-byte UTF-8 sequences', () => {
    expect(unescapeColons('a\\x3ab')).toBe('a:b');
    expect(unescapeColons('\\xc3\\xa9')).toBe('é');
    expect(unescapeColons('\\x5cx41')).toBe('\\x41');
  });

  it('keeps malformed escapes verbatim', () => {
    expect(unescapeColons('\\xZZ')).toBe('\\xZZ');
    expect(unescapeColons('end\\x3')).toBe('end\\x3');
    expect(unescapeColons('\\x')).toBe('\\x');
  });
});
