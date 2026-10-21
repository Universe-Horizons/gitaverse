/**
 * The productivity method group (Registry of methods over Facade services): `blame.*`,
 * `search.*`, `authors.*`, `settings.*`, `keybindings.*`, `themes.*`, `profiles.*`,
 * `workspaces.*`, `launchpad.*`, `wip.*`, `files.*`, `terminal.*` and `notifications.*`, and the
 * events that bridge the services' observers to connections.
 *
 * Handlers only resolve the repository session, convert wire values to service requests and map
 * the results to DTOs; every mutation of a repository (`files.write`) runs through the command
 * pipeline (locking, snapshots, journal and refresh are the pipeline's). A service the host did
 * not provide answers `Unsupported` for its methods, so a host without a pty (for instance) still
 * serves everything else.
 */
import { type z } from 'zod';

import {
  defineMethod,
  type EventSink,
  type MethodGroup,
  type MethodSpec,
  type RequestContext,
} from '@git-averse/api';
import {
  isSettingKey,
  pathKey,
  settingDefinitions,
  settingKeys,
  type AuthorIndex,
  type ExternalChange,
  type LaunchpadService,
  type NotificationEvents,
  type NotificationService,
  type ProfileService,
  type RepositoryRegistry,
  type RepositorySession,
  type RunOptions,
  type SearchIndex,
  type SettingKey,
  type SettingsService,
  type TerminalId,
  type TerminalService,
  type WipService,
  type WorkingFileService,
  type WorkspaceService,
  type NewProfile,
  type ProfilePatch,
} from '@git-averse/application';
import {
  parseRepoId,
  parseRepoRelativePath,
  parseRevspec,
  type RepoRelativePath,
  type RepositoryInfo,
  type Revspec,
} from '@git-averse/domain';
import {
  AppError,
  err,
  ok,
  type AsyncResult,
  type CallOptions,
  type Logger,
  type Release,
  type Result,
  type ResultStream,
} from '@git-averse/kernel';

import { productivityDto, toBytes, type BlameHunkLike } from './dto.js';
import {
  defaultBlameLines,
  productivitySchemas,
  type ProductivityEventName,
  type ProductivityMethodName,
} from './schemas.js';

/** What the group needs of the blame engine (`BlamePort` of the git CLI engine, structurally). */
export interface BlameApiPort {
  blame(
    repo: RepositoryInfo,
    rev: Revspec,
    path: RepoRelativePath,
    opts: {
      readonly ignoreWhitespace?: boolean;
      readonly moves?: boolean;
      readonly copies?: boolean;
    },
    o?: CallOptions,
  ): ResultStream<BlameHunkLike>;
}

/**
 * The services the group serves; every member is optional. A missing member makes its methods
 * answer `Unsupported` (and its events silent).
 */
export interface ProductivityServices {
  readonly blame?: BlameApiPort;
  readonly search?: Pick<SearchIndex, 'query' | 'rebuild'>;
  readonly authors?: Pick<AuthorIndex, 'groups' | 'refresh' | 'truncated'>;
  readonly settings?: Pick<
    SettingsService,
    'getResolved' | 'setByKey' | 'reset' | 'keybindings' | 'themes' | 'events'
  >;
  readonly profiles?: Pick<
    ProfileService,
    'list' | 'active' | 'get' | 'create' | 'update' | 'switch' | 'remove' | 'events'
  >;
  readonly workspaces?: Pick<
    WorkspaceService,
    | 'list'
    | 'get'
    | 'create'
    | 'update'
    | 'remove'
    | 'reorder'
    | 'addRepo'
    | 'removeRepo'
    | 'include'
    | 'setFavourite'
    | 'setAlias'
    | 'importCodeWorkspace'
    | 'syncFolder'
    | 'refresh'
    | 'relocate'
    | 'missingRepos'
    | 'bulk'
    | 'events'
  >;
  readonly launchpad?: Pick<LaunchpadService, 'items'>;
  readonly wip?: Pick<WipService, 'repos'>;
  readonly files?: Pick<WorkingFileService, 'read' | 'write' | 'version' | 'changedSince'>;
  readonly terminal?: Pick<
    TerminalService,
    'open' | 'write' | 'resize' | 'close' | 'list' | 'get' | 'attach' | 'events'
  >;
  readonly notifications?: Pick<NotificationService, 'notify' | 'reset' | 'events'>;
}

/** Collaborators of {@link productivityMethods}. */
export interface ProductivityDeps {
  readonly services: ProductivityServices;
  /** Where repository ids resolve to sessions (the host's `RepositoryRegistry`). */
  readonly sessions: Pick<RepositoryRegistry, 'get' | 'list' | 'events'>;
  /** Logs bridge failures (default: dropped). Terminal output is never logged. */
  readonly logger?: Pick<Logger, 'error'>;
}

type Utf8Decoder = InstanceType<typeof TextDecoder>;

/** A terminal id from the wire; an unknown id is answered `NotFound` by the service. */
// The brand only marks ids minted by the terminal service; the service validates lookups.
const termId = (id: string): TerminalId => id as TerminalId;

const m = productivitySchemas.methods;

/** Names of the group's methods. */
export const productivityMethodNames = Object.keys(m) as readonly ProductivityMethodName[];

/** Names of the group's events. */
export const productivityEventNames = Object.keys(
  productivitySchemas.events,
) as readonly ProductivityEventName[];

type Defined<T> = { [K in keyof T]: Exclude<T[K], undefined> };

/** Drops `undefined` members, which `exactOptionalPropertyTypes` services do not accept. */
function strip<T extends object>(o: T): Defined<T> {
  const out: Record<string, unknown> = {};
  for (const [k, v] of Object.entries(o)) if (v !== undefined) out[k] = v;
  // Every remaining member is defined by construction, which is what `Defined<T>` says.
  return out as Defined<T>;
}

function repoNotOpen(repoId: string): Result<never> {
  return err(
    AppError.create({
      code: 'NotFound',
      message: {
        key: 'error.api.repoNotOpen',
        fallback: 'Repository {repoId} is not open.',
        params: { repoId },
      },
    }),
  );
}

function unavailable(feature: string): Result<never> {
  return err(
    AppError.create({
      code: 'Unsupported',
      message: {
        key: 'error.api.unavailable',
        fallback: '{feature} is not available in this host.',
        params: { feature },
      },
    }),
  );
}

function notFound(key: string, fallback: string, params: Record<string, string>): Result<never> {
  return err(AppError.create({ code: 'NotFound', message: { key, fallback, params } }));
}

function invalid(key: string, fallback: string, params?: Record<string, string>): Result<never> {
  return err(
    AppError.create({
      code: 'InvalidArgument',
      message: { key, fallback, ...(params === undefined ? {} : { params }) },
    }),
  );
}

type Params<N extends ProductivityMethodName> = z.infer<(typeof m)[N]['params']>;
type Answer<N extends ProductivityMethodName> = z.input<(typeof m)[N]['result']>;
type Handlers = {
  [N in ProductivityMethodName]: (ctx: RequestContext, p: Params<N>) => AsyncResult<Answer<N>>;
};

interface MessageIn {
  readonly key: string;
  readonly fallback: string;
  readonly params?: Record<string, string | number> | undefined;
}
const messageOf = (x: MessageIn) => strip({ key: x.key, fallback: x.fallback, params: x.params });

/** Builds the method group over the productivity services. */
export function productivityMethods(deps: ProductivityDeps): MethodGroup {
  const s = deps.services;
  const dto = productivityDto;
  const decoders = new Map<string, Utf8Decoder>();

  const sessionOf = (repoId: string): Result<RepositorySession> => {
    const id = parseRepoId(repoId);
    if (!id.ok) return id;
    const session = deps.sessions.get(id.value);
    return session === undefined ? repoNotOpen(repoId) : ok(session);
  };

  /** The path settings overrides are keyed by: the worktree, or the git dir of a bare repository. */
  const repoPathOf = (session: RepositorySession): string =>
    session.info.worktree ?? session.info.gitDir;

  const runOptions = (ctx: RequestContext): RunOptions => ({
    ...ctx.options,
    opId: ctx.correlationId,
  });

  /** An optional repository reference of a method: absent stays absent, unknown is an error. */
  const optionalRepo = (repoId: string | undefined): Result<RepositorySession | undefined> => {
    if (repoId === undefined) return ok(undefined);
    return sessionOf(repoId);
  };

  const need = <K extends keyof ProductivityServices>(
    key: K,
    feature: string,
  ): Result<NonNullable<ProductivityServices[K]>> => {
    const v = s[key];
    // The key names a member of the services object, whose type is the declared one.
    return v === undefined ? unavailable(feature) : ok(v as NonNullable<ProductivityServices[K]>);
  };

  const handlers: Handlers = {
    // --- blame (F-034) ----------------------------------------------------------------------
    'blame.file': async (ctx, p) => {
      const blame = need('blame', 'Blame');
      if (!blame.ok) return blame;
      const session = sessionOf(p.repoId);
      if (!session.ok) return session;
      const rev = parseRevspec(p.rev);
      if (!rev.ok) return rev;
      const path = parseRepoRelativePath(p.path);
      if (!path.ok) return path;
      const max = p.maxLines ?? defaultBlameLines;
      const withLines = p.lines !== false;
      const stream = blame.value.blame(
        session.value.info,
        rev.value,
        path.value,
        strip({ ignoreWhitespace: p.ignoreWhitespace, moves: p.moves, copies: p.copies }),
        ctx.options,
      );
      const hunks = [];
      let lineCount = 0;
      let truncated = false;
      for await (const h of stream) {
        if (lineCount + h.lineCount > max) {
          truncated = true;
          stream.cancel();
          break;
        }
        lineCount += h.lineCount;
        hunks.push(dto.blameHunk(h, withLines));
      }
      if (!truncated) {
        const done = await stream.completion;
        if (!done.ok) return done;
      }
      return ok({ path: p.path, rev: p.rev, hunks, lineCount, truncated });
    },

    // --- search (F-134, F-013) --------------------------------------------------------------
    'search.query': (_ctx, p) => {
      const search = need('search', 'Search');
      if (!search.ok) return Promise.resolve(search);
      const repo = p.repoId === undefined ? ok(undefined) : parseRepoId(p.repoId);
      if (!repo.ok) return Promise.resolve(repo);
      const hits = search.value.query(
        p.text,
        strip({ kinds: p.kinds, limit: p.limit, repo: repo.value }),
      );
      return Promise.resolve(ok({ hits: hits.map((h) => dto.searchHit(h)) }));
    },
    'search.rebuild': async (ctx, p) => {
      const search = need('search', 'Search');
      if (!search.ok) return search;
      const session = optionalRepo(p.repoId);
      if (!session.ok) return session;
      const r = await search.value.rebuild(session.value, ctx.options);
      if (!r.ok) return r;
      return ok({
        entries: r.value.entries,
        failures: r.value.failures.map((f) => ({
          provider: f.provider,
          error: dto.itemError(f.error),
        })),
      });
    },
    'authors.list': async (ctx, p) => {
      const authors = need('authors', 'The author index');
      if (!authors.ok) return authors;
      const session = sessionOf(p.repoId);
      if (!session.ok) return session;
      const cached = authors.value.groups(session.value);
      if (p.refresh === true || (p.refresh === undefined && cached.length === 0)) {
        const r = await authors.value.refresh(session.value, ctx.options);
        if (!r.ok) return r;
        return ok({
          groups: r.value.map((g) => dto.authorGroup(g)),
          truncated: authors.value.truncated(session.value),
        });
      }
      return ok({
        groups: cached.map((g) => dto.authorGroup(g)),
        truncated: authors.value.truncated(session.value),
      });
    },

    // --- settings ---------------------------------------------------------------------------
    'settings.get': (_ctx, p) => {
      const settings = need('settings', 'Settings');
      if (!settings.ok) return Promise.resolve(settings);
      if (!isSettingKey(p.key)) return Promise.resolve(unknownSetting(p.key));
      const session = optionalRepo(p.repoId);
      if (!session.ok) return Promise.resolve(session);
      const r = settings.value.getResolved(
        p.key,
        session.value === undefined ? {} : { repo: repoPathOf(session.value) },
      );
      return Promise.resolve(ok({ key: p.key, value: r.value, origin: r.origin }));
    },
    'settings.getAll': (_ctx, p) => {
      const settings = need('settings', 'Settings');
      if (!settings.ok) return Promise.resolve(settings);
      const session = optionalRepo(p.repoId);
      if (!session.ok) return Promise.resolve(session);
      const o = session.value === undefined ? {} : { repo: repoPathOf(session.value) };
      return Promise.resolve(
        ok({
          settings: settingKeys.map((key) => {
            const r = settings.value.getResolved(key, o);
            return { key, value: r.value, origin: r.origin };
          }),
        }),
      );
    },
    'settings.set': async (ctx, p) => {
      const settings = need('settings', 'Settings');
      if (!settings.ok) return settings;
      const session = optionalRepo(p.repoId);
      if (!session.ok) return session;
      const r = await settings.value.setByKey(
        p.key,
        p.value,
        strip({
          ...ctx.options,
          repo: session.value === undefined ? undefined : repoPathOf(session.value),
        }),
      );
      return r.ok ? ok({}) : r;
    },
    'settings.reset': async (ctx, p) => {
      const settings = need('settings', 'Settings');
      if (!settings.ok) return settings;
      if (!isSettingKey(p.key)) return unknownSetting(p.key);
      const session = optionalRepo(p.repoId);
      if (!session.ok) return session;
      const r = await settings.value.reset(
        p.key,
        strip({
          ...ctx.options,
          repo: session.value === undefined ? undefined : repoPathOf(session.value),
        }),
      );
      return r.ok ? ok({}) : r;
    },
    'settings.definitions': () => {
      const settings = need('settings', 'Settings');
      if (!settings.ok) return Promise.resolve(settings);
      return Promise.resolve(
        ok({
          definitions: settingKeys.map((key: SettingKey) => {
            const d = settingDefinitions[key];
            return { key, default: d.defaultValue, profile: d.profile, repo: d.repo };
          }),
        }),
      );
    },
    'keybindings.resolve': () => {
      const settings = need('settings', 'Settings');
      if (!settings.ok) return Promise.resolve(settings);
      return Promise.resolve(ok(dto.keybindings(settings.value.keybindings.resolve())));
    },
    'keybindings.setUser': async (ctx, p) => {
      const settings = need('settings', 'Settings');
      if (!settings.ok) return settings;
      const r = await settings.value.keybindings.setUser(p.entries, ctx.options);
      if (!r.ok) return r;
      return ok(dto.keybindings(settings.value.keybindings.resolve()));
    },
    'keybindings.import': async (ctx, p) => {
      const settings = need('settings', 'Settings');
      if (!settings.ok) return settings;
      const r = await settings.value.keybindings.importJsonc(p.text, ctx.options);
      return r.ok ? ok(dto.keybindings(r.value)) : r;
    },
    'keybindings.export': () => {
      const settings = need('settings', 'Settings');
      if (!settings.ok) return Promise.resolve(settings);
      return Promise.resolve(ok({ text: settings.value.keybindings.exportJsonc() }));
    },
    'themes.list': () => {
      const settings = need('settings', 'Settings');
      if (!settings.ok) return Promise.resolve(settings);
      return Promise.resolve(ok({ themes: settings.value.themes.list().map((t) => ({ ...t })) }));
    },
    'themes.get': (_ctx, p) => {
      const settings = need('settings', 'Settings');
      if (!settings.ok) return Promise.resolve(settings);
      if (!settings.value.themes.list().some((t) => t.id === p.id)) {
        return Promise.resolve(
          notFound('error.api.themeNotFound', 'There is no theme {id}.', { id: p.id }),
        );
      }
      return Promise.resolve(ok(dto.theme(settings.value.themes.resolve(p.id))));
    },
    'themes.active': (_ctx, p) => {
      const settings = need('settings', 'Settings');
      if (!settings.ok) return Promise.resolve(settings);
      const session = optionalRepo(p.repoId);
      if (!session.ok) return Promise.resolve(session);
      return Promise.resolve(
        ok(
          dto.theme(
            settings.value.themes.active(
              p.system,
              session.value === undefined ? {} : { repo: repoPathOf(session.value) },
            ),
          ),
        ),
      );
    },

    // --- profiles (F-141) -------------------------------------------------------------------
    'profiles.list': () => {
      const profiles = need('profiles', 'Profiles');
      if (!profiles.ok) return Promise.resolve(profiles);
      return Promise.resolve(
        ok({
          activeId: profiles.value.active()?.id ?? null,
          profiles: profiles.value.list().map((x) => dto.profile(x)),
        }),
      );
    },
    'profiles.get': (_ctx, p) => {
      const profiles = need('profiles', 'Profiles');
      if (!profiles.ok) return Promise.resolve(profiles);
      const found = profiles.value.get(p.id);
      return Promise.resolve(
        found === undefined
          ? notFound('error.api.profileNotFound', 'There is no profile {id}.', { id: p.id })
          : ok(dto.profile(found)),
      );
    },
    'profiles.create': async (ctx, p) => {
      const profiles = need('profiles', 'Profiles');
      if (!profiles.ok) return profiles;
      const r = await profiles.value.create(newProfile(p), ctx.options);
      return r.ok ? ok(dto.profile(r.value)) : r;
    },
    'profiles.update': async (ctx, p) => {
      const profiles = need('profiles', 'Profiles');
      if (!profiles.ok) return profiles;
      const r = await profiles.value.update(p.id, newProfile(p.patch), ctx.options);
      return r.ok ? ok(dto.profile(r.value)) : r;
    },
    'profiles.switch': async (ctx, p) => {
      const profiles = need('profiles', 'Profiles');
      if (!profiles.ok) return profiles;
      const r = await profiles.value.switch(p.id, ctx.options);
      return r.ok ? ok(dto.profile(r.value)) : r;
    },
    'profiles.remove': async (ctx, p) => {
      const profiles = need('profiles', 'Profiles');
      if (!profiles.ok) return profiles;
      const r = await profiles.value.remove(p.id, ctx.options);
      return r.ok ? ok({}) : r;
    },

    // --- workspaces (F-029, F-030, F-126, F-127) --------------------------------------------
    'workspaces.list': async (ctx, p) => {
      const ws = need('workspaces', 'Workspaces');
      if (!ws.ok) return ws;
      const r = await ws.value.list(strip({ ...ctx.options, checkMissing: p.checkMissing }));
      return r.ok ? ok({ workspaces: r.value.map(dto.workspace) }) : r;
    },
    'workspaces.get': async (ctx, p) => {
      const ws = need('workspaces', 'Workspaces');
      if (!ws.ok) return ws;
      const r = await ws.value.get(p.id, strip({ ...ctx.options, checkMissing: p.checkMissing }));
      return r.ok ? ok(dto.workspace(r.value)) : r;
    },
    'workspaces.create': async (ctx, p) => {
      const ws = need('workspaces', 'Workspaces');
      if (!ws.ok) return ws;
      const r = await ws.value.create(strip({ name: p.name, color: p.color }), ctx.options);
      return r.ok ? ok(dto.workspace(r.value)) : r;
    },
    'workspaces.update': async (ctx, p) => {
      const ws = need('workspaces', 'Workspaces');
      if (!ws.ok) return ws;
      const r = await ws.value.update(p.id, strip(p.patch), ctx.options);
      return r.ok ? ok(dto.workspace(r.value)) : r;
    },
    'workspaces.remove': async (ctx, p) => {
      const ws = need('workspaces', 'Workspaces');
      if (!ws.ok) return ws;
      const r = await ws.value.remove(p.id, ctx.options);
      return r.ok ? ok({}) : r;
    },
    'workspaces.reorder': async (ctx, p) => {
      const ws = need('workspaces', 'Workspaces');
      if (!ws.ok) return ws;
      const r = await ws.value.reorder(p.ids, ctx.options);
      return r.ok ? ok({}) : r;
    },
    'workspaces.addRepo': async (ctx, p) => {
      const ws = need('workspaces', 'Workspaces');
      if (!ws.ok) return ws;
      const r = await ws.value.addRepo(p.workspaceId, p.path, ctx.options);
      return r.ok ? ok(dto.workspaceRepo(r.value)) : r;
    },
    'workspaces.removeRepo': async (ctx, p) => {
      const ws = need('workspaces', 'Workspaces');
      if (!ws.ok) return ws;
      const r = await ws.value.removeRepo(p.workspaceId, p.repoId, ctx.options);
      return r.ok ? ok({}) : r;
    },
    'workspaces.include': async (ctx, p) => {
      const ws = need('workspaces', 'Workspaces');
      if (!ws.ok) return ws;
      const r = await ws.value.include(p.workspaceId, p.path, ctx.options);
      return r.ok ? ok(dto.syncResult(r.value)) : r;
    },
    'workspaces.setFavourite': async (ctx, p) => {
      const ws = need('workspaces', 'Workspaces');
      if (!ws.ok) return ws;
      const r = await ws.value.setFavourite(p.repoId, p.favourite, ctx.options);
      return r.ok ? ok(dto.workspaceRepo(r.value)) : r;
    },
    'workspaces.setAlias': async (ctx, p) => {
      const ws = need('workspaces', 'Workspaces');
      if (!ws.ok) return ws;
      const r = await ws.value.setAlias(p.repoId, p.alias, ctx.options);
      return r.ok ? ok(dto.workspaceRepo(r.value)) : r;
    },
    'workspaces.importCodeWorkspace': async (ctx, p) => {
      const ws = need('workspaces', 'Workspaces');
      if (!ws.ok) return ws;
      const r = await ws.value.importCodeWorkspace(p.path, ctx.options);
      return r.ok ? ok(dto.syncResult(r.value)) : r;
    },
    'workspaces.syncFolder': async (ctx, p) => {
      const ws = need('workspaces', 'Workspaces');
      if (!ws.ok) return ws;
      const r = await ws.value.syncFolder(
        p.path,
        strip({
          ...ctx.options,
          maxDepth: p.maxDepth,
          maxRepos: p.maxRepos,
          includeHidden: p.includeHidden,
          maxDirectories: p.maxDirectories,
        }),
      );
      return r.ok ? ok(dto.syncResult(r.value)) : r;
    },
    'workspaces.refresh': async (ctx, p) => {
      const ws = need('workspaces', 'Workspaces');
      if (!ws.ok) return ws;
      const r = await ws.value.refresh(p.id, ctx.options);
      return r.ok ? ok(dto.syncResult(r.value)) : r;
    },
    'workspaces.relocate': async (ctx, p) => {
      const ws = need('workspaces', 'Workspaces');
      if (!ws.ok) return ws;
      const r = await ws.value.relocate(p.repoId, p.newPath, ctx.options);
      return r.ok ? ok(dto.workspaceRepo(r.value)) : r;
    },
    'workspaces.missing': async (ctx) => {
      const ws = need('workspaces', 'Workspaces');
      if (!ws.ok) return ws;
      const r = await ws.value.missingRepos(ctx.options);
      return r.ok
        ? ok({
            missing: r.value.map((x) => ({
              repo: dto.workspaceRepo(x.repo),
              workspaces: [...x.workspaces],
            })),
          })
        : r;
    },
    'workspaces.bulk': async (ctx, p) => {
      const ws = need('workspaces', 'Workspaces');
      if (!ws.ok) return ws;
      const r = await ws.value.bulk(
        p.action,
        p.workspaceId,
        strip({
          ...ctx.options,
          repoIds: p.repoIds,
          concurrency: p.concurrency,
          fetch: p.fetch === undefined ? undefined : strip(p.fetch),
          pull: p.pull === undefined ? undefined : strip(p.pull),
          record: p.record,
          keepOpen: p.keepOpen,
        }),
      );
      return r.ok ? ok(dto.bulkResult(r.value)) : r;
    },
    'launchpad.items': async (ctx, p) => {
      const lp = need('launchpad', 'The launchpad');
      if (!lp.ok) return lp;
      const r = await lp.value.items(
        p.workspaceId,
        strip({
          kinds: p.kinds,
          scope: p.scope,
          repoIds: p.repoIds,
          text: p.text,
          state: p.state,
          drafts: p.drafts,
          limit: p.limit,
        }),
        strip({
          ...ctx.options,
          concurrency: p.concurrency,
          maxPages: p.maxPages,
          perPage: p.perPage,
        }),
      );
      return r.ok ? ok(dto.launchpad(r.value)) : r;
    },
    'wip.repos': async (ctx, p) => {
      const wip = need('wip', 'The WIP view');
      if (!wip.ok) return wip;
      const r = await wip.value.repos(
        p.workspaceId,
        strip({
          ...ctx.options,
          includeClean: p.includeClean,
          concurrency: p.concurrency,
          repoIds: p.repoIds,
        }),
      );
      return r.ok ? ok(dto.wipReport(r.value)) : r;
    },

    // --- working files (F-144) --------------------------------------------------------------
    'files.read': async (ctx, p) => {
      const files = need('files', 'Working files');
      if (!files.ok) return files;
      const session = sessionOf(p.repoId);
      if (!session.ok) return session;
      const r = await files.value.read(
        session.value,
        p.path,
        strip({ ...ctx.options, encoding: p.encoding, maxBytes: p.maxBytes }),
      );
      return r.ok ? ok(dto.workingFile(r.value)) : r;
    },
    'files.write': async (ctx, p) => {
      const files = need('files', 'Working files');
      if (!files.ok) return files;
      const session = sessionOf(p.repoId);
      if (!session.ok) return session;
      const r = await files.value.write(
        session.value,
        p.path,
        p.content,
        strip({
          encoding: p.encoding,
          eol: p.eol,
          bom: p.bom,
          stage: p.stage,
          expected: p.expected,
        }),
        runOptions(ctx),
      );
      return r.ok ? ok(dto.written(r.value)) : r;
    },
    'files.version': async (ctx, p) => {
      const files = need('files', 'Working files');
      if (!files.ok) return files;
      const session = sessionOf(p.repoId);
      if (!session.ok) return session;
      const r = await files.value.version(session.value, p.path, ctx.options);
      return r.ok
        ? ok({
            version: r.value === null ? null : { mtimeMs: r.value.mtimeMs, size: r.value.size },
          })
        : r;
    },
    'files.changedSince': async (ctx, p) => {
      const files = need('files', 'Working files');
      if (!files.ok) return files;
      const session = sessionOf(p.repoId);
      if (!session.ok) return session;
      const r = await files.value.changedSince(session.value, p.path, p.seen, ctx.options);
      return r.ok ? ok({ change: r.value satisfies ExternalChange }) : r;
    },

    // --- terminal (F-145) -------------------------------------------------------------------
    'terminal.open': async (ctx, p) => {
      const term = need('terminal', 'The terminal');
      if (!term.ok) return term;
      const session = sessionOf(p.repoId);
      if (!session.ok) return session;
      const id = await term.value.open(
        session.value,
        strip({
          worktree: p.worktree,
          cols: p.cols,
          rows: p.rows,
          env: p.env,
          signal: ctx.signal,
        }),
      );
      if (!id.ok) return id;
      const info = term.value.get(id.value);
      if (info === undefined) {
        // The shell ended and the terminal was closed before the answer could be built.
        return notFound('error.api.terminalGone', 'The terminal {id} has already closed.', {
          id: id.value,
        });
      }
      return ok({ id: id.value, info: dto.terminalInfo(info) });
    },
    'terminal.write': (_ctx, p) => {
      const term = need('terminal', 'The terminal');
      if (!term.ok) return Promise.resolve(term);
      const id = termId(p.id);
      let text: string;
      if (typeof p.data === 'string') {
        // Text after an incomplete byte sequence: flush the pending bytes first (as U+FFFD), so
        // input keeps its order and the stale bytes cannot corrupt a later byte write.
        const d = decoders.get(p.id);
        text = d === undefined ? p.data : d.decode() + p.data;
      } else {
        if (term.value.get(id) === undefined) {
          return Promise.resolve(
            notFound('error.api.terminalGone', 'The terminal {id} does not exist.', { id: p.id }),
          );
        }
        // One streaming decoder per terminal: a multi-byte character may span two writes.
        let d = decoders.get(p.id);
        if (d === undefined) {
          d = new TextDecoder('utf-8');
          decoders.set(p.id, d);
        }
        text = d.decode(p.data, { stream: true });
      }
      const r = term.value.write(id, text);
      return Promise.resolve(r.ok ? ok({}) : r);
    },
    'terminal.resize': (_ctx, p) => {
      const term = need('terminal', 'The terminal');
      if (!term.ok) return Promise.resolve(term);
      const r = term.value.resize(termId(p.id), p.cols, p.rows);
      return Promise.resolve(r.ok ? ok({}) : r);
    },
    'terminal.close': async (_ctx, p) => {
      const term = need('terminal', 'The terminal');
      if (!term.ok) return term;
      const r = await term.value.close(termId(p.id));
      return r.ok ? ok({}) : r;
    },
    'terminal.list': (_ctx, p) => {
      const term = need('terminal', 'The terminal');
      if (!term.ok) return Promise.resolve(term);
      const repo = p.repoId === undefined ? ok(undefined) : parseRepoId(p.repoId);
      if (!repo.ok) return Promise.resolve(repo);
      return Promise.resolve(
        ok({
          terminals: term.value
            .list(strip({ repoId: repo.value, worktree: p.worktree }))
            .map(dto.terminalInfo),
        }),
      );
    },
    'terminal.replay': (_ctx, p) => {
      const term = need('terminal', 'The terminal');
      if (!term.ok) return Promise.resolve(term);
      const id = termId(p.id);
      const attached = term.value.attach(id, () => undefined);
      if (!attached.ok) return Promise.resolve(attached);
      attached.value.release();
      const info = term.value.get(id);
      if (info === undefined) {
        return Promise.resolve(
          notFound('error.api.terminalGone', 'The terminal {id} does not exist.', { id: p.id }),
        );
      }
      return Promise.resolve(
        ok({
          info: dto.terminalInfo(info),
          data: toBytes(attached.value.replay),
          truncated: attached.value.truncated,
          offset: attached.value.offset,
        }),
      );
    },

    // --- notifications (F-146) --------------------------------------------------------------
    'notifications.notify': (_ctx, p) => {
      const n = need('notifications', 'Notifications');
      if (!n.ok) return Promise.resolve(n);
      // `notify` is synchronous: the outcome event fires before it returns.
      let outcome: Answer<'notifications.notify'> = { delivered: false };
      const watchers: Release[] = [
        n.value.events.on(
          'notification.delivered',
          (e: NotificationEvents['notification.delivered']) => {
            outcome = { delivered: true, id: e.id };
          },
        ),
        n.value.events.on(
          'notification.suppressed',
          (e: NotificationEvents['notification.suppressed']) => {
            outcome = { delivered: false, reason: e.reason };
          },
        ),
      ];
      try {
        n.value.notify(
          strip({
            severity: p.severity,
            source: p.source,
            title: p.title === undefined ? undefined : messageOf(p.title),
            message: messageOf(p.message),
            dedupeKey: p.dedupeKey,
            data: p.data,
          }),
        );
      } finally {
        for (const w of watchers) w.release();
      }
      return Promise.resolve(ok(outcome));
    },
    'notifications.reset': () => {
      const n = need('notifications', 'Notifications');
      if (!n.ok) return Promise.resolve(n);
      n.value.reset();
      return Promise.resolve(ok({}));
    },
  };

  const methods: Record<string, MethodSpec> = {};
  for (const name of productivityMethodNames) {
    // Each handler is typed for its own method by `Handlers`; the table is built generically.
    methods[name] = defineMethod(m[name], handlers[name] as never);
  }

  const start = (sink: EventSink): Release => bridgeEvents(deps, sink, decoders);

  return { name: 'productivity', methods, events: productivitySchemas.events, start };
}

function unknownSetting(key: string): Result<never> {
  return invalid('error.api.unknownSetting', 'Unknown setting {key}.', { key: key.slice(0, 100) });
}

/** The profile fields of a request (identity, avatar, integrations, preferences, sync). */
function newProfile(p: {
  readonly [K in keyof NewProfile]?: NewProfile[K] | undefined;
}): NewProfile & ProfilePatch {
  // `name` is required for a creation; the service validates it for both uses.
  return strip(p) as NewProfile & ProfilePatch;
}

/**
 * Bridges the services' observers to `sink`: settings, profile, workspace and notification
 * events to every connection, terminal events to the connections watching the terminal's
 * repository. A listener that throws never reaches the services (it is logged); terminal output
 * is never logged.
 */
export function bridgeEvents(
  deps: ProductivityDeps,
  sink: EventSink,
  decoders: Map<string, Utf8Decoder> = new Map<string, Utf8Decoder>(),
): Release {
  const s = deps.services;
  const dto = productivityDto;
  const releases: Release[] = [];

  const emit = (
    name: ProductivityEventName,
    payload: unknown,
    scope?: { readonly repoId: string },
  ): void => {
    try {
      sink.emit(name, payload, scope);
    } catch (e: unknown) {
      deps.logger?.error('productivity event emit failed', { event: name, error: String(e) });
    }
  };

  /** Open session whose repository path is `path` (settings overrides are keyed by path). */
  const repoIdOfPath = (path: string): string | undefined => {
    const key = pathKey(path);
    return deps.sessions.list().find((r) => pathKey(r.path) === key)?.id;
  };

  if (s.settings !== undefined) {
    releases.push(
      s.settings.events.on('settings.changed', (e) => {
        const repoId = e.repo === undefined ? undefined : repoIdOfPath(e.repo);
        emit('settings.changed', {
          scope: e.scope,
          keys: [...e.keys],
          ...(repoId === undefined ? {} : { repoId }),
        });
      }),
    );
  }
  if (s.profiles !== undefined) {
    releases.push(
      s.profiles.events.on('profile.changed', (e) => {
        emit('profile.changed', { kind: e.kind, id: e.id });
      }),
    );
  }
  if (s.workspaces !== undefined) {
    releases.push(
      s.workspaces.events.on('workspaces.changed', (e) => {
        emit('workspaces.changed', {
          reason: e.reason,
          ...(e.workspaceId === undefined ? {} : { workspaceId: e.workspaceId }),
          ...(e.repoId === undefined ? {} : { repoId: e.repoId }),
        });
      }),
      s.workspaces.events.on('workspaces.bulk', (e) => {
        emit('workspaces.bulkProgress', dto.bulkProgress(e));
      }),
    );
  }
  if (s.notifications !== undefined) {
    releases.push(
      s.notifications.events.on('notification.delivered', (e) => {
        emit('notification.delivered', dto.delivered(e));
      }),
    );
  }
  const terminal = s.terminal;
  if (terminal !== undefined) {
    const repoOf = new Map<string, string>();
    const scoped = (id: string): string | undefined => {
      const known = repoOf.get(id);
      if (known !== undefined) return known;
      const info = terminal.get(termId(id));
      if (info !== undefined) repoOf.set(id, info.repoId);
      return info?.repoId;
    };
    releases.push(
      terminal.events.on('terminal.opened', (e) => {
        repoOf.set(e.info.id, e.info.repoId);
        emit('terminal.opened', { info: dto.terminalInfo(e.info) }, { repoId: e.info.repoId });
      }),
      terminal.events.on('terminal.data', (e) => {
        const repoId = scoped(e.id);
        if (repoId === undefined) return;
        emit(
          'terminal.data',
          { repoId, id: e.id, data: toBytes(e.data), offset: e.offset },
          { repoId },
        );
      }),
      terminal.events.on('terminal.cwd', (e) => {
        const repoId = scoped(e.id);
        if (repoId !== undefined)
          emit('terminal.cwd', { repoId, id: e.id, cwd: e.cwd }, { repoId });
      }),
      terminal.events.on('terminal.resized', (e) => {
        const repoId = scoped(e.id);
        if (repoId !== undefined) {
          emit('terminal.resized', { repoId, id: e.id, cols: e.cols, rows: e.rows }, { repoId });
        }
      }),
      terminal.events.on('terminal.exited', (e) => {
        const repoId = scoped(e.id);
        if (repoId !== undefined) {
          emit(
            'terminal.exited',
            {
              repoId,
              id: e.id,
              exit: {
                exitCode: e.exit.exitCode,
                ...(e.exit.signal === undefined ? {} : { signal: e.exit.signal }),
              },
            },
            { repoId },
          );
        }
      }),
      terminal.events.on('terminal.closed', (e) => {
        const repoId = scoped(e.id);
        repoOf.delete(e.id);
        decoders.delete(e.id);
        if (repoId !== undefined) {
          emit('terminal.closed', { repoId, id: e.id, reason: e.reason }, { repoId });
        }
      }),
    );
  }
  return {
    release: () => {
      for (const r of releases.splice(0)) r.release();
    },
  };
}
