import { devNull, tmpdir } from 'node:os';

import { describe, expect, it } from 'vitest';

import { assembleEnv } from './env.js';
import { GitFixtureError, runGit, runGitOk, text } from './git-runner.js';

const env = assembleEnv({ home: tmpdir(), configPath: devNull, parent: process.env });

describe('runGit', () => {
  it('captures stdout, stderr and the exit status without rejecting', async () => {
    const ok = await runGit('git', ['--version'], { env });
    expect(ok.code).toBe(0);
    expect(text(ok)).toMatch(/^git version /);
    const bad = await runGit('git', ['definitely-not-a-command'], { env });
    expect(bad.code).not.toBe(0);
    expect(bad.stderr).toContain('definitely-not-a-command');
  });

  it('feeds stdin as text and as bytes', async () => {
    const a = await runGit('git', ['hash-object', '--stdin'], { env, stdin: 'hello\n' });
    const b = await runGit('git', ['hash-object', '--stdin'], {
      env,
      stdin: new TextEncoder().encode('hello\n'),
    });
    expect(text(a)).toBe(text(b));
  });

  it('tolerates a process that exits without reading stdin', async () => {
    const r = await runGit('git', ['--version'], { env, stdin: 'x'.repeat(5_000_000) });
    expect(r.code).toBe(0);
  });

  it('rejects when the executable does not exist', async () => {
    await expect(runGit('/nonexistent/git', [], { env })).rejects.toThrow();
  });

  it('kills the process after the timeout and reports it', async () => {
    const hang = process.execPath;
    await expect(
      runGit(hang, ['-e', 'setTimeout(()=>{}, 60000)'], { env, timeoutMs: 100 }),
    ).rejects.toMatchObject({
      name: 'GitFixtureError',
      code: -1,
    });
  });

  it('returns large outputs completely', async () => {
    const r = await runGit(
      process.execPath,
      ['-e', "process.stdout.write('x'.repeat(3_000_000))"],
      { env },
    );
    expect(r.stdout.byteLength).toBe(3_000_000);
  });
});

describe('runGitOk', () => {
  it('throws GitFixtureError with the command, status and stderr', async () => {
    const e = await runGitOk('git', ['definitely-not-a-command'], { env }).catch((x: unknown) => x);
    expect(e).toBeInstanceOf(GitFixtureError);
    expect((e as GitFixtureError).message).toContain('definitely-not-a-command');
    expect((e as GitFixtureError).code).not.toBe(0);
  });

  it('returns the result on success', async () => {
    expect((await runGitOk('git', ['--version'], { env })).code).toBe(0);
  });
});

describe('text', () => {
  it('decodes UTF-8 and strips exactly one trailing newline', () => {
    const r = (s: string) => ({ stdout: new TextEncoder().encode(s), stderr: '', code: 0 });
    expect(text(r('é\n'))).toBe('é');
    expect(text(r('a\r\n'))).toBe('a');
    expect(text(r('a\n\n'))).toBe('a\n');
    expect(text(r(''))).toBe('');
  });
});
