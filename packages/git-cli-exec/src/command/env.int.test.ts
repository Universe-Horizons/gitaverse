/**
 * The inherited environment allowlist against real git (ADR-0002 amendment 2026-10-21): the
 * signing and SSH variables reach git and its children, everything else does not, and
 * `GIT_TRACE*` needs the opt-in. The "ssh" and "gpg" programs are local shell scripts that
 * record what they see; nothing connects to a network.
 */
import { chmod, mkdir, readFile, stat, writeFile } from 'node:fs/promises';
import { join } from 'node:path';

import { afterAll, beforeAll, describe, expect, it } from 'vitest';

import {
  isOs,
  makeIsolatedGitEnv,
  RepoFixture,
  type IsolatedGitEnv,
  type Repo,
} from '@git-averse/git-fixtures';
import { RecordingLogger } from '@git-averse/testing';

import { dec, unwrap, unwrapErr } from '../__fixtures__/helpers.js';
import { infoOf, intStack, type IntStack } from '../__fixtures__/int-stack.js';
import { realEnv, realFs } from '../__fixtures__/real-os.js';
import { RealProcessSpawner } from '../__fixtures__/real-spawner.js';
import { GitLocator } from '../locate/git-locator.js';

import { GitCommandBuilder } from './builder.js';

const leakValue = 'fake-leak-value-not-allowlisted';

describe.skipIf(isOs('win32'))('inherited environment reaching real git', () => {
  let env: IsolatedGitEnv;
  let stack: IntStack;
  let repo: Repo;
  let tools: string;
  let gnupgHome: string;

  beforeAll(async () => {
    env = await makeIsolatedGitEnv();
    tools = join(env.home, 'tools');
    gnupgHome = join(env.home, 'custom gnupg home');
    await mkdir(tools, { recursive: true });
    await mkdir(gnupgHome, { recursive: true, mode: 0o700 });
    // Fake ssh: records its environment, then fails like an unreachable host.
    await script(
      'fake-ssh',
      `env > '${join(tools, 'ssh-env.txt')}'\necho "fake-ssh: no network in tests" >&2\nexit 255\n`,
    );
    // Fake gpg: records GNUPGHOME and produces a placeholder detached signature.
    await script(
      'fake-gpg',
      [
        `printf '%s\\n' "\${GNUPGHOME-<unset>}" > '${join(tools, 'gpg-home.txt')}'`,
        'cat > /dev/null',
        `printf '\\n[GNUPG:] SIG_CREATED D 1 8 00 0 FAKEFPR\\n' >&2`,
        `printf -- '-----BEGIN PGP SIGNATURE-----\\n\\nZmFrZQ==\\n-----END PGP SIGNATURE-----\\n'`,
        '',
      ].join('\n'),
    );
    stack = await intStack(env, {
      GNUPGHOME: gnupgHome,
      GIT_SSH_COMMAND: join(tools, 'fake-ssh'),
      GIT_AVERSE_LEAK_CHECK: leakValue,
      GIT_SSL_NO_VERIFY: '1',
      GIT_TRACE: join(tools, 'trace-without-opt-in.log'),
      EDITOR: leakValue,
    });
    repo = await RepoFixture.in(env)
      .commit('base', { files: { 'f.txt': '1\n' } })
      .build();
  });
  afterAll(async () => {
    await repo.dispose();
    await env.dispose();
  });

  async function script(name: string, body: string): Promise<void> {
    const path = join(tools, name);
    await writeFile(path, `#!/bin/sh\n${body}`);
    await chmod(path, 0o755);
  }

  const git = (): GitCommandBuilder => GitCommandBuilder.for(infoOf(repo), stack.installation);

  it('GIT_SSH_COMMAND reaches git; only allowlisted variables reach its children', async () => {
    const e = unwrapErr(
      await stack.executor.run(
        git().sub('ls-remote').arg('ssh://example.invalid/fake/repo.git').build(),
      ),
    );
    expect(JSON.stringify(e.details)).toContain('fake-ssh: no network in tests');
    const seen = await readFile(join(tools, 'ssh-env.txt'), 'utf8');
    const vars = new Map(
      seen
        .split('\n')
        .filter((l) => l.includes('='))
        .map((l) => [l.slice(0, l.indexOf('=')), l.slice(l.indexOf('=') + 1)] as const),
    );
    expect(vars.get('GNUPGHOME')).toBe(gnupgHome);
    expect(vars.get('GIT_TERMINAL_PROMPT')).toBe('0');
    expect(vars.get('LC_ALL')).toBe('C');
    expect(seen).not.toContain(leakValue);
    for (const k of ['GIT_AVERSE_LEAK_CHECK', 'GIT_SSL_NO_VERIFY', 'GIT_TRACE', 'EDITOR']) {
      expect(vars.has(k), k).toBe(false);
    }
    await expect(stat(join(tools, 'trace-without-opt-in.log'))).rejects.toThrow();
  });

  it('GNUPGHOME reaches the signing program git runs for commit.gpgsign', async () => {
    await repo.git(['config', 'gpg.program', join(tools, 'fake-gpg')]);
    await repo.git(['config', 'commit.gpgsign', 'true']);
    await repo.writeFile('f.txt', '2\n');
    await repo.git(['add', 'f.txt']);
    unwrap(await stack.executor.run(git().sub('commit').opt('-m', 'signed').build()));
    expect((await readFile(join(tools, 'gpg-home.txt'), 'utf8')).trim()).toBe(gnupgHome);
    const head = unwrap(
      await stack.executor.run(git().sub('cat-file').flag('-p').arg('HEAD').readOnly().build()),
    );
    expect(dec(head.stdout)).toContain('gpgsig -----BEGIN PGP SIGNATURE-----');
  });

  it('GIT_TRACE reaches git only with the opt-in, with GIT_TRACE_REDACT pinned', async () => {
    const traceFile = join(tools, 'trace-with-opt-in.log');
    const locator = new GitLocator({
      env: realEnv({ ...env.env, GIT_TRACE: traceFile, GIT_TRACE_REDACT: '0' }),
      fs: realFs,
      spawner: new RealProcessSpawner(),
      logger: new RecordingLogger(),
      envPolicy: { inheritTrace: true },
    });
    const inst = unwrap(await locator.locate(stack.installation.executable));
    const cmd = GitCommandBuilder.for(infoOf(repo), inst).sub('status').readOnly().build();
    expect(cmd.env['GIT_TRACE_REDACT']).toBe('1');
    unwrap(await stack.executor.run(cmd));
    expect(await readFile(traceFile, 'utf8')).toContain('trace: built-in: git status');
  });
});
