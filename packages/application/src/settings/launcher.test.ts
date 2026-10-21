import { describe, expect, it } from 'vitest';

import { FakeEnv, FakeProcessSpawner } from '@git-averse/testing';

import { SpawnerExternalLauncher } from './launcher.js';

describe('SpawnerExternalLauncher', () => {
  it('spawns without a shell, with the host environment, no stdin and the given cwd', async () => {
    const spawner = new FakeProcessSpawner();
    spawner.on({ executable: 'tool' }).stdout('out').stderr('err').exit(3);
    const env = new FakeEnv({ vars: { PATH: '/bin', DISPLAY: ':0' } });
    const launcher = new SpawnerExternalLauncher(spawner, env);
    const r = launcher.launch({ executable: 'tool', args: ['a b', '--x'], cwd: '/repo' });
    expect(r.ok).toBe(true);
    if (!r.ok) return;
    expect(await r.value.exit).toEqual({ code: 3, signal: null });
    expect(r.value.pid).toBeTypeOf('number');
    const spec = spawner.calls[0]?.spec;
    expect(spec).toMatchObject({
      executable: 'tool',
      args: ['a b', '--x'],
      cwd: '/repo',
      stdin: 'ignore',
    });
    expect(spec?.env).toEqual(env.inherited);
  });

  it('omits cwd when none is given', () => {
    const spawner = new FakeProcessSpawner();
    spawner.on({ executable: 'tool' }).exit(0);
    new SpawnerExternalLauncher(spawner, new FakeEnv()).launch({ executable: 'tool', args: [] });
    expect(spawner.calls[0]?.spec.cwd).toBeUndefined();
  });

  it('passes spawn errors through', () => {
    const spawner = new FakeProcessSpawner();
    spawner.on({ executable: 'ghost' }).spawnError('NotFound');
    const r = new SpawnerExternalLauncher(spawner, new FakeEnv()).launch({
      executable: 'ghost',
      args: [],
    });
    expect(!r.ok && r.error.code).toBe('NotFound');
  });

  it('honours an already aborted signal and kills the tool on abort', async () => {
    const spawner = new FakeProcessSpawner();
    spawner.on({ executable: 'slow' }).hang();
    const launcher = new SpawnerExternalLauncher(spawner, new FakeEnv());
    const aborted = new AbortController();
    aborted.abort();
    const r0 = launcher.launch({ executable: 'slow', args: [] }, { signal: aborted.signal });
    expect(!r0.ok && r0.error.code).toBe('Cancelled');
    const c = new AbortController();
    const r = launcher.launch({ executable: 'slow', args: [] }, { signal: c.signal });
    expect(r.ok).toBe(true);
    c.abort();
    if (r.ok) expect((await r.value.exit).signal).toBe('SIGKILL');
  });

  it('drains output of a chatty tool so it never stalls', async () => {
    const spawner = new FakeProcessSpawner();
    spawner
      .on({ executable: 'chatty' })
      .stdout(Array.from({ length: 200 }, () => 'x'.repeat(1000)))
      .exit(0);
    const r = new SpawnerExternalLauncher(spawner, new FakeEnv()).launch({
      executable: 'chatty',
      args: [],
    });
    expect(r.ok && (await r.value.exit).code).toBe(0);
  });
});
