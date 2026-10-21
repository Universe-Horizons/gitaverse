import { existsSync, mkdirSync, mkdtempSync, readFileSync, rmSync, statSync } from 'node:fs';
import { createConnection } from 'node:net';
import { tmpdir } from 'node:os';
import { join } from 'node:path';

import { afterAll, beforeAll, describe, expect, it } from 'vitest';

import { AppError, REDACTED, err, ok, secret } from '@git-averse/kernel';
import { FakeClock, RecordingLogger } from '@git-averse/testing';

import {
  AskpassBridge,
  classifyPrompt,
  helperScript,
  launcherScript,
  type AskpassBridgeDeps,
} from './askpass-bridge.js';
import type { AskpassHandler, AskpassRequest } from './types.js';

let base: string;

beforeAll(() => {
  base = mkdtempSync(join(tmpdir(), 'ga-askpass-test-'));
});

afterAll(() => {
  rmSync(base, { recursive: true, force: true });
});

interface TestDeps extends AskpassBridgeDeps {
  readonly clock: FakeClock;
  readonly logger: RecordingLogger;
}

function deps(over: Partial<Omit<AskpassBridgeDeps, 'clock' | 'logger'>> = {}): TestDeps {
  return {
    tmpDir: base,
    runtime: { executable: process.execPath },
    platform: 'linux',
    ...over,
    clock: new FakeClock(),
    logger: new RecordingLogger(),
  };
}

/** Plays the helper: sends one request line and returns the reply line (or '' when closed). */
function ask(address: string, payload: unknown, raw?: string): Promise<string> {
  return new Promise((resolve) => {
    const tcp = /^tcp:([^:]+):(\d+)$/.exec(address);
    const socket = tcp ? createConnection(Number(tcp[2]), tcp[1]) : createConnection(address);
    let buf = '';
    socket.setEncoding('utf8');
    socket.on('connect', () => socket.write(raw ?? `${JSON.stringify(payload)}\n`));
    socket.on('data', (d: string) => {
      buf += d;
    });
    socket.on('error', () => {
      resolve(buf);
    });
    socket.on('close', () => {
      resolve(buf.trim());
    });
  });
}

async function started(
  handler: AskpassHandler,
  over: Partial<Omit<AskpassBridgeDeps, 'clock' | 'logger'>> = {},
) {
  const d = deps(over);
  const r = await new AskpassBridge(d).start(handler);
  if (!r.ok) throw new Error(r.error.message.fallback);
  return { session: r.value, d };
}

describe('classifyPrompt', () => {
  it('git username and password prompts (with user, host; URL redacted)', () => {
    expect(classifyPrompt("Username for 'https://example.com': ")).toEqual({
      kind: 'username',
      prompt: "Username for 'https://example.com': ",
      url: 'https://example.com',
      host: 'example.com',
    });
    expect(classifyPrompt("Password for 'https://bob@example.com:8443': ")).toEqual({
      kind: 'password',
      prompt: `Password for 'https://${REDACTED}@example.com:8443': `,
      url: `https://${REDACTED}@example.com:8443`,
      host: 'example.com',
      username: 'bob',
    });
  });

  it('ssh passphrase, password and host key prompts', () => {
    expect(classifyPrompt("Enter passphrase for key '/home/u/.ssh/id_ed25519': ")).toMatchObject({
      kind: 'passphrase',
      keyPath: '/home/u/.ssh/id_ed25519',
    });
    expect(classifyPrompt('Enter passphrase for /home/u/.ssh/id_rsa:')).toMatchObject({
      kind: 'passphrase',
    });
    expect(classifyPrompt("git@example.com's password: ")).toMatchObject({
      kind: 'password',
      username: 'git',
      host: 'example.com',
    });
    expect(
      classifyPrompt(
        "The authenticity of host 'h (1.2.3.4)' can't be established.\nAre you sure you want to continue connecting (yes/no/[fingerprint])? ",
      ),
    ).toMatchObject({ kind: 'hostKey' });
    expect(classifyPrompt('Proxy password: ')).toMatchObject({ kind: 'password' });
    expect(classifyPrompt('Something else?')).toMatchObject({ kind: 'other' });
  });

  it('caps very long prompts', () => {
    expect(classifyPrompt('x'.repeat(10_000)).prompt.length).toBe(4096);
  });
});

describe('scripts', () => {
  it('POSIX launcher quotes paths and runs the helper with the runtime', () => {
    const s = launcherScript('linux', "/opt/my node/node's", '/tmp/a b/askpass.cjs');
    expect(s).toBe(
      `#!/bin/sh\nELECTRON_RUN_AS_NODE=1 exec '/opt/my node/node'\\''s' '/tmp/a b/askpass.cjs' "$@"\n`,
    );
  });

  it('Windows launcher is an sh script (never cmd): forward slashes, no MSYS conversion', () => {
    const s = launcherScript('win32', "C:\\Program Files\\n'x\\node.exe", 'C:\\t\\askpass.cjs');
    expect(s).toBe(
      `#!/bin/sh\nMSYS_NO_PATHCONV=1 MSYS2_ARG_CONV_EXCL='*' ELECTRON_RUN_AS_NODE=1 ` +
        `exec 'C:/Program Files/n'\\''x/node.exe' 'C:/t/askpass.cjs' "$@"\n`,
    );
  });

  it('Windows runtime paths with % and quotes are quoted for sh, not refused', () => {
    expect(launcherScript('win32', 'C:\\100%\\"n"\\node.exe', 'C:\\t\\a.cjs')).toContain(
      `exec 'C:/100%/"n"/node.exe' 'C:/t/a.cjs' "$@"`,
    );
  });

  it('no launcher expands its arguments through cmd.exe syntax', () => {
    for (const platform of ['win32', 'linux', 'darwin'] as const) {
      const s = launcherScript(platform, 'C:\\n\\node.exe', 'C:\\t\\askpass.cjs');
      expect(s.startsWith('#!/bin/sh\n')).toBe(true);
      expect(s).not.toMatch(/%\*|%[0-9]|@echo|\r/);
      expect(s).toContain('"$@"');
    }
  });

  it('the helper reads its address and token from the environment and has a timeout', () => {
    const h = helperScript(1234);
    expect(h).toContain('GIT_AVERSE_ASKPASS_SOCKET');
    expect(h).toContain('GIT_AVERSE_ASKPASS_TOKEN');
    expect(h).toContain('setTimeout(fail, 1234)');
  });
});

describe('AskpassBridge', () => {
  it('start: private files and the askpass environment', async () => {
    const { session } = await started(() => Promise.resolve(ok(null)));
    const env = session.env;
    expect(Object.keys(env).sort()).toEqual([
      'GIT_ASKPASS',
      'GIT_AVERSE_ASKPASS_SOCKET',
      'GIT_AVERSE_ASKPASS_TOKEN',
      'SSH_ASKPASS',
      'SSH_ASKPASS_REQUIRE',
    ]);
    expect(env['SSH_ASKPASS']).toBe(env['GIT_ASKPASS']);
    expect(env['SSH_ASKPASS_REQUIRE']).toBe('force');
    expect(env['GIT_AVERSE_ASKPASS_TOKEN']).toMatch(/^[0-9a-f]{64}$/);
    const launcher = env['GIT_ASKPASS'] ?? '';
    expect(statSync(launcher).mode & 0o777).toBe(0o700);
    const dir = join(launcher, '..');
    expect(statSync(dir).mode & 0o777).toBe(0o700);
    expect(readFileSync(launcher, 'utf8')).toContain(process.execPath);
    expect(session.pending).toBe(0);
    session.release();
    session.release();
    await session.closed;
    expect(existsSync(dir)).toBe(false);
  });

  it('answers an authenticated request with the handler secret', async () => {
    const seen: AskpassRequest[] = [];
    const { session, d } = await started((req) => {
      seen.push(req);
      return Promise.resolve(ok(secret('fake-token-0001')));
    });
    const reply = await ask(session.env['GIT_AVERSE_ASKPASS_SOCKET'] ?? '', {
      v: 1,
      token: session.env['GIT_AVERSE_ASKPASS_TOKEN'],
      prompt: "Password for 'https://u@example.com': ",
    });
    expect(JSON.parse(reply)).toEqual({ ok: true, answer: 'fake-token-0001' });
    expect(seen).toEqual([
      expect.objectContaining({ kind: 'password', host: 'example.com', username: 'u' }),
    ]);
    expect(JSON.stringify(d.logger.records)).not.toContain('fake-token-0001');
    session.release();
    await session.closed;
  });

  it('declines a wrong token, malformed JSON, non-string prompt, and handler declines/errors', async () => {
    let calls = 0;
    const answers: (() => ReturnType<AskpassHandler>)[] = [
      () => Promise.resolve(ok(null)),
      () => Promise.resolve(err(AppError.cancelled())),
      () => Promise.resolve(ok(secret('two\nlines'))),
      () => Promise.reject(new Error('handler defect')),
    ];
    const { session, d } = await started(() => {
      const next = answers[calls++];
      return next === undefined ? Promise.resolve(ok(null)) : next();
    });
    const address = session.env['GIT_AVERSE_ASKPASS_SOCKET'] ?? '';
    const token = session.env['GIT_AVERSE_ASKPASS_TOKEN'];
    const declined = JSON.stringify({ ok: false });
    expect(await ask(address, { v: 1, token: 'ab'.repeat(32), prompt: 'Password: ' })).toBe(
      declined,
    );
    expect(await ask(address, { v: 1, token: 'zz', prompt: 'Password: ' })).toBe(declined);
    expect(await ask(address, { v: 1, token: 'abc', prompt: 'Password: ' })).toBe(declined);
    // The real token with one extra (or one missing) hex digit is not the token.
    expect(await ask(address, { v: 1, token: `${token ?? ''}0`, prompt: 'Password: ' })).toBe(
      declined,
    );
    expect(
      await ask(address, { v: 1, token: (token ?? '').slice(0, -1), prompt: 'Password: ' }),
    ).toBe(declined);
    expect(await ask(address, { v: 1, token, prompt: 7 })).toBe(declined);
    expect(await ask(address, null, 'not json\n')).toBe(declined);
    expect(await ask(address, null, 'null\n')).toBe(declined);
    expect(calls).toBe(0);
    for (let i = 0; i < 4; i++)
      expect(await ask(address, { v: 1, token, prompt: 'Password: ' })).toBe(declined);
    expect(calls).toBe(4);
    expect(d.logger.records.some((r) => r.msg === 'askpass.rejected')).toBe(true);
    expect(d.logger.records.some((r) => r.msg === 'askpass.handlerFailed')).toBe(true);
    session.release();
    await session.closed;
  });

  it('drops oversized requests', async () => {
    const { session } = await started(() => Promise.resolve(ok(null)));
    const reply = await ask(
      session.env['GIT_AVERSE_ASKPASS_SOCKET'] ?? '',
      null,
      'x'.repeat(70 * 1024),
    );
    expect(reply).toBe('');
    session.release();
    await session.closed;
  });

  it('counts pending prompts and declines on request timeout', async () => {
    let release: (() => void) | undefined;
    const { session, d } = await started(
      (_req, o) =>
        new Promise((resolve) => {
          release = () => {
            resolve(ok(secret('late-answer-x')));
          };
          o.signal.addEventListener('abort', () => {
            resolve(ok(secret('aborted-answer')));
          });
        }),
      { requestTimeoutMs: 1000 },
    );
    const pending = ask(session.env['GIT_AVERSE_ASKPASS_SOCKET'] ?? '', {
      v: 1,
      token: session.env['GIT_AVERSE_ASKPASS_TOKEN'],
      prompt: "Username for 'https://h': ",
    });
    while (session.pending === 0) await new Promise((r) => setImmediate(r));
    expect(session.pending).toBe(1);
    await d.clock.advance(1000);
    expect(await pending).toBe(JSON.stringify({ ok: false }));
    expect(session.pending).toBe(0);
    release?.();
    session.release();
    await session.closed;
  });

  it('release aborts pending prompts and refuses new connections', async () => {
    let aborted = false;
    const { session } = await started(
      (_req, o) =>
        new Promise((resolve) => {
          o.signal.addEventListener('abort', () => {
            aborted = true;
            resolve(ok(null));
          });
        }),
    );
    const address = session.env['GIT_AVERSE_ASKPASS_SOCKET'] ?? '';
    const pending = ask(address, {
      v: 1,
      token: session.env['GIT_AVERSE_ASKPASS_TOKEN'],
      prompt: 'Password: ',
    });
    while (session.pending === 0) await new Promise((r) => setImmediate(r));
    session.release();
    await pending;
    expect(aborted).toBe(true);
    await session.closed;
    expect(await ask(address, { v: 1 })).toBe('');
  });

  it('falls back to loopback TCP when the socket path would be too long', async () => {
    const long = join(base, 'x'.repeat(120));
    mkdirSync(long);
    const { session } = await started(() => Promise.resolve(ok(secret('tcp-answer-1'))), {
      tmpDir: long,
    });
    const address = session.env['GIT_AVERSE_ASKPASS_SOCKET'] ?? '';
    expect(address).toMatch(/^tcp:127\.0\.0\.1:\d+$/);
    const reply = await ask(address, {
      v: 1,
      token: session.env['GIT_AVERSE_ASKPASS_TOKEN'],
      prompt: 'Password: ',
    });
    expect(JSON.parse(reply)).toEqual({ ok: true, answer: 'tcp-answer-1' });
    session.release();
    await session.closed;
  });

  it('uses injected randomness for the token', async () => {
    const { session } = await started(() => Promise.resolve(ok(null)), {
      randomBytes: (n) => new Uint8Array(n).fill(0xab),
    });
    expect(session.env['GIT_AVERSE_ASKPASS_TOKEN']).toBe('ab'.repeat(32));
    session.release();
    await session.closed;
  });

  it('Io when the directory cannot be created; nothing left behind', async () => {
    const r = await new AskpassBridge(deps({ tmpDir: join(base, 'missing', 'deeper') })).start(() =>
      Promise.resolve(ok(null)),
    );
    expect(!r.ok && r.error.code).toBe('Io');
  });

  it('refuses a runtime path with control characters (it cannot be one launcher line)', async () => {
    for (const platform of ['win32', 'linux'] as const) {
      const r = await new AskpassBridge(
        deps({ platform, runtime: { executable: 'C:\\a\nb\\node.exe' } }),
      ).start(() => Promise.resolve(ok(null)));
      expect(!r.ok && r.error.code).toBe('InvalidArgument');
    }
  });
});
