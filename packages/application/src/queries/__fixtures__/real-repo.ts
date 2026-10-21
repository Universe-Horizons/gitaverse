/**
 * Integration-test support: a real fixture repository served through the in-memory read model,
 * re-synchronised from git (refs, commits, blobs, status, index and worktree contents) after
 * the test changes the repository.
 *
 * The application package may not import `@git-averse/git-cli-engine` (package-graph.json), so
 * the read side is the model built from real git output; the maintenance port runs real git.
 */
import { existsSync } from 'node:fs';
import { readFile } from 'node:fs/promises';
import { join } from 'node:path';

import {
  createTestSession,
  readModelOfRepo,
  type TestSession,
} from '@git-averse/application-testing';
import {
  unsafeRepoRelativePath,
  type ChangeArea,
  type StatusCode,
  type StatusEntry,
} from '@git-averse/domain';
import type { Repo } from '@git-averse/git-fixtures';
import { ok } from '@git-averse/kernel';
import type { MaintenancePort } from '@git-averse/ports';
import type { InMemoryReadModel, ScenarioData } from '@git-averse/testing';

import { changed } from './harness.js';

const modes = { head: '100644', index: '100644', worktree: '100644' } as const;

function code(c: string): StatusCode {
  // Porcelain v1 uses a space for "unmodified"; v2 and the domain use a dot.
  return (c === ' ' ? '.' : c) as StatusCode;
}

/** Status entries, staged and worktree contents of `repo` (porcelain v1, untracked: all). */
async function workingState(repo: Repo, data: ScenarioData) {
  const out = await repo.git(['status', '--porcelain=v1', '-z', '--untracked-files=all']);
  const records = new TextDecoder().decode(out.stdout).split('\0');
  const entries: StatusEntry[] = [];
  const head = data.status.head.oid;
  const index = new Map<string, Uint8Array>();
  if (head !== undefined) {
    for (const [key, bytes] of Object.entries(data.blobs)) {
      if (key.startsWith(`${head}:`)) index.set(key.slice(head.length + 1), bytes);
    }
  }
  for (let i = 0; i < records.length; i++) {
    const rec = records[i] ?? '';
    if (rec.length < 4) continue;
    const x = rec[0] ?? ' ';
    const y = rec[1] ?? ' ';
    const path = rec.slice(3);
    let origPath: string | undefined;
    if (x === 'R' || x === 'C') origPath = records[++i];
    entries.push({
      path: unsafeRepoRelativePath(path),
      ...(origPath === undefined ? {} : { origPath: unsafeRepoRelativePath(origPath) }),
      index: x === '?' ? '?' : code(x),
      worktree: y === '?' ? '?' : code(y),
      modes,
      pathLossy: false,
    });
    if (x === 'D') index.delete(path);
    else if (x !== ' ' && x !== '?') index.set(path, (await repo.git(['show', `:${path}`])).stdout);
    if (origPath !== undefined && x === 'R') index.delete(origPath);
  }
  const worktree = new Map(index);
  for (const e of entries) {
    if (e.worktree === 'D') worktree.delete(e.path);
    else if (e.worktree !== '.') {
      worktree.set(e.path, new Uint8Array(await readFile(join(repo.path, e.path))));
    }
  }
  return { entries, index: Object.fromEntries(index), worktree: Object.fromEntries(worktree) };
}

/** The model data of `repo` now: snapshot, blobs and the working state. */
export async function dataOf(repo: Repo): Promise<ScenarioData> {
  const data = (await readModelOfRepo(repo)).data;
  if (data.repo.isBare) return data;
  const { entries, index, worktree } = await workingState(repo, data);
  return {
    ...data,
    status: { ...data.status, entries, untrackedMode: 'all' },
    index,
    worktreeFiles: worktree,
  };
}

/** A real-git maintenance port (commit-graph probe and write) for `repo`. */
export function realMaintenance(repo: Repo): MaintenancePort {
  return {
    hasCommitGraph: () => {
      const info = join(repo.commonDir, 'objects', 'info');
      const present =
        existsSync(join(info, 'commit-graph')) ||
        existsSync(join(info, 'commit-graphs', 'commit-graph-chain'));
      return Promise.resolve(ok({ present, changedPaths: present }));
    },
    writeCommitGraph: async (_repo, opts) => {
      await repo.git([
        'commit-graph',
        'write',
        '--reachable',
        ...(opts.changedPaths ? ['--changed-paths'] : []),
      ]);
      return ok(undefined);
    },
    gc: async () => {
      await repo.git(['gc', '--quiet']);
      return ok(undefined);
    },
  };
}

/** A session over `repo`'s data with real-git maintenance. */
export async function realSession(repo: Repo): Promise<{
  s: TestSession;
  model: InMemoryReadModel;
  sync: (areas: readonly ChangeArea[]) => Promise<void>;
}> {
  const model = await readModelOfRepo(repo);
  const first = await dataOf(repo);
  model.mutate((d) => Object.assign(d, first));
  const s = await createTestSession({
    readModel: model,
    write: { maintenance: realMaintenance(repo) },
  });
  const sync = async (areas: readonly ChangeArea[]): Promise<void> => {
    const next = await dataOf(repo);
    model.mutate((d) => Object.assign(d, next));
    changed(s, areas);
  };
  return { s, model, sync };
}
