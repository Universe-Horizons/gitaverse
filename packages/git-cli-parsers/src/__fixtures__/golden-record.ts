/** Runs a golden case against real git in an isolated fixture environment (test code only). */
import { dirname } from 'node:path';

import { RepoFixture, type IsolatedGitEnv } from '@git-averse/git-fixtures';

import { parseGitVersion, type FormatCapabilities, type GitVersion } from '../index.js';

import type { GoldenCase } from './golden-corpus.js';
import { capsFor, folderFor, normalizePaths, type GoldenInputs } from './golden-io.js';

export interface RecordedCase {
  readonly version: GitVersion;
  readonly folder: string;
  readonly caps: FormatCapabilities;
  readonly inputs: GoldenInputs;
}

const versions = new WeakMap<IsolatedGitEnv, GitVersion>();

/** The version of the git binary an environment uses. */
export async function envGitVersion(env: IsolatedGitEnv): Promise<GitVersion> {
  const known = versions.get(env);
  if (known !== undefined) return known;
  const { spawnSync } = await import('node:child_process');
  const r = spawnSync(env.git, ['--version'], { env: { ...env.env }, encoding: 'utf8' });
  const v = parseGitVersion(r.stdout);
  if (!v.ok) throw new Error(`cannot parse git --version: ${r.stdout}`);
  versions.set(env, v.value);
  return v.value;
}

/** Builds the case's repository, runs its commands and returns the normalised inputs. */
export async function recordCase(env: IsolatedGitEnv, c: GoldenCase): Promise<RecordedCase> {
  const version = await envGitVersion(env);
  const caps = capsFor(version);
  const root = dirname(env.home);
  const repo = await c.recipe(RepoFixture.in(env, { name: c.name })).build();
  try {
    const raw = await c.record(repo, caps, { root });
    const inputs: Record<string, Uint8Array> = {};
    for (const [key, bytes] of Object.entries(raw)) {
      inputs[key] = await normalizePaths(bytes, root);
    }
    return { version, folder: folderFor(version), caps, inputs };
  } finally {
    await repo.dispose();
  }
}
