/**
 * Helpers shared by the write contract suites (`../contracts/*.contract.ts`). Suites see only
 * the port under test, the repository info and the git-fixtures `Repo` (ground truth through
 * real git); nothing here knows the implementation.
 */
import { expect } from 'vitest';

import {
  unsafeOid,
  unsafeRefName,
  unsafeRepoRelativePath,
  unsafeRevspec,
  type Oid,
  type RefName,
  type RepositoryInfo,
  type Revspec,
} from '@git-averse/domain';
import type { IsolatedGitEnv, Repo } from '@git-averse/git-fixtures';
import type { AppError, ErrorCode, Result } from '@git-averse/kernel';
import type { Pathspec } from '@git-averse/ports';

/** What every write binding's `make` returns. */
export interface WriteSubject<P> {
  readonly port: P;
  readonly info: RepositoryInfo;
  readonly repo: Repo;
  /** The isolated environment the repository lives in (to build more fixtures). */
  readonly env: IsolatedGitEnv;
  dispose(): Promise<void>;
}

/** Unwraps an Ok or fails the test with the error. */
export function unwrap<T>(r: Result<T>): T {
  if (!r.ok) {
    throw new Error(
      `expected Ok, got Err ${r.error.code}: ${r.error.message.fallback} ${JSON.stringify(r.error.details)}`,
    );
  }
  return r.value;
}

/** Asserts an Err with `code` and returns the error. */
export function expectErr<T>(r: Result<T>, code: ErrorCode): AppError {
  if (r.ok) throw new Error(`expected Err ${code}, got Ok ${JSON.stringify(r.value)}`);
  expect(r.error.code, JSON.stringify(r.error.details)).toBe(code);
  return r.error;
}

const dec = new TextDecoder();

/** Trimmed stdout of a fixture git call. */
export async function git(repo: Repo, args: readonly string[]): Promise<string> {
  return dec.decode((await repo.git(args)).stdout).trim();
}

/** Raw stdout of a fixture git call (not trimmed). */
export async function gitRaw(repo: Repo, args: readonly string[]): Promise<string> {
  return dec.decode((await repo.git(args)).stdout);
}

/** `git status --porcelain=v1 -z` entries as `XY path`. */
export async function status(repo: Repo): Promise<string[]> {
  const out = await gitRaw(repo, ['status', '--porcelain=v1', '-z', '--untracked-files=all']);
  return out.split('\0').filter((s) => s !== '');
}

/** Paths in the index that differ from HEAD. */
export async function stagedPaths(repo: Repo): Promise<string[]> {
  const out = await gitRaw(repo, ['diff', '--cached', '--name-only', '-z']);
  return out.split('\0').filter((s) => s !== '');
}

/** Paths whose worktree content differs from the index. */
export async function unstagedPaths(repo: Repo): Promise<string[]> {
  const out = await gitRaw(repo, ['diff', '--name-only', '-z']);
  return out.split('\0').filter((s) => s !== '');
}

/** Reads a worktree file as text (null when missing). */
export async function readWorktree(repo: Repo, rel: string): Promise<string | null> {
  const { readFile } = await import('node:fs/promises');
  const { join } = await import('node:path');
  try {
    return await readFile(join(repo.path, rel), 'utf8');
  } catch {
    return null;
  }
}

/** Value of a ref, or null. */
export async function refValue(repo: Repo, ref: string): Promise<string | null> {
  const r = await repo.git(['rev-parse', '-q', '--verify', ref], { expectFail: true });
  return r.code === 0 ? dec.decode(r.stdout).trim() : null;
}

export const ref = (s: string): RefName => unsafeRefName(s);
export const rev = (s: string): Revspec => unsafeRevspec(s);
export const oid = (s: string): Oid => unsafeOid(s);
export const spec = (path: string): Pathspec => ({ path });
export const rel = unsafeRepoRelativePath;
