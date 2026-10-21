/**
 * The method and event schemas of the Round 1 API (read and app-state groups). `ApiMethods` and
 * `ApiEvents` are derived from them; method groups take their schemas from here, so a method
 * cannot exist without a schema (and a type test checks every schema has a handler).
 */
import { z } from 'zod';

import { appStateKeys, graphColumnSchema, openTabSchema } from '@git-averse/application';

import {
  avatarRefSchema,
  blobInfoSchema,
  blobSchema,
  changeAreaSchema,
  commitDetailsSchema,
  commitSummarySchema,
  configEntrySchema,
  cursorParam,
  diffSchema,
  doctorCheckSchema,
  fileDiffSchema,
  fileHistoryEntrySchema,
  generationsSchema,
  graphHandleParam,
  graphHandleSchema,
  graphRowsSchema,
  identityParam,
  logRecordSchema,
  oidParam,
  refNameParam,
  refsViewSchema,
  repoIdParam,
  repoRelativePathParam,
  repoSummarySchema,
  repositoryInfoSchema,
  revspecParam,
  statusSchema,
  visibilitySchema,
} from './common.js';

/** Largest `graph.rows` window the schema accepts (the server may configure a smaller one). */
export const maxWindowRowsLimit = 1000;

/** Version of the envelope and method protocol; bumped on breaking wire changes. */
export const API_PROTOCOL_VERSION = 1;

const noParams = z.object({}).strict();
const nothing = z.null();

/** User graph filters on the wire (ref names validated; branded by the handler). */
export const graphFiltersParam = z
  .object({
    hidden: z.array(refNameParam).max(10_000).optional(),
    soloed: z.array(refNameParam).max(10_000).optional(),
    hideRemotes: z.boolean().optional(),
    hideTags: z.boolean().optional(),
    hideStashes: z.boolean().optional(),
    smart: z.boolean().optional(),
    authors: z.array(z.string().min(1).max(512)).max(1000).optional(),
    firstParent: z.boolean().optional(),
  })
  .strict();
export type GraphFiltersParam = z.infer<typeof graphFiltersParam>;

/** What a diff compares. */
export const diffSpecParam = z.discriminatedUnion('kind', [
  z.object({ kind: z.literal('worktree') }).strict(),
  z.object({ kind: z.literal('index') }).strict(),
  z.object({ kind: z.literal('head') }).strict(),
  z
    .object({
      kind: z.literal('commit'),
      oid: oidParam,
      parent: z.union([oidParam, z.literal('first'), z.literal('all')]).optional(),
    })
    .strict(),
  z.object({ kind: z.literal('range'), from: revspecParam, to: revspecParam }).strict(),
  z.object({ kind: z.literal('stash'), index: z.number().int().nonnegative() }).strict(),
  z.object({ kind: z.literal('commitVsWorktree'), oid: oidParam }).strict(),
]);
export type DiffSpecParam = z.infer<typeof diffSpecParam>;

/** Diff options. */
export const diffOptionsParam = z
  .object({
    ignoreWhitespace: z.enum(['none', 'eol', 'change', 'all']).optional(),
    context: z.number().int().min(0).max(10_000).optional(),
    renames: z.boolean().optional(),
    copies: z.boolean().optional(),
    renameLimit: z.number().int().min(0).max(1_000_000).optional(),
    algorithm: z.enum(['myers', 'minimal', 'patience', 'histogram']).optional(),
    maxBytes: z.number().int().positive().optional(),
  })
  .strict();
export type DiffOptionsParam = z.infer<typeof diffOptionsParam>;

const pathspecParam = z
  .object({
    path: z
      .string()
      .min(1)
      .max(4096)
      .refine((s) => !s.includes('\0'), 'NUL in pathspec'),
    magic: z.enum(['literal', 'glob', 'exclude', 'top', 'icase']).optional(),
  })
  .strict();

/** A commit search (Specification); paging is the method's `cursor` and `limit`. */
export const commitQueryParam = z
  .object({
    text: z.string().max(4096).optional(),
    textIn: z
      .array(z.enum(['message', 'author', 'committer']))
      .max(3)
      .optional(),
    pickaxe: z
      .object({ text: z.string().max(4096), regex: z.boolean().optional() })
      .strict()
      .optional(),
    grepRegex: z.boolean().optional(),
    authors: z.array(z.string().min(1).max(512)).max(100).optional(),
    paths: z.array(pathspecParam).max(1000).optional(),
    since: z.number().int().optional(),
    until: z.number().int().optional(),
    refs: z.union([z.array(revspecParam).max(1000), z.literal('all')]).optional(),
    shaPrefix: z.string().max(64).optional(),
  })
  .strict();
export type CommitQueryParam = z.infer<typeof commitQueryParam>;

const pageLimit = z.number().int().min(1).max(1000);

const layoutParam = z
  .object({
    compact: z.boolean().optional(),
    pinnedBranchTip: oidParam.optional(),
    maxLanes: z.number().int().min(1).max(0xffff).optional(),
  })
  .strict();

const repoUiPatchParam = z
  .object({
    graphColumns: z.array(graphColumnSchema).max(32).optional(),
    hiddenRefs: z.array(z.string().min(1).max(1024)).max(10_000).optional(),
    soloedRefs: z.array(z.string().min(1).max(1024)).max(10_000).optional(),
    filters: graphFiltersParam.optional(),
    initialCommitLimit: z.number().int().optional(),
  })
  .strict();

const pathString = z.string().min(1).max(4096);

const recentRepoDto = z.object({
  path: z.string(),
  alias: z.string().optional(),
  lastOpenedAt: z.number(),
  missing: z.boolean(),
});
const favouriteRepoDto = z.object({ path: z.string(), addedAt: z.number() });
const perRepoUiStateDto = z.object({
  graphColumns: z.array(graphColumnSchema),
  hiddenRefs: z.array(z.string()),
  soloedRefs: z.array(z.string()),
  filters: z.object({
    hidden: z.array(z.string()),
    soloed: z.array(z.string()),
    hideRemotes: z.boolean().optional(),
    hideTags: z.boolean().optional(),
    hideStashes: z.boolean().optional(),
    smart: z.boolean().optional(),
    authors: z.array(z.string()).optional(),
    firstParent: z.boolean().optional(),
  }),
  initialCommitLimit: z.number().int(),
});

/** Every method's parameter and result schema, by method name (`area.verb`). */
const methods = {
  // --- app -----------------------------------------------------------------------------------
  'app.version': {
    params: noParams,
    result: z.object({ name: z.string(), version: z.string(), protocol: z.number().int() }),
  },
  'app.doctor': {
    params: noParams,
    result: z.object({
      version: z.string(),
      protocol: z.number().int(),
      sessions: z.array(repoSummarySchema),
      checks: z.array(doctorCheckSchema),
    }),
  },
  // --- repositories --------------------------------------------------------------------------
  'repos.open': {
    params: z.object({ path: pathString, visibility: visibilitySchema.optional() }).strict(),
    result: z.object({
      repoId: z.string(),
      info: repositoryInfoSchema,
      summary: repoSummarySchema.optional(),
    }),
  },
  'repos.close': { params: z.object({ repoId: repoIdParam }).strict(), result: nothing },
  'repos.list': { params: noParams, result: z.object({ repos: z.array(repoSummarySchema) }) },
  // --- graph ---------------------------------------------------------------------------------
  'graph.open': {
    params: z
      .object({
        repoId: repoIdParam,
        initialLimit: z.number().int().min(1).max(10_000_000).optional(),
        filters: graphFiltersParam.optional(),
        order: z.enum(['topo', 'date', 'auto']).optional(),
        layout: layoutParam.optional(),
      })
      .strict(),
    result: graphHandleSchema,
  },
  'graph.rows': {
    params: z
      .object({
        handle: graphHandleParam,
        from: z.number().int().nonnegative(),
        to: z.number().int().nonnegative(),
      })
      .strict()
      .refine((p) => p.to >= p.from, { message: 'to must not be below from', path: ['to'] })
      .refine((p) => p.to - p.from <= maxWindowRowsLimit, {
        message: `at most ${String(maxWindowRowsLimit)} rows per window`,
        path: ['to'],
      }),
    result: graphRowsSchema,
  },
  'graph.loadMore': {
    params: z
      .object({
        handle: graphHandleParam,
        count: z.union([z.number().int().min(1).max(10_000_000), z.literal('all')]),
      })
      .strict(),
    result: z.object({ total: z.number().int().nonnegative(), complete: z.boolean() }),
  },
  'graph.setFilters': {
    params: z.object({ handle: graphHandleParam, filters: graphFiltersParam }).strict(),
    result: graphHandleSchema,
  },
  'graph.close': { params: z.object({ handle: graphHandleParam }).strict(), result: nothing },
  // --- refs, status --------------------------------------------------------------------------
  'refs.list': { params: z.object({ repoId: repoIdParam }).strict(), result: refsViewSchema },
  'refs.enrich': {
    params: z.object({ repoId: repoIdParam, refs: z.array(refNameParam).max(1000) }).strict(),
    result: nothing,
  },
  'status.get': { params: z.object({ repoId: repoIdParam }).strict(), result: statusSchema },
  // --- diffs ---------------------------------------------------------------------------------
  'diff.summary': {
    params: z
      .object({ repoId: repoIdParam, spec: diffSpecParam, options: diffOptionsParam.optional() })
      .strict(),
    result: diffSchema,
  },
  'diff.file': {
    params: z
      .object({
        repoId: repoIdParam,
        spec: diffSpecParam,
        path: repoRelativePathParam,
        options: diffOptionsParam.extend({ intraline: z.boolean().optional() }).strict().optional(),
      })
      .strict(),
    result: fileDiffSchema,
  },
  'diff.combinedSummary': {
    params: z
      .object({
        repoId: repoIdParam,
        oids: z.array(oidParam).max(10_000),
        includeWip: z.boolean(),
        options: diffOptionsParam.optional(),
      })
      .strict(),
    result: diffSchema,
  },
  // --- commits, history, blobs, config -------------------------------------------------------
  'commit.details': {
    params: z.object({ repoId: repoIdParam, oid: oidParam }).strict(),
    result: commitDetailsSchema,
  },
  'commits.search': {
    params: z
      .object({
        repoId: repoIdParam,
        query: commitQueryParam,
        cursor: cursorParam.optional(),
        limit: pageLimit.optional(),
      })
      .strict(),
    result: z.object({ items: z.array(commitSummarySchema), next: z.string().optional() }),
  },
  'history.file': {
    params: z
      .object({
        repoId: repoIdParam,
        path: repoRelativePathParam,
        cursor: cursorParam.optional(),
        limit: pageLimit.optional(),
      })
      .strict(),
    result: z.object({ items: z.array(fileHistoryEntrySchema), next: z.string().optional() }),
  },
  'blob.read': {
    params: z
      .object({
        repoId: repoIdParam,
        rev: revspecParam,
        path: repoRelativePathParam,
        maxBytes: z
          .number()
          .int()
          .positive()
          .max(1024 * 1024 * 1024)
          .optional(),
      })
      .strict(),
    result: blobSchema,
  },
  'blob.info': {
    params: z
      .object({ repoId: repoIdParam, rev: revspecParam, path: repoRelativePathParam })
      .strict(),
    result: blobInfoSchema,
  },
  'config.list': {
    params: z.object({ repoId: repoIdParam.optional() }).strict(),
    result: z.object({ entries: z.array(configEntrySchema) }),
  },
  'avatars.resolve': {
    params: z.object({ identities: z.array(identityParam.strict()).max(500) }).strict(),
    result: z.object({ avatars: z.array(avatarRefSchema) }),
  },
  // --- app state -----------------------------------------------------------------------------
  'appstate.get': {
    params: z.discriminatedUnion('key', [
      z.object({ key: z.literal('recents') }).strict(),
      z.object({ key: z.literal('favourites') }).strict(),
      z.object({ key: z.literal('tabs') }).strict(),
      z.object({ key: z.literal('repoUi'), repoKey: pathString }).strict(),
    ]),
    result: z.discriminatedUnion('key', [
      z.object({ key: z.literal('recents'), value: z.array(recentRepoDto) }),
      z.object({ key: z.literal('favourites'), value: z.array(favouriteRepoDto) }),
      z.object({ key: z.literal('tabs'), value: z.array(openTabSchema) }),
      z.object({ key: z.literal('repoUi'), repoKey: z.string(), value: perRepoUiStateDto }),
    ]),
  },
  'appstate.set': {
    params: z.union([
      z
        .object({
          key: z.literal('recents'),
          op: z.literal('touch'),
          path: pathString,
          alias: z.string().min(1).max(256).optional(),
        })
        .strict(),
      z
        .object({
          key: z.literal('recents'),
          op: z.enum(['remove', 'markMissing']),
          path: pathString,
        })
        .strict(),
      z
        .object({ key: z.literal('favourites'), op: z.enum(['add', 'remove']), path: pathString })
        .strict(),
      z
        .object({
          key: z.literal('tabs'),
          op: z.literal('set'),
          tabs: z.array(openTabSchema).max(100),
        })
        .strict(),
      z
        .object({
          key: z.literal('repoUi'),
          op: z.literal('update'),
          repoKey: pathString,
          patch: repoUiPatchParam,
        })
        .strict(),
    ]),
    result: nothing,
  },
} as const;

/** Every event's payload schema, by event name (`area.pastTenseVerb`). */
const events = {
  'repo.changed': z.object({
    repoId: z.string(),
    areas: z.array(changeAreaSchema),
    generations: generationsSchema,
    cause: z.enum(['watcher', 'command', 'manual']),
  }),
  'graph.replaced': z.object({
    repoId: z.string(),
    old: z.string(),
    new: graphHandleSchema,
    anchors: z.array(z.object({ oid: z.string(), row: z.number().int().nonnegative() })),
  }),
  'graph.progress': z.object({
    repoId: z.string(),
    handle: z.string(),
    loaded: z.number().int().nonnegative(),
    complete: z.boolean(),
  }),
  'registry.changed': z.discriminatedUnion('kind', [
    z.object({ kind: z.literal('opened'), summary: repoSummarySchema }),
    z.object({ kind: z.literal('closed'), repoId: z.string() }),
  ]),
  log: logRecordSchema,
  'appstate.changed': z.object({ keys: z.array(z.enum(appStateKeys)) }),
} as const;

/** The wire schemas: `methods[name] = { params, result }`, `events[name] = payload`. */
export const schemas = { methods, events } as const;

/** Names of the API's methods. */
export type ApiMethodName = keyof typeof methods;
/** Names of the API's events. */
export type ApiEventName = keyof typeof events;

/** Parameter and result types of every method (inferred from {@link schemas}). */
export type ApiMethods = {
  readonly [K in ApiMethodName]: {
    readonly params: z.infer<(typeof methods)[K]['params']>;
    readonly result: z.infer<(typeof methods)[K]['result']>;
  };
};

/** Payload types of every event (inferred from {@link schemas}). */
export type ApiEvents = { readonly [K in ApiEventName]: z.infer<(typeof events)[K]> };
