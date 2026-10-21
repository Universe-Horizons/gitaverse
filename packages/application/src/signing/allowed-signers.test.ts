import { describe, expect, it } from 'vitest';

import {
  addSigner,
  parseAllowedSigners,
  parsePublicKey,
  removeSigner,
  validatePrincipal,
} from './allowed-signers.js';

const k1 = 'AAAAC3NzaC1lZDI1NTE5AAAAIOnePieceOfTestKeyMaterial1111111111111111';
const k2 = 'AAAAC3NzaC1lZDI1NTE5AAAAIOtwoPieceOfTestKeyMaterial2222222222222222';
const ed = (k: string, c = ''): string => `ssh-ed25519 ${k}${c === '' ? '' : ` ${c}`}`;
const key = { type: 'ssh-ed25519', key: k1, comment: 'me@laptop' };

const sample = [
  '# managed by hand',
  '',
  `alice@example.com ${ed(k1, 'alice laptop')}`,
  'this line is not understood',
  `bob@example.com,carol@example.com namespaces="git,file" ${ed(k2)}`,
  '',
].join('\n');

describe('parseAllowedSigners', () => {
  it('parses principals, options, key and comment with 1-based line numbers', () => {
    expect(parseAllowedSigners(sample)).toEqual([
      {
        principals: ['alice@example.com'],
        keyType: 'ssh-ed25519',
        key: k1,
        comment: 'alice laptop',
        line: 3,
      },
      {
        principals: ['bob@example.com', 'carol@example.com'],
        options: 'namespaces="git,file"',
        keyType: 'ssh-ed25519',
        key: k2,
        line: 5,
      },
    ]);
  });

  it('skips comments, blanks and malformed lines; an empty file has no entries', () => {
    expect(parseAllowedSigners('')).toEqual([]);
    expect(parseAllowedSigners('# x\n\n   \n  # y\nnonsense\n')).toEqual([]);
    expect(parseAllowedSigners(`a@b.c ssh-ed25519 not*base64`)).toEqual([]);
    expect(parseAllowedSigners(`a@b.c ssh-ed25519`)).toEqual([]);
    expect(parseAllowedSigners(`ssh-ed25519 ${k1}`)).toEqual([]);
  });

  it('handles CRLF, tabs, quoted principals with spaces and options containing spaces', () => {
    const text = `"a b@x.org"\t${ed(k1)}\r\ncarol@x.org valid-after="2024 01" ${ed(k2)}\r\n`;
    const r = parseAllowedSigners(text);
    expect(r.map((s) => s.principals)).toEqual([['a b@x.org'], ['carol@x.org']]);
    expect(r[1]?.options).toBe('valid-after="2024 01"');
  });

  it('accepts ecdsa, rsa and security-key types and unicode principals/comments', () => {
    const lines = [
      `ü@例え.jp ecdsa-sha2-nistp256 ${k1} ключ`,
      `x@y ssh-rsa ${k1}`,
      `x@y sk-ssh-ed25519@openssh.com ${k1}`,
    ].join('\n');
    const r = parseAllowedSigners(lines);
    expect(r.map((s) => s.keyType)).toEqual([
      'ecdsa-sha2-nistp256',
      'ssh-rsa',
      'sk-ssh-ed25519@openssh.com',
    ]);
    expect(r[0]?.principals).toEqual(['ü@例え.jp']);
    expect(r[0]?.comment).toBe('ключ');
  });

  it('copes with a very large file', () => {
    const big = Array.from({ length: 20000 }, (_, i) => `u${String(i)}@x ${ed(k1)}`).join('\n');
    expect(parseAllowedSigners(big)).toHaveLength(20000);
  });
});

describe('parsePublicKey', () => {
  it('parses type, key and comment, with an optional key:: prefix', () => {
    expect(parsePublicKey(`${ed(k1, 'a b  c')}\n`)).toEqual({
      ok: true,
      value: { type: 'ssh-ed25519', key: k1, comment: 'a b  c' },
    });
    expect(parsePublicKey(`key::${ed(k1)}`)).toMatchObject({ ok: true });
  });

  it.each([
    ['empty', ''],
    ['one token', 'ssh-ed25519'],
    ['unknown type', `ssh-bogus ${k1}`],
    ['plain word type', `hello ${k1}`],
    ['bad base64', 'ssh-ed25519 ###'],
    ['multi line', `${ed(k1)}\n${ed(k2)}`],
    ['nul', `${ed(k1)}\0`],
  ])('rejects %s', (_n, input) => {
    const r = parsePublicKey(input);
    expect(r.ok).toBe(false);
    if (!r.ok) expect(r.error.code).toBe('InvalidArgument');
  });
});

describe('validatePrincipal', () => {
  it.each(['a@b.c', '*@corp.example', 'ü@例え.jp'])('accepts %s', (p) => {
    expect(validatePrincipal(p)).toEqual({ ok: true, value: p });
  });
  it.each(['', 'a b', 'a,b', 'a"b', 'a\nb', 'a\u0000b', 'x'.repeat(257)])('rejects %j', (p) => {
    const r = validatePrincipal(p);
    expect(r.ok).toBe(false);
  });
});

describe('addSigner', () => {
  it('appends a git-namespaced entry and keeps everything else byte for byte', () => {
    const r = addSigner(sample, 'dave@example.com', key);
    expect(r.added).toBe(true);
    expect(r.text.startsWith(sample)).toBe(true);
    expect(r.text.endsWith(`dave@example.com namespaces="git" ${ed(k1, 'me@laptop')}\n`)).toBe(
      true,
    );
    expect(parseAllowedSigners(r.text).at(-1)?.principals).toEqual(['dave@example.com']);
  });

  it('is idempotent for the same principal and key (also inside a multi-principal line)', () => {
    expect(addSigner(sample, 'alice@example.com', key)).toEqual({ text: sample, added: false });
    expect(addSigner(sample, 'carol@example.com', { ...key, key: k2 }).added).toBe(false);
  });

  it('adds a second key for an existing principal', () => {
    const r = addSigner(sample, 'alice@example.com', { ...key, key: k2 });
    expect(r.added).toBe(true);
    expect(
      parseAllowedSigners(r.text).filter((s) => s.principals.includes('alice@example.com')),
    ).toHaveLength(2);
  });

  it('creates the file content from nothing, adds a missing final newline, keeps CRLF', () => {
    expect(addSigner('', 'a@b.c', { ...key, comment: '' }).text).toBe(
      `a@b.c namespaces="git" ${ed(k1)}\n`,
    );
    expect(addSigner('# c', 'a@b.c', key).text.startsWith('# c\na@b.c')).toBe(true);
    const crlf = addSigner('# c\r\nx@y ssh-rsa ' + k1 + '\r\n', 'a@b.c', key).text;
    expect(crlf.split('\r\n')).toHaveLength(4);
    expect(crlf.replace(/\r\n/g, '')).not.toContain('\n');
  });
});

describe('removeSigner', () => {
  it('deletes the entry of a single principal and keeps comments and unknown lines', () => {
    const r = removeSigner(sample, 'alice@example.com');
    expect(r.removed).toBe(1);
    expect(r.text).toBe(sample.replace(`alice@example.com ${ed(k1, 'alice laptop')}\n`, ''));
    expect(r.text).toContain('this line is not understood');
    expect(r.text).toContain('# managed by hand');
  });

  it('drops only the principal from a multi-principal entry and keeps its options', () => {
    const r = removeSigner(sample, 'bob@example.com');
    expect(r.removed).toBe(1);
    expect(r.text).toContain(`carol@example.com namespaces="git,file" ${ed(k2)}`);
    expect(r.text).not.toContain('bob@example.com');
  });

  it('removes every entry of the principal, and reports 0 (text unchanged) when absent', () => {
    const twice = `${sample}alice@example.com ${ed(k2)}\n`;
    expect(removeSigner(twice, 'alice@example.com').removed).toBe(2);
    expect(removeSigner(sample, 'nobody@example.com')).toEqual({ text: sample, removed: 0 });
  });

  it('preserves CRLF and a missing final newline', () => {
    const text = `# c\r\na@b.c ${ed(k1)}\r\nz@z.z ${ed(k2)}`;
    const r = removeSigner(text, 'a@b.c');
    expect(r.text).toBe(`# c\r\nz@z.z ${ed(k2)}`);
  });

  it('requantifies a quoted principal list that still needs quoting', () => {
    const text = `"a b@x,c@x" ${ed(k1)}\n`;
    expect(removeSigner(text, 'c@x').text).toBe(`"a b@x" ${ed(k1)}\n`);
  });

  it('leaves an empty file when the last entry goes', () => {
    expect(removeSigner(`a@b.c ${ed(k1)}\n`, 'a@b.c').text).toBe('');
  });
});
