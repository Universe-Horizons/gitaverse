/**
 * The built-in search providers: branches, tags, files, commands, repositories and worktrees,
 * plus a generic list provider for hosts and modules that own other data (profiles, settings).
 */
import { shortRef, unsafeRevspec, type Ref, type RepoRelativePath } from '@git-averse/domain';
import {
  abortReason,
  err,
  ok,
  type AsyncResult,
  type CallOptions,
  type Release,
  type Result,
} from '@git-averse/kernel';

import type { CommandRegistry } from '../commands/index.js';
import type { RefsService } from '../queries/index.js';
import type { RepoSummary } from '../session/index.js';

import type { SearchEntry, SearchKind, SearchProvider, SearchSession } from './types.js';

/** The last path segment of a native or repository path (either separator, trailing ones ignored). */
export function baseName(path: string): string {
  const trimmed = path.replace(/[\\/]+$/, '');
  const at = Math.max(trimmed.lastIndexOf('/'), trimmed.lastIndexOf('\\'));
  const name = trimmed.slice(at + 1);
  return name === '' ? path : name;
}

/** Local and remote branches (`RefsService`), refreshed when refs or HEAD change. */
export function branchProvider(refs: Pick<RefsService, 'list'>): SearchProvider {
  return {
    name: 'branches',
    kind: 'branch',
    scope: 'repo',
    areas: ['refs', 'head'],
    async list(session, o) {
      if (session === undefined) return ok([]);
      const view = await refs.list(session, o);
      if (!view.ok) return view;
      const entries: SearchEntry[] = [];
      const add = (r: Ref, detail: string): void => {
        entries.push({ kind: 'branch', id: r.name, label: shortRef(r.name), detail });
      };
      for (const r of view.value.local)
        add(r, r.name === view.value.head.ref ? 'current' : 'local');
      for (const g of view.value.remotes) for (const r of g.refs) add(r, 'remote');
      return ok(entries);
    },
  };
}

/** Tags (`RefsService`), refreshed when refs change. */
export function tagProvider(refs: Pick<RefsService, 'list'>): SearchProvider {
  return {
    name: 'tags',
    kind: 'tag',
    scope: 'repo',
    areas: ['refs'],
    async list(session, o) {
      if (session === undefined) return ok([]);
      const view = await refs.list(session, o);
      if (!view.ok) return view;
      return ok(
        view.value.tags.map((r): SearchEntry => ({
          kind: 'tag',
          id: r.name,
          label: shortRef(r.name),
          detail: 'tag',
        })),
      );
    },
  };
}

/** Options of {@link fileProvider}. */
export interface FileProviderOptions {
  /** Most paths indexed per repository (default 500 000); the rest is dropped. */
  readonly maxFiles?: number;
  /** Directories read in parallel (default 4). */
  readonly concurrency?: number;
  /**
   * Replaces the default listing (the committed tree at HEAD through `BlobPort.lsTree`), for
   * example with a host that runs `git ls-files`.
   */
  readonly list?: (session: SearchSession, o?: CallOptions) => AsyncResult<readonly string[]>;
}

/** Default and ceiling of {@link FileProviderOptions.maxFiles}. */
export const defaultMaxFiles = 500_000;

/**
 * The files of the repository (committed tree at HEAD, directories walked with `lsTree`),
 * refreshed when HEAD changes. An unborn HEAD has no files. Submodules are not entered.
 */
export function fileProvider(opts: FileProviderOptions = {}): SearchProvider {
  const maxFiles = Math.max(1, opts.maxFiles ?? defaultMaxFiles);
  const concurrency = Math.max(1, opts.concurrency ?? 4);
  return {
    name: 'files',
    kind: 'file',
    scope: 'repo',
    areas: ['head'],
    async list(session, o) {
      if (session === undefined) return ok([]);
      const paths =
        opts.list === undefined
          ? await walkTree(session, maxFiles, concurrency, o)
          : await opts.list(session, o);
      if (!paths.ok) return paths;
      const entries: SearchEntry[] = [];
      for (const p of paths.value) {
        if (entries.length >= maxFiles) break;
        entries.push({ kind: 'file', id: p, label: p });
      }
      return ok(entries);
    },
  };
}

async function walkTree(
  session: SearchSession,
  maxFiles: number,
  concurrency: number,
  o: CallOptions | undefined,
): AsyncResult<string[]> {
  const head = await session.engine.discovery.head(session.info, o);
  if (!head.ok) return head;
  if (head.value.oid === undefined) return ok([]);
  const rev = unsafeRevspec(head.value.oid); // an object id is a valid revspec
  const files: string[] = [];
  let level: (RepoRelativePath | undefined)[] = [undefined];
  while (level.length > 0 && files.length < maxFiles) {
    const dirs = level;
    const next: RepoRelativePath[] = [];
    let cursor = 0;
    let failed: Result<never> | undefined;
    const worker = async (): Promise<void> => {
      while (failed === undefined && cursor < dirs.length && files.length < maxFiles) {
        if (o?.signal?.aborted === true) {
          failed = err(abortReason(o.signal));
          return;
        }
        const r = await session.engine.blob.lsTree(session.info, rev, dirs[cursor++], o);
        if (!r.ok) {
          failed = r;
          return;
        }
        for (const e of r.value) {
          if (e.type === 'tree') next.push(e.path);
          else if (e.type === 'blob') files.push(e.path);
        }
      }
    };
    await Promise.all(Array.from({ length: Math.min(concurrency, dirs.length) }, () => worker()));
    if (failed !== undefined) return failed;
    level = next;
  }
  files.sort(compareCodeUnits);
  return ok(files.length > maxFiles ? files.slice(0, maxFiles) : files);
}

function compareCodeUnits(a: string, b: string): number {
  return a < b ? -1 : a > b ? 1 : 0;
}

/** Options of {@link commandProvider}. */
export interface CommandProviderOptions {
  /** The label of a command (default: its type, such as `branch.create`). */
  readonly titleOf?: (type: string) => string;
}

/** The registered command handlers (`CommandRegistry.list`), read on every refresh. */
export function commandProvider(
  registry: Pick<CommandRegistry, 'list'>,
  opts: CommandProviderOptions = {},
): SearchProvider {
  return {
    name: 'commands',
    kind: 'command',
    scope: 'global',
    list() {
      return Promise.resolve(
        ok(
          registry.list().map((d): SearchEntry => ({
            kind: 'command',
            id: d.type,
            label: opts.titleOf?.(d.type) ?? d.type,
            detail: d.kind,
            keywords: d.type.split(/[._-]+/).filter((w) => w !== ''),
          })),
        ),
      );
    },
  };
}

/** What {@link repoProvider} and {@link worktreeProvider} read: the registry's list and events. */
export interface RegistryView {
  list(): readonly RepoSummary[];
  readonly events: {
    on(k: 'repo.opened' | 'repo.closed', fn: () => void): Release;
  };
}

function registrySubscribe(registry: RegistryView): (onChange: () => void) => Release {
  return (onChange) => {
    const a = registry.events.on('repo.opened', onChange);
    const b = registry.events.on('repo.closed', onChange);
    return {
      release: () => {
        a.release();
        b.release();
      },
    };
  };
}

/** The open repositories (main worktrees), refreshed when one opens or closes. */
export function repoProvider(registry: RegistryView): SearchProvider {
  return {
    name: 'repos',
    kind: 'repo',
    scope: 'global',
    list() {
      return Promise.resolve(
        ok(
          registry
            .list()
            .filter((s) => !s.isLinkedWorktree)
            .map((s): SearchEntry => ({
              kind: 'repo',
              id: s.path,
              label: baseName(s.path),
              detail: s.path,
            })),
        ),
      );
    },
    subscribe: registrySubscribe(registry),
  };
}

/** The open linked worktrees, refreshed when one opens or closes. */
export function worktreeProvider(registry: RegistryView): SearchProvider {
  return {
    name: 'worktrees',
    kind: 'worktree',
    scope: 'global',
    list() {
      return Promise.resolve(
        ok(
          registry
            .list()
            .filter((s) => s.isLinkedWorktree)
            .map((s): SearchEntry => ({
              kind: 'worktree',
              id: s.path,
              label: baseName(s.path),
              detail: s.path,
            })),
        ),
      );
    },
    subscribe: registrySubscribe(registry),
  };
}

/** Options of {@link listProvider}. */
export interface ListProviderOptions {
  readonly name: string;
  readonly kind: SearchKind;
  readonly entries: (o?: CallOptions) => readonly SearchEntry[] | Promise<readonly SearchEntry[]>;
  readonly subscribe?: (onChange: () => void) => Release;
}

/**
 * A global provider over a function, for data other modules own (profiles, settings): the host
 * registers `listProvider({ name: 'settings', kind: 'setting', entries: ... })`.
 */
export function listProvider(opts: ListProviderOptions): SearchProvider {
  return {
    name: opts.name,
    kind: opts.kind,
    scope: 'global',
    async list(_session, o) {
      if (o?.signal?.aborted === true) return err(abortReason(o.signal));
      return ok(await opts.entries(o));
    },
    ...(opts.subscribe === undefined ? {} : { subscribe: opts.subscribe }),
  };
}
