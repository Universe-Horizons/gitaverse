import { describe, expect, it } from 'vitest';

import { AppError, secret, type CallOptions, type Result } from '@git-averse/kernel';
import type { ProcessSpawnerPort } from '@git-averse/ports';
import {
  ControllableProcessSpawner,
  FakeClock,
  FakeEnv,
  FakeProcessSpawner,
} from '@git-averse/testing';

import { renderKeyParameters } from './gpg-cli.js';

import { GpgCli } from './index.js';

const FPR = '1C63DF6FD75DB0E8F8C79480DF3335369248B2D5';
const LISTING = [
  'sec:u:255:22:DF3335369248B2D5:1792555600:::u:::scSC:::+::ed25519:::0:',
  `fpr:::::::::${FPR}:`,
  'uid:u::::1792555600::H::Ann <ann@example.org>::::::::::0:',
  '',
].join('\n');

const decode = (b: Uint8Array): string => new TextDecoder().decode(b);

function errOf<T>(r: Result<T>): AppError {
  if (r.ok) throw new Error('expected Err');
  return r.error;
}
function valueOf<T>(r: Result<T>): T {
  if (!r.ok) throw new Error(`expected Ok, got ${r.error.code}`);
  return r.value;
}

function setup(opts: { vars?: Record<string, string>; homeDir?: string; program?: string } = {}) {
  const spawner = new FakeProcessSpawner();
  const env = new FakeEnv({ vars: { PATH: '/usr/bin', HOME: '/home/test', ...opts.vars } });
  const gpg = new GpgCli(spawner, env, {
    ...(opts.homeDir === undefined ? {} : { homeDir: opts.homeDir }),
    ...(opts.program === undefined ? {} : { program: opts.program }),
  });
  return { spawner, gpg, env };
}

const isList = (spec: { args: readonly string[] }): boolean =>
  spec.args.includes('--list-secret-keys');

describe('GpgCli.listSecretKeys', () => {
  it('spawns gpg with colon-listing arguments and parses the output', async () => {
    const { spawner, gpg } = setup();
    spawner.on(isList).stdout(LISTING);
    const keys = valueOf(await gpg.listSecretKeys());
    expect(keys).toHaveLength(1);
    expect(keys[0]).toMatchObject({ fingerprint: FPR, keyId: 'DF3335369248B2D5' });
    expect(spawner.argvs[0]).toEqual([
      '--batch',
      '--no-tty',
      '--with-colons',
      '--fixed-list-mode',
      '--fingerprint',
      '--list-secret-keys',
    ]);
    expect(spawner.calls[0]?.spec.executable).toBe('gpg');
    expect(spawner.calls[0]?.spec.stdin).toBe('ignore');
    spawner.verifyAllConsumed();
  });

  it('parses chunked output split at arbitrary points', async () => {
    const { spawner, gpg } = setup();
    spawner.on(isList).stdout(LISTING.split(/(?<=.{7})/));
    expect(valueOf(await gpg.listSecretKeys())).toHaveLength(1);
  });

  it('uses a custom program', async () => {
    const { spawner, gpg } = setup({ program: '/opt/gnupg/bin/gpg2' });
    spawner.on(isList).stdout('');
    expect(valueOf(await gpg.listSecretKeys())).toEqual([]);
    expect(spawner.calls[0]?.spec.executable).toBe('/opt/gnupg/bin/gpg2');
  });

  it('passes GNUPGHOME only when homeDir is set', async () => {
    const without = setup();
    without.spawner.on(isList).stdout('');
    await without.gpg.listSecretKeys();
    expect(without.spawner.calls[0]?.spec.env).not.toHaveProperty('GNUPGHOME');

    const withHome = setup({ homeDir: '/tmp/with space/gnupg' });
    withHome.spawner.on(isList).stdout('');
    await withHome.gpg.listSecretKeys();
    expect(withHome.spawner.calls[0]?.spec.env['GNUPGHOME']).toBe('/tmp/with space/gnupg');
    expect(withHome.spawner.calls[0]?.args.join(' ')).not.toContain('gnupg');
  });

  it('homeDir overrides an inherited GNUPGHOME; other inherited variables are kept', async () => {
    const { spawner, gpg } = setup({ homeDir: '/mine', vars: { GNUPGHOME: '/theirs' } });
    spawner.on(isList).stdout('');
    await gpg.listSecretKeys();
    const env = spawner.calls[0]?.spec.env;
    expect(env?.['GNUPGHOME']).toBe('/mine');
    expect(env?.['PATH']).toBe('/usr/bin');
    expect(env?.['LC_ALL']).toBe('C');
  });

  it('keeps an inherited GNUPGHOME when homeDir is not set', async () => {
    const { spawner, gpg } = setup({ vars: { GNUPGHOME: '/theirs' } });
    spawner.on(isList).stdout('');
    await gpg.listSecretKeys();
    expect(spawner.calls[0]?.spec.env['GNUPGHOME']).toBe('/theirs');
  });

  it('maps a missing gpg to NotFound', async () => {
    const { spawner, gpg } = setup();
    spawner.on(isList).spawnError('NotFound');
    expect(errOf(await gpg.listSecretKeys()).code).toBe('NotFound');
  });

  it('maps other spawn failures to Io and keeps the cause', async () => {
    const { spawner, gpg } = setup();
    spawner.on(isList).spawnError('Internal');
    const e = errOf(await gpg.listSecretKeys());
    expect(e.code).toBe('Io');
    expect(AppError.is(e.cause) && e.cause.code).toBe('Internal');
  });

  it('maps a non-zero exit to Io with the stderr tail and exit code', async () => {
    const { spawner, gpg } = setup();
    spawner.on(isList).stderr('gpg: fatal: bad keyring').exit(2);
    const e = errOf(await gpg.listSecretKeys());
    expect(e.code).toBe('Io');
    expect(e.details.exitCode).toBe(2);
    expect(e.details.stderrTail).toContain('bad keyring');
  });

  it('treats the "no secret key" exit of old gpg versions as an empty keyring', async () => {
    const { spawner, gpg } = setup();
    spawner.on(isList).stderr('gpg: error reading key: No secret key').exit(2);
    expect(valueOf(await gpg.listSecretKeys())).toEqual([]);
  });

  it('a signal-terminated gpg is an Io error', async () => {
    const { spawner, gpg } = setup();
    spawner.on(isList).signal('SIGSEGV');
    const e = errOf(await gpg.listSecretKeys());
    expect(e.code).toBe('Io');
    expect(e.details['signal']).toBe('SIGSEGV');
  });

  it('maps unparsable output to ParseError', async () => {
    const { spawner, gpg } = setup();
    spawner.on(isList).stdout('sec:u:255:22:NOTHEX:1700000000\n');
    expect(errOf(await gpg.listSecretKeys()).code).toBe('ParseError');
  });

  it('returns Cancelled without spawning when the signal is already aborted', async () => {
    const { spawner, gpg } = setup();
    const ac = new AbortController();
    ac.abort();
    expect(errOf(await gpg.listSecretKeys({ signal: ac.signal })).code).toBe('Cancelled');
    expect(spawner.calls).toHaveLength(0);
  });

  it('kills gpg and returns Cancelled when aborted mid-run', async () => {
    const spawner = new ControllableProcessSpawner({ exitOnKill: true });
    const gpg = new GpgCli(spawner, new FakeEnv());
    const ac = new AbortController();
    const pending = gpg.listSecretKeys({ signal: ac.signal });
    const proc = await spawner.next();
    proc.emitStdout('sec:u:255');
    ac.abort();
    expect(await proc.killed).toBe('tree');
    expect(errOf(await pending).code).toBe('Cancelled');
  });

  it('returns the Timeout carried by an abort reason', async () => {
    const spawner = new ControllableProcessSpawner({ exitOnKill: true });
    const gpg = new GpgCli(spawner, new FakeEnv());
    const ac = new AbortController();
    const pending = gpg.listSecretKeys({ signal: ac.signal });
    await spawner.next();
    ac.abort(AppError.timeout(5));
    expect(errOf(await pending).code).toBe('Timeout');
  });

  it('fails instead of buffering unbounded output', async () => {
    const spawner = new ControllableProcessSpawner({ exitOnKill: true });
    const gpg = new GpgCli(spawner, new FakeEnv());
    const pending = gpg.listSecretKeys();
    const proc = await spawner.next();
    const chunk = new Uint8Array(8 * 1024 * 1024).fill(0x61);
    for (let i = 0; i < 9; i++) proc.emitStdout(chunk);
    expect(await proc.killed).toBe('tree');
    expect(errOf(await pending).code).toBe('Io');
  });

  it('handles very long stderr by keeping only a bounded tail in the error', async () => {
    const { spawner, gpg } = setup();
    spawner.on(isList).stderr('x'.repeat(100_000)).exit(1);
    const e = errOf(await gpg.listSecretKeys());
    expect(e.details.stderrTail?.length).toBeLessThanOrEqual(4096);
  });
});

describe('GpgCli child environment', () => {
  it('on win32 replaces differently cased GNUPGHOME and LC_ALL instead of duplicating them', async () => {
    const spawner = new FakeProcessSpawner();
    const env = new FakeEnv({
      platform: 'win32',
      vars: { Path: 'C:\\Windows', GnuPGHome: 'C:\\theirs', lc_all: 'de_DE', GPG_TTY: 'con' },
    });
    const gpg = new GpgCli(spawner, env, { homeDir: 'C:\\mine' });
    spawner.on(isList).stdout('');
    valueOf(await gpg.listSecretKeys());
    expect(spawner.calls[0]?.spec.env).toEqual({
      Path: 'C:\\Windows',
      GPG_TTY: 'con',
      LC_ALL: 'C',
      GNUPGHOME: 'C:\\mine',
    });
  });

  it('on win32 keeps a differently cased inherited GNUPGHOME when homeDir is not set', async () => {
    const spawner = new FakeProcessSpawner();
    const env = new FakeEnv({ platform: 'win32', vars: { GnuPGHome: 'C:\\theirs' } });
    spawner.on(isList).stdout('');
    valueOf(await new GpgCli(spawner, env).listSecretKeys());
    expect(spawner.calls[0]?.spec.env).toEqual({ GnuPGHome: 'C:\\theirs', LC_ALL: 'C' });
  });

  it('on linux variable names are case-sensitive, so only exact matches are replaced', async () => {
    const spawner = new FakeProcessSpawner();
    const env = new FakeEnv({ vars: { gnupghome: '/lower', GNUPGHOME: '/theirs' } });
    spawner.on(isList).stdout('');
    valueOf(await new GpgCli(spawner, env, { homeDir: '/mine' }).listSecretKeys());
    expect(spawner.calls[0]?.spec.env).toEqual({
      gnupghome: '/lower',
      GNUPGHOME: '/mine',
      LC_ALL: 'C',
    });
  });
});

describe('GpgCli timeouts', () => {
  /** Wraps a spawner so the test can see the `CallOptions` each spawn received. */
  function observed(inner: ProcessSpawnerPort): {
    spawner: ProcessSpawnerPort;
    seen: (CallOptions | undefined)[];
  } {
    const seen: (CallOptions | undefined)[] = [];
    return {
      seen,
      spawner: {
        spawn: (spec, o) => {
          seen.push(o);
          return inner.spawn(spec, o);
        },
      },
    };
  }

  it('with a clock, enforces timeoutMs itself: kills gpg and fails with Timeout', async () => {
    const clock = new FakeClock();
    const inner = new ControllableProcessSpawner({ exitOnKill: true });
    const { spawner, seen } = observed(inner);
    const gpg = new GpgCli(spawner, new FakeEnv(), { clock });
    const pending = gpg.listSecretKeys({ timeoutMs: 250, priority: 'background' });
    const proc = await inner.next();
    expect(seen[0]).not.toHaveProperty('timeoutMs');
    expect(seen[0]?.priority).toBe('background');
    expect(clock.pendingTimers).toBe(1);
    await clock.advance(249);
    expect(proc.killMode).toBeUndefined();
    await clock.advance(1);
    expect(await proc.killed).toBe('tree');
    const e = errOf(await pending);
    expect(e.code).toBe('Timeout');
    expect(e.details['timeoutMs']).toBe(250);
    expect(clock.pendingTimers).toBe(0);
  });

  it('with a clock, releases the deadline timer when gpg finishes in time', async () => {
    const clock = new FakeClock();
    const spawner = new FakeProcessSpawner();
    spawner.on(isList).stdout(LISTING);
    const gpg = new GpgCli(spawner, new FakeEnv(), { clock });
    expect(valueOf(await gpg.listSecretKeys({ timeoutMs: 1000 }))).toHaveLength(1);
    expect(clock.pendingTimers).toBe(0);
  });

  it('with a clock, a zero timeout fails with Timeout before spawning', async () => {
    const spawner = new FakeProcessSpawner();
    const gpg = new GpgCli(spawner, new FakeEnv(), { clock: new FakeClock() });
    expect(errOf(await gpg.version({ timeoutMs: 0 })).code).toBe('Timeout');
    expect(spawner.calls).toHaveLength(0);
  });

  it('with a clock, the caller signal still wins and reports Cancelled', async () => {
    const clock = new FakeClock();
    const inner = new ControllableProcessSpawner({ exitOnKill: true });
    const gpg = new GpgCli(inner, new FakeEnv(), { clock });
    const ac = new AbortController();
    const pending = gpg.listSecretKeys({ timeoutMs: 1000, signal: ac.signal });
    await inner.next();
    ac.abort();
    expect(errOf(await pending).code).toBe('Cancelled');
    expect(clock.pendingTimers).toBe(0);
  });

  it('without a clock, hands timeoutMs and a signal linked to the caller to the spawner', async () => {
    const inner = new ControllableProcessSpawner({ exitOnKill: true });
    const { spawner, seen } = observed(inner);
    const ac = new AbortController();
    const gpg = new GpgCli(spawner, new FakeEnv());
    const pending = gpg.listSecretKeys({ timeoutMs: 42, signal: ac.signal, correlationId: 'c1' });
    await inner.next();
    expect(seen[0]?.timeoutMs).toBe(42);
    expect(seen[0]?.correlationId).toBe('c1');
    // The spawner receives a linked signal that follows the caller's one while gpg runs.
    expect(seen[0]?.signal?.aborted).toBe(false);
    ac.abort();
    expect(seen[0]?.signal?.aborted).toBe(true);
    expect(errOf(await pending).code).toBe('Cancelled');
  });
});

describe('GpgCli.version', () => {
  const isVersion = (spec: { args: readonly string[] }): boolean => spec.args[0] === '--version';

  it('extracts the version from the first line', async () => {
    const { spawner, gpg } = setup();
    spawner
      .on(isVersion)
      .stdout('gpg (GnuPG) 2.4.4\nlibgcrypt 1.10.3\nCopyright (C) 2024 g10 Code GmbH\n');
    expect(valueOf(await gpg.version())).toBe('2.4.4');
    expect(spawner.argvs[0]).toEqual(['--version']);
  });

  it.each([
    ['gpg (GnuPG) 2.2.27', '2.2.27'],
    ['gpg (GnuPG/MacGPG2) 2.2.34', '2.2.34'],
    ['gpg.exe (GnuPG) 2.4.5-unstable', '2.4.5-unstable'],
    ['gpg (GnuPG) 2.4.4\r', '2.4.4'],
    ['something unexpected', 'something unexpected'],
  ])('parses %j', async (line, expected) => {
    const { spawner, gpg } = setup();
    spawner.on(isVersion).stdout(`${line}\nmore\n`);
    expect(valueOf(await gpg.version())).toBe(expected);
  });

  it('returns null when gpg is not installed', async () => {
    const { spawner, gpg } = setup();
    spawner.on(isVersion).spawnError('NotFound');
    expect(valueOf(await gpg.version())).toBeNull();
  });

  it('fails with ParseError on empty output and Io on a failing gpg', async () => {
    const a = setup();
    a.spawner.on(isVersion).stdout('');
    expect(errOf(await a.gpg.version()).code).toBe('ParseError');
    const b = setup();
    b.spawner.on(isVersion).exit(1);
    expect(errOf(await b.gpg.version()).code).toBe('Io');
  });

  it('propagates cancellation', async () => {
    const { gpg } = setup();
    const ac = new AbortController();
    ac.abort();
    expect(errOf(await gpg.version({ signal: ac.signal })).code).toBe('Cancelled');
  });
});

describe('GpgCli.generateKey', () => {
  const isGen = (spec: { args: readonly string[] }): boolean => spec.args.includes('--gen-key');

  function scripted(extra: { homeDir?: string } = {}) {
    const s = setup(extra);
    s.spawner.on(isGen).stdout(`[GNUPG:] KEY_CREATED B ${FPR}\n`).stderr('gpg: key created');
    s.spawner.on(isList).stdout(LISTING);
    return s;
  }

  it('sends the parameter file on stdin, never in argv, then lists the new key', async () => {
    const { spawner, gpg } = scripted();
    const key = valueOf(
      await gpg.generateKey({ name: 'Ann Example', email: 'ann@example.org', comment: 'work' }),
    );
    expect(key.fingerprint).toBe(FPR);
    const gen = spawner.calls[0];
    expect(gen?.args).toEqual(['--batch', '--no-tty', '--status-fd', '1', '--gen-key']);
    const stdin = decode(gen?.stdin ?? new Uint8Array());
    expect(stdin).toContain('Name-Real: Ann Example\n');
    expect(stdin).toContain('Name-Comment: work\n');
    expect(stdin).toContain('Name-Email: ann@example.org\n');
    expect(stdin).toContain('Key-Type: EDDSA\n');
    expect(stdin).toContain('Expire-Date: 0\n');
    expect(stdin).toContain('%no-protection\n');
    expect(stdin.endsWith('%commit\n')).toBe(true);
    for (const arg of gen?.args ?? []) {
      expect(arg).not.toContain('Ann');
      expect(arg).not.toContain('ann@example.org');
    }
    expect(gen?.stdinClosed).toBe(true);
    expect(spawner.calls[1]?.args.at(-1)).toBe(FPR);
    expect(spawner.calls[1]?.args).toContain('--list-secret-keys');
    spawner.verifyAllConsumed();
  });

  it('passes the passphrase on stdin only and enables loopback pinentry', async () => {
    const { spawner, gpg } = scripted();
    const pass = secret('correct horse battery staple');
    valueOf(await gpg.generateKey({ name: 'Ann', email: 'ann@example.org', passphrase: pass }));
    const gen = spawner.calls[0];
    expect(gen?.args).toEqual([
      '--batch',
      '--no-tty',
      '--status-fd',
      '1',
      '--pinentry-mode',
      'loopback',
      '--gen-key',
    ]);
    const stdin = decode(gen?.stdin ?? new Uint8Array());
    expect(stdin).toContain('Passphrase: correct horse battery staple\n');
    expect(stdin).not.toContain('%no-protection');
    for (const call of spawner.calls) {
      expect(JSON.stringify([call.args, call.spec.env])).not.toContain('correct horse');
    }
  });

  it('honours homeDir for key generation as well', async () => {
    const { spawner, gpg } = scripted({ homeDir: '/tmp/gh' });
    valueOf(await gpg.generateKey({ name: 'Ann', email: 'ann@example.org' }));
    for (const call of spawner.calls) expect(call.spec.env['GNUPGHOME']).toBe('/tmp/gh');
  });

  it('maps a missing gpg to NotFound', async () => {
    const { spawner, gpg } = setup();
    spawner.on(isGen).spawnError('NotFound');
    expect(errOf(await gpg.generateKey({ name: 'Ann', email: 'ann@example.org' })).code).toBe(
      'NotFound',
    );
  });

  it('maps a failing gpg to Io and does not leak the passphrase into the error', async () => {
    const { spawner, gpg } = setup();
    spawner.on(isGen).stderr('gpg: key generation failed: pinentry cancelled').exit(2);
    const e = errOf(
      await gpg.generateKey({
        name: 'Ann',
        email: 'ann@example.org',
        passphrase: secret('hunter2-secret'),
      }),
    );
    expect(e.code).toBe('Io');
    expect(e.details.exitCode).toBe(2);
    expect(JSON.stringify(e)).not.toContain('hunter2-secret');
  });

  it('fails with Io when gpg reports no created key', async () => {
    const { spawner, gpg } = setup();
    spawner.on(isGen).stdout('[GNUPG:] PROGRESS primegen\n');
    expect(errOf(await gpg.generateKey({ name: 'Ann', email: 'ann@example.org' })).code).toBe('Io');
  });

  it('fails with Io when the new key is not in the following listing', async () => {
    const { spawner, gpg } = setup();
    spawner.on(isGen).stdout(`[GNUPG:] KEY_CREATED B ${'AB'.repeat(20)}\n`);
    spawner.on(isList).stdout(LISTING);
    expect(errOf(await gpg.generateKey({ name: 'Ann', email: 'ann@example.org' })).code).toBe('Io');
  });

  it('propagates a listing failure after creation', async () => {
    const { spawner, gpg } = setup();
    spawner.on(isGen).stdout(`[GNUPG:] KEY_CREATED B ${FPR}\n`);
    spawner.on(isList).exit(2);
    expect(errOf(await gpg.generateKey({ name: 'Ann', email: 'ann@example.org' })).code).toBe('Io');
  });

  it('rejects an unusable spec with InvalidArgument without spawning', async () => {
    const { spawner, gpg } = setup();
    for (const spec of [
      { name: '', email: 'a@b.org' },
      { name: 'A', email: '' },
      { name: 'A\nKey-Type: RSA', email: 'a@b.org' },
      { name: 'A', email: 'a@b.org\n%commit' },
      { name: 'A', email: 'not-an-email' },
      { name: 'A <x>', email: 'a@b.org' },
    ]) {
      expect(errOf(await gpg.generateKey(spec)).code).toBe('InvalidArgument');
    }
    expect(spawner.calls).toHaveLength(0);
  });

  it('propagates cancellation before spawning', async () => {
    const { spawner, gpg } = setup();
    const ac = new AbortController();
    ac.abort();
    expect(
      errOf(await gpg.generateKey({ name: 'A', email: 'a@b.org' }, { signal: ac.signal })).code,
    ).toBe('Cancelled');
    expect(spawner.calls).toHaveLength(0);
  });
});

describe('renderKeyParameters', () => {
  const render = (spec: Parameters<typeof renderKeyParameters>[0]): string =>
    valueOf(renderKeyParameters(spec));
  const code = (spec: Parameters<typeof renderKeyParameters>[0]): string =>
    errOf(renderKeyParameters(spec)).code;
  const base = { name: 'Ann', email: 'ann@example.org' };

  it('renders an ed25519 key with an encryption subkey by default', () => {
    expect(render(base)).toBe(
      [
        'Key-Type: EDDSA',
        'Key-Curve: ed25519',
        'Key-Usage: sign',
        'Subkey-Type: ECDH',
        'Subkey-Curve: cv25519',
        'Subkey-Usage: encrypt',
        'Name-Real: Ann',
        'Name-Email: ann@example.org',
        'Expire-Date: 0',
        '%no-protection',
        '%commit',
        '',
      ].join('\n'),
    );
  });

  it.each([
    ['rsa3072', '3072'],
    ['rsa4096', '4096'],
  ] as const)('renders %s', (algorithm, bits) => {
    const text = render({ ...base, algorithm });
    expect(text).toContain('Key-Type: RSA\n');
    expect(text).toContain(`Key-Length: ${bits}\n`);
    expect(text).toContain(`Subkey-Length: ${bits}\n`);
  });

  it('renders the expiry in days; null and absent mean never', () => {
    expect(render({ ...base, expiresInDays: 365 })).toContain('Expire-Date: 365d\n');
    expect(render({ ...base, expiresInDays: null })).toContain('Expire-Date: 0\n');
  });

  it('rejects bad expiry values', () => {
    for (const d of [0, -1, 1.5, Number.NaN, Number.POSITIVE_INFINITY, 36501]) {
      expect(code({ ...base, expiresInDays: d })).toBe('InvalidArgument');
    }
  });

  it('keeps unicode and spaces in names and trims surrounding whitespace', () => {
    const text = render({ name: '  Álvaro  Núñez ', email: ' a@b.org ', comment: ' ünï ' });
    expect(text).toContain('Name-Real: Álvaro  Núñez\n');
    expect(text).toContain('Name-Comment: ünï\n');
    expect(text).toContain('Name-Email: a@b.org\n');
  });

  it('omits an empty comment', () => {
    expect(render({ ...base, comment: '   ' })).not.toContain('Name-Comment');
  });

  it('rejects parameter injection through any field', () => {
    for (const bad of ['x\ny', 'x\ry', 'x\0y']) {
      expect(code({ ...base, name: bad })).toBe('InvalidArgument');
      expect(code({ ...base, comment: bad })).toBe('InvalidArgument');
      expect(code({ name: 'A', email: `${bad}@b.org` })).toBe('InvalidArgument');
      expect(code({ ...base, passphrase: secret(bad) })).toBe('InvalidArgument');
    }
    expect(code({ ...base, comment: 'a (b)' })).toBe('InvalidArgument');
  });

  it('rejects empty and whitespace-padded passphrases (gpg would silently trim them)', () => {
    for (const p of ['', ' x', 'x ', '\tx']) {
      expect(code({ ...base, passphrase: secret(p) })).toBe('InvalidArgument');
    }
    expect(render({ ...base, passphrase: secret('a b:c%d') })).toContain('Passphrase: a b:c%d\n');
  });

  it('rejects an unknown algorithm', () => {
    // @ts-expect-error deliberately outside the union
    expect(code({ ...base, algorithm: 'dsa1024' })).toBe('InvalidArgument');
  });
});
