/**
 * Fakes of the services the unit tests do not run for real: the blame engine, the working-file
 * service, the Launchpad and WIP services, and a registry stand-in for bulk workspace actions.
 * Each records its calls so a test sees what a method handed to the service.
 */
import type {
  CommandResult,
  LaunchpadResult,
  RepoSummary,
  RepositorySession,
  SessionVisibility,
  WipReport,
  WorkingFile,
  WrittenFile,
} from '@git-averse/application';
import type { Oid, Signature } from '@git-averse/domain';
import {
  AppError,
  createResultStream,
  err,
  ok,
  type AsyncResult,
  type CallOptions,
  type Result,
  type ResultStream,
} from '@git-averse/kernel';

import type { BlameHunkLike } from '../dto.js';
import type { BlameApiPort, ProductivityServices } from '../methods.js';

export const oid = (c: string): Oid => c.repeat(40) as Oid; // a 40-digit hex fixture id

export const signature = (name: string, time = 1_700_000_000): Signature => ({
  name,
  email: `${name.toLowerCase()}@example.test`,
  time,
  offsetMinutes: 60,
});

/** A blame hunk of `lines.length` lines. */
export function hunk(
  start: number,
  lines: readonly string[],
  extra: Partial<BlameHunkLike> = {},
): BlameHunkLike {
  return {
    oid: oid('a'),
    finalStart: start,
    lineCount: lines.length,
    origStart: start,
    path: 'a.txt',
    author: signature('Ada'),
    committer: signature('Bob'),
    summary: 'first',
    boundary: false,
    lines,
    ...extra,
  };
}

export interface BlameCall {
  readonly repo: unknown;
  readonly rev: string;
  readonly path: string;
  readonly opts: unknown;
  readonly options: CallOptions | undefined;
}

/** A scripted `BlameApiPort`. */
export class FakeBlame implements BlameApiPort {
  readonly calls: BlameCall[] = [];
  hunks: readonly BlameHunkLike[] = [];
  failure: AppError | undefined;
  /** Set to count how many hunks the consumer took before stopping. */
  taken = 0;
  cancelled = false;

  blame(
    repo: Parameters<BlameApiPort['blame']>[0],
    rev: string,
    path: string,
    opts: unknown,
    options?: CallOptions,
  ): ResultStream<BlameHunkLike> {
    this.calls.push({ repo, rev, path, opts, options });
    const stream = createResultStream<BlameHunkLike>(
      async (push, signal) => {
        if (this.failure !== undefined) return err(this.failure);
        let n = 0;
        for (const h of this.hunks) {
          if (signal.aborted) {
            this.cancelled = true;
            return err(
              AppError.create({ code: 'Cancelled', message: { key: 'x', fallback: 'x' } }),
            );
          }
          await push(h);
          n++;
          this.taken = n;
        }
        return ok({ count: n, partial: false });
      },
      options?.signal === undefined ? {} : { signal: options.signal },
    );
    return stream;
  }
}

export interface FileCall {
  readonly method: string;
  readonly args: readonly unknown[];
}

const sampleFile: WorkingFile = {
  path: 'a.txt',
  binary: false,
  content: 'hello\r\nworld\r\n',
  encoding: 'utf-8',
  bom: false,
  eol: 'crlf',
  lossy: false,
  symlink: false,
  version: { mtimeMs: 1000, size: 14 },
};

const sampleWritten: WrittenFile = {
  path: 'a.txt',
  created: false,
  changed: true,
  bytes: 14,
  staged: true,
  createdDirs: [],
  before: 'aaaa',
  after: 'bbbb',
  indexAfter: 'c'.repeat(40),
  version: { mtimeMs: 2000, size: 14 },
};

/** A scripted working-file service. */
export class FakeFiles implements NonNullable<ProductivityServices['files']> {
  readonly calls: FileCall[] = [];
  file: WorkingFile = sampleFile;
  written: WrittenFile = sampleWritten;
  failure: AppError | undefined;
  version_: { mtimeMs: number; size: number } | null = { mtimeMs: 1000, size: 14 };
  change: 'unchanged' | 'modified' | 'deleted' | 'created' = 'unchanged';

  #fail(): Result<never> | undefined {
    return this.failure === undefined ? undefined : err(this.failure);
  }

  read(_s: RepositorySession, path: string, o?: unknown): AsyncResult<WorkingFile> {
    this.calls.push({ method: 'read', args: [path, o] });
    return Promise.resolve(this.#fail() ?? ok(this.file));
  }

  write(
    _s: RepositorySession,
    path: string,
    content: string,
    options: unknown,
    o?: unknown,
  ): AsyncResult<CommandResult<WrittenFile>> {
    this.calls.push({ method: 'write', args: [path, content, options, o] });
    return Promise.resolve(
      this.#fail() ?? ok({ opId: 'op-1', value: this.written, warnings: [], journalEntryId: 'j1' }),
    );
  }

  version(_s: RepositorySession, path: string, o?: unknown) {
    this.calls.push({ method: 'version', args: [path, o] });
    return Promise.resolve(this.#fail() ?? ok(this.version_));
  }

  changedSince(_s: RepositorySession, path: string, seen: unknown, o?: unknown) {
    this.calls.push({ method: 'changedSince', args: [path, seen, o] });
    return Promise.resolve(this.#fail() ?? ok(this.change));
  }
}

export interface LaunchpadCall {
  readonly workspaceId: string;
  readonly filters: unknown;
  readonly options: unknown;
}

/** A scripted Launchpad service. */
export class FakeLaunchpad {
  readonly calls: LaunchpadCall[] = [];
  result: LaunchpadResult = {
    items: [],
    skipped: [],
    failures: [],
    counts: { pr: 0, issue: 0, wip: 0 },
    truncated: false,
  };
  failure: AppError | undefined;

  items(workspaceId: string, filters: unknown, options: unknown): AsyncResult<LaunchpadResult> {
    this.calls.push({ workspaceId, filters, options });
    return Promise.resolve(this.failure === undefined ? ok(this.result) : err(this.failure));
  }
}

/** A scripted WIP service. */
export class FakeWip {
  readonly calls: { workspaceId: string; options: unknown }[] = [];
  report: WipReport = { repos: [], skipped: [], failures: [], examined: 0 };
  failure: AppError | undefined;

  repos(workspaceId: string, options: unknown): AsyncResult<WipReport> {
    this.calls.push({ workspaceId, options });
    return Promise.resolve(this.failure === undefined ? ok(this.report) : err(this.failure));
  }
}

/** A fake registry for bulk workspace actions: opens fake sessions, records opens and closes. */
export class FakeSessions {
  readonly opened: string[] = [];
  readonly closed: string[] = [];
  readonly #open = new Map<string, { id: string; path: string; visibility: SessionVisibility }>();
  readonly failOpen = new Map<string, AppError>();

  open(
    path: string,
    o?: { visibility?: SessionVisibility } & CallOptions,
  ): AsyncResult<RepositorySession> {
    const failure = this.failOpen.get(path);
    if (failure !== undefined) return Promise.resolve(err(failure));
    this.opened.push(path);
    let s = this.#open.get(path);
    if (s === undefined) {
      s = { id: `s:${path}`, path, visibility: o?.visibility ?? 'visible' };
      this.#open.set(path, s);
    }
    // Structural fake of the session surface bulk actions use (id, path, info.isBare).
    return Promise.resolve(ok({ ...s, info: { isBare: false } } as unknown as RepositorySession));
  }

  close(id: string): Promise<void> {
    this.closed.push(id);
    for (const [p, s] of this.#open) if (s.id === id) this.#open.delete(p);
    return Promise.resolve();
  }

  list(): readonly RepoSummary[] {
    return [...this.#open.values()] as unknown as RepoSummary[]; // only `id` and `path` are read
  }
}
