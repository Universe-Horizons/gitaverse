import { createHash } from 'node:crypto';
import { mkdir } from 'node:fs/promises';
import { join } from 'node:path';

import { describe, expect, it } from 'vitest';

import { collect, eventually, makeTempDir, nodeScript, text } from '../__fixtures__/helpers.js';

import { NodeProcessSpawner } from './node-process-spawner.js';
import { PipeIterable } from './pipe-iterable.js';

const isWindows = process.platform === 'win32';
const spawner = new NodeProcessSpawner({ killGraceMs: 500 });

function isAlive(pid: number): boolean {
  try {
    process.kill(pid, 0);
    return true;
  } catch {
    return false;
  }
}

function spawnOk(...args: Parameters<NodeProcessSpawner['spawn']>) {
  const r = spawner.spawn(...args);
  if (!r.ok) throw new Error(`spawn failed: ${r.error.message.fallback}`);
  return r.value;
}

describe('NodeProcessSpawner with real processes', () => {
  it('preserves the order of each stream while stdout and stderr interleave', async () => {
    const script = `
      for (let i = 0; i < 2000; i++) {
        process.stdout.write('o' + i + '\\n');
        process.stderr.write('e' + i + '\\n');
      }`;
    const h = spawnOk(nodeScript(script));
    const [out, errOut, exit] = await Promise.all([collect(h.stdout), collect(h.stderr), h.exit]);
    const expected = (p: string): string =>
      Array.from({ length: 2000 }, (_, i) => `${p}${String(i)}\n`).join('');
    expect(text(out)).toBe(expected('o'));
    expect(text(errOut)).toBe(expected('e'));
    expect(exit).toEqual({ code: 0, signal: null });
  });

  it('applies back-pressure: 50 MB through a slow consumer with a bounded buffer', async () => {
    const highWaterMark = 256 * 1024;
    const slow = new NodeProcessSpawner({ highWaterMark });
    const script = `
      const chunk = Buffer.alloc(1 << 20);
      for (let i = 0; i < chunk.length; i++) chunk[i] = i & 0xff;
      let left = 50;
      const write = () => {
        while (left > 0) { left--; if (!process.stdout.write(chunk)) { process.stdout.once('drain', write); return; } }
      };
      write();`;
    const r = slow.spawn(nodeScript(script));
    expect(r.ok).toBe(true);
    if (!r.ok) return;
    const h = r.value;
    expect(h.stdout).toBeInstanceOf(PipeIterable);
    const hash = createHash('sha256');
    let total = 0;
    let reads = 0;
    for await (const chunk of h.stdout) {
      total += chunk.byteLength;
      hash.update(chunk);
      if (++reads % 64 === 0) await new Promise((res) => setTimeout(res, 1));
    }
    expect(total).toBe(50 * 1024 * 1024);
    const expectedHash = createHash('sha256');
    const chunk = Buffer.alloc(1 << 20);
    for (let i = 0; i < chunk.length; i++) chunk[i] = i & 0xff;
    for (let i = 0; i < 50; i++) expectedHash.update(chunk);
    expect(hash.digest('hex')).toBe(expectedHash.digest('hex'));
    // The buffer never grows far beyond the mark (one pipe read can overshoot it).
    const stdout = h.stdout;
    if (stdout instanceof PipeIterable) {
      expect(stdout.peakBufferedBytes).toBeLessThanOrEqual(highWaterMark + 1024 * 1024);
    }
    expect(await h.exit).toEqual({ code: 0, signal: null });
  }, 60_000);

  it('the child blocks while nobody reads (back-pressure reaches the producer)', async () => {
    const tiny = new NodeProcessSpawner({ highWaterMark: 1024 });
    const script = `
      const chunk = Buffer.alloc(64 * 1024, 120);
      let n = 0;
      const write = () => { while (n < 200) { n++; if (!process.stdout.write(chunk)) { process.stdout.once('drain', write); return; } } };
      write();`;
    const r = tiny.spawn(nodeScript(script));
    if (!r.ok) throw new Error('spawn');
    let exited = false;
    void r.value.exit.then(() => {
      exited = true;
    });
    await new Promise((res) => setTimeout(res, 300));
    // 12.5 MB cannot fit in the pipe plus a 1 KiB buffer: the child is still writing.
    expect(exited).toBe(false);
    const out = await collect(r.value.stdout);
    expect(out.byteLength).toBe(200 * 64 * 1024);
    await r.value.exit;
  });

  it('writes stdin incrementally and closes it', async () => {
    const h = spawnOk(
      nodeScript(
        `let s = ''; process.stdin.on('data', (d) => s += d); process.stdin.on('end', () => process.stdout.write('got:' + s));`,
      ),
    );
    await h.writeStdin(new TextEncoder().encode('hello '));
    await h.writeStdin(new TextEncoder().encode('wörld'));
    h.closeStdin();
    h.closeStdin();
    expect(text(await collect(h.stdout))).toBe('got:hello wörld');
    expect((await h.exit).code).toBe(0);
    // Writing after close is a no-op that resolves.
    await expect(h.writeStdin(new Uint8Array([1]))).resolves.toBeUndefined();
  });

  it('feeds spec.stdin bytes and closes the pipe', async () => {
    const input = new Uint8Array(3 * 1024 * 1024).fill(97);
    const h = spawnOk({
      ...nodeScript(
        `let n = 0; process.stdin.on('data', (d) => n += d.length); process.stdin.on('end', () => process.stdout.write(String(n)));`,
      ),
      stdin: input,
    });
    expect(text(await collect(h.stdout))).toBe(String(input.byteLength));
    await h.exit;
  });

  it("stdin 'ignore' gives the child no input", async () => {
    const h = spawnOk({
      ...nodeScript(
        `process.stdin.on('data', () => {}); process.stdin.on('end', () => process.stdout.write('eof'));`,
      ),
      stdin: 'ignore',
    });
    expect(text(await collect(h.stdout))).toBe('eof');
    await expect(h.writeStdin(new Uint8Array([1]))).resolves.toBeUndefined();
    h.closeStdin();
    await h.exit;
  });

  it('survives the child exiting before reading its stdin (EPIPE)', async () => {
    const h = spawnOk(nodeScript('process.exit(0)'));
    await h.exit;
    await expect(h.writeStdin(new Uint8Array(1024 * 1024))).resolves.toBeUndefined();
    h.closeStdin();
  });

  it('reports exit codes', async () => {
    for (const code of [0, 1, 2, 128, 255]) {
      const h = spawnOk(nodeScript(`process.exit(${String(code)})`));
      expect(await h.exit).toEqual({ code, signal: null });
    }
  });

  it.skipIf(isWindows)('reports the terminating signal', async () => {
    const h = spawnOk(nodeScript(`process.kill(process.pid, 'SIGKILL')`));
    expect(await h.exit).toEqual({ code: null, signal: 'SIGKILL' });
  });

  it("kill('graceful') sends SIGTERM to the child", async () => {
    const h = spawnOk(nodeScript(`process.stdout.write('ready'); setInterval(() => {}, 1000);`));
    const it = h.stdout[Symbol.asyncIterator]();
    await it.next();
    h.kill('graceful');
    h.kill('graceful');
    const exit = await h.exit;
    if (isWindows) expect(exit.code === null || exit.code !== 0).toBe(true);
    else expect(exit).toEqual({ code: null, signal: 'SIGTERM' });
    h.kill('graceful');
  });

  it("kill('tree') terminates grandchildren", async () => {
    const script = `
      const { spawn } = require('node:child_process');
      const gc = spawn(process.execPath, ['-e', 'setInterval(() => {}, 1000)'], { stdio: 'ignore' });
      process.stdout.write(String(gc.pid) + '\\n');
      setInterval(() => {}, 1000);`;
    const h = spawnOk(nodeScript(script));
    let line = '';
    for await (const chunk of h.stdout) {
      line += text(chunk);
      if (line.includes('\n')) break;
    }
    const grandchild = Number.parseInt(line, 10);
    expect(Number.isInteger(grandchild)).toBe(true);
    expect(isAlive(grandchild)).toBe(true);
    h.kill('tree');
    h.kill('tree');
    await h.exit;
    await eventually(() => !isAlive(grandchild), { message: 'grandchild still alive' });
  });

  it("kill('tree') escalates to SIGKILL for children that ignore SIGTERM", async () => {
    const h = spawnOk(
      nodeScript(
        `process.on('SIGTERM', () => {}); process.stdout.write('ready'); setInterval(() => {}, 1000);`,
      ),
    );
    const it = h.stdout[Symbol.asyncIterator]();
    await it.next();
    h.kill('tree');
    const exit = await h.exit;
    if (!isWindows) expect(exit.signal).toBe('SIGKILL');
  });

  it('kills the tree when the signal aborts, and exit still resolves', async () => {
    const c = new AbortController();
    const h = spawnOk(nodeScript(`process.stdout.write('ready'); setInterval(() => {}, 1000);`), {
      signal: c.signal,
    });
    const it = h.stdout[Symbol.asyncIterator]();
    await it.next();
    c.abort();
    const exit = await h.exit;
    expect(exit.code === 0).toBe(false);
  });

  it('kills the tree after timeoutMs', async () => {
    const h = spawnOk(nodeScript(`setInterval(() => {}, 1000);`), { timeoutMs: 100 });
    const exit = await h.exit;
    expect(exit.code === 0).toBe(false);
  });

  it('runs in a cwd with spaces and non-ASCII characters', async () => {
    const tmp = await makeTempDir();
    try {
      const cwd = join(tmp.path, 'dír with spaces ü');
      await mkdir(cwd);
      const h = spawnOk({ ...nodeScript('process.stdout.write(process.cwd())'), cwd });
      expect(text(await collect(h.stdout))).toBe(cwd);
      await h.exit;
    } finally {
      await tmp.dispose();
    }
  });

  it('exposes the pid and handles many short-lived processes', async () => {
    const handles = Array.from({ length: 20 }, () =>
      spawnOk(nodeScript('process.stdout.write("x")')),
    );
    for (const h of handles) expect(h.pid).toBeGreaterThan(0);
    const outs = await Promise.all(handles.map(async (h) => text(await collect(h.stdout))));
    expect(outs).toEqual(Array<string>(20).fill('x'));
    await Promise.all(handles.map((h) => h.exit));
  });

  it('an unread stderr does not lose stdout after an early break', async () => {
    const h = spawnOk(
      nodeScript(`for (let i = 0; i < 1000; i++) process.stdout.write('line ' + i + '\\n');`),
    );
    const iterator = h.stdout[Symbol.asyncIterator]();
    await iterator.next();
    await iterator.return?.();
    const [errOut, exit] = await Promise.all([collect(h.stderr), h.exit]);
    expect(errOut.byteLength).toBe(0);
    expect(exit.code).toBe(0);
  });
});
