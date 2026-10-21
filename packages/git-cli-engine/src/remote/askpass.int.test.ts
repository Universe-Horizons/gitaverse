/**
 * Scripted askpass authentication end to end: real git talks to a local HTTP server (Basic auth
 * in front of `git http-backend`, 127.0.0.1, fake credentials); credential prompts travel
 * through the real helper program to the `AskpassBridge` handler.
 */
import { execFile, spawn } from 'node:child_process';
import { existsSync, mkdtempSync, readdirSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { basename, dirname, join } from 'node:path';

import { afterAll, beforeAll, describe, expect, it } from 'vitest';

import {
  RepoFixture,
  makeIsolatedGitEnv,
  removeWithRetry,
  type IsolatedGitEnv,
  type Repo,
} from '@git-averse/git-fixtures';
import { ok, secret, type Secret } from '@git-averse/kernel';

import { RealClock } from '../write/__fixtures__/real-os.js';

import { expectErr, unwrap } from './__fixtures__/fake-stack.js';
import { gitText, infoOf, intStack, type IntStack } from './__fixtures__/int-stack.js';
import { startHttpGitServer, type LocalGitServer } from './__fixtures__/servers.js';
import { AskpassBridge } from './askpass-bridge.js';
import type { AskpassHandler, AskpassRequest, AskpassSession } from './types.js';

const USER = 'fixture-user';
const TOKEN = 'fake-token-not-a-real-secret-7f3a';

let env: IsolatedGitEnv;
let stack: IntStack;
let repo: Repo;
let server: LocalGitServer;
let bridgeDir: string;
let url: string;

beforeAll(async () => {
  env = await makeIsolatedGitEnv();
  stack = await intStack(env);
  repo = await RepoFixture.in(env)
    .commit('a', { files: { 'README.md': 'private\n' } })
    .commit('b', { files: { 'src/x.ts': 'export {};\n' } })
    .remote('origin')
    .build();
  const bare = repo.remotes['origin'] ?? '';
  server = await startHttpGitServer({
    git: env.git,
    root: dirname(bare),
    env: env.env,
    credentials: { user: USER, password: TOKEN },
  });
  url = `${server.url}/${basename(bare)}`;
  bridgeDir = mkdtempSync(join(tmpdir(), 'ga-askpass-int-'));
});

afterAll(async () => {
  await server.close();
  await env.dispose();
  await removeWithRetry(bridgeDir);
});

function bridge(): AskpassBridge {
  return new AskpassBridge({
    tmpDir: bridgeDir,
    runtime: { executable: process.execPath },
    platform:
      process.platform === 'win32' ? 'win32' : process.platform === 'darwin' ? 'darwin' : 'linux',
    clock: new RealClock(),
    logger: stack.logger,
  });
}

/** A session answering user name and password; records every request. */
async function session(
  answer: (r: AskpassRequest) => Secret | null,
): Promise<{ s: AskpassSession & { readonly closed: Promise<void> }; seen: AskpassRequest[] }> {
  const seen: AskpassRequest[] = [];
  const handler: AskpassHandler = (req) => {
    seen.push(req);
    return Promise.resolve(ok(answer(req)));
  };
  const s = unwrap(await bridge().start(handler));
  return { s, seen };
}

const good = (r: AskpassRequest): Secret | null =>
  r.kind === 'username' ? secret(USER) : r.kind === 'password' ? secret(TOKEN) : null;

describe('askpass over HTTP Basic auth', () => {
  it('the real helper prints the handler answer for a prompt', async () => {
    const { s } = await session(() => secret('helper-answer-1'));
    const out = await new Promise<string>((resolve, reject) => {
      execFile(
        s.env['GIT_ASKPASS'] ?? '',
        ["Password for 'https://h': "],
        { env: { ...env.env, ...s.env } },
        (e, stdout) => {
          if (e !== null) reject(new Error(e.message));
          else resolve(stdout);
        },
      );
    });
    expect(out).toBe('helper-answer-1\n');
    s.release();
  });

  it('the launcher forwards a raw prompt full of shell and cmd metacharacters verbatim', async () => {
    const work = mkdtempSync(join(bridgeDir, 'raw-'));
    const prompt = `Enter "&calc&|%PATH%^!x! $(touch pwned1) \`touch pwned2\`; touch pwned3 '"' password: `;
    const { s, seen } = await session(() => secret('raw-answer'));
    const out = await new Promise<string>((resolve, reject) => {
      execFile(
        s.env['GIT_ASKPASS'] ?? '',
        [prompt],
        { cwd: work, env: { ...env.env, ...s.env } },
        (e, stdout) => {
          if (e !== null) reject(new Error(e.message));
          else resolve(stdout);
        },
      );
    });
    expect(out).toBe('raw-answer\n');
    expect(seen.map((r) => r.prompt)).toEqual([prompt]);
    expect(readdirSync(work)).toEqual([]);
    s.release();
    await s.closed;
  });

  it('git spawns the launcher with a hostile prompt: it arrives verbatim, nothing runs', async () => {
    // Shell and cmd.exe metacharacters in a URL user name, as a repository-controlled
    // submodule URL or redirect could put in a prompt. Run on Windows CI too (Git for Windows).
    const work = mkdtempSync(join(bridgeDir, 'hostile-'));
    // No spaces, so the classifier reports the raw user name (the prompt text is redacted).
    const hostile = `a"&calc&|%PATH%^!x!$(touch\${IFS}pwned1)\`touch\${IFS}pwned2\`;touch\${IFS}pwned3'"`;
    const { s, seen } = await session((r) => (r.kind === 'password' ? secret('pw-1') : null));
    const out = await new Promise<string>((resolve, reject) => {
      const child = spawn(env.git, ['credential', 'fill'], {
        cwd: work,
        env: { ...env.env, ...s.env, GIT_TERMINAL_PROMPT: '0' },
      });
      let stdout = '';
      child.stdout.setEncoding('utf8');
      child.stdout.on('data', (d: string) => (stdout += d));
      child.on('error', reject);
      child.on('close', (code) => {
        if (code === 0) resolve(stdout);
        else reject(new Error(`git credential fill exited ${String(code)}`));
      });
      child.stdin.end(`protocol=https\nhost=h.invalid\nusername=${hostile}\n\n`);
    });
    expect(out).toContain('password=pw-1');
    expect(seen).toHaveLength(1);
    expect(seen[0]?.kind).toBe('password');
    // Newer git percent-encodes the user name in the prompt; older git passes it raw.
    const user = seen[0]?.username ?? '';
    expect(user === hostile || decodeURIComponent(user) === hostile).toBe(true);
    expect(seen[0]?.host).toBe('h.invalid');
    expect(readdirSync(work)).toEqual([]);
    for (const f of ['pwned1', 'pwned2', 'pwned3'])
      expect(existsSync(join(process.cwd(), f))).toBe(false);
    s.release();
    await s.closed;
  });

  it('ls-remote, clone, fetch and push authenticate through the bridge', async () => {
    const { s, seen } = await session(good);
    const askpass = s;
    const listed = unwrap(await stack.remote.lsRemote(null, url, { askpass }));
    expect(listed.refs.find((r) => r.name === 'refs/heads/main')?.oid).toBe(repo.oid('b'));
    expect(seen.map((r) => r.kind)).toEqual(['username', 'password']);
    expect(seen[0]).toMatchObject({ url: server.url, host: '127.0.0.1' });
    expect(seen[1]).toMatchObject({ username: USER });

    const dest = `${repo.path}-http-clone`;
    unwrap(await stack.remote.clone(url, dest, {}, { askpass }).result);
    expect(await gitText(repo, ['rev-parse', 'HEAD'], dest)).toBe(repo.oid('b'));

    const info = infoOf(
      { ...repo, path: dest, gitDir: join(dest, '.git'), commonDir: join(dest, '.git') },
      'http',
    );
    await repo.git(['commit', '-q', '--allow-empty', '-m', 'over http'], { cwd: dest });
    const pushed = unwrap(
      await stack.remote.push(info, { remote: 'origin', refspecs: ['main'] }, { askpass }).result,
    );
    expect(pushed.updates[0]?.status).toBe('fastForward');
    unwrap(await stack.remote.fetch(info, { remotes: ['origin'] }, { askpass }).result);
    expect(
      server.requests.some((r) => r.user === USER && r.path.endsWith('git-receive-pack')),
    ).toBe(true);

    const everything = JSON.stringify({ logs: stack.logger.records, seen });
    expect(everything).not.toContain(TOKEN);
    s.release();
    await s.closed;
  });

  it('a wrong password is AuthFailed and the secret never appears in the error', async () => {
    const wrong = 'fake-wrong-password-0000';
    const { s } = await session((r) => (r.kind === 'username' ? secret(USER) : secret(wrong)));
    const e = expectErr(await stack.remote.lsRemote(null, url, { askpass: s }), 'AuthFailed');
    expect(JSON.stringify(e)).not.toContain(wrong);
    s.release();
  });

  it('a declined prompt is AuthFailed', async () => {
    const { s, seen } = await session(() => null);
    expectErr(await stack.remote.lsRemote(null, url, { askpass: s }), 'AuthFailed');
    expect(seen.length).toBeGreaterThan(0);
    s.release();
  });

  it('without a session the fixture askpass answers nothing: AuthFailed, never a hang', async () => {
    expectErr(await stack.remote.lsRemote(null, url), 'AuthFailed');
  });

  it('a released session makes the helper fail (AuthFailed)', async () => {
    const { s } = await session(good);
    s.release();
    await s.closed;
    expectErr(await stack.remote.lsRemote(null, url, { askpass: s }), 'AuthFailed');
  });
});
