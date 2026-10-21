/**
 * zod schemas of the wire types (DTOs). They are the single source of truth: every DTO type is
 * `z.infer` of a schema here, and the server validates parameters (and, by default, results)
 * against them.
 *
 * Two flavours of string fields:
 * - parameter schemas (`*Param`) validate content (object ids, ref names, repository-relative
 *   paths, revisions) so handlers can brand values with the domain `parse*` functions;
 * - result schemas use plain strings: the data comes from the core, already validated, and
 *   re-checking 100k status paths per call would cost more than it protects.
 *
 * Brands never cross the boundary (coding-standards §4): DTOs carry plain strings.
 */
import { z } from 'zod';

import {
  changeAreas,
  conflictKinds,
  parseOid,
  parseRefName,
  parseRepoId,
  parseRepoRelativePath,
  parseRevspec,
  statusCodes,
} from '@git-averse/domain';
import { errorCodes, logLevels } from '@git-averse/kernel';

// --- JSON values ------------------------------------------------------------------------------

/** A JSON value (what error details and log fields may contain on the wire). */
export type JsonValue =
  string | number | boolean | null | readonly JsonValue[] | { readonly [key: string]: JsonValue };

/** Schema of {@link JsonValue}. */
export const jsonValueSchema: z.ZodType<JsonValue> = z.lazy(() =>
  z.union([
    z.string(),
    z.number(),
    z.boolean(),
    z.null(),
    z.array(jsonValueSchema),
    z.record(jsonValueSchema),
  ]),
);

/** A JSON object. */
export const jsonObjectSchema = z.record(jsonValueSchema);

// --- parameter primitives ---------------------------------------------------------------------

const maxPathLength = 4096;

/** A repository id as issued by `repos.open`. */
export const repoIdParam = z
  .string()
  .min(1)
  .max(maxPathLength)
  .refine((s) => parseRepoId(s).ok, 'invalid repository id');

/** A full object id (40 or 64 hex digits; the handler's `parseOid` lower-cases it). */
export const oidParam = z.string().refine((s) => parseOid(s).ok, 'invalid object id');

/** A full ref name (`refs/heads/main`). */
export const refNameParam = z
  .string()
  .min(1)
  .max(1024)
  .refine((s) => parseRefName(s).ok, 'invalid ref name');

/** A revision (no leading `-`, no control characters). */
export const revspecParam = z
  .string()
  .min(1)
  .max(1024)
  .refine((s) => parseRevspec(s).ok, 'invalid revision');

/** A repository-relative path (forward slashes, no `..`, not absolute). */
export const repoRelativePathParam = z
  .string()
  .min(1)
  .max(maxPathLength)
  .refine((s) => parseRepoRelativePath(s).ok, 'invalid repository-relative path');

/** A graph handle id. */
export const graphHandleParam = z.string().min(1).max(256);

/** An opaque paging cursor. */
export const cursorParam = z.string().min(1).max(4096);

/** An identity given by a client (avatars). */
export const identityParam = z.object({ name: z.string().max(1024), email: z.string().max(1024) });

// --- shared result pieces ---------------------------------------------------------------------

/** A translatable user-facing text. */
export const messageSchema = z.object({
  key: z.string(),
  fallback: z.string(),
  params: z.record(z.union([z.string(), z.number()])).optional(),
});

/** The error shape on the wire: an `AppError` without `cause`, redacted, JSON-safe details. */
export const errorDtoSchema = z.object({
  code: z.enum(errorCodes),
  message: messageSchema,
  retryable: z.boolean(),
  details: jsonObjectSchema,
});
export type ErrorDto = z.infer<typeof errorDtoSchema>;

/** One generation counter per change area. */
export const generationsSchema = z.object(
  // `Object.fromEntries` loses the key type; every change area is mapped.
  Object.fromEntries(changeAreas.map((a) => [a, z.number().int().nonnegative()])) as Record<
    (typeof changeAreas)[number],
    z.ZodNumber
  >,
);

export const changeAreaSchema = z.enum(changeAreas);

export const identitySchema = z.object({ name: z.string(), email: z.string() });
export type IdentityDto = z.infer<typeof identitySchema>;

export const signatureSchema = z.object({
  name: z.string(),
  email: z.string(),
  time: z.number(),
  offsetMinutes: z.number().int(),
});

export const signatureStatusSchema = z.object({
  state: z.enum([
    'good',
    'bad',
    'untrusted',
    'expired',
    'expiredKey',
    'revoked',
    'missingKey',
    'none',
  ]),
  signer: z.string().optional(),
  key: z.string().optional(),
});

export const trailerSchema = z.object({ token: z.string(), value: z.string() });

export const commitSchema = z.object({
  oid: z.string(),
  tree: z.string(),
  parents: z.array(z.string()),
  author: signatureSchema,
  committer: signatureSchema,
  subject: z.string(),
  body: z.string(),
  signature: signatureStatusSchema.optional(),
  trailers: z.array(trailerSchema).optional(),
});
export type CommitDto = z.infer<typeof commitSchema>;

export const commitSummarySchema = z.object({
  oid: z.string(),
  parents: z.array(z.string()),
  author: signatureSchema,
  subject: z.string(),
});
export type CommitSummaryDto = z.infer<typeof commitSummarySchema>;

const aheadBehindSchema = z.object({
  ahead: z.number().int().nonnegative(),
  behind: z.number().int().nonnegative(),
});

export const tagAnnotationSchema = z.object({
  tagger: signatureSchema.optional(),
  subject: z.string(),
  body: z.string(),
  signature: signatureStatusSchema.optional(),
});

export const refSchema = z.object({
  name: z.string(),
  oid: z.string(),
  objectType: z.enum(['commit', 'tag', 'tree', 'blob']),
  peeled: z.string().optional(),
  isHead: z.boolean(),
  upstream: z.string().optional(),
  upstreamRemote: z.string().optional(),
  track: aheadBehindSchema.extend({ gone: z.boolean().optional() }).optional(),
  worktreePath: z.string().optional(),
  annotation: tagAnnotationSchema.optional(),
  aheadBehindHead: aheadBehindSchema.optional(),
});
export type RefDto = z.infer<typeof refSchema>;

export const stashSchema = z.object({
  index: z.number().int().nonnegative(),
  oid: z.string(),
  baseOid: z.string(),
  indexOid: z.string(),
  untrackedOid: z.string().optional(),
  message: z.string(),
  time: z.number(),
});
export type StashDto = z.infer<typeof stashSchema>;

export const headStateSchema = z.object({
  kind: z.enum(['branch', 'detached', 'unborn']),
  ref: z.string().optional(),
  oid: z.string().optional(),
});

export const refsViewSchema = z.object({
  head: headStateSchema,
  local: z.array(refSchema),
  remotes: z.array(z.object({ remote: z.string(), refs: z.array(refSchema) })),
  tags: z.array(refSchema),
  stashes: z.array(stashSchema),
  counts: z.object({
    local: z.number().int().nonnegative(),
    remote: z.number().int().nonnegative(),
    tags: z.number().int().nonnegative(),
    stashes: z.number().int().nonnegative(),
  }),
  generations: z.object({
    refs: z.number().int().nonnegative(),
    head: z.number().int().nonnegative(),
    stash: z.number().int().nonnegative(),
  }),
});
export type RefsViewDto = z.infer<typeof refsViewSchema>;

const statusCodeSchema = z.enum(statusCodes);

export const statusEntrySchema = z.object({
  path: z.string(),
  origPath: z.string().optional(),
  index: statusCodeSchema,
  worktree: statusCodeSchema,
  submodule: z
    .object({
      commitChanged: z.boolean(),
      trackedChanges: z.boolean(),
      untrackedChanges: z.boolean(),
    })
    .optional(),
  modes: z.object({ head: z.string(), index: z.string(), worktree: z.string() }),
  conflict: z.enum(conflictKinds).optional(),
  pathLossy: z.boolean(),
});

export const operationStateSchema = z.discriminatedUnion('kind', [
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

export const statusSchema = z.object({
  head: headStateSchema,
  upstream: z
    .object({ ref: z.string(), ahead: z.number().int(), behind: z.number().int() })
    .optional(),
  entries: z.array(statusEntrySchema),
  stashCount: z.number().int().nonnegative().optional(),
  operation: operationStateSchema,
  untrackedMode: z.enum(['all', 'normal', 'no']),
  truncated: z.boolean(),
});
export type StatusDto = z.infer<typeof statusSchema>;

const diffStatusSchema = z.enum(['A', 'M', 'D', 'R', 'C', 'T', 'U', 'X']);

export const fileDiffSummarySchema = z.object({
  path: z.string(),
  origPath: z.string().optional(),
  status: diffStatusSchema,
  similarity: z.number().optional(),
  additions: z.number().int().nonnegative().optional(),
  deletions: z.number().int().nonnegative().optional(),
  binary: z.boolean(),
  modeOld: z.string().optional(),
  modeNew: z.string().optional(),
  submodule: z.boolean().optional(),
});

export const diffSchema = z.object({
  files: z.array(fileDiffSummarySchema),
  truncated: z.boolean(),
});
export type DiffDto = z.infer<typeof diffSchema>;

export const diffLineSchema = z.object({
  kind: z.enum(['context', 'add', 'del']),
  text: z.string(),
  oldNo: z.number().int().optional(),
  newNo: z.number().int().optional(),
  noNewline: z.boolean().optional(),
});

export const hunkSchema = z.object({
  header: z.object({
    oldStart: z.number().int().nonnegative(),
    oldLines: z.number().int().nonnegative(),
    newStart: z.number().int().nonnegative(),
    newLines: z.number().int().nonnegative(),
    section: z.string().optional(),
  }),
  lines: z.array(diffLineSchema),
});

export const intralinePairSchema = z.object({
  delIndex: z.number().int().nonnegative(),
  addIndex: z.number().int().nonnegative(),
  segments: z.array(z.object({ kind: z.enum(['equal', 'add', 'del']), text: z.string() })),
  similarity: z.number(),
});

export const fileDiffSchema = fileDiffSummarySchema.extend({
  hunks: z.array(hunkSchema),
  eol: z.enum(['lf', 'crlf', 'mixed']),
  truncated: z.boolean(),
  noNewlineAtEof: z.object({ old: z.boolean(), new: z.boolean() }),
  words: z.array(intralinePairSchema).optional(),
});
export type FileDiffDto = z.infer<typeof fileDiffSchema>;

export const blobInfoSchema = z.object({
  isBinary: z.boolean(),
  mime: z.string().optional(),
  size: z.number().int().nonnegative(),
});
export type BlobInfoDto = z.infer<typeof blobInfoSchema>;

export const blobSchema = z.object({
  oid: z.string(),
  size: z.number().int().nonnegative(),
  /** Raw bytes: a `Uint8Array` on MessagePort, base64 in the JSON codec. */
  bytes: z.instanceof(Uint8Array),
  truncated: z.boolean(),
  info: blobInfoSchema,
  text: z
    .object({
      encoding: z.enum(['utf-8', 'utf-16le', 'utf-16be', 'latin1']),
      eol: z.enum(['lf', 'crlf', 'mixed', 'none']),
      content: z.string(),
      lossy: z.boolean(),
      bom: z.boolean(),
    })
    .optional(),
});
export type BlobDto = z.infer<typeof blobSchema>;

export const fileHistoryEntrySchema = z.object({
  commit: commitSummarySchema,
  path: z.string(),
  previousPath: z.string().optional(),
  status: z.enum(['A', 'M', 'D', 'R', 'C', 'T']),
});

export const configEntrySchema = z.object({
  key: z.string(),
  value: z.string(),
  scope: z.enum(['system', 'global', 'local', 'worktree', 'command']),
  origin: z.string(),
});

export const commitDetailsSchema = z.object({
  commit: commitSchema,
  parents: z.array(commitSummarySchema),
  refs: z.array(refSchema),
  signature: signatureStatusSchema.optional(),
  files: diffSchema,
  trailers: z.array(trailerSchema),
  coAuthors: z.array(identitySchema),
});
export type CommitDetailsDto = z.infer<typeof commitDetailsSchema>;

export const repositoryInfoSchema = z.object({
  id: z.string(),
  worktree: z.string().nullable(),
  gitDir: z.string(),
  commonDir: z.string(),
  isBare: z.boolean(),
  isShallow: z.boolean(),
  objectFormat: z.enum(['sha1', 'sha256']),
});
export type RepositoryInfoDto = z.infer<typeof repositoryInfoSchema>;

export const visibilitySchema = z.enum(['visible', 'hidden', 'background']);

export const repoSummarySchema = z.object({
  id: z.string(),
  path: z.string(),
  gitDir: z.string(),
  commonDir: z.string(),
  worktreeGroup: z.string(),
  isBare: z.boolean(),
  isLinkedWorktree: z.boolean(),
  visibility: visibilitySchema,
  watching: z.boolean(),
});
export type RepoSummaryDto = z.infer<typeof repoSummarySchema>;

// --- graph ------------------------------------------------------------------------------------

export const graphOrderSchema = z.enum(['topo', 'date']);

export const graphHandleSchema = z.object({
  id: z.string(),
  repoId: z.string(),
  refsGeneration: z.number().int().nonnegative(),
  total: z.number().int().nonnegative(),
  complete: z.boolean(),
  order: graphOrderSchema,
  commitGraph: z.enum(['present', 'absent']),
});
export type GraphHandleDto = z.infer<typeof graphHandleSchema>;

export const rowLabelSchema = z.object({
  kind: z.enum(['head', 'branch', 'remoteBranch', 'tag']),
  ref: z.string().optional(),
  name: z.string(),
  isHead: z.boolean(),
  grouped: z.array(z.string()),
  decorations: z.array(
    z.object({
      kind: z.string(),
      text: z.string().optional(),
      data: z.record(z.union([z.string(), z.number(), z.boolean()])).optional(),
    }),
  ),
});
export type RowLabelDto = z.infer<typeof rowLabelSchema>;

export const syntheticRowSchema = z.discriminatedUnion('kind', [
  z.object({
    kind: z.literal('wip'),
    id: z.string(),
    worktreePath: z.string(),
    isMain: z.boolean(),
    parent: z.string().optional(),
    branch: z.string().optional(),
    counts: z
      .object({
        staged: z.number().int().nonnegative(),
        unstaged: z.number().int().nonnegative(),
        untracked: z.number().int().nonnegative(),
        conflicted: z.number().int().nonnegative(),
      })
      .optional(),
    operation: z.enum(['none', 'merge', 'rebase', 'cherryPick', 'revert', 'bisect']).optional(),
  }),
  z.object({
    kind: z.literal('stash'),
    id: z.string(),
    index: z.number().int().nonnegative(),
    oid: z.string(),
    parent: z.string(),
    message: z.string(),
    time: z.number(),
  }),
]);
export type SyntheticRowDto = z.infer<typeof syntheticRowSchema>;

/** Words per edge in {@link GraphRowsDto.edges}: `fromLane, toLane, toRow, kind`. */
export const GRAPH_EDGE_WORDS = 4;

/**
 * A window of graph rows, columnar so the bulk travels as typed arrays (structured clone keeps
 * them on MessagePort; the JSON codec writes base64). Row `i` (view row `from + i`) is:
 * `oids[i]`, `lanes[i]`, `colors[i]`, `authorIds[i]` (-1 for synthetic rows), `times[i]`,
 * `subjects[i]`, `flags[i]` (bit 0: merge), edges `edgeOffsets[i] .. edgeOffsets[i + 1]` of
 * {@link GRAPH_EDGE_WORDS} words each (`toRow` `0xFFFFFFFF` = not loaded; `kind` 0 parent,
 * 1 merge). Labels and synthetic rows are sparse lists keyed by `row` (index into the window).
 */
export const graphRowsSchema = z
  .object({
    from: z.number().int().nonnegative(),
    count: z.number().int().nonnegative(),
    oids: z.array(z.string()),
    lanes: z.instanceof(Uint32Array),
    colors: z.instanceof(Uint32Array),
    authorIds: z.instanceof(Int32Array),
    times: z.instanceof(Float64Array),
    flags: z.instanceof(Uint8Array),
    subjects: z.array(z.string()),
    edgeOffsets: z.instanceof(Uint32Array),
    edges: z.instanceof(Uint32Array),
    labels: z.array(
      z.object({ row: z.number().int().nonnegative(), labels: z.array(rowLabelSchema) }),
    ),
    synthetic: z.array(
      z.object({ row: z.number().int().nonnegative(), value: syntheticRowSchema }),
    ),
    authors: z.array(z.object({ id: z.number().int(), name: z.string(), email: z.string() })),
  })
  .superRefine((v, ctx) => {
    const n = v.count;
    const sized: readonly [string, number][] = [
      ['oids', v.oids.length],
      ['lanes', v.lanes.length],
      ['colors', v.colors.length],
      ['authorIds', v.authorIds.length],
      ['times', v.times.length],
      ['flags', v.flags.length],
      ['subjects', v.subjects.length],
    ];
    for (const [name, length] of sized) {
      if (length !== n) {
        ctx.addIssue({ code: z.ZodIssueCode.custom, path: [name], message: 'length != count' });
      }
    }
    if (v.edgeOffsets.length !== n + 1) {
      ctx.addIssue({
        code: z.ZodIssueCode.custom,
        path: ['edgeOffsets'],
        message: 'length != count + 1',
      });
    } else if ((v.edgeOffsets[n] ?? 0) * GRAPH_EDGE_WORDS !== v.edges.length) {
      ctx.addIssue({ code: z.ZodIssueCode.custom, path: ['edges'], message: 'length mismatch' });
    }
  });
export type GraphRowsDto = z.infer<typeof graphRowsSchema>;

// --- avatars, doctor, log ---------------------------------------------------------------------

export const avatarRefSchema = z.discriminatedUnion('kind', [
  z.object({ kind: z.literal('initials'), initials: z.string(), color: z.number().int() }),
  z.object({
    kind: z.literal('image'),
    url: z.string(),
    provider: z.string(),
    initials: z.string(),
    color: z.number().int(),
  }),
]);
export type AvatarRefDto = z.infer<typeof avatarRefSchema>;

export const doctorCheckSchema = z.object({
  id: z.string(),
  ok: z.boolean(),
  message: messageSchema,
  details: jsonObjectSchema.optional(),
});
export type DoctorCheck = z.infer<typeof doctorCheckSchema>;

export const logRecordSchema = z.object({
  level: z.enum(logLevels),
  msg: z.string(),
  time: z.number().optional(),
  fields: jsonObjectSchema,
});
export type LogRecordDto = z.infer<typeof logRecordSchema>;
