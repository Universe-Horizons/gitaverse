import { describe, expect, it } from 'vitest';

import { unsafeRevspec } from '@git-averse/domain';
import { AppError } from '@git-averse/kernel';
import { ControllableProcessSpawner, FakeClock, FakeProcessSpawner } from '@git-averse/testing';

import {
  dec,
  enc,
  expectPending,
  fakeInstallation,
  fakeRepo,
  makeExecutor,
  settle,
  unwrap,
  unwrapErr,
} from '../__fixtures__/helpers.js';
import { GitCommandBuilder } from '../command/builder.js';
import type { GitCommand } from '../command/git-command.js';

const inst = fakeInstallation({ env: { PATH: '/usr/bin', HOME: '/home/t', GIT_DIR: '/evil' } });
const repo = fakeRepo();
const git = (): GitCommandBuilder => GitCommandBuilder.for(repo, inst);
const status = (): GitCommand => git().sub('status').flag('--porcelain=v2').readOnly().build();

async function collect(it: AsyncIterable<Uint8Array>): Promise<string> {
  let s = '';
  for await (const c of it) s += dec(c);
  return s;
}

describe('GitExecutor.run', () => {
  it('spawns the command exactly as built and returns its output', async () => {
    const spawner = new FakeProcessSpawner();
    spawner
      .on(['status', '--porcelain=v2'])
      .stdout(['1 .M', ' a\n'])
      .stderr('warning: x\n')
      .exit(0);
    const { executor, metrics } = makeExecutor(spawner);
    const cmd = status();
    const out = unwrap(await executor.run(cmd));
    expect(dec(out.stdout)).toBe('1 .M a\n');
    expect(out.stderr).toBe('warning: x\n');
    expect(out.exitCode).toBe(0);
    const spec = spawner.calls[0]?.spec;
    expect(spec).toMatchObject({
      executable: '/usr/bin/git',
      args: cmd.args,
      cwd: '/repo',
      stdin: 'ignore',
      windowsHide: true,
    });
    expect(spec?.env).toEqual(cmd.env);
    expect(spec?.env['GIT_DIR']).toBeUndefined();
    expect(spec?.env['GIT_OPTIONAL_LOCKS']).toBe('0');
    expect(metrics.counterValue('git.spawn', { subcommand: 'status' })).toBe(1);
    spawner.verifyAllConsumed();
  });

  it('measures the duration on the monotonic clock', async () => {
    const clock = new FakeClock();
    const spawner = new FakeProcessSpawner({ clock });
    spawner.on(['status']).delay(300).exit(0);
    const { executor } = makeExecutor(spawner, { clock });
    const p = executor.run(status());
    await settle();
    await clock.advance(300);
    expect(unwrap(await p).durationMs).toBe(300);
  });

  it('writes stdin bytes (secrets travel only here)', async () => {
    const spawner = new FakeProcessSpawner();
    spawner.on(['commit']).awaitStdinClose().exit(0);
    const { executor } = makeExecutor(spawner);
    unwrap(await executor.run(git().sub('commit').flag('-F').arg('-').stdin('message\n').build()));
    expect(dec(spawner.calls[0]?.stdin ?? new Uint8Array())).toBe('message\n');
  });

  it('treats expected non-zero exits as success', async () => {
    const spawner = new FakeProcessSpawner();
    spawner.on(['diff']).stdout('diff --git').exit(1);
    const { executor } = makeExecutor(spawner);
    const out = unwrap(
      await executor.run(git().sub('diff').flag('--exit-code').expectExit(0, 1).readOnly().build()),
    );
    expect(out.exitCode).toBe(1);
  });

  it('classifies unexpected exits through the StderrClassifier', async () => {
    const spawner = new FakeProcessSpawner();
    spawner
      .on(['status'])
      .stderr('fatal: not a git repository (or any of the parent directories): .git\n')
      .exit(128);
    const { executor, metrics, logger } = makeExecutor(spawner);
    const e = unwrapErr(await executor.run(status()));
    expect(e.code).toBe('NotARepository');
    expect(e.details).toMatchObject({
      exitCode: 128,
      gitVersion: '2.43.0',
      matcher: 'notARepository',
    });
    expect(e.details.command?.[0]).toBe('git');
    expect(e.details.stderrTail).toContain('not a git repository');
    expect(metrics.counterValue('git.failed', { code: 'NotARepository' })).toBe(1);
    expect(logger.find('git.failed')).toHaveLength(1);
  });

  it('unmatched failures are GitFailed with the exit code', async () => {
    const spawner = new FakeProcessSpawner();
    spawner.on(['log']).stderr('something odd\n').exit(3);
    const { executor } = makeExecutor(spawner);
    const e = unwrapErr(await executor.run(git().sub('log').build()));
    expect(e.code).toBe('GitFailed');
    expect(e.message.params).toEqual({ subcommand: 'log', exitCode: 3 });
  });

  it('passes the stdout tail to the classifier (nothing to commit)', async () => {
    const spawner = new FakeProcessSpawner();
    spawner
      .on(['commit'])
      .stdout('On branch main\nnothing to commit, working tree clean\n')
      .exit(1);
    const { executor } = makeExecutor(spawner);
    expect(unwrapErr(await executor.run(git().sub('commit').build())).code).toBe('NothingToCommit');
  });

  it('a process killed by someone else is GitFailed with the signal', async () => {
    const spawner = new FakeProcessSpawner();
    spawner.on(['log']).signal('SIGSEGV');
    const { executor } = makeExecutor(spawner);
    const e = unwrapErr(await executor.run(git().sub('log').build()));
    expect(e.code).toBe('GitFailed');
    expect(e.details['signal']).toBe('SIGSEGV');
  });

  it('rejected and tampered commands fail with InvalidArgument without spawning', async () => {
    const spawner = new FakeProcessSpawner();
    const { executor } = makeExecutor(spawner);
    expect(unwrapErr(await executor.run(git().sub('log').flag('--').build())).code).toBe(
      'InvalidArgument',
    );
    const tampered: GitCommand = { ...status(), env: { ...status().env, GIT_DIR: '/evil' } };
    expect(unwrapErr(await executor.run(tampered)).code).toBe('InvalidArgument');
    const badConfig: GitCommand = { ...status(), args: ['-c', 'core.pager=evil', 'status'] };
    expect(unwrapErr(await executor.run(badConfig)).code).toBe('InvalidArgument');
    const s = executor.stream(tampered);
    expect(unwrapErr(await s.done).code).toBe('InvalidArgument');
    expect(await collect(s.stdout)).toBe('');
    expect(unwrapErr(await s.stdout.completion).code).toBe('InvalidArgument');
    expect(spawner.calls).toHaveLength(0);
  });

  it('maps spawn failures: missing git → GitNotFound, missing cwd → NotFound, others kept', async () => {
    const spawner = new FakeProcessSpawner();
    const nf = (path: string): AppError =>
      AppError.create({
        code: 'NotFound',
        message: { key: 'k', fallback: 'f' },
        details: { path },
      });
    spawner.on(['status']).spawnError(nf('/usr/bin/git'));
    spawner.on(['log']).spawnError(nf('/gone'));
    spawner.on(['diff']).spawnError('Io');
    spawner.on(['show']).spawnError('NotFound');
    const { executor, metrics } = makeExecutor(spawner);
    const e1 = unwrapErr(await executor.run(status()));
    expect(e1.code).toBe('GitNotFound');
    expect(e1.details.path).toBe('/usr/bin/git');
    const e2 = unwrapErr(await executor.run(git().sub('log').build()));
    expect(e2.code).toBe('NotFound');
    expect(e2.details.command).toBeDefined();
    expect(unwrapErr(await executor.run(git().sub('diff').build())).code).toBe('Io');
    expect(unwrapErr(await executor.run(git().sub('show').build())).code).toBe('GitNotFound');
    expect(metrics.counterValue('git.spawn.failed', { subcommand: 'status' })).toBe(1);
  });

  it('a command timeout kills the process tree and maps to Timeout', async () => {
    const clock = new FakeClock();
    const spawner = new FakeProcessSpawner({ clock });
    spawner.on(['commit']).stderr('running hook...\n').hang();
    const { executor, scheduler } = makeExecutor(spawner, { clock });
    const p = executor.run(git().sub('commit').timeout(1000).build());
    await settle();
    await clock.advance(999);
    await expectPending(p);
    await clock.advance(1);
    const e = unwrapErr(await p);
    expect(e.code).toBe('Timeout');
    expect(e.retryable).toBe(true);
    expect(e.details).toMatchObject({ timeoutMs: 1000 });
    expect(e.details.stderrTail).toContain('running hook');
    expect(spawner.calls[0]?.killed).toBe('tree');
    expect(scheduler.stats.running).toBe(0);
  });

  it('a call deadline (o.timeoutMs) covers queueing and running', async () => {
    const clock = new FakeClock();
    const spawner = new ControllableProcessSpawner();
    const { executor } = makeExecutor(spawner, { clock, maxConcurrent: 1, reservedInteractive: 0 });
    const blocker = executor.run(status());
    const first = await spawner.next();
    const queued = executor.run(status(), { timeoutMs: 500 });
    await settle();
    await clock.advance(500);
    expect(unwrapErr(await queued).code).toBe('Timeout');
    expect(spawner.processes).toHaveLength(1);
    first.exit(0);
    unwrap(await blocker);

    const running = executor.run(git().sub('commit').build(), { timeoutMs: 200 });
    const proc = await spawner.next();
    await clock.advance(200);
    expect(await proc.killed).toBe('tree');
    proc.exitWithSignal('SIGKILL');
    expect(unwrapErr(await running).code).toBe('Timeout');
  });

  it('cancel of a running kill-class command kills it and returns Cancelled', async () => {
    const spawner = new ControllableProcessSpawner();
    const { executor, scheduler } = makeExecutor(spawner);
    const ac = new AbortController();
    const p = executor.run(status(), { signal: ac.signal });
    const proc = await spawner.next();
    proc.emitStdout('partial');
    ac.abort();
    expect(await proc.killed).toBe('tree');
    proc.exitWithSignal('SIGTERM');
    const e = unwrapErr(await p);
    expect(e.code).toBe('Cancelled');
    expect(e.details.command).toBeDefined();
    expect(scheduler.stats.running).toBe(0);
  });

  it('cancel while queued never spawns and returns Cancelled', async () => {
    const spawner = new ControllableProcessSpawner();
    const { executor, scheduler } = makeExecutor(spawner, {
      maxConcurrent: 1,
      reservedInteractive: 0,
    });
    const blocker = executor.run(status());
    const first = await spawner.next();
    const ac = new AbortController();
    const queued = executor.run(status(), { signal: ac.signal });
    await settle();
    expect(scheduler.stats.queued).toBe(1);
    ac.abort();
    expect(unwrapErr(await queued).code).toBe('Cancelled');
    expect(spawner.processes).toHaveLength(1);
    first.exit(0);
    unwrap(await blocker);
    expect(unwrapErr(await executor.run(status(), { signal: AbortSignal.abort() })).code).toBe(
      'Cancelled',
    );
    expect(spawner.processes).toHaveLength(1);
  });

  it('cancel of a running queued-only command lets it finish with its real outcome', async () => {
    const spawner = new ControllableProcessSpawner();
    const { executor, logger } = makeExecutor(spawner);
    const ac = new AbortController();
    const p = executor.run(git().sub('commit').build(), { signal: ac.signal });
    const proc = await spawner.next();
    ac.abort();
    await settle();
    expect(proc.killMode).toBeUndefined();
    proc.emitStdout('[main abc123] msg\n');
    proc.exit(0);
    expect(dec(unwrap(await p).stdout)).toContain('[main abc123]');
    expect(logger.find('git.cancel.ignored')).toHaveLength(1);
  });

  it('cooperative cancel asks git to stop gracefully', async () => {
    const spawner = new ControllableProcessSpawner();
    const { executor } = makeExecutor(spawner);
    const cmd = git().sub('fetch').cancellable('cooperative').build();
    const ac = new AbortController();
    const p = executor.run(cmd, { signal: ac.signal });
    const proc = await spawner.next();
    ac.abort();
    expect(await proc.killed).toBe('graceful');
    proc.exitWithSignal('SIGTERM');
    expect(unwrapErr(await p).code).toBe('Cancelled');

    const ac2 = new AbortController();
    const p2 = executor.run(cmd, { signal: ac2.signal });
    const proc2 = await spawner.next();
    ac2.abort();
    proc2.exit(0);
    expect(unwrap(await p2).exitCode).toBe(0);
  });

  it('retries a read-only command once on IndexLocked', async () => {
    const clock = new FakeClock();
    const spawner = new FakeProcessSpawner({ clock });
    const locked = "fatal: Unable to create '/repo/.git/index.lock': File exists.\n";
    spawner.on(['status']).stderr(locked).exit(128).times(2);
    const { executor, metrics } = makeExecutor(spawner, { clock, retryDelayMs: 100 });
    const p = executor.run(status());
    await settle();
    expect(spawner.calls).toHaveLength(1);
    await clock.advance(100);
    const e = unwrapErr(await p);
    expect(e.code).toBe('IndexLocked');
    expect(e.retryable).toBe(true);
    expect(spawner.calls).toHaveLength(2);
    expect(metrics.counterValue('git.retry', { reason: 'indexLock' })).toBe(1);

    spawner.on(['status']).stderr(locked).exit(128);
    spawner.on(['status']).stdout('ok').exit(0);
    const p2 = executor.run(status());
    await settle();
    await clock.advance(100);
    expect(dec(unwrap(await p2).stdout)).toBe('ok');
  });

  it('does not retry writes on IndexLocked, and the retry wait honours cancellation', async () => {
    const clock = new FakeClock();
    const spawner = new FakeProcessSpawner({ clock });
    const locked = "fatal: Unable to create '/repo/.git/index.lock': File exists.\n";
    spawner.on(['commit']).stderr(locked).exit(128);
    spawner.on(['status']).stderr(locked).exit(128);
    const { executor } = makeExecutor(spawner, { clock });
    expect(unwrapErr(await executor.run(git().sub('commit').build())).code).toBe('IndexLocked');
    expect(spawner.calls).toHaveLength(1);
    const ac = new AbortController();
    const p = executor.run(status(), { signal: ac.signal });
    await settle();
    ac.abort();
    expect(unwrapErr(await p).code).toBe('Cancelled');
    expect(spawner.calls).toHaveLength(2);
  });

  it('kills the process when stdout exceeds maxStdoutBytes', async () => {
    const spawner = new ControllableProcessSpawner({ exitOnKill: true });
    const { executor } = makeExecutor(spawner);
    const p = executor.run(git().sub('log').readOnly().build(), { maxStdoutBytes: 10 });
    const proc = await spawner.next();
    proc.emitStdout('12345678');
    proc.emitStdout('90abc');
    const e = unwrapErr(await p);
    expect(e.code).toBe('Io');
    expect(e.details['reason']).toBe('outputTooLarge');
    expect(proc.killMode).toBe('tree');
  });

  it('collects large output exactly and decodes multi-byte stderr split across chunks', async () => {
    const spawner = new ControllableProcessSpawner();
    const { executor } = makeExecutor(spawner);
    const p = executor.run(git().sub('cat-file').arg('blob').arg('HEAD:big').readOnly().build());
    const proc = await spawner.next();
    const chunk = new Uint8Array(64 * 1024).fill(0x61);
    for (let i = 0; i < 80; i++) proc.emitStdout(chunk);
    const euro = enc('€ünï');
    proc.emitStderr(euro.subarray(0, 2));
    proc.emitStderr(euro.subarray(2));
    proc.exit(0);
    const out = unwrap(await p);
    expect(out.stdout.length).toBe(80 * 64 * 1024);
    expect(out.stdout.every((b) => b === 0x61)).toBe(true);
    expect(out.stderr).toBe('€ünï');
  });

  it('passes the priority and repository to the scheduler', async () => {
    const spawner = new ControllableProcessSpawner();
    const { executor, scheduler } = makeExecutor(spawner, {
      maxConcurrent: 2,
      reservedInteractive: 1,
    });
    const bg = executor.run(status(), { priority: 'background' });
    const bgProc = await spawner.next();
    const visible = executor.run(status());
    await settle();
    expect(scheduler.stats.queuedByPriority.visible).toBe(1);
    const interactive = executor.run(status(), { priority: 'interactive' });
    const iProc = await spawner.next();
    expect(scheduler.stats.runningByPriority).toMatchObject({ background: 1, interactive: 1 });
    iProc.exit(0);
    bgProc.exit(0);
    (await spawner.next()).exit(0);
    await Promise.all([bg, visible, interactive]);
  });
});

describe('GitExecutor.stream', () => {
  it('streams stdout chunks and stderr text, then completes', async () => {
    const spawner = new ControllableProcessSpawner();
    const { executor } = makeExecutor(spawner);
    const s = executor.stream(git().sub('log').flag('-z').readOnly().build());
    const proc = await spawner.next();
    const stderrText = (async () => {
      let t = '';
      for await (const x of s.stderr) t += x;
      return t;
    })();
    const out = collect(s.stdout);
    proc.emitStdout('a\0');
    proc.emitStderr('hook: ok\n');
    proc.emitStdout('b\0');
    proc.exit(0);
    expect(await out).toBe('a\0b\0');
    expect(await stderrText).toBe('hook: ok\n');
    expect(unwrap(await s.done)).toMatchObject({ exitCode: 0, stderr: 'hook: ok\n' });
    expect(unwrap(await s.stdout.completion)).toEqual({ count: 2, partial: false });
  });

  it('a failing command ends the stream with the classified error', async () => {
    const spawner = new FakeProcessSpawner();
    spawner.on(['log']).stdout('x').stderr("fatal: bad revision 'nope'\n").exit(128);
    const { executor } = makeExecutor(spawner);
    const s = executor.stream(git().sub('log').rev(unsafeRevspec('nope')).readOnly().build());
    expect(await collect(s.stdout)).toBe('x');
    const c = unwrapErr(await s.stdout.completion);
    expect(c.code).toBe('UnknownRevision');
    expect(c.details['partial']).toBe(true);
    expect(unwrapErr(await s.done).code).toBe('UnknownRevision');
  });

  it('done settles even if stdout is never iterated', async () => {
    const spawner = new FakeProcessSpawner();
    spawner.on(['status']).stdout('small').exit(0);
    const { executor } = makeExecutor(spawner);
    const s = executor.stream(status());
    expect(unwrap(await s.done).exitCode).toBe(0);
  });

  it('cancelling stdout kills a kill-class command', async () => {
    const spawner = new ControllableProcessSpawner();
    const { executor } = makeExecutor(spawner);
    const s = executor.stream(status());
    const proc = await spawner.next();
    const it = s.stdout[Symbol.asyncIterator]();
    proc.emitStdout('one');
    const first: IteratorResult<Uint8Array> = await it.next();
    expect(first.done === true ? '' : dec(first.value)).toBe('one');
    s.stdout.cancel();
    expect(await proc.killed).toBe('tree');
    proc.exitWithSignal('SIGKILL');
    expect(unwrapErr(await s.done).code).toBe('Cancelled');
    expect(unwrapErr(await s.stdout.completion).code).toBe('Cancelled');
  });

  it('cancelling stdout before iterating also kills, and breaking out of the loop does too', async () => {
    const spawner = new ControllableProcessSpawner();
    const { executor } = makeExecutor(spawner);
    const s = executor.stream(status());
    const proc = await spawner.next();
    s.stdout.cancel();
    expect(await proc.killed).toBe('tree');
    proc.exitWithSignal('SIGKILL');
    expect(unwrapErr(await s.done).code).toBe('Cancelled');

    const s2 = executor.stream(status());
    const proc2 = await spawner.next();
    proc2.emitStdout('x');
    for await (const chunk of s2.stdout) {
      expect(dec(chunk)).toBe('x');
      break;
    }
    expect(await proc2.killed).toBe('tree');
    proc2.exitWithSignal('SIGKILL');
    expect(unwrapErr(await s2.done).code).toBe('Cancelled');
  });

  it('cancelling stdout of a queued-only command drains it and keeps the real outcome', async () => {
    const spawner = new ControllableProcessSpawner();
    const { executor } = makeExecutor(spawner);
    const s = executor.stream(git().sub('commit').build());
    const proc = await spawner.next();
    s.stdout.cancel();
    await settle();
    expect(proc.killMode).toBeUndefined();
    proc.emitStdout('more output nobody reads');
    proc.exit(0);
    expect(unwrap(await s.done).exitCode).toBe(0);
    expect(unwrapErr(await s.stdout.completion).code).toBe('Cancelled');
  });

  it('an external abort kills a running kill-class stream', async () => {
    const spawner = new ControllableProcessSpawner();
    const { executor } = makeExecutor(spawner);
    const ac = new AbortController();
    const s = executor.stream(status(), { signal: ac.signal });
    const proc = await spawner.next();
    ac.abort();
    expect(await proc.killed).toBe('tree');
    proc.exitWithSignal('SIGKILL');
    expect(unwrapErr(await s.done).code).toBe('Cancelled');
    expect(unwrapErr(await s.stdout.completion).code).toBe('Cancelled');
  });

  it('interactive stdin reaches the process; a closed stream ignores writes', async () => {
    const spawner = new ControllableProcessSpawner();
    const { executor } = makeExecutor(spawner);
    const s = executor.stream(
      git().sub('cat-file').flag('--batch-command').readOnly().interactiveStdin().build(),
    );
    const proc = await spawner.next();
    expect(proc.spec.stdin).toBeUndefined();
    await s.stdin.write('info HEAD\n');
    await s.stdin.write(enc('flush\n'));
    expect(dec(proc.stdin)).toBe('info HEAD\nflush\n');
    s.stdin.close();
    await settle();
    expect(proc.stdinClosed).toBe(true);
    proc.exit(0);
    await s.done;
    const failed = executor.stream({ ...status(), subcommand: 'nope' as 'status' });
    await failed.stdin.write('ignored');
    failed.stdin.close();
    expect(unwrapErr(await failed.done).code).toBe('InvalidArgument');
  });

  it('an error that is not an AppError from the scheduler propagates as a defect', async () => {
    const spawner = new FakeProcessSpawner();
    const { executor, scheduler } = makeExecutor(spawner);
    scheduler.acquire = () => Promise.reject(new Error('boom'));
    await expect(executor.run(status())).rejects.toThrow('boom');
    expect(AppError.is(new Error('x'))).toBe(false);
  });
});
