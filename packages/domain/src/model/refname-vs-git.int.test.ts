import * as fc from 'fast-check';
import { afterAll, beforeAll, describe, expect, it } from 'vitest';

import {
  RepoFixture,
  makeIsolatedGitEnv,
  type IsolatedGitEnv,
  type Repo,
} from '@git-averse/git-fixtures';

import { parseRefName } from './ref-name.js';

/*
 * Oracle: real `git check-ref-format`, run through git-fixtures so the user's global and system
 * git configuration and every inherited `GIT_*` variable are ignored. `check-ref-format` needs no
 * repository; the empty fixture is simply the sanctioned way to spawn git from a test
 * (coding-standards §7).
 */
let env: IsolatedGitEnv;
let repo: Repo;

beforeAll(async () => {
  env = await makeIsolatedGitEnv();
  repo = await RepoFixture.in(env).build();
});

afterAll(async () => {
  await env.dispose();
});

async function gitAccepts(name: string, pattern: boolean): Promise<boolean> {
  const args = ['check-ref-format', ...(pattern ? ['--refspec-pattern'] : []), name];
  const r = await repo.git(args, { expectFail: true });
  if (r.code === 0) return true;
  if (r.code === 1) return false;
  // Any other status is a usage error: the oracle could not be asked, so the test is wrong.
  throw new Error(`git ${args.join(' ')} exited with ${String(r.code)}: ${r.stderr.trim()}`);
}

/** Characters that matter to check-ref-format, over-represented so rules are hit often. */
const alphabet = [
  'a',
  'b',
  'Z',
  '0',
  '-',
  '_',
  '.',
  '/',
  '/',
  '.',
  '@',
  '{',
  '}',
  '*',
  '?',
  '[',
  ']',
  '\\',
  ' ',
  '~',
  '^',
  ':',
  '\t',
  '\x01',
  '\x7f',
  'é',
  '日',
  'l',
  'o',
  'c',
  'k',
];
const arbTail = fc
  .array(
    fc.oneof(
      fc.constantFrom(...alphabet),
      fc.constantFrom('..', '.lock', '@{', '//', '/.', '.lock/'),
    ),
    {
      maxLength: 12,
    },
  )
  .map((parts) => parts.join(''));
const arbName = fc.oneof(
  arbTail.map((t) => `refs/heads/${t}`),
  arbTail.map((t) => `refs/${t}`),
  arbTail,
);

describe('parseRefName agrees with git check-ref-format', () => {
  const fixed = [
    'refs/heads/main',
    'refs/heads/a..b',
    'refs/heads/a.lock',
    'refs/heads/.a',
    'refs/heads/a.',
    'refs/heads//a',
    'refs/heads/a/',
    '@',
    'a',
    'a/b',
    'refs/heads/a@{b',
    'refs/heads/@',
    'refs/heads/a b',
    'refs/heads/a~1',
    'refs/heads/a^',
    'refs/heads/a:b',
    'refs/heads/a?',
    'refs/heads/a*',
    'refs/heads/a[',
    'refs/heads/a\\b',
    'refs/heads/é',
    'refs/heads/a\x7f',
    'refs/heads/a\x01',
    'refs/heads/a/b.lock/c',
    'refs/heads/a.lock.b',
    '/refs/heads/a',
    'refs/heads/*',
    'refs/heads/*/*',
    'refs/*/a',
    '',
  ];

  it.each(fixed)('fixed case %j', async (name) => {
    expect(parseRefName(name).ok).toBe(await gitAccepts(name, false));
    expect(parseRefName(name, { allowPattern: true }).ok).toBe(await gitAccepts(name, true));
  });

  // numRuns stays at fast-check's default so FC_NUM_RUNS can raise it in nightly runs (testing.md §6).
  it('generated names (strict)', async () => {
    await fc.assert(
      fc.asyncProperty(arbName, async (name) => {
        fc.pre(!name.startsWith('-'));
        expect(parseRefName(name).ok, JSON.stringify(name)).toBe(await gitAccepts(name, false));
      }),
    );
  }, 120_000);

  it('generated names (refspec pattern)', async () => {
    await fc.assert(
      fc.asyncProperty(arbName, async (name) => {
        fc.pre(!name.startsWith('-'));
        expect(parseRefName(name, { allowPattern: true }).ok, JSON.stringify(name)).toBe(
          await gitAccepts(name, true),
        );
      }),
    );
  }, 120_000);

  it('rejects a leading dash, which git cannot even be asked about (it parses it as an option)', () => {
    expect(parseRefName('-a/b').ok).toBe(false);
    expect(parseRefName('--x/y').ok).toBe(false);
  });
});
