import { mkdtempSync, rmSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';

import { afterEach, describe, expect, it } from 'vitest';

import { AppError, type Result } from '@git-averse/kernel';
import { FakeEnv } from '@git-averse/testing';

import { NodePty, loadNodePty } from './node-pty.js';
import type { PtyHandle } from './pty-port.js';
import { selectShell } from './shell.js';

// The native prebuild may be unavailable on a host: skip then (spec).
let available = true;
try {
  loadNodePty();
} catch {
  available = false;
}
const isWin = process.platform === 'win32';
const describeReal = available ? describe : describe.skip;

const env = new FakeEnv({
  platform: isWin ? 'win32' : 'linux',
  vars: isWin
    ? {
        SystemRoot: process.env['SystemRoot'] ?? 'C:\\Windows',
        COMSPEC: process.env['COMSPEC'] ?? 'C:\\Windows\\System32\\cmd.exe',
      }
    : {
        PATH: '/usr/local/bin:/usr/bin:/bin',
        HOME: tmpdir(),
        SHELL: '/bin/sh',
        GITHUB_TOKEN: 'ghp_fake_not_real',
      },
});

const live: PtyHandle[] = [];
const dirs: string[] = [];
afterEach(async () => {
  for (const h of live.splice(0)) {
    h.kill('SIGKILL');
    await h.exit;
  }
  for (const d of dirs.splice(0)) rmSync(d, { recursive: true, force: true });
});

function start(
  extra: Record<string, string> = {},
  size: { cols?: number; rows?: number } = {},
): PtyHandle {
  const cwd = mkdtempSync(join(tmpdir(), 'ga-pty-'));
  dirs.push(cwd);
  const r: Result<PtyHandle> = new NodePty(env).spawn(selectShell(env), {
    cwd,
    env: extra,
    ...size,
  });
  if (!r.ok) throw new Error(`spawn failed: ${r.error.message.fallback}`);
  live.push(r.value);
  return r.value;
}

function collector(h: PtyHandle): {
  text: () => string;
  until: (re: RegExp, ms?: number) => Promise<string>;
} {
  let buf = '';
  h.onData((c) => {
    buf += c;
  });
  return {
    text: () => buf,
    until: async (re, ms = 10_000) => {
      const end = Date.now() + ms;
      while (!re.test(buf)) {
        if (Date.now() > end)
          throw new Error(`timeout waiting for ${String(re)}; got ${JSON.stringify(buf)}`);
        await new Promise((r) => setTimeout(r, 20));
      }
      return buf;
    },
  };
}

describeReal('NodePty with a real shell', () => {
  it('echo round-trip, including unicode', async () => {
    const h = start();
    const out = collector(h);
    expect(h.pid).toBeGreaterThan(0);
    h.write(isWin ? 'echo MARK_héllo_ñ\r\n' : 'echo MARK_$((6*7))_héllo_ñ\n');
    await out.until(isWin ? /MARK_héllo_ñ/ : /MARK_42_héllo_ñ\r?\n/);
  });

  it('runs in the requested cwd and gets only allowlisted environment plus extras', async () => {
    const h = start({ GA_EXTRA: 'visible' });
    const out = collector(h);
    if (isWin) {
      h.write('echo EXTRA=%GA_EXTRA% TOK=%GITHUB_TOKEN%\r\n');
      await out.until(/EXTRA=visible TOK=%GITHUB_TOKEN%/);
    } else {
      h.write('echo "EXTRA=$GA_EXTRA TOK=[$GITHUB_TOKEN] TERM=$TERM"; pwd\n');
      await out.until(/EXTRA=visible TOK=\[\] TERM=xterm-256color\r?\n/);
      await out.until(/ga-pty-/);
    }
  });

  it.skipIf(isWin)(
    'resize is visible to the shell (stty size) and updates the handle',
    async () => {
      const h = start({}, { cols: 80, rows: 24 });
      const out = collector(h);
      expect(h.resize(132, 43).ok).toBe(true);
      expect([h.cols, h.rows]).toEqual([132, 43]);
      h.write('stty size\n');
      await out.until(/43 132\r?\n/);
    },
  );

  it('reports the exit code, then rejects writes', async () => {
    const h = start();
    h.write(isWin ? 'exit 7\r\n' : 'exit 7\n');
    const exit = await h.exit;
    expect(exit.exitCode).toBe(7);
    const w = h.write('x');
    expect(!w.ok && w.error.code).toBe('PreconditionFailed');
  });

  it('kill ends the session; signal is reported on POSIX', async () => {
    const h = start();
    h.kill('SIGKILL');
    const exit = await h.exit;
    if (!isWin) expect(exit.signal).toBeGreaterThan(0);
  });

  it('abort signal kills the process', async () => {
    const cwd = mkdtempSync(join(tmpdir(), 'ga-pty-'));
    dirs.push(cwd);
    const ac = new AbortController();
    const r = new NodePty(env).spawn(selectShell(env), { cwd }, { signal: ac.signal });
    if (!r.ok) throw new Error('spawn');
    live.push(r.value);
    ac.abort();
    const exit = await r.value.exit;
    if (!isWin) expect(exit.signal).toBe(9);
    expect(r.value.write('x').ok).toBe(false);
  });

  it('streams a large burst of output without loss', async () => {
    if (isWin) return;
    const h = start();
    const out = collector(h);
    h.write('i=0; while [ $i -lt 3000 ]; do echo "line-$i"; i=$((i+1)); done; echo DONE_$i\n');
    await out.until(/DONE_3000/, 20_000);
    // Every line arrives exactly as printed (the first may follow the shell prompt).
    const seen = new Set([...out.text().matchAll(/(?:^|\$ )(line-\d+)\r?$/gm)].map((m) => m[1]));
    expect(seen.size).toBe(3000);
    expect(seen.has('line-0') && seen.has('line-2999')).toBe(true);
  });

  it.skipIf(isWin)('NotFound for a missing executable', () => {
    const cwd = mkdtempSync(join(tmpdir(), 'ga-pty-'));
    dirs.push(cwd);
    const r = new NodePty(env).spawn({ executable: join(cwd, 'no-such-shell') }, { cwd });
    expect(!r.ok && AppError.is(r.error) && r.error.code).toBe(isWin ? false : 'NotFound');
  });
});
