import { describe, expect, it } from 'vitest';

import { REDACTED, redact, redactText, secret } from './secret.js';

describe('secret', () => {
  it('returns the same string, branded', () => {
    const s = secret('pa55word');
    expect(s).toBe('pa55word');
    expect(typeof s).toBe('string');
  });

  it('does not register the empty string', () => {
    secret('');
    expect(redact('unchanged')).toBe('unchanged');
  });
});

describe('redact strings', () => {
  it('masks registered secrets everywhere, including overlaps and repeats', () => {
    secret('abcXYZ1');
    secret('XYZ1qq');
    expect(redact('pre abcXYZ1qq post abcXYZ1')).toBe(`pre ${REDACTED} post ${REDACTED}`);
  });

  it('prefers masking the longer secret when one contains another', () => {
    secret('zq7');
    secret('zq7-longer-77');
    expect(redact('x=zq7-longer-77;zq7')).toBe(`x=${REDACTED};${REDACTED}`);
  });

  it.each([
    ['https://user:pw@github.com/o/r.git', `https://${REDACTED}@github.com/o/r.git`],
    ['http://ghp_token@host:8080/x', `http://${REDACTED}@host:8080/x`],
    ['ssh://git@host/x', 'ssh://git@host/x'],
    ['ssh://git@host:7999/p/r.git', 'ssh://git@host:7999/p/r.git'],
    ['git+ssh://git@host/x', 'git+ssh://git@host/x'],
    ['SSH+GIT://git@host/x', 'SSH+GIT://git@host/x'],
    ['ssh://git:pw@host/x', `ssh://${REDACTED}@host/x`],
    ['sshx://git@host/x', `sshx://${REDACTED}@host/x`],
    ['https://git@host/x', `https://${REDACTED}@host/x`],
    [
      "fatal: unable to access 'https://u:p@h.example/': 403",
      `fatal: unable to access 'https://${REDACTED}@h.example/': 403`,
    ],
    ['https://host/path?q=a@b', 'https://host/path?q=a@b'],
    ['git@github.com:o/r.git', 'git@github.com:o/r.git'],
    ['no url here', 'no url here'],
  ])('URL credentials: %s', (input, expected) => {
    expect(redact(input)).toBe(expected);
  });

  it.each([
    ['https://h/x?access_token=abc&x=1', `https://h/x?access_token=${REDACTED}&x=1`],
    ['https://h/x?a=1&private_token=zz#frag', `https://h/x?a=1&private_token=${REDACTED}#frag`],
    ['https://h/x?PASSWORD=p', `https://h/x?PASSWORD=${REDACTED}`],
  ])('credential query parameters: %s', (input, expected) => {
    expect(redact(input)).toBe(expected);
  });

  it.each([
    ['Authorization: Bearer abc.def', `Authorization: Bearer ${REDACTED}`],
    ['authorization: basic dXNlcg==', `authorization: basic ${REDACTED}`],
    ['Proxy-Authorization: Negotiate YII=', `Proxy-Authorization: Negotiate ${REDACTED}`],
    ['Authorization: rawtoken', `Authorization: ${REDACTED}`],
    ['Authorization:\tBearer\tx y z', `Authorization:\tBearer\t${REDACTED}`],
    [
      'http.extraHeader=Authorization: token ghp_x',
      `http.extraHeader=Authorization: token ${REDACTED}`,
    ],
    ['a\nAuthorization: Bearer x\r\nb', `a\nAuthorization: Bearer ${REDACTED}\r\nb`],
  ])('Authorization headers: %j', (input, expected) => {
    expect(redact(input)).toBe(expected);
  });

  it('handles unicode and paths with spaces untouched', () => {
    const text = 'C:\\Users\\Zoë Ü\\my repo\\file name.txt ünïcødé 😀';
    expect(redact(text)).toBe(text);
  });

  it('redactText equals redact for strings', () => {
    expect(redactText('https://u:p@h/')).toBe(redact('https://u:p@h/'));
  });
});

describe('redact values', () => {
  it('passes primitives through', () => {
    for (const v of [1, true, null, undefined, 10n]) expect(redact(v)).toBe(v);
    const sym = Symbol('s');
    expect(redact(sym)).toBe(sym);
  });

  it('deep-copies plain objects and arrays without mutating input', () => {
    const input = { a: ['https://u:p@h/x'], b: { c: 'ok' } };
    const out = redact(input);
    expect(out).toEqual({ a: [`https://${REDACTED}@h/x`], b: { c: 'ok' } });
    expect(out).not.toBe(input);
    expect(input.a[0]).toBe('https://u:p@h/x');
  });

  it('blanks credential-like keys but keeps empty or nullish values', () => {
    expect(
      redact({
        password: 'x',
        Token: 42,
        access_token: 'y',
        apiKey: 'k',
        'api-key': 'k',
        cookie: 'c',
        credentials: { user: 'u' },
        passphrase: '',
        secret: null,
        clientSecret: undefined,
        username: 'alice',
      }),
    ).toEqual({
      password: REDACTED,
      Token: REDACTED,
      access_token: REDACTED,
      apiKey: REDACTED,
      'api-key': REDACTED,
      cookie: REDACTED,
      credentials: REDACTED,
      passphrase: '',
      secret: null,
      clientSecret: undefined,
      username: 'alice',
    });
  });

  it('handles null-prototype objects', () => {
    const o = Object.create(null) as Record<string, unknown>;
    o['password'] = 'x';
    expect(redact(o)).toEqual({ password: REDACTED });
  });

  it('copies Errors with redacted message, stack, own props and cause', () => {
    const cause = new Error('inner https://u:p@h/');
    const e = new Error('outer https://u:p@h/', { cause }) as Error & { code?: string };
    e.code = 'ENOENT';
    e.name = 'CustomError';
    const out = redact(e) as Error & { code?: string; cause?: Error };
    expect(out).toBeInstanceOf(Error);
    expect(out).not.toBe(e);
    expect(out.name).toBe('CustomError');
    expect(out.message).toBe(`outer https://${REDACTED}@h/`);
    expect(out.stack).not.toContain('u:p@');
    expect(out.code).toBe('ENOENT');
    expect(out.cause?.message).toBe(`inner https://${REDACTED}@h/`);
  });

  it('copies an Error whose cause is an own enumerable property once', () => {
    const e = new Error('x') as Error & { cause?: unknown };
    Object.defineProperty(e, 'cause', { value: 'https://u:p@h/', enumerable: true });
    const out = redact(e) as Error & { cause?: unknown };
    expect(out.cause).toBe(`https://${REDACTED}@h/`);
  });

  it('copies an Error without a stack', () => {
    const e = new Error('m');
    delete (e as { stack?: string }).stack;
    const out = redact(e) as Error;
    expect(out.message).toBe('m');
  });

  it('copies Maps (credential keys too) and Sets', () => {
    const m = new Map<unknown, unknown>([
      ['authorization', 'Bearer x'],
      ['url', 'https://u:p@h/'],
      [1, 'https://a:b@h/'],
    ]);
    const out = redact(m) as Map<unknown, unknown>;
    expect(out.get('authorization')).toBe(REDACTED);
    expect(out.get('url')).toBe(`https://${REDACTED}@h/`);
    expect(out.get(1)).toBe(`https://${REDACTED}@h/`);
    const s = redact(new Set(['https://u:p@h/', 2])) as Set<unknown>;
    expect([...s]).toEqual([`https://${REDACTED}@h/`, 2]);
  });

  it('preserves cycles', () => {
    const a: Record<string, unknown> = { url: 'https://u:p@h/' };
    a['self'] = a;
    const out = redact(a) as Record<string, unknown>;
    expect(out['self']).toBe(out);
    expect(out['url']).toBe(`https://${REDACTED}@h/`);
  });

  it('truncates very deep structures', () => {
    let deep: Record<string, unknown> = { leaf: 'x' };
    for (let i = 0; i < 40; i++) deep = { next: deep };
    expect(JSON.stringify(redact(deep))).toContain('[Truncated]');
  });

  it('passes non-plain objects through', () => {
    const bytes = new Uint8Array([1, 2]);
    class Handle {
      readonly password = 'x';
    }
    const h = new Handle();
    expect(redact(bytes)).toBe(bytes);
    expect(redact(h)).toBe(h);
  });

  it('forgets the oldest secrets beyond the registry bound', () => {
    secret('first-secret-registered');
    for (let i = 0; i < 1100; i++) secret(`bulk-secret-${String(i).padStart(5, '0')}`);
    expect(redact('bulk-secret-01099')).toBe(REDACTED);
    expect(redact('first-secret-registered')).toBe('first-secret-registered');
  });

  it('re-registering refreshes a secret', () => {
    secret('refreshed-secret');
    for (let i = 0; i < 1000; i++) secret(`r-${String(i).padStart(5, '0')}`);
    secret('refreshed-secret');
    for (let i = 0; i < 100; i++) secret(`s-${String(i).padStart(5, '0')}`);
    expect(redact('refreshed-secret')).toBe(REDACTED);
  });
});

describe('redact: exact boundaries and patterns', () => {
  it('uses the documented marker', () => {
    expect(REDACTED).toBe('[REDACTED]');
  });

  it.each([
    'access_token',
    'refresh_token',
    'id_token',
    'private_token',
    'token',
    'password',
    'passwd',
    'client_secret',
    'api_key',
    'api-key',
    'apikey',
    'key',
    'sig',
    'signature',
  ])('query parameter %s is redacted', (name) => {
    expect(redact(`https://h/p?x=1&${name}=v4lue&y=2`)).toBe(
      `https://h/p?x=1&${name}=${REDACTED}&y=2`,
    );
  });

  it('leaves non-credential query parameters alone', () => {
    const url = 'https://h/p?tokens=1&mykey=2&page=3';
    expect(redact(url)).toBe(url);
  });

  it.each([
    ['Authorization : Bearer abc', `Authorization : Bearer ${REDACTED}`],
    ['Authorization:Bearer abc', `Authorization:Bearer ${REDACTED}`],
    ['Authorization:abc', `Authorization:${REDACTED}`],
    ['authorization=Digest a=1, b=2', `authorization=Digest ${REDACTED}`],
    ['Authorization: NTLM x', `Authorization: NTLM ${REDACTED}`],
    ['Authorization: AWS4-HMAC-SHA256 Credential=x', `Authorization: AWS4-HMAC-SHA256 ${REDACTED}`],
    ['Authorization: Token t', `Authorization: Token ${REDACTED}`],
  ])('Authorization variants: %j', (input, expected) => {
    expect(redact(input)).toBe(expected);
  });

  it.each([
    'authorization',
    'Proxy-Authorization',
    'password',
    'passwd',
    'passphrase',
    'token',
    'accessToken',
    'access_token',
    'refreshToken',
    'refresh_token',
    'idToken',
    'id_token',
    'privateToken',
    'private_token',
    'secret',
    'clientSecret',
    'client_secret',
    'cookie',
    'Set-Cookie',
    'apiKey',
    'api_key',
    'privateKey',
    'private-key',
    'private_key',
    'credential',
    'credentials',
  ])('credential key %s is blanked', (key) => {
    expect(redact({ [key]: 'v' })).toEqual({ [key]: REDACTED });
  });

  it.each(['tokenizer', 'mytoken', 'secrets_dir', 'passwordHint', 'cookies', 'keyring'])(
    'key %s is not a credential key',
    (key) => {
      expect(redact({ [key]: 'v' })).toEqual({ [key]: 'v' });
    },
  );

  it('keeps exactly 1024 secrets: the 1025th registration forgets the oldest', () => {
    secret('boundary-oldest');
    for (let i = 1; i < 1024; i++) secret(`boundary-${String(i).padStart(5, '0')}`);
    expect(redact('boundary-oldest')).toBe(REDACTED);
    secret('boundary-last');
    expect(redact('boundary-oldest')).toBe('boundary-oldest');
    expect(redact('boundary-00001')).toBe(REDACTED);
  });

  it('copies the stack verbatim apart from redaction', () => {
    const e = new Error('m https://u:p@h/');
    const out = redact(e) as Error;
    expect(out.stack).toBe(String(redact(e.stack)));
  });

  it('does not invent a cause', () => {
    expect('cause' in (redact(new Error('x')) as Error)).toBe(false);
  });

  it('copies enumerable Error properties, blanking credential keys', () => {
    const e = Object.assign(new Error('x'), { password: 'p', url: 'https://u:p@h/' });
    const out = redact(e) as Error & { password: string; url: string };
    expect(out.password).toBe(REDACTED);
    expect(out.url).toBe(`https://${REDACTED}@h/`);
  });

  const nestArrays = (levels: number): unknown => {
    let v: unknown = 'leaf';
    for (let i = 0; i < levels; i++) v = [v];
    return v;
  };

  it('keeps 16 levels of containers and truncates the 17th', () => {
    expect(JSON.stringify(redact(nestArrays(16)))).toBe(JSON.stringify(nestArrays(16)));
    expect(JSON.stringify(redact(nestArrays(17)))).toContain('[Truncated]');
  });

  it('counts depth through Maps, Sets and Error causes too', () => {
    let m: unknown = 'leaf';
    for (let i = 0; i < 20; i++) m = new Map([['k', m]]);
    let inner: unknown = redact(m);
    for (let i = 0; i < 16 && inner instanceof Map; i++) inner = inner.get('k');
    expect(inner).toBe('[Truncated]');

    let s: unknown = 'leaf';
    for (let i = 0; i < 20; i++) s = new Set([s]);
    let si: unknown = redact(s);
    for (let i = 0; i < 16 && si instanceof Set; i++) si = [...si][0];
    expect(si).toBe('[Truncated]');

    let e: unknown = 'leaf';
    for (let i = 0; i < 20; i++) e = new Error(`e${String(i)}`, { cause: e });
    let ei: unknown = redact(e);
    let hops = 0;
    while (ei instanceof Error) {
      ei = ei.cause;
      hops++;
    }
    expect(ei).toBe('[Truncated]');
    expect(hops).toBe(16);

    let ep: unknown = 'leaf';
    for (let i = 0; i < 20; i++) ep = Object.assign(new Error('x'), { inner: ep });
    let epi: unknown = redact(ep);
    let epHops = 0;
    while (epi instanceof Error) {
      epi = (epi as Error & { inner: unknown }).inner;
      epHops++;
    }
    expect(epi).toBe('[Truncated]');
    expect(epHops).toBe(16);
  });
});
