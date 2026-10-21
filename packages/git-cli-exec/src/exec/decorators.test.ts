import { describe, expect, it } from 'vitest';

import { FakeClock, FakeMetrics, FakeProcessSpawner, RecordingLogger } from '@git-averse/testing';

import {
  fakeInstallation,
  fakeRepo,
  makeExecutor,
  settle,
  unwrap,
} from '../__fixtures__/helpers.js';
import { GitCommandBuilder } from '../command/builder.js';

import { LoggingGitExecutor, TimingGitExecutor } from './decorators.js';

const git = (): GitCommandBuilder => GitCommandBuilder.for(fakeRepo(), fakeInstallation());

describe('TimingGitExecutor', () => {
  it('records duration and calls per subcommand and outcome, for run and stream', async () => {
    const clock = new FakeClock();
    const spawner = new FakeProcessSpawner({ clock });
    spawner.on(['status']).delay(40).exit(0);
    spawner.on(['log']).stderr("fatal: bad revision 'x'\n").exit(128);
    spawner.on(['diff']).stdout('d').exit(0);
    const { executor } = makeExecutor(spawner, { clock });
    const metrics = new FakeMetrics();
    const timed = new TimingGitExecutor(executor, { clock, metrics });
    const p = timed.run(git().sub('status').build());
    await settle();
    await clock.advance(40);
    unwrap(await p);
    await timed.run(git().sub('log').build());
    const s = timed.stream(git().sub('diff').build());
    for await (const chunk of s.stdout) expect(chunk.length).toBe(1);
    await s.done;
    await settle();
    expect(
      metrics.histogramValues('git.duration_ms', {
        subcommand: 'status',
        outcome: 'ok',
        mode: 'run',
      }),
    ).toEqual([40]);
    expect(
      metrics.counterValue('git.calls', {
        subcommand: 'log',
        outcome: 'UnknownRevision',
        mode: 'run',
      }),
    ).toBe(1);
    expect(
      metrics.counterValue('git.calls', { subcommand: 'diff', outcome: 'ok', mode: 'stream' }),
    ).toBe(1);
  });
});

describe('LoggingGitExecutor', () => {
  it('logs successes at debug and failures at warn with the redacted argv only', async () => {
    const spawner = new FakeProcessSpawner();
    spawner.on(['status']).stdout('secret-ish output').exit(0);
    spawner.on(['log']).stderr("fatal: bad revision 'x'\n").exit(128);
    spawner.on(['diff']).exit(0);
    const { executor } = makeExecutor(spawner);
    const logger = new RecordingLogger();
    const logged = new LoggingGitExecutor(executor, logger);
    await logged.run(git().sub('status').build(), { correlationId: 'c-1' });
    await logged.run(git().sub('log').build());
    const s = logged.stream(git().sub('diff').build());
    for await (const chunk of s.stdout) expect(chunk).toBeDefined();
    await s.done;
    await settle();
    const ok = logger.find('git.ok');
    expect(ok).toHaveLength(2);
    expect(ok[0]?.level).toBe('debug');
    expect(ok[0]?.fields).toMatchObject({ correlationId: 'c-1', exitCode: 0 });
    expect(JSON.stringify(logger.records)).not.toContain('secret-ish output');
    const failed = logger.find('git.failed');
    expect(failed).toHaveLength(1);
    expect(failed[0]?.level).toBe('warn');
    expect(failed[0]?.fields).toMatchObject({ code: 'UnknownRevision', exitCode: 128 });
  });

  it('never logs environment values (proxy credentials, askpass, SSH command)', async () => {
    const values = {
      HTTPS_PROXY: 'http://proxyuser:fake-proxy-pass@proxy.invalid:3128',
      GIT_SSH_COMMAND: 'ssh -i /home/u/.ssh/fake_key_marker',
      GIT_ASKPASS: '/opt/fake-askpass-marker',
      GNUPGHOME: '/home/u/.fake-gnupg-marker',
    };
    const spawner = new FakeProcessSpawner();
    spawner.on(['status']).exit(0);
    spawner.on(['fetch']).stderr('fatal: unable to access remote\n').exit(128);
    const { executor, logger: inner } = makeExecutor(spawner);
    const logger = new RecordingLogger();
    const logged = new LoggingGitExecutor(executor, logger);
    const inst = fakeInstallation({ env: { PATH: '/usr/bin', ...values } });
    const status = GitCommandBuilder.for(fakeRepo(), inst).sub('status').build();
    const fetch = GitCommandBuilder.for(fakeRepo(), inst).sub('fetch').build();
    expect(status.env).toMatchObject(values);
    await logged.run(status);
    const failed = await logged.run(fetch);
    expect(failed.ok).toBe(false);
    await settle();
    const text = JSON.stringify([logger.records, inner.records, failed.ok ? null : failed.error]);
    for (const v of Object.values(values)) expect(text).not.toContain(v);
    expect(text).not.toContain('fake-proxy-pass');
  });

  it('logs cancellations at debug', async () => {
    const spawner = new FakeProcessSpawner();
    const { executor } = makeExecutor(spawner);
    const logger = new RecordingLogger();
    const logged = new LoggingGitExecutor(executor, logger);
    await logged.run(git().sub('status').build(), { signal: AbortSignal.abort() });
    expect(logger.find('git.cancelled')[0]?.level).toBe('debug');
    expect(logger.find('git.failed')).toHaveLength(0);
  });
});
