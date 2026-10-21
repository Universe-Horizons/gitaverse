/**
 * Wire schemas of the rewrite method group: parameters and results of every method and the
 * payload of the banner event. zod is the single source of the wire types.
 *
 * Two layers of validation, on purpose (like `api-remote`):
 * - these schemas check shapes, limits and cheap syntax (control characters, a leading `-` that
 *   a command line would take for an option, lengths), so a bad request fails at the boundary;
 * - the services re-validate semantics (revisions, paths, plans) and answer `InvalidArgument`.
 *
 * No transforms and no defaults: input and output types coincide and the services apply the
 * defaults.
 */
import { z } from 'zod';

import type { ApiEvents, ApiMethods } from '@git-averse/api';
import { rewriteCommandKinds } from '@git-averse/application';
import { conflictKinds, parseRepoId } from '@git-averse/domain';

// --- primitives -------------------------------------------------------------------------------

/** True when `s` contains a control character (C0, DEL): never valid in names or paths. */
export function hasControl(s: string): boolean {
  for (let i = 0; i < s.length; i++) {
    const c = s.charCodeAt(i);
    if (c < 0x20 || c === 0x7f) return true;
  }
  return false;
}

const noNul = (s: string): boolean => !s.includes('\0');

/** A repository id as issued by `repos.open`. */
export const repoIdParam = z
  .string()
  .min(1)
  .max(4096)
  .refine((s) => parseRepoId(s).ok, 'invalid repository id');

/** A branch, tag, commit or revision expression: bounded, no control characters, never an option. */
const revText = z
  .string()
  .min(1)
  .max(1024)
  .refine((s) => !hasControl(s), 'control character in revision')
  .refine((s) => !s.startsWith('-'), 'a revision cannot start with a dash');

/** A commit id or an abbreviation of one. */
const oidText = z
  .string()
  .min(4)
  .max(64)
  .regex(/^[0-9a-fA-F]+$/, 'not a commit id');

/** A path inside the working tree (the service resolves and validates it). */
const pathText = z
  .string()
  .min(1)
  .max(4096)
  .refine((s) => !hasControl(s), 'control character in path');

/** A label of a todo: no whitespace or comment character (the plan re-validates). */
const labelText = z
  .string()
  .min(1)
  .max(255)
  .refine((s) => !hasControl(s), 'control character in label');

/** A message or text of bounded size (a commit message, a merged file). */
const messageText = z.string().max(1_000_000).refine(noNul, 'NUL in text');

/** A merged file's text: large, but bounded below the service's 32 MiB read limit. */
const fileText = z
  .string()
  .max(32 * 1024 * 1024)
  .refine(noNul, 'NUL in text');

const flag = z.boolean().optional();

const maxPlanEntries = 20_000;
const maxPaths = 10_000;

// --- shared records ---------------------------------------------------------------------------

const messageSchema = z.object({
  key: z.string(),
  fallback: z.string(),
  params: z.record(z.union([z.string(), z.number()])).optional(),
});

const warningSchema = z.object({
  code: z.string(),
  message: messageSchema,
  details: z.record(z.union([z.string(), z.number(), z.boolean()])).optional(),
});
export type WarningDto = z.infer<typeof warningSchema>;

/** What a command answers: the operation id, its typed value, warnings, journal entry. */
function commandResultOf<V extends z.ZodTypeAny>(value: V) {
  return z.object({
    opId: z.string(),
    value,
    warnings: z.array(warningSchema),
    journalEntryId: z.string().optional(),
  });
}

const operationKindSchema = z.enum(['merge', 'rebase', 'cherryPick', 'revert', 'bisect']);

const operationStateSchema = z.discriminatedUnion('kind', [
  z.object({ kind: z.literal('none') }),
  z.object({ kind: z.literal('merge'), heads: z.array(z.string()) }),
  z.object({
    kind: z.literal('rebase'),
    interactive: z.boolean(),
    onto: z.string().optional(),
    headName: z.string().optional(),
    current: z.number().int().optional(),
    total: z.number().int().optional(),
  }),
  z.object({ kind: z.literal('cherryPick'), head: z.string() }),
  z.object({ kind: z.literal('revert'), head: z.string() }),
  z.object({ kind: z.literal('bisect') }),
]);
export type OperationStateDto = z.infer<typeof operationStateSchema>;

const stageInfoSchema = z.object({ mode: z.string(), oid: z.string() });

const conflictEntrySchema = z.object({
  path: z.string(),
  pathLossy: z.boolean(),
  kind: z.enum(conflictKinds),
  type: z.enum(['file', 'symlink', 'submodule']),
  base: stageInfoSchema.optional(),
  ours: stageInfoSchema.optional(),
  theirs: stageInfoSchema.optional(),
});
export type ConflictEntryDto = z.infer<typeof conflictEntrySchema>;

const conflictSummarySchema = z.object({
  path: z.string(),
  kind: z.enum(conflictKinds),
  type: z.enum(['file', 'symlink', 'submodule']),
});

const sidesSchema = z.object({ ours: z.string(), theirs: z.string() });

const stopReasonSchema = z.enum(['conflicts', 'edit', 'break', 'exec', 'empty', 'hook', 'other']);

const bannerSchema = z.object({
  operation: operationStateSchema,
  kind: z.union([operationKindSchema, z.literal('none')]),
  conflicts: z.array(conflictEntrySchema),
  stoppedAt: z.string().optional(),
  progress: z.object({ current: z.number().int(), total: z.number().int() }).optional(),
  remaining: z.number().int().optional(),
  sides: sidesSchema,
  actions: z.object({ continue: z.boolean(), skip: z.boolean(), abort: z.boolean() }),
});
export type BannerDto = z.infer<typeof bannerSchema>;

const headSchema = z.object({ ref: z.string().nullable(), oid: z.string().nullable() });

const refChangeSchema = z.object({
  ref: z.string(),
  before: z.string().nullable(),
  after: z.string().nullable(),
});

const outcomeShape = {
  status: z.enum(['completed', 'fastForward', 'merged', 'upToDate', 'squashed', 'stopped']),
  reason: stopReasonSchema.optional(),
  operation: z.union([operationKindSchema, z.literal('none')]).optional(),
  conflicts: z.array(conflictSummarySchema),
  autostash: z.enum(['applied', 'conflicted']).optional(),
  pre: headSchema,
  post: headSchema,
  target: z.object({ ref: z.string().nullable(), before: z.string() }),
  refs: z.array(refChangeSchema),
  indexBefore: z.string().nullable(),
  staged: z.object({ index: z.string().nullable() }).optional(),
};
const outcomeSchema = z.object(outcomeShape);
export type RewriteOutcomeDto = z.infer<typeof outcomeSchema>;

const cherryPickResultSchema = z.object({ ...outcomeShape, picked: z.number().int().min(0) });
export type CherryPickResultDto = z.infer<typeof cherryPickResultSchema>;

const sequenceResultSchema = z.object({
  status: z.enum(['completed', 'upToDate', 'stopped']),
  reason: stopReasonSchema.optional(),
  operation: z.union([operationKindSchema, z.literal('none')]).optional(),
  conflicts: z.array(conflictSummarySchema),
  head: z.string().nullable(),
});
export type SequenceResultDto = z.infer<typeof sequenceResultSchema>;

const abortResultSchema = z.object({ aborted: operationKindSchema, head: z.string().nullable() });
export type AbortResultDto = z.infer<typeof abortResultSchema>;

const resolvedResultSchema = z.object({
  paths: z.array(z.string()),
  remaining: z.number().int().min(0),
});
export type ResolvedResultDto = z.infer<typeof resolvedResultSchema>;

// --- rebase plans -----------------------------------------------------------------------------

const commitAction = z.enum(['pick', 'reword', 'edit', 'squash', 'fixup', 'drop']);

/** One item of a plan (the JSON of `PlanEntry`). */
export const planEntrySchema = z.union([
  z
    .object({
      action: commitAction,
      oid: oidText,
      subject: z.string().max(10_000).optional(),
      message: messageText.optional(),
      fixupMessage: z.enum(['discard', 'use']).optional(),
    })
    .strict(),
  z
    .object({
      action: z.literal('exec'),
      command: z
        .string()
        .min(1)
        .max(8192)
        .refine((s) => !hasControl(s), 'an exec command is one line'),
    })
    .strict(),
  z.object({ action: z.literal('break') }).strict(),
  z.object({ action: z.enum(['label', 'reset']), label: labelText }).strict(),
  z
    .object({
      action: z.literal('merge'),
      heads: z.array(labelText).min(1).max(64),
      original: oidText.optional(),
      message: messageText.optional(),
    })
    .strict(),
  z.object({ action: z.literal('update-ref'), ref: revText }).strict(),
]);
export type PlanEntryDto = z.infer<typeof planEntrySchema>;

const planEntries = z.array(planEntrySchema).min(1).max(maxPlanEntries);

/** What a rebase replays and where to. */
export const rangeSchema = z
  .object({
    upstream: revText.optional(),
    onto: revText.optional(),
    from: revText.optional(),
    to: revText.optional(),
    root: flag,
  })
  .strict();
export type RebaseRangeDto = z.infer<typeof rangeSchema>;

const planSchema = z.object({
  entries: z.array(planEntrySchema),
  todo: z.string(),
  range: rangeSchema.optional(),
  /** The plan is the unchanged list of `pick`s of its range (running it is a plain rebase). */
  plain: z.boolean(),
});
export type PlanDto = z.infer<typeof planSchema>;

const rebaseOptions = {
  rebaseMerges: z.union([z.boolean(), z.literal('rebase-cousins')]).optional(),
  autostash: flag,
  updateRefs: flag,
};

// --- conflicts --------------------------------------------------------------------------------

const labelSchema = z.object({
  kind: z.string(),
  raw: z.string().optional(),
  ref: z.string().optional(),
  commit: z.string().optional(),
  subject: z.string().optional(),
  path: z.string().optional(),
  display: z.string().optional(),
});

const conflictChunkSchema = z.object({
  kind: z.literal('conflict'),
  index: z.number().int().min(0),
  startLine: z.number().int().min(0),
  endLine: z.number().int().min(0),
  ours: z.string(),
  base: z.string().optional(),
  theirs: z.string(),
  labels: z.object({
    ours: z.string().optional(),
    base: z.string().optional(),
    theirs: z.string().optional(),
  }),
});

const contextSegmentSchema = z.object({
  kind: z.literal('context'),
  startLine: z.number().int().min(0),
  text: z.string(),
});

const conflictFileViewSchema = z.object({
  path: z.string(),
  style: z.enum(['merge', 'diff3', 'zdiff3']),
  markerSize: z.number().int(),
  eol: z.enum(['lf', 'crlf', 'mixed', 'none']),
  segments: z.array(z.union([contextSegmentSchema, conflictChunkSchema])),
  sides: z.object({ ours: labelSchema, base: labelSchema.optional(), theirs: labelSchema }),
});
export type ConflictFileViewDto = z.infer<typeof conflictFileViewSchema>;

const stageContentSchema = z.object({
  mode: z.string(),
  oid: z.string(),
  size: z.number().int().min(0),
  truncated: z.boolean(),
  /** UTF-8 text, or `null` when the content is binary or not valid UTF-8. */
  text: z.string().nullable(),
});
export type StageContentDto = z.infer<typeof stageContentSchema>;

const stagesSchema = z.object({
  path: z.string(),
  kind: z.enum(conflictKinds),
  type: z.enum(['file', 'symlink', 'submodule']),
  base: stageContentSchema.optional(),
  ours: stageContentSchema.optional(),
  theirs: stageContentSchema.optional(),
});
export type ConflictStagesDto = z.infer<typeof stagesSchema>;

const resolutionSchema = z.discriminatedUnion('kind', [
  z.object({ kind: z.literal('ours') }).strict(),
  z.object({ kind: z.literal('theirs') }).strict(),
  z.object({ kind: z.literal('delete') }).strict(),
  z.object({ kind: z.literal('text'), text: fileText }).strict(),
]);

const toolSchema = z
  .object({
    executable: z
      .string()
      .min(1)
      .max(4096)
      .refine((s) => !hasControl(s), 'control character in executable')
      .refine((s) => !s.startsWith('-'), 'an executable cannot start with a dash')
      .refine(
        (s) => /^(?:[A-Za-z]:[\\/]|\/|\\\\)/.test(s) || !/[\\/]/.test(s),
        'a program name or an absolute path is required',
      ),
    args: z.array(z.string().max(8192).refine(noNul, 'NUL in argument')).max(64),
    trustExitCode: flag,
  })
  .strict();

// --- previews ---------------------------------------------------------------------------------

const mergePreviewSchema = z.object({
  tree: z.string(),
  clean: z.boolean(),
  conflicts: z.array(conflictEntrySchema),
  messages: z.array(
    z.object({ paths: z.array(z.string()), type: z.string(), message: z.string() }),
  ),
});

const mergeAnalysisSchema = z.object({
  ours: z.string(),
  theirs: z.string(),
  mergeBase: z.string().nullable(),
  upToDate: z.boolean(),
  fastForward: z.boolean(),
  preview: mergePreviewSchema.optional(),
});
export type MergeAnalysisDto = z.infer<typeof mergeAnalysisSchema>;

// --- methods ----------------------------------------------------------------------------------

const withRepo = <S extends z.ZodRawShape>(shape: S) =>
  z.object({ repoId: repoIdParam, ...shape }).strict();

const repoOnly = withRepo({});

const sequencerParams = withRepo({ expect: operationKindSchema.optional() });

const pathList = z.array(pathText).min(1).max(maxPaths);

const methodSchemas = {
  'merge.run': {
    params: withRepo({
      source: revText,
      ff: z.enum(['auto', 'only', 'no']).optional(),
      message: messageText.optional(),
      allowUnrelatedHistories: flag,
      noVerify: flag,
    }),
    result: commandResultOf(outcomeSchema),
  },
  'merge.fastForward': {
    params: withRepo({ target: revText, branch: revText.optional() }),
    result: commandResultOf(outcomeSchema),
  },
  'merge.squash': {
    params: withRepo({ source: revText, allowUnrelatedHistories: flag }),
    result: commandResultOf(outcomeSchema),
  },
  'merge.squashMessage': {
    params: withRepo({ source: revText }),
    result: z.object({ message: z.string() }),
  },
  'merge.analyze': {
    params: withRepo({ source: revText, ours: revText.optional() }),
    result: mergeAnalysisSchema,
  },

  'rebase.plan': {
    params: withRepo({ range: rangeSchema, limit: z.number().int().min(1).max(10_000).optional() }),
    result: planSchema,
  },
  'rebase.todo': {
    params: z
      .object({
        entries: z.array(planEntrySchema).max(maxPlanEntries),
        range: rangeSchema.optional(),
      })
      .strict(),
    result: planSchema,
  },
  'rebase.parseTodo': {
    params: z
      .object({
        text: z.string().max(10_000_000).refine(noNul, 'NUL in text'),
        range: rangeSchema.optional(),
      })
      .strict(),
    result: planSchema,
  },
  'rebase.run': {
    params: withRepo({
      range: rangeSchema.optional(),
      plan: planEntries.optional(),
      ...rebaseOptions,
    }),
    result: commandResultOf(outcomeSchema),
  },
  'rebase.reword': {
    params: withRepo({ oid: oidText, message: messageText, autostash: flag }),
    result: commandResultOf(outcomeSchema),
  },
  'rebase.drop': {
    params: withRepo({ oids: z.array(oidText).min(1).max(1000), autostash: flag }),
    result: commandResultOf(outcomeSchema),
  },

  'cherryPick.run': {
    params: withRepo({
      oids: z.array(revText).min(1).max(1000),
      mainline: z.number().int().min(1).max(64).optional(),
      noCommit: flag,
      recordOrigin: flag,
      allowEmpty: flag,
      keepRedundant: flag,
    }),
    result: commandResultOf(cherryPickResultSchema),
  },
  'cherryPick.plan': {
    params: withRepo({ oids: z.array(oidText).min(1).max(1000) }),
    result: planSchema,
  },
  'cherryPick.runPlan': {
    params: withRepo({ plan: planEntries, autostash: flag }),
    result: commandResultOf(outcomeSchema),
  },

  'operation.state': { params: repoOnly, result: bannerSchema },
  'operation.continue': { params: sequencerParams, result: commandResultOf(sequenceResultSchema) },
  'operation.skip': { params: sequencerParams, result: commandResultOf(sequenceResultSchema) },
  'operation.abort': { params: sequencerParams, result: commandResultOf(abortResultSchema) },

  'conflicts.list': {
    params: repoOnly,
    result: z.object({
      operation: operationStateSchema,
      entries: z.array(conflictEntrySchema),
      sides: sidesSchema,
    }),
  },
  'conflicts.stages': {
    params: withRepo({
      path: pathText,
      maxBytes: z
        .number()
        .int()
        .min(0)
        .max(64 * 1024 * 1024)
        .optional(),
    }),
    result: stagesSchema,
  },
  'conflicts.parse': { params: withRepo({ path: pathText }), result: conflictFileViewSchema },
  'conflicts.takeSide': {
    params: withRepo({ paths: pathList, side: z.enum(['ours', 'theirs']) }),
    result: commandResultOf(resolvedResultSchema),
  },
  'conflicts.resolve': {
    params: withRepo({ path: pathText, resolution: resolutionSchema }),
    result: commandResultOf(resolvedResultSchema),
  },
  'conflicts.markResolved': {
    params: withRepo({ paths: pathList }),
    result: commandResultOf(resolvedResultSchema),
  },
  'conflicts.launchTool': {
    params: withRepo({ path: pathText, tool: toolSchema }),
    result: z.object({ exitCode: z.number().int().nullable(), resolved: z.boolean() }),
  },
} as const;

// --- events -----------------------------------------------------------------------------------

const eventSchemas = {
  /**
   * The in-progress banner of a repository changed (an operation started, stopped, moved on or
   * ended: `banner.kind` is `none` then). Sent to connections watching the repository.
   */
  'operation.changed': z.object({ repoId: z.string(), banner: bannerSchema }),
} as const;

/** All wire schemas of the group. */
export const rewriteSchemas = { methods: methodSchemas, events: eventSchemas } as const;

export type RewriteMethodName = keyof typeof methodSchemas;
export type RewriteEventName = keyof typeof eventSchemas;

/** Parameter and result types of the group's methods. */
export type RewriteMethods = {
  [K in RewriteMethodName]: {
    params: z.infer<(typeof methodSchemas)[K]['params']>;
    result: z.infer<(typeof methodSchemas)[K]['result']>;
  };
};

/** Payload types of the group's events. */
export type RewriteEvents = { [K in RewriteEventName]: z.infer<(typeof eventSchemas)[K]> };

/** The method table of a client of the read and rewrite groups together. */
export type RewriteCoreMethods = ApiMethods & RewriteMethods;

/** The event table of a client of the read and rewrite groups together. */
export type RewriteCoreEvents = ApiEvents & RewriteEvents;

/** The rewrite command kinds (from the application module), for the coverage map. */
export { rewriteCommandKinds };
