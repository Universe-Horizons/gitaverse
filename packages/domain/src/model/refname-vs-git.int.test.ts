import { execFile } from 'node:child_process';
import { mkdtemp, rm } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { promisify } from 'node:util';

import * as fc from 'fast-check';
import { afterAll, beforeAll, describe, expect, it } from 'vitest';

import { parseRefName } from './ref-name.js';

/*
 * Oracle: real `git check-ref-format`. The environment is isolated from the user's global and
 * system git configuration (the same recipe as git-fixtures' makeIsolatedGitEnv; it is inlined
 * because this module is built in the same wave as the fixtures package).
 */
const run = promisify(execFile);

let home = '';
let env: Record<string, string> = {};

beforeAll(async () => {
  home = await mkdtemp(join(tmpdir(), 'git-averse-refname-'));
  env = {
    PATH: process.env['PATH'] ?? '',
    HOME: home,
    XDG_CONFIG_HOME: join(home, 'xdg'),
    GIT_CONFIG_GLOBAL: process.platform === 'win32' ? 'NUL' : '/dev/null',
    GIT_CONFIG_NOSYSTEM: '1',
    GIT_TERMINAL_PROMPT: '0',
    LC_ALL: 'C',
  };
});

afterAll(async () => {
  await rm(home, { recursive: true, force: true });
});

async function gitAccepts(name: string, pattern: boolean): Promise<boolean> {
  const args = ['check-ref-format', ...(pattern ? ['--refspec-pattern'] : []), name];
  try {
    await run('git', args, { env, cwd: home });
    return true;
  } catch (e) {
    const code = (e as { code?: unknown }).code;
    if (code === 1) return false;
    throw e;
  }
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
  ];

  it.each(fixed)('fixed case %j', async (name) => {
    expect(parseRefName(name).ok).toBe(await gitAccepts(name, false));
    expect(parseRefName(name, { allowPattern: true }).ok).toBe(await gitAccepts(name, true));
  });

  it('generated names (strict)', async () => {
    await fc.assert(
      fc.asyncProperty(arbName, async (name) => {
        fc.pre(!name.startsWith('-'));
        expect(parseRefName(name).ok, JSON.stringify(name)).toBe(await gitAccepts(name, false));
      }),
      { numRuns: 400 },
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
      { numRuns: 400 },
    );
  }, 120_000);

  it('rejects a leading dash, which git cannot even be asked about (it parses it as an option)', () => {
    expect(parseRefName('-a/b').ok).toBe(false);
    expect(parseRefName('--x/y').ok).toBe(false);
  });
});
