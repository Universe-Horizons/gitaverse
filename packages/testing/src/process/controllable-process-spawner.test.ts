import { describe, expect, it } from 'vitest';

import { ok, singleFlight, type AsyncResult } from '@git-averse/kernel';
import type { ProcessSpawnerPort, ProcessSpec } from '@git-averse/ports';

import { collectText, errCode, tick, unwrapOk } from '../__fixtures__/helpers.js';
import { utf8 } from '../internal/bytes.js';

import { ControllableProcessSpawner } from './controllable-process-spawner.js';

const spec = (args: readonly string[], extra: Partial<ProcessSpec> = {}): ProcessSpec => ({
  executable: '/usr/bin/git',
  args,
  env: {},
  ...extra,
});

describe('ControllableProcessSpawner', () => {
  it('hands out processes in spawn order through next()', async () => {
    const s = new ControllableProcessSpawner();
    unwrapOk(s.spawn(spec(['a'])));
    unwrapOk(s.spawn(spec(['b'])));
    expect((await s.next()).spec.args).toEqual(['a']);
    expect((await s.next()).spec.args).toEqual(['b']);
    expect(s.processes.map((p) => p.spec.args[0])).toEqual(['a', 'b']);
  });

  it('next() waits for a future spawn', async () => {
    const s = new ControllableProcessSpawner();
    const pending = s.next();
    const pending2 = s.next();
    unwrapOk(s.spawn(spec(['first'])));
    unwrapOk(s.spawn(spec(['second'])));
    expect((await pending).spec.args).toEqual(['first']);
    expect((await pending2).spec.args).toEqual(['second']);
  });

  it('delivers what the test emits and the exit code', async () => {
    const s = new ControllableProcessSpawner();
    const h = unwrapOk(s.spawn(spec(['log'])));
    const p = await s.next();
    expect(p.handle).toBe(h);
    expect(p.pid).toBe(h.pid);
    const out = collectText(h.stdout);
    const err = collectText(h.stderr);
    p.emitStdout('héllo ');
    p.emitStdout(utf8('world'));
    p.emitStderr('warning: x');
    p.exit(1);
    p.emitStdout('ignored after exit');
    p.exit(0);
    expect(await out).toBe('héllo world');
    expect(await err).toBe('warning: x');
    expect(await h.exit).toEqual({ code: 1, signal: null });
    expect(p.exited).toEqual({ code: 1, signal: null });
    expect(s.running).toHaveLength(0);
  });

  it('endOutput closes the pipes before the exit status arrives', async () => {
    const s = new ControllableProcessSpawner();
    const h = unwrapOk(s.spawn(spec(['x'])));
    const p = await s.next();
    p.emitStdout('data');
    p.endOutput();
    expect(await collectText(h.stdout)).toBe('data');
    expect(p.exited).toBeUndefined();
    expect(s.running).toEqual([p]);
    p.exitWithSignal('SIGPIPE');
    expect(await h.exit).toEqual({ code: null, signal: 'SIGPIPE' });
  });

  it('captures stdin from the spec and from writeStdin', async () => {
    const s = new ControllableProcessSpawner();
    const h = unwrapOk(s.spawn(spec(['apply'])));
    const p = await s.next();
    expect(p.stdinClosed).toBe(false);
    await h.writeStdin(utf8('line 1\r\n'));
    await h.writeStdin(utf8('línea 2\n'));
    expect(new TextDecoder().decode(p.stdin)).toBe('line 1\r\nlínea 2\n');
    h.closeStdin();
    expect(p.stdinClosed).toBe(true);
    await h.writeStdin(utf8('dropped'));
    expect(new TextDecoder().decode(p.stdin)).toBe('line 1\r\nlínea 2\n');

    unwrapOk(s.spawn(spec(['hash-object'], { stdin: utf8('given') })));
    const q = await s.next();
    expect(new TextDecoder().decode(q.stdin)).toBe('given');
    expect(q.stdinClosed).toBe(true);
  });

  it('exiting closes stdin', async () => {
    const s = new ControllableProcessSpawner();
    unwrapOk(s.spawn(spec(['x'])));
    const p = await s.next();
    p.exit(0);
    expect(p.stdinClosed).toBe(true);
  });

  it('killed resolves with the first kill mode; the test decides when it exits', async () => {
    const s = new ControllableProcessSpawner();
    const h = unwrapOk(s.spawn(spec(['fetch'])));
    const p = await s.next();
    expect(p.killMode).toBeUndefined();
    h.kill('graceful');
    h.kill('tree');
    expect(await p.killed).toBe('graceful');
    expect(p.killMode).toBe('graceful');
    expect(p.exited).toBeUndefined();
    p.exitWithSignal('SIGTERM');
    expect(await h.exit).toEqual({ code: null, signal: 'SIGTERM' });
  });

  it('exitOnKill ends a killed process with the matching signal', async () => {
    const s = new ControllableProcessSpawner({ exitOnKill: true });
    const h = unwrapOk(s.spawn(spec(['x'])));
    const p = await s.next();
    h.kill('tree');
    expect(await p.killed).toBe('tree');
    expect(await h.exit).toEqual({ code: null, signal: 'SIGKILL' });
  });

  it('a kill after exit does not resolve killed', async () => {
    const s = new ControllableProcessSpawner();
    const h = unwrapOk(s.spawn(spec(['x'])));
    const p = await s.next();
    p.exit(0);
    h.kill('tree');
    expect(p.killMode).toBeUndefined();
    let killed = false;
    void p.killed.then(() => {
      killed = true;
    });
    await tick();
    expect(killed).toBe(false);
  });

  it('aborting the spawn signal kills the tree; an aborted signal fails the spawn', async () => {
    const s = new ControllableProcessSpawner();
    const ac = new AbortController();
    const h = unwrapOk(s.spawn(spec(['x']), { signal: ac.signal }));
    const p = await s.next();
    ac.abort();
    expect(await p.killed).toBe('tree');
    p.exitWithSignal('SIGKILL');
    await h.exit;

    expect(errCode(s.spawn(spec(['y']), { signal: ac.signal }))).toBe('Cancelled');
    expect(s.processes).toHaveLength(1);
  });

  it('failNextSpawn fails exactly one spawn', () => {
    const s = new ControllableProcessSpawner();
    s.failNextSpawn('NotFound');
    expect(errCode(s.spawn(spec(['x'])))).toBe('NotFound');
    expect(s.spawn(spec(['x'])).ok).toBe(true);
  });

  it('pids are distinct', () => {
    const s = new ControllableProcessSpawner();
    const a = unwrapOk(s.spawn(spec(['a'])));
    const b = unwrapOk(s.spawn(spec(['b'])));
    expect(a.pid).not.toBe(b.pid);
  });
});

/** Runs `git <args>` through `spawner` and returns stdout (what an executor would do). */
async function gitOutput(
  spawner: ProcessSpawnerPort,
  args: readonly string[],
  signal: AbortSignal,
): AsyncResult<string> {
  const h = spawner.spawn(spec(args), { signal });
  if (!h.ok) return h;
  const out = await collectText(h.value.stdout);
  await h.value.exit;
  return ok(out);
}

describe('singleFlight with ControllableProcessSpawner', () => {
  it('concurrent callers share one process', async () => {
    const s = new ControllableProcessSpawner();
    const read = singleFlight(
      (args: readonly string[], signal) => gitOutput(s, args, signal),
      (args) => args.join(' '),
    );
    const a = read(['rev-parse', 'HEAD']);
    const b = read(['rev-parse', 'HEAD']);
    const p = await s.next();
    p.emitStdout('abc\n');
    p.exit(0);
    expect(await a).toEqual(ok('abc\n'));
    expect(await b).toEqual(ok('abc\n'));
    expect(s.processes).toHaveLength(1);
  });

  it('the process is killed only when the last subscriber aborts', async () => {
    const s = new ControllableProcessSpawner({ exitOnKill: true });
    const read = singleFlight(
      (args: readonly string[], signal) => gitOutput(s, args, signal),
      (args) => args.join(' '),
    );
    const ac1 = new AbortController();
    const ac2 = new AbortController();
    const a = read(['log'], { signal: ac1.signal });
    const b = read(['log'], { signal: ac2.signal });
    const p = await s.next();
    ac1.abort();
    expect(errCode(await a)).toBe('Cancelled');
    await tick();
    expect(p.killMode).toBeUndefined();
    ac2.abort();
    expect(errCode(await b)).toBe('Cancelled');
    expect(await p.killed).toBe('tree');
  });

  it('a new caller after completion starts a new process', async () => {
    const s = new ControllableProcessSpawner();
    const read = singleFlight(
      (args: readonly string[], signal) => gitOutput(s, args, signal),
      (args) => args.join(' '),
    );
    const first = read(['status']);
    const p1 = await s.next();
    p1.exit(0);
    await first;
    const second = read(['status']);
    const p2 = await s.next();
    p2.emitStdout('again');
    p2.exit(0);
    expect(await second).toEqual(ok('again'));
    expect(s.processes).toHaveLength(2);
  });
});
