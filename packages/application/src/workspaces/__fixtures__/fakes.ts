/** Fakes and builders shared by the workspaces unit tests. */
import type { StatusEntry, WorkingTreeStatus } from '@git-averse/domain';
import { type AppError, err, ok, type AsyncResult, type CallOptions } from '@git-averse/kernel';
import {
  FakeClock,
  InMemoryDocumentStore,
  InMemoryFileSystem,
  RecordingLogger,
} from '@git-averse/testing';

import type { RepoSummary, RepositorySession, SessionVisibility } from '../../session/index.js';
import type { SessionProvider } from '../internal/sessions.js';
import { WorkspaceService, type WorkspaceServiceDeps } from '../workspace-service.js';

/** A fake registry: opens fake sessions, records opens and closes. */
export class FakeSessions implements SessionProvider {
  readonly opened: string[] = [];
  readonly closed: string[] = [];
  readonly visibilities = new Map<string, SessionVisibility | undefined>();
  readonly #open = new Map<
    string,
    { id: string; path: string; visibility: SessionVisibility; info: { isBare: boolean } }
  >();
  readonly failOpen = new Map<string, AppError>();
  readonly bare = new Set<string>();

  preopen(path: string, visibility: SessionVisibility = 'visible'): void {
    this.#open.set(path, {
      id: `s:${path}`,
      path,
      visibility,
      info: { isBare: this.bare.has(path) },
    });
  }

  take(path: string, visibility: SessionVisibility): void {
    const s = this.#open.get(path);
    if (s !== undefined) s.visibility = visibility;
  }

  open(
    path: string,
    o?: { visibility?: SessionVisibility } & CallOptions,
  ): AsyncResult<RepositorySession> {
    const failure = this.failOpen.get(path);
    if (failure !== undefined) return Promise.resolve(err(failure));
    this.opened.push(path);
    this.visibilities.set(path, o?.visibility);
    let s = this.#open.get(path);
    if (s === undefined) {
      s = {
        id: `s:${path}`,
        path,
        visibility: o?.visibility ?? 'visible',
        info: { isBare: this.bare.has(path) },
      };
      this.#open.set(path, s);
    }
    return Promise.resolve(ok(s as unknown as RepositorySession)); // structural fake of the session surface used here
  }

  close(id: string): Promise<void> {
    this.closed.push(id);
    for (const [p, s] of this.#open) if (s.id === id) this.#open.delete(p);
    return Promise.resolve();
  }

  list(): readonly RepoSummary[] {
    return [...this.#open.values()] as unknown as RepoSummary[]; // only `id` is read
  }

  get openCount(): number {
    return this.#open.size;
  }
}

/** A status entry. */
export function entry(
  path: string,
  index: StatusEntry['index'],
  worktree: StatusEntry['worktree'],
  conflict?: StatusEntry['conflict'],
): StatusEntry {
  return {
    path,
    index,
    worktree,
    modes: {},
    pathLossy: false,
    ...(conflict === undefined ? {} : { conflict }),
  } as unknown as StatusEntry; // branded path and mode types are irrelevant to the counters
}

/** A status with the given entries. */
export function status(
  entries: readonly StatusEntry[],
  extra: Partial<WorkingTreeStatus> = {},
): WorkingTreeStatus {
  return {
    head: { kind: 'branch', ref: 'refs/heads/main' },
    entries,
    operation: { kind: 'none' },
    untrackedMode: 'normal',
    truncated: false,
    ...extra,
  } as unknown as WorkingTreeStatus; // refs and oids are branded strings in the domain
}

export interface Harness {
  readonly store: InMemoryDocumentStore;
  readonly clock: FakeClock;
  readonly fs: InMemoryFileSystem;
  readonly logger: RecordingLogger;
  readonly sessions: FakeSessions;
  readonly service: WorkspaceService;
}

/** A service over in-memory fakes. */
export function harness(extra: Partial<WorkspaceServiceDeps> = {}): Harness {
  const store = new InMemoryDocumentStore();
  const clock = new FakeClock();
  const fs = new InMemoryFileSystem();
  const logger = new RecordingLogger();
  const sessions = new FakeSessions();
  const service = new WorkspaceService({ store, clock, logger, fs, sessions, ...extra });
  return { store, clock, fs, logger, sessions, service };
}

/** Seeds `.git` markers so each path is a repository. */
export function seedRepos(fs: InMemoryFileSystem, ...paths: string[]): void {
  for (const p of paths) fs.seed({ [`${p}/.git/HEAD`]: 'ref: refs/heads/main\n' });
}

/** Unwraps an Ok. */
export function value<T>(r: {
  readonly ok: boolean;
  readonly value?: T;
  readonly error?: unknown;
}): T {
  if (!r.ok) throw new Error(`expected Ok, got ${JSON.stringify(r.error)}`);
  return r.value as T; // checked ok above
}

/** The code of an Err, or `undefined` for an Ok. */
export function errorCode(r: {
  readonly ok: boolean;
  readonly error?: { readonly code: string };
}): string | undefined {
  return r.ok ? undefined : r.error?.code;
}

export async function settle(): Promise<void> {
  for (let i = 0; i < 30; i++) await Promise.resolve();
  await new Promise<void>((resolve) => setImmediate(resolve));
}
