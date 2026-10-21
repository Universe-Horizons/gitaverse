/**
 * Wire schemas of the productivity method group: parameters and results of every method and the
 * payload of every event. zod is the single source of the wire types.
 *
 * Two layers of validation, on purpose (like the other groups):
 * - these schemas check shapes, limits and cheap syntax (control characters, a leading `-` that a
 *   command line would take for an option, lengths), so a bad request fails at the boundary;
 * - the services re-validate semantics (settings values, paths, plans) and answer
 *   `InvalidArgument`.
 *
 * No transforms and no defaults: input and output types coincide and the services apply the
 * defaults. Terminal output travels as `Uint8Array` (binary frames): a `Uint8Array` on a
 * MessagePort, base64 in the JSON codec.
 */
import { z } from 'zod';

import type { ApiEvents, ApiMethods } from '@git-averse/api';
import {
  profileAvatarSchema,
  profileIdentitySchema,
  profileIntegrationSchema,
  pullModes,
  searchKinds,
} from '@git-averse/application';
import { parseRepoId } from '@git-averse/domain';

// --- primitives -------------------------------------------------------------------------------

/** True when `s` contains a control character (C0, DEL): never valid in names or paths. */
export function hasControl(s: string): boolean {
  for (let i = 0; i < s.length; i++) {
    const c = s.charCodeAt(i);
    if (c < 0x20 || c === 0x7f) return true;
  }
  return false;
}

/** A repository id as issued by `repos.open`. */
export const repoIdParam = z
  .string()
  .min(1)
  .max(4096)
  .refine((s) => parseRepoId(s).ok, 'invalid repository id');

/** A revision expression: bounded, no control characters, never an option. */
const revText = z
  .string()
  .min(1)
  .max(1024)
  .refine((s) => !hasControl(s), 'control character in revision')
  .refine((s) => !s.startsWith('-'), 'a revision cannot start with a dash');

/** A path inside the working tree (the service resolves and validates it). */
const pathText = z
  .string()
  .min(1)
  .max(4096)
  .refine((s) => !hasControl(s), 'control character in path');

/** A path on the machine (a folder to scan, a `.code-workspace` file): absolute or not, checked by the service. */
const fsPathText = z
  .string()
  .min(1)
  .max(4096)
  .refine((s) => !hasControl(s), 'control character in path');

/** An identifier minted by a service (workspace, repository record, profile, terminal). */
const idText = z
  .string()
  .min(1)
  .max(256)
  .refine((s) => !hasControl(s), 'control character in id');

/** A name shown to the user. */
const nameText = z
  .string()
  .min(1)
  .max(256)
  .refine((s) => !hasControl(s), 'control character in name');

const messageSchema = z.object({
  key: z.string(),
  fallback: z.string(),
  params: z.record(z.union([z.string(), z.number()])).optional(),
});

/** A request message from a client (bounded, no control characters except line breaks). */
const requestMessage = z.object({
  key: z
    .string()
    .min(1)
    .max(200)
    .regex(/^[A-Za-z0-9._-]+$/, 'invalid message key'),
  fallback: z.string().min(1).max(2000),
  params: z.record(z.union([z.string().max(1000), z.number()])).optional(),
});

/** An error of one item of a partial result (a failed repository, a failed provider). */
const itemErrorSchema = z.object({ code: z.string(), message: messageSchema });
export type ItemErrorDto = z.infer<typeof itemErrorSchema>;

const jsonScalar = z.union([z.string().max(2000), z.number(), z.boolean(), z.null()]);

const flag = z.boolean().optional();

const withRepo = <S extends z.ZodRawShape>(shape: S) =>
  z.object({ repoId: repoIdParam, ...shape }).strict();

const strictObject = <S extends z.ZodRawShape>(shape: S) => z.object(shape).strict();

const empty = strictObject({});
const ack = z.object({});

// --- blame ------------------------------------------------------------------------------------

const signatureSchema = z.object({
  name: z.string(),
  email: z.string(),
  time: z.number(),
  offsetMinutes: z.number(),
});

const blameHunkSchema = z.object({
  oid: z.string(),
  finalStart: z.number().int(),
  lineCount: z.number().int(),
  origStart: z.number().int(),
  path: z.string(),
  author: signatureSchema,
  committer: signatureSchema,
  summary: z.string(),
  previous: z.object({ oid: z.string(), path: z.string() }).optional(),
  boundary: z.boolean(),
  /** Absent when the request set `lines: false`. */
  lines: z.array(z.string()).optional(),
});
export type BlameHunkDto = z.infer<typeof blameHunkSchema>;

const blameResultSchema = z.object({
  path: z.string(),
  rev: z.string(),
  hunks: z.array(blameHunkSchema),
  /** Lines covered by `hunks`. */
  lineCount: z.number().int(),
  /** The hunk list was cut at `maxLines`; `lineCount` counts what was kept. */
  truncated: z.boolean(),
});
export type BlameResultDto = z.infer<typeof blameResultSchema>;

/** Default and largest `maxLines` of `blame.file`. */
export const defaultBlameLines = 100_000;
export const maxBlameLines = 2_000_000;

// --- search -----------------------------------------------------------------------------------

const searchKindSchema = z.enum(searchKinds);

const searchHitSchema = z.object({
  kind: searchKindSchema,
  id: z.string(),
  label: z.string(),
  detail: z.string().optional(),
  repoId: z.string().optional(),
  score: z.number(),
  ranges: z.array(z.tuple([z.number().int(), z.number().int()])),
});
export type SearchHitDto = z.infer<typeof searchHitSchema>;

const authorGroupSchema = z.object({
  key: z.string(),
  name: z.string(),
  emails: z.array(z.string()),
  identities: z.array(z.object({ name: z.string(), email: z.string() })),
  commits: z.number().int(),
  lastTime: z.number(),
  filter: z.array(z.string()),
});
export type AuthorGroupDto = z.infer<typeof authorGroupSchema>;

// --- settings ---------------------------------------------------------------------------------

const settingKeyText = z
  .string()
  .min(1)
  .max(100)
  .refine((s) => !hasControl(s), 'control character in key');

const originSchema = z.enum(['default', 'app', 'profile', 'repo']);

const settingEntrySchema = z.object({
  key: z.string(),
  value: z.unknown(),
  origin: originSchema,
});
export type SettingEntryDto = z.infer<typeof settingEntrySchema>;

const settingDefinitionSchema = z.object({
  key: z.string(),
  default: z.unknown(),
  profile: z.boolean(),
  repo: z.boolean(),
});

const keybindingSchema = z.object({
  chord: z.string(),
  command: z.string(),
  when: z.string().optional(),
  args: z.unknown().optional(),
  source: z.enum(['default', 'user']),
});

const keybindingResolutionSchema = z.object({
  bindings: z.array(keybindingSchema),
  overridden: z.array(keybindingSchema),
  conflicts: z.array(
    z.object({
      chord: z.string(),
      when: z.string().optional(),
      kind: z.enum(['duplicate', 'prefix']),
      commands: z.array(z.string()),
      with: z.string().optional(),
    }),
  ),
  issues: z.array(z.object({ index: z.number().int(), reason: z.string() })),
});
export type KeybindingResolutionDto = z.infer<typeof keybindingResolutionSchema>;

const themeSchema = z.object({
  id: z.string(),
  name: z.string(),
  base: z.string(),
  builtin: z.boolean(),
  colors: z.record(z.string()),
});
export type ThemeDto = z.infer<typeof themeSchema>;

const maxKeybindingEntries = 5000;
const maxJsoncText = 1_000_000;

// --- profiles ---------------------------------------------------------------------------------

const profileSchemaDto = z.object({
  id: z.string(),
  name: z.string(),
  identity: z.object({
    name: z.string().optional(),
    email: z.string().optional(),
    signingKey: z.string().optional(),
  }),
  avatar: z.union([
    z.object({ kind: z.literal('initials') }),
    z.object({ kind: z.literal('url'), url: z.string() }),
    z.object({ kind: z.literal('file'), path: z.string() }),
  ]),
  integrations: z.array(z.object({ provider: z.string(), accountId: z.string() })),
  preferences: z.record(z.unknown()),
  /** Number of tabs saved with the profile (the tabs themselves belong to `appstate`). */
  tabCount: z.number().int(),
  gitconfigSync: z.boolean(),
  createdAt: z.number(),
  updatedAt: z.number(),
});
export type ProfileDto = z.infer<typeof profileSchemaDto>;

const profileFields = {
  name: nameText,
  identity: profileIdentitySchema.optional(),
  avatar: profileAvatarSchema.optional(),
  integrations: z.array(profileIntegrationSchema).max(50).optional(),
  preferences: z.record(z.unknown()).optional(),
  gitconfigSync: flag,
};

// --- workspaces -------------------------------------------------------------------------------

const workspaceRepoSchema = z.object({
  id: z.string(),
  path: z.string(),
  alias: z.string().optional(),
  name: z.string(),
  favourite: z.boolean(),
  missing: z.boolean().optional(),
});
export type WorkspaceRepoDto = z.infer<typeof workspaceRepoSchema>;

const workspaceSchemaDto = z.object({
  id: z.string(),
  name: z.string(),
  kind: z.enum(['manual', 'folder', 'codeWorkspace']),
  source: z.string().optional(),
  color: z.string().optional(),
  hidden: z.boolean(),
  favourite: z.boolean(),
  order: z.number().int(),
  repos: z.array(workspaceRepoSchema),
  excluded: z.array(z.string()),
  createdAt: z.number(),
  syncedAt: z.number().optional(),
});
export type WorkspaceDto = z.infer<typeof workspaceSchemaDto>;

const syncResultSchema = z.object({
  workspace: workspaceSchemaDto,
  created: z.boolean(),
  added: z.number().int(),
  removed: z.number().int(),
  skipped: z.array(z.object({ path: z.string(), reason: z.string() })),
  truncated: z.boolean(),
});
export type SyncResultDto = z.infer<typeof syncResultSchema>;

const bulkActionSchema = z.enum(['fetch', 'pull', 'open']);
const bulkStatusSchema = z.enum(['ok', 'failed', 'skipped', 'cancelled']);

const bulkResultSchema = z.object({
  action: bulkActionSchema,
  workspaceId: z.string(),
  items: z.array(
    z.object({
      repoId: z.string(),
      path: z.string(),
      status: bulkStatusSchema,
      reason: z.string().optional(),
      error: itemErrorSchema.optional(),
      outcome: z.string().optional(),
      updates: z.number().int().optional(),
      sessionId: z.string().optional(),
      durationMs: z.number(),
    }),
  ),
  summary: z.object({
    ok: z.number().int(),
    failed: z.number().int(),
    skipped: z.number().int(),
    cancelled: z.number().int(),
    conflicts: z.number().int(),
  }),
  cancelled: z.boolean(),
});
export type BulkResultDto = z.infer<typeof bulkResultSchema>;

const bulkProgressSchema = z.object({
  action: bulkActionSchema,
  workspaceId: z.string(),
  repoId: z.string(),
  path: z.string(),
  state: z.enum(['started', 'finished']),
  status: bulkStatusSchema.optional(),
  done: z.number().int(),
  total: z.number().int(),
});

const wipRepoSchema = z.object({
  repoId: z.string(),
  path: z.string(),
  name: z.string(),
  head: z.enum(['branch', 'detached', 'unborn']),
  branch: z.string().nullable(),
  upstream: z.object({ ahead: z.number().int(), behind: z.number().int() }).optional(),
  staged: z.number().int(),
  unstaged: z.number().int(),
  untracked: z.number().int(),
  conflicted: z.number().int(),
  changed: z.number().int(),
  truncated: z.boolean(),
  stashCount: z.number().int(),
  operation: z.enum(['none', 'merge', 'rebase', 'cherryPick', 'revert', 'bisect']),
  dirty: z.boolean(),
});
export type WipRepoDto = z.infer<typeof wipRepoSchema>;

const sourceSchema = z.enum(['pr', 'issue', 'wip', 'repo']);

const launchpadBase = {
  id: z.string(),
  repoId: z.string(),
  repoPath: z.string(),
  repoName: z.string(),
  title: z.string(),
  updatedAt: z.number().nullable(),
  webUrl: z.string().nullable(),
};

const launchpadItemSchema = z.discriminatedUnion('kind', [
  z.object({
    ...launchpadBase,
    kind: z.literal('pr'),
    number: z.number().int(),
    state: z.enum(['open', 'closed', 'merged']),
    draft: z.boolean(),
    author: z.string(),
    headBranch: z.string(),
    baseBranch: z.string(),
    reviewState: z.enum(['approved', 'changesRequested', 'reviewRequired', 'none']),
    mergeable: z.boolean().nullable(),
    labels: z.array(z.string()),
  }),
  z.object({
    ...launchpadBase,
    kind: z.literal('issue'),
    number: z.number().int(),
    key: z.string(),
    state: z.enum(['open', 'closed']),
    author: z.string(),
    labels: z.array(z.string()),
    assignees: z.array(z.string()),
  }),
  z.object({ ...launchpadBase, kind: z.literal('wip'), wip: wipRepoSchema }),
]);
export type LaunchpadItemDto = z.infer<typeof launchpadItemSchema>;

const launchpadResultSchema = z.object({
  items: z.array(launchpadItemSchema),
  skipped: z.array(
    z.object({ repoId: z.string(), path: z.string(), source: sourceSchema, reason: z.string() }),
  ),
  failures: z.array(
    z.object({
      repoId: z.string(),
      path: z.string(),
      source: sourceSchema,
      error: itemErrorSchema,
    }),
  ),
  counts: z.object({ pr: z.number().int(), issue: z.number().int(), wip: z.number().int() }),
  truncated: z.boolean(),
});
export type LaunchpadResultDto = z.infer<typeof launchpadResultSchema>;

const wipReportSchema = z.object({
  repos: z.array(wipRepoSchema),
  skipped: z.array(z.object({ repoId: z.string(), path: z.string(), reason: z.string() })),
  failures: z.array(z.object({ repoId: z.string(), path: z.string(), error: itemErrorSchema })),
  examined: z.number().int(),
});
export type WipReportDto = z.infer<typeof wipReportSchema>;

const maxIds = 10_000;
const idList = z.array(idText).max(maxIds);
const hexColor = z.string().regex(/^#[0-9a-fA-F]{6}$/, 'not a #rrggbb colour');

// --- working files ----------------------------------------------------------------------------

/** Largest text of `files.write` in UTF-16 code units (the service caps the encoded bytes). */
export const maxFileTextChars = 16 * 1024 * 1024;

const fileVersionSchema = z.object({
  mtimeMs: z.number().nonnegative(),
  size: z.number().int().min(0),
});
export type FileVersionDto = z.infer<typeof fileVersionSchema>;

const workingFileSchema = z.object({
  path: z.string(),
  binary: z.boolean(),
  content: z.string(),
  encoding: z.enum(['utf-8', 'utf-16le', 'utf-16be', 'latin1', 'binary']),
  bom: z.boolean(),
  eol: z.enum(['lf', 'crlf', 'mixed', 'none']),
  lossy: z.boolean(),
  symlink: z.boolean(),
  version: fileVersionSchema,
});
export type WorkingFileDto = z.infer<typeof workingFileSchema>;

const warningSchema = z.object({
  code: z.string(),
  message: messageSchema,
  details: z.record(z.union([z.string(), z.number(), z.boolean()])).optional(),
});

const writtenFileSchema = z.object({
  opId: z.string(),
  value: z.object({
    path: z.string(),
    created: z.boolean(),
    changed: z.boolean(),
    bytes: z.number().int(),
    staged: z.boolean(),
    createdDirs: z.array(z.string()),
    version: fileVersionSchema,
  }),
  warnings: z.array(warningSchema),
  journalEntryId: z.string().optional(),
});
export type WrittenFileDto = z.infer<typeof writtenFileSchema>;

// --- terminal ---------------------------------------------------------------------------------

const terminalExitSchema = z.object({
  exitCode: z.number().int(),
  signal: z.number().int().optional(),
});

const terminalInfoSchema = z.object({
  id: z.string(),
  repoId: z.string(),
  worktree: z.string(),
  cwd: z.string(),
  state: z.enum(['running', 'exited']),
  exit: terminalExitSchema.optional(),
  cols: z.number().int(),
  rows: z.number().int(),
  pid: z.number().int(),
  bufferedChars: z.number().int(),
});
export type TerminalInfoDto = z.infer<typeof terminalInfoSchema>;

/** Most bytes of one `terminal.write`. */
export const maxTerminalWriteBytes = 1_048_576;

const terminalInput = z.union([
  z.string().max(maxTerminalWriteBytes),
  z
    .custom<Uint8Array>((v) => v instanceof Uint8Array)
    .refine((b) => b.length <= maxTerminalWriteBytes, 'input too large'),
]);

const terminalEnv = z
  .record(
    z
      .string()
      .max(64)
      .regex(/^[A-Za-z_][A-Za-z0-9_]*$/, 'invalid variable name'),
    z.string().max(4096),
  )
  .refine((r) => Object.keys(r).length <= 64, 'too many variables');

const terminalSize = z.number().int().min(1).max(10_000);

const closeReasonSchema = z.enum(['requested', 'sessionClosed', 'serviceDisposed']);

// --- notifications ----------------------------------------------------------------------------

const severitySchema = z.enum(['info', 'success', 'warning', 'error']);

const notificationData = z
  .record(z.string().max(200), jsonScalar)
  .refine((r) => Object.keys(r).length <= 32, 'too many data members');

const deliveredSchema = z.object({
  id: z.number().int(),
  severity: severitySchema,
  source: z.string(),
  title: messageSchema.optional(),
  message: messageSchema,
  route: z.enum(['toast', 'desktop', 'both']),
  position: z.enum(['top-left', 'top-right', 'bottom-left', 'bottom-right']),
  at: z.number(),
  suppressedRepeats: z.number().int(),
  data: z.record(z.unknown()).optional(),
});
export type DeliveredNotificationDto = z.infer<typeof deliveredSchema>;

// --- methods ----------------------------------------------------------------------------------

const methodSchemas = {
  // --- blame (F-034) ------------------------------------------------------------------------
  'blame.file': {
    params: withRepo({
      rev: revText,
      path: pathText,
      ignoreWhitespace: flag,
      moves: flag,
      copies: flag,
      /** Leave the line texts out (the client has the file). Default: include them. */
      lines: flag,
      maxLines: z.number().int().min(1).max(maxBlameLines).optional(),
    }),
    result: blameResultSchema,
  },

  // --- search (F-134, F-013) ----------------------------------------------------------------
  'search.query': {
    params: strictObject({
      text: z.string().max(1024),
      kinds: z.array(searchKindSchema).max(searchKinds.length).optional(),
      limit: z.number().int().min(1).max(1000).optional(),
      repoId: repoIdParam.optional(),
    }),
    result: z.object({ hits: z.array(searchHitSchema) }),
  },
  'search.rebuild': {
    params: strictObject({ repoId: repoIdParam.optional() }),
    result: z.object({
      entries: z.number().int(),
      failures: z.array(z.object({ provider: z.string(), error: itemErrorSchema })),
    }),
  },
  'authors.list': {
    params: withRepo({ refresh: flag }),
    result: z.object({ groups: z.array(authorGroupSchema), truncated: z.boolean() }),
  },

  // --- settings (F-135 to F-140, F-146 policy) ----------------------------------------------
  'settings.get': {
    params: strictObject({ key: settingKeyText, repoId: repoIdParam.optional() }),
    result: settingEntrySchema,
  },
  'settings.getAll': {
    params: strictObject({ repoId: repoIdParam.optional() }),
    result: z.object({ settings: z.array(settingEntrySchema) }),
  },
  'settings.set': {
    params: strictObject({
      key: settingKeyText,
      value: z.unknown(),
      repoId: repoIdParam.optional(),
    }),
    result: ack,
  },
  'settings.reset': {
    params: strictObject({ key: settingKeyText, repoId: repoIdParam.optional() }),
    result: ack,
  },
  'settings.definitions': {
    params: empty,
    result: z.object({ definitions: z.array(settingDefinitionSchema) }),
  },
  'keybindings.resolve': { params: empty, result: keybindingResolutionSchema },
  'keybindings.setUser': {
    params: strictObject({ entries: z.array(z.unknown()).max(maxKeybindingEntries) }),
    result: keybindingResolutionSchema,
  },
  'keybindings.import': {
    params: strictObject({ text: z.string().max(maxJsoncText) }),
    result: keybindingResolutionSchema,
  },
  'keybindings.export': { params: empty, result: z.object({ text: z.string() }) },
  'themes.list': {
    params: empty,
    result: z.object({
      themes: z.array(z.object({ id: z.string(), name: z.string(), builtin: z.boolean() })),
    }),
  },
  'themes.get': { params: strictObject({ id: nameText }), result: themeSchema },
  'themes.active': {
    params: strictObject({
      system: z.enum(['light', 'dark']),
      repoId: repoIdParam.optional(),
    }),
    result: themeSchema,
  },

  // --- profiles (F-141) ---------------------------------------------------------------------
  'profiles.list': {
    params: empty,
    result: z.object({ activeId: z.string().nullable(), profiles: z.array(profileSchemaDto) }),
  },
  'profiles.get': { params: strictObject({ id: idText }), result: profileSchemaDto },
  'profiles.create': { params: strictObject(profileFields), result: profileSchemaDto },
  'profiles.update': {
    params: strictObject({
      id: idText,
      patch: strictObject({ ...profileFields, name: nameText.optional() }),
    }),
    result: profileSchemaDto,
  },
  'profiles.switch': { params: strictObject({ id: idText }), result: profileSchemaDto },
  'profiles.remove': { params: strictObject({ id: idText }), result: ack },

  // --- workspaces (F-029, F-030, F-126, F-127) ----------------------------------------------
  'workspaces.list': {
    params: strictObject({ checkMissing: flag }),
    result: z.object({ workspaces: z.array(workspaceSchemaDto) }),
  },
  'workspaces.get': {
    params: strictObject({ id: idText, checkMissing: flag }),
    result: workspaceSchemaDto,
  },
  'workspaces.create': {
    params: strictObject({ name: nameText, color: hexColor.optional() }),
    result: workspaceSchemaDto,
  },
  'workspaces.update': {
    params: strictObject({
      id: idText,
      patch: strictObject({
        name: nameText.optional(),
        color: hexColor.nullable().optional(),
        hidden: flag,
        favourite: flag,
      }),
    }),
    result: workspaceSchemaDto,
  },
  'workspaces.remove': { params: strictObject({ id: idText }), result: ack },
  'workspaces.reorder': { params: strictObject({ ids: idList }), result: ack },
  'workspaces.addRepo': {
    params: strictObject({ workspaceId: idText, path: fsPathText }),
    result: workspaceRepoSchema,
  },
  'workspaces.removeRepo': {
    params: strictObject({ workspaceId: idText, repoId: idText }),
    result: ack,
  },
  'workspaces.include': {
    params: strictObject({ workspaceId: idText, path: fsPathText }),
    result: syncResultSchema,
  },
  'workspaces.setFavourite': {
    params: strictObject({ repoId: idText, favourite: z.boolean() }),
    result: workspaceRepoSchema,
  },
  'workspaces.setAlias': {
    params: strictObject({ repoId: idText, alias: nameText.nullable() }),
    result: workspaceRepoSchema,
  },
  'workspaces.importCodeWorkspace': {
    params: strictObject({ path: fsPathText }),
    result: syncResultSchema,
  },
  'workspaces.syncFolder': {
    params: strictObject({
      path: fsPathText,
      maxDepth: z.number().int().min(0).max(32).optional(),
      maxRepos: z.number().int().min(1).max(10_000).optional(),
      includeHidden: flag,
      maxDirectories: z.number().int().min(1).max(200_000).optional(),
    }),
    result: syncResultSchema,
  },
  'workspaces.refresh': { params: strictObject({ id: idText }), result: syncResultSchema },
  'workspaces.relocate': {
    params: strictObject({ repoId: idText, newPath: fsPathText }),
    result: workspaceRepoSchema,
  },
  'workspaces.missing': {
    params: empty,
    result: z.object({
      missing: z.array(z.object({ repo: workspaceRepoSchema, workspaces: z.array(z.string()) })),
    }),
  },
  'workspaces.bulk': {
    params: strictObject({
      action: bulkActionSchema,
      workspaceId: idText,
      repoIds: idList.optional(),
      concurrency: z.number().int().min(1).max(16).optional(),
      fetch: strictObject({
        remotes: z.union([z.literal('all'), z.array(nameText).max(100)]).optional(),
        prune: flag,
        pruneTags: flag,
        tags: flag,
      }).optional(),
      pull: strictObject({
        mode: z.enum(pullModes).optional(),
        autostash: flag,
      }).optional(),
      record: flag,
      keepOpen: flag,
    }),
    result: bulkResultSchema,
  },
  'launchpad.items': {
    params: strictObject({
      workspaceId: idText,
      kinds: z
        .array(z.enum(['pr', 'issue', 'wip']))
        .max(3)
        .optional(),
      scope: z.enum(['all', 'mine', 'assigned', 'reviewRequested']).optional(),
      repoIds: idList.optional(),
      text: z.string().max(256).optional(),
      state: z.enum(['open', 'all']).optional(),
      drafts: flag,
      limit: z.number().int().min(1).max(5000).optional(),
      concurrency: z.number().int().min(1).max(16).optional(),
      maxPages: z.number().int().min(1).max(20).optional(),
      perPage: z.number().int().min(1).max(100).optional(),
    }),
    result: launchpadResultSchema,
  },
  'wip.repos': {
    params: strictObject({
      workspaceId: idText,
      includeClean: flag,
      concurrency: z.number().int().min(1).max(16).optional(),
      repoIds: idList.optional(),
    }),
    result: wipReportSchema,
  },

  // --- working files (F-144) ----------------------------------------------------------------
  'files.read': {
    params: withRepo({
      path: pathText,
      encoding: z.enum(['utf-8', 'utf-16le', 'utf-16be', 'latin1']).optional(),
      maxBytes: z
        .number()
        .int()
        .min(1)
        .max(256 * 1024 * 1024)
        .optional(),
    }),
    result: workingFileSchema,
  },
  'files.write': {
    params: withRepo({
      path: pathText,
      content: z.string().max(maxFileTextChars),
      encoding: z.enum(['utf-8', 'utf-16le', 'utf-16be', 'latin1']),
      eol: z.enum(['lf', 'crlf', 'keep']),
      bom: flag,
      stage: flag,
      /** The version `files.read` returned (stale-write detection); `null`: the file must not exist. */
      expected: fileVersionSchema.nullable().optional(),
    }),
    result: writtenFileSchema,
  },
  'files.version': {
    params: withRepo({ path: pathText }),
    result: z.object({ version: fileVersionSchema.nullable() }),
  },
  'files.changedSince': {
    params: withRepo({ path: pathText, seen: fileVersionSchema.nullable() }),
    result: z.object({ change: z.enum(['unchanged', 'modified', 'deleted', 'created']) }),
  },

  // --- terminal (F-145) ---------------------------------------------------------------------
  'terminal.open': {
    params: withRepo({
      worktree: fsPathText.optional(),
      cols: terminalSize.optional(),
      rows: terminalSize.optional(),
      env: terminalEnv.optional(),
    }),
    result: z.object({ id: z.string(), info: terminalInfoSchema }),
  },
  'terminal.write': {
    params: strictObject({ id: idText, data: terminalInput }),
    result: ack,
  },
  'terminal.resize': {
    params: strictObject({ id: idText, cols: terminalSize, rows: terminalSize }),
    result: ack,
  },
  'terminal.close': { params: strictObject({ id: idText }), result: ack },
  'terminal.list': {
    params: strictObject({ repoId: repoIdParam.optional(), worktree: fsPathText.optional() }),
    result: z.object({ terminals: z.array(terminalInfoSchema) }),
  },
  /** Output produced so far (bounded) as bytes, and the offset the next `terminal.data` continues at. */
  'terminal.replay': {
    params: strictObject({ id: idText }),
    result: z.object({
      info: terminalInfoSchema,
      data: z.instanceof(Uint8Array),
      truncated: z.boolean(),
      offset: z.number().int().min(0),
    }),
  },

  // --- notifications (F-146) ----------------------------------------------------------------
  /** Raises a notification through the policy; the answer says whether it was delivered or why not. */
  'notifications.notify': {
    params: strictObject({
      severity: severitySchema,
      source: z
        .string()
        .min(1)
        .max(100)
        .regex(/^[A-Za-z0-9._:-]+$/, 'invalid source'),
      title: requestMessage.optional(),
      message: requestMessage,
      dedupeKey: z.string().min(1).max(256).optional(),
      data: notificationData.optional(),
    }),
    result: z.object({
      delivered: z.boolean(),
      /** Set when delivered. */
      id: z.number().int().optional(),
      /** Set when suppressed. */
      reason: z
        .enum(['disabled', 'below-minimum', 'muted-source', 'duplicate', 'route-none'])
        .optional(),
    }),
  },
  'notifications.reset': { params: empty, result: ack },
} as const;

// --- events -----------------------------------------------------------------------------------

const eventSchemas = {
  'settings.changed': z.object({
    scope: z.enum(['app', 'repo', 'profile', 'keybindings', 'themes']),
    keys: z.array(z.string()),
    repoId: z.string().optional(),
  }),
  'profile.changed': z.object({
    kind: z.enum(['created', 'updated', 'switched', 'removed', 'reloaded']),
    id: z.string(),
  }),
  'workspaces.changed': z.object({
    reason: z.enum([
      'created',
      'updated',
      'removed',
      'reordered',
      'repos',
      'relocated',
      'synced',
      'reloaded',
    ]),
    workspaceId: z.string().optional(),
    repoId: z.string().optional(),
  }),
  'workspaces.bulkProgress': bulkProgressSchema,
  'notification.delivered': deliveredSchema,
  'terminal.opened': z.object({ info: terminalInfoSchema }),
  /** Output as a binary frame; `offset` is the number of characters produced before this chunk. */
  'terminal.data': z.object({
    repoId: z.string(),
    id: z.string(),
    data: z.instanceof(Uint8Array),
    offset: z.number().int().min(0),
  }),
  'terminal.cwd': z.object({ repoId: z.string(), id: z.string(), cwd: z.string() }),
  'terminal.resized': z.object({
    repoId: z.string(),
    id: z.string(),
    cols: z.number().int(),
    rows: z.number().int(),
  }),
  'terminal.exited': z.object({
    repoId: z.string(),
    id: z.string(),
    exit: terminalExitSchema,
  }),
  'terminal.closed': z.object({
    repoId: z.string(),
    id: z.string(),
    reason: closeReasonSchema,
  }),
} as const;

/** All wire schemas of the group. */
export const productivitySchemas = { methods: methodSchemas, events: eventSchemas } as const;

export type ProductivityMethodName = keyof typeof methodSchemas;
export type ProductivityEventName = keyof typeof eventSchemas;

/** Parameter and result types of the group's methods. */
export type ProductivityMethods = {
  [K in ProductivityMethodName]: {
    params: z.infer<(typeof methodSchemas)[K]['params']>;
    result: z.infer<(typeof methodSchemas)[K]['result']>;
  };
};

/** Payload types of the group's events. */
export type ProductivityEvents = {
  [K in ProductivityEventName]: z.infer<(typeof eventSchemas)[K]>;
};

/** The method table of a client of the read and productivity groups together. */
export type ProductivityCoreMethods = ApiMethods & ProductivityMethods;

/** The event table of a client of the read and productivity groups together. */
export type ProductivityCoreEvents = ApiEvents & ProductivityEvents;
