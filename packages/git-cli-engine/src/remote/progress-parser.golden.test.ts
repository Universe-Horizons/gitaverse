/**
 * Golden corpus (ADR-0003 layer G) of `--progress` stderr: real captures from git (clone, fetch,
 * push over the file transport; temporary paths rewritten to /tmp/fx) plus transcribed samples
 * of what local git cannot produce (a TERM-enabled sideband with `ESC[K`, Windows CRLF, the Git
 * LFS filter meter). Every input is also fed through `chunkedVariants`.
 * Re-record with `GOLDEN_RECORD=1 npx vitest run --project engine <this file>`.
 */
import { dirname } from 'node:path';

import { describe, expect, it } from 'vitest';

import {
  RepoFixture,
  makeIsolatedGitEnv,
  type IsolatedGitEnv,
  type Repo,
} from '@git-averse/git-fixtures';
import { chunkedVariants, recordGolden, verifyGolden } from '@git-averse/testing';

import { ProgressParser } from './progress-parser.js';
import type { ProgressEvent } from './types.js';

const enc = new TextEncoder();

function files(n: number, salt: string): Record<string, string> {
  const out: Record<string, string> = {};
  for (let i = 0; i < n; i++)
    out[`dir${String(i % 4)}/f${String(i)}.txt`] = `${salt} ${'x'.repeat(i * 7)}\n`;
  return out;
}

/** Runs `produce` with a fresh isolated environment and normalises temporary paths. */
async function capture(produce: (env: IsolatedGitEnv) => Promise<string>): Promise<Uint8Array> {
  const env = await makeIsolatedGitEnv();
  try {
    const root = dirname(env.home);
    return enc.encode((await produce(env)).split(root).join('/tmp/fx'));
  } finally {
    await env.dispose();
  }
}

async function source(env: IsolatedGitEnv): Promise<Repo> {
  return RepoFixture.in(env)
    .commit('a', { files: files(24, 'one') })
    .commit('b', { files: files(24, 'two') })
    .remote('origin')
    .build();
}

const cases: Record<string, () => Promise<Uint8Array>> = {
  'clone-file-transport': () =>
    capture(async (env) => {
      const repo = await source(env);
      const r = await repo.git(
        ['clone', '--progress', `file://${repo.remotes['origin'] ?? ''}`, `${repo.path}-clone`],
        { cwd: dirname(repo.path) },
      );
      return r.stderr;
    }),
  'fetch-unpacking': () =>
    capture(async (env) => {
      const repo = await source(env);
      const other = `${repo.path}-other`;
      await repo.git(['clone', '-q', repo.remotes['origin'] ?? '', other], {
        cwd: dirname(repo.path),
      });
      for (let i = 0; i < 6; i++)
        await repo.writeFile(`more/m${String(i)}.txt`, `more ${String(i)}\n`);
      await repo.git(['add', 'more']);
      await repo.git(['commit', '-q', '-m', 'more']);
      await repo.git(['push', '-q', 'origin', 'main']);
      const r = await repo.git(['fetch', '--progress', 'origin'], { cwd: other });
      return r.stderr;
    }),
  'push-new-branch': () =>
    capture(async (env) => {
      const repo = await source(env);
      await repo.writeFile('new.txt', 'new\n');
      await repo.git(['add', 'new.txt']);
      await repo.git(['commit', '-q', '-m', 'new']);
      const r = await repo.git([
        'push',
        '--progress',
        '--porcelain',
        'origin',
        'HEAD:refs/heads/topic',
      ]);
      return r.stderr;
    }),
  'sideband-ansi-crlf': () =>
    Promise.resolve(
      enc.encode(
        'remote: Enumerating objects: 12, done.\u001b[K\r\n' +
          'remote: Counting objects:  50% (6/12)\u001b[K\rremote: Counting objects: 100% (12/12)\u001b[K\rremote: Counting objects: 100% (12/12), done.\u001b[K\r\n' +
          'remote: Compressing objects: 100% (8/8), done.\u001b[K\r\n' +
          'remote: Total 12 (delta 2), reused 0 (delta 0), pack-reused 0\u001b[K\r\n' +
          'Unpacking objects:  50% (6/12)\rUnpacking objects: 100% (12/12), 1.05 KiB | 538.00 KiB/s, done.\r\n' +
          'From https://example.com/team/ünïcødé.git\r\n' +
          ' * [new branch]      main       -> origin/main\r\n',
      ),
    ),
  'lfs-filtering': () =>
    Promise.resolve(
      enc.encode(
        'Updating files: 100% (3/3), done.\n' +
          'Filtering content:  50% (1/2), 1.00 MiB | 512.00 KiB/s\r' +
          'Filtering content: 100% (2/2), 2.00 MiB | 1.00 MiB/s\r' +
          'Filtering content: 100% (2/2), 2.00 MiB | 1.00 MiB/s, done.\n',
      ),
    ),
};

function parseChunks(chunks: readonly Uint8Array[]): ProgressEvent[] {
  const p = new ProgressParser();
  const out: ProgressEvent[] = [];
  for (const c of chunks) out.push(...p.push(c));
  const end = p.end();
  if (!end.ok) throw new Error('parse error');
  out.push(...end.value);
  return out;
}

describe('ProgressParser goldens', () => {
  for (const [name, produce] of Object.entries(cases)) {
    it(`${name} matches its expectation for every chunking`, async () => {
      const input = await recordGolden(`progress/${name}`, produce);
      const events = parseChunks([input]);
      verifyGolden(`progress/${name}`, events);
      for (const chunks of chunkedVariants(input)) expect(parseChunks(chunks)).toEqual(events);
    });
  }
});
