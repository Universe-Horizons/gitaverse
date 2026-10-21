/**
 * Wire schemas of the local method group: parameters of every command kind, of every method,
 * the results and the events. zod is the single source of the wire types (like `@git-averse/api`).
 *
 * Two layers of validation, on purpose:
 * - these schemas check the shape, the limits and the cheap syntax of values (object ids, paths,
 *   lengths), so a bad request fails at the boundary with field paths;
 * - the command handlers re-validate semantics (ref names, revisions, defaults) when the
 *   executor runs the command, and answer `InvalidArgument` themselves.
 *
 * No transforms and no defaults here: input and output types coincide and the handlers apply
 * the defaults.
 */
import { z } from 'zod';

import { errorDtoSchema, jsonValueSchema, type ApiEvents, type ApiMethods } from '@git-averse/api';
import { commandKinds, type CommandKind } from '@git-averse/application';
import { parseOid, parseRepoId, parseRepoPath, parseRepoRelativePath } from '@git-averse/domain';

// --- primitives -------------------------------------------------------------------------------

const maxPath = 4096;

/** True when `s` contains a NUL (never valid in a path, name or message). */
function hasNul(s: string): boolean {
  return s.includes('\0');
}

/** True for a valid repository-relative path (a trailing `/` of a directory is allowed). */
function isRelativePath(s: string): boolean {
  const trimmed = s.endsWith('/') ? s.replace(/\/+$/, '') : s;
  return trimmed !== '' && parseRepoRelativePath(trimmed).ok;
}

/** A repository id as issued by `repos.open`. */
export const repoIdParam = z
  .string()
  .min(1)
  .max(maxPath)
  .refine((s) => parseRepoId(s).ok, 'invalid repository id');

const oidParam = z.string().refine((s) => parseOid(s).ok, 'invalid object id');

/** A repository-relative path (forward slashes, no `..`, not absolute). */
const relPath = z.string().min(1).max(maxPath).refine(isRelativePath, 'invalid repository path');

/** A path in the client's notation: repository-relative, native or absolute (services convert). */
const nativePath = z
  .string()
  .min(1)
  .max(maxPath)
  .refine((s) => !hasNul(s), 'NUL in path');

/**
 * An absolute path on the host (POSIX or Windows style, whatever the host): `init.create` and the
 * worktree methods must never resolve a path against the core process's working directory.
 */
const absPath = z
  .string()
  .min(1)
  .max(maxPath)
  .refine((s) => parseRepoPath(s).ok, 'an absolute path without NUL');

const noNul = (s: string): boolean => !hasNul(s);

/** A branch, tag, remote-tracking or revision name (the handler validates it fully). */
const refText = z.string().min(1).max(1024).refine(noNul, 'NUL in name');

/** Free text (messages, patches): bounded, no NUL. */
const text = z.string().max(1_000_000).refine(noNul, 'NUL in text');
const textMin1 = z.string().min(1).max(1_000_000).refine(noNul, 'NUL in text');

const shortText = z.string().max(4096).refine(noNul, 'NUL in text');
const shortTextMin1 = z.string().min(1).max(4096).refine(noNul, 'NUL in text');

const flag = z.boolean().optional();
const contextParam = z.number().int().min(0).max(1000).optional();
const stashIndex = z.number().int().min(0).max(1_000_000);

const identityParam = z
  .object({ name: z.string().max(1024), email: z.string().min(1).max(1024) })
  .strict();

const selectionParam = z
  .object({
    path: relPath,
    hunks: z
      .array(
        z
          .object({
            index: z.number().int().min(0),
            lines: z.array(z.number().int().min(0)).min(1).optional(),
          })
          .strict(),
      )
      .min(1),
  })
  .strict();

function pathList<P extends z.ZodType<string>>(path: P) {
  return z.union([z.literal('all'), z.array(path).min(1).max(100_000)]);
}

// --- command parameters -----------------------------------------------------------------------

/**
 * The parameter shapes of every command kind, over a path schema (`relPath` for the pipeline,
 * `nativePath` for the convenience methods whose services convert native and absolute paths).
 */
function commandShapes<P extends z.ZodType<string>>(path: P) {
  const paths = pathList(path);
  const pathArray = z.array(path).min(1).max(100_000);
  return {
    stage: { paths },
    unstage: { paths },
    stageHunks: { selection: selectionParam, context: contextParam },
    unstageHunks: { selection: selectionParam, context: contextParam },
    applyPatch: { patch: textMin1, index: flag, worktree: flag, reverse: flag },
    discard: {
      target: z.discriminatedUnion('kind', [
        z.object({ kind: z.literal('paths'), paths }).strict(),
        z
          .object({ kind: z.literal('hunks'), selection: selectionParam, context: contextParam })
          .strict(),
      ]),
      staged: flag,
      untracked: flag,
      ignored: flag,
    },
    clean: { paths: pathArray.optional(), directories: flag, ignored: flag },
    revertHunkFromCommit: {
      oid: oidParam,
      selection: selectionParam,
      context: contextParam,
      toIndex: flag,
    },
    restoreFromCommit: { oid: oidParam, paths: pathArray, staged: flag },
    commit: {
      message: textMin1,
      amend: flag,
      noVerify: flag,
      sign: flag,
      coAuthors: z.array(identityParam).max(100).optional(),
      allowEmpty: flag,
    },
    'commit.amendMessage': { message: textMin1, noVerify: flag },
    'branch.create': { name: refText, startPoint: refText.optional(), force: flag, track: flag },
    'branch.delete': {
      names: z.array(refText).min(1).max(10_000),
      force: flag,
      remote: flag,
    },
    'branch.rename': { from: refText, to: refText, force: flag },
    'branch.checkout': {
      target: refText,
      policy: z.enum(['refuse', 'autostash', 'force']).optional(),
      createBranch: refText.optional(),
      detach: flag,
    },
    'branch.setUpstream': { branch: refText, upstream: refText.nullable() },
    'tag.create': {
      name: refText,
      target: refText.optional(),
      message: textMin1.optional(),
      sign: flag,
      force: flag,
    },
    'tag.delete': { names: z.array(refText).min(1).max(10_000) },
    'tag.rename': { from: refText, to: refText },
    'tag.move': { name: refText, target: refText },
    'stash.push': {
      message: shortText.optional(),
      paths: pathArray.optional(),
      includeUntracked: flag,
      keepIndex: flag,
      staged: flag,
    },
    'stash.apply': { index: stashIndex, reinstateIndex: flag },
    'stash.pop': { index: stashIndex, reinstateIndex: flag },
    'stash.drop': { indices: z.array(stashIndex).min(1).max(10_000) },
    'stash.applyPaths': { index: stashIndex, paths: pathArray, staged: flag },
    'stash.rename': { index: stashIndex, message: shortTextMin1 },
    reset: { target: refText, mode: z.enum(['soft', 'mixed', 'hard', 'keep']).optional() },
    revert: {
      oids: z.array(oidParam).min(1).max(10_000),
      noCommit: flag,
      mainline: z.number().int().min(1).max(64).optional(),
    },
    'worktree.add': {
      path: absPath,
      branch: refText.optional(),
      newBranch: refText.optional(),
      commitish: refText.optional(),
      detach: flag,
      force: flag,
    },
    'worktree.remove': { path: absPath, force: flag, deleteBranch: flag },
    'worktree.lock': { path: absPath, reason: shortText.optional() },
    'worktree.unlock': { path: absPath },
    'worktree.prune': {},
    'submodule.add': {
      url: shortTextMin1,
      path,
      name: shortTextMin1.optional(),
      branch: shortTextMin1.optional(),
    },
    'submodule.init': { paths: pathArray.optional() },
    'submodule.update': { paths: pathArray.optional(), init: flag, recursive: flag },
    'submodule.remove': { path },
    'ignore.add': {
      pattern: shortTextMin1,
      file: z.enum(['root', 'nested', 'exclude']).optional(),
    },
    'ignore.stopTracking': { paths: pathArray },
    'hooks.setHooksPath': { path: shortTextMin1.nullable() },
    'hooks.setEnabled': { name: z.string().min(1).max(255), enabled: z.boolean() },
    'signing.configure': {
      format: z.enum(['openpgp', 'ssh']),
      key: shortTextMin1,
      program: shortTextMin1.optional(),
      signCommits: z.boolean(),
      signTags: z.boolean(),
      scope: z.enum(['local', 'global']),
      allowedSignersFile: shortTextMin1.optional(),
    },
  } as const satisfies Record<CommandKind, z.ZodRawShape>;
}

/** Shapes with repository-relative paths: what `commands.run` accepts. */
export const relativeShapes = commandShapes(relPath);
/** Shapes with native or absolute paths: what the convenience methods accept. */
export const nativeShapes = commandShapes(nativePath);

const strictCommands: Record<string, z.ZodTypeAny> = Object.fromEntries(
  commandKinds.map((kind) => [kind, z.object(relativeShapes[kind]).strict()]),
);

/**
 * The parameter schema of each command kind, as `commands.run` validates them (strict objects,
 * repository-relative paths).
 */
export const commandSchemas: Readonly<Record<CommandKind, z.ZodTypeAny>> = Object.freeze(
  // Every kind in `commandKinds` is a key of `relativeShapes` (`satisfies Record<CommandKind, ...>`).
  strictCommands as unknown as Record<CommandKind, z.ZodTypeAny>,
);

/** The command spec of `commands.run`: the kind, and params checked against that kind's schema. */
export const commandSpecParam = z
  .object({ type: z.enum(commandKinds), params: z.unknown() })
  .strict()
  .superRefine((spec, ctx) => {
    const parsed = commandSchemas[spec.type].safeParse(spec.params);
    if (parsed.success) return;
    for (const issue of parsed.error.issues) {
      ctx.addIssue({ ...issue, path: ['params', ...issue.path] });
    }
  });

// --- results ----------------------------------------------------------------------------------

const messageSchema = z.object({
  key: z.string(),
  fallback: z.string(),
  params: z.record(z.union([z.string(), z.number()])).optional(),
});

export const warningSchema = z.object({
  code: z.string(),
  message: messageSchema,
  details: z.record(z.union([z.string(), z.number(), z.boolean()])).optional(),
});
export type WarningDto = z.infer<typeof warningSchema>;

/** What a command answers: the operation id, its value (plain JSON), warnings, journal entry. */
export const commandResultSchema = z.object({
  opId: z.string(),
  value: jsonValueSchema,
  warnings: z.array(warningSchema),
  journalEntryId: z.string().optional(),
});
export type CommandResultDto = z.infer<typeof commandResultSchema>;

export const journalEntrySchema = z.object({
  id: z.string(),
  at: z.number(),
  type: z.string(),
  params: jsonValueSchema,
  description: messageSchema,
  touches: z.array(z.string()),
  snapshot: z.string().nullable(),
  result: jsonValueSchema,
  status: z.enum(['done', 'undone']),
  /** False for entries that cannot be undone (migrated from schema 1). */
  undoable: z.boolean(),
});
export type JournalEntryDto = z.infer<typeof journalEntrySchema>;

export const hookInfoSchema = z.object({
  name: z.string(),
  path: z.string(),
  enabled: z.boolean(),
});
export type HookInfoDto = z.infer<typeof hookInfoSchema>;

export const hooksViewSchema = z.object({
  path: z.string(),
  configured: z.string().nullable(),
  hooks: z.array(hookInfoSchema),
});
export type HooksViewDto = z.infer<typeof hooksViewSchema>;

export const signingStatusSchema = z.object({
  format: z.enum(['openpgp', 'ssh', 'x509', 'unknown']),
  signingKey: z.string().nullable(),
  signCommits: z.boolean(),
  signTags: z.boolean(),
  program: z.string().nullable(),
  allowedSignersFile: z.string().nullable(),
  gpg: z.object({ available: z.boolean(), version: z.string().nullable() }),
  problems: z.array(z.object({ code: z.string(), message: z.string() })),
});
export type SigningStatusDto = z.infer<typeof signingStatusSchema>;

export const gpgKeySchema = z.object({
  keyId: z.string(),
  fingerprint: z.string(),
  userIds: z.array(z.string()),
  algorithm: z.string(),
  created: z.number(),
  expires: z.number().optional(),
  canSign: z.boolean(),
  validity: z.enum(['valid', 'expired', 'revoked', 'invalid', 'unknown']),
});
export type GpgKeyDto = z.infer<typeof gpgKeySchema>;

export const sshKeySchema = z.object({
  path: z.string(),
  name: z.string(),
  type: z.string(),
  key: z.string(),
  comment: z.string(),
  publicKey: z.string(),
});
export type SshKeyDto = z.infer<typeof sshKeySchema>;

export const allowedSignerSchema = z.object({
  principals: z.array(z.string()),
  options: z.string().optional(),
  keyType: z.string(),
  key: z.string(),
  comment: z.string().optional(),
  line: z.number().int(),
});
export type AllowedSignerDto = z.infer<typeof allowedSignerSchema>;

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
export type SignatureStatusDto = z.infer<typeof signatureStatusSchema>;

export const stashSchema = z.object({
  index: z.number().int(),
  oid: z.string(),
  baseOid: z.string(),
  message: z.string(),
  time: z.number(),
});
export type StashEntryDto = z.infer<typeof stashSchema>;

export const worktreeSchema = z.object({
  path: z.string(),
  head: z.string().optional(),
  branch: z.string().optional(),
  isBare: z.boolean(),
  isDetached: z.boolean(),
  isMain: z.boolean(),
  locked: z.object({ reason: z.string().optional() }).optional(),
  prunable: z.object({ reason: z.string().optional() }).optional(),
});
export type WorktreeDto = z.infer<typeof worktreeSchema>;

export const submoduleSchema = z.object({
  name: z.string(),
  path: z.string(),
  url: z.string().optional(),
  head: z.string().optional(),
  state: z.enum(['initialized', 'uninitialized', 'modified', 'conflict', 'missing']),
});
export type SubmoduleDto = z.infer<typeof submoduleSchema>;

const repositoryInfoResult = z.object({
  id: z.string(),
  worktree: z.string().nullable(),
  gitDir: z.string(),
  commonDir: z.string(),
  isBare: z.boolean(),
  isShallow: z.boolean(),
  objectFormat: z.enum(['sha1', 'sha256']),
});

// --- methods ----------------------------------------------------------------------------------

const withRepo = <S extends z.ZodRawShape>(shape: S) =>
  z.object({ repoId: repoIdParam, ...shape }).strict();

const nothing = z.null();
const repoOnly = withRepo({});

const n = nativeShapes;

/** Parameter schemas of the methods that are not simple command wrappers. */
const queryParams = {
  commandsRun: withRepo({ spec: commandSpecParam }),
  commandsList: z.object({}).strict(),
  commandsCancel: z.object({ opId: z.string().min(1).max(512) }).strict(),
  undoPrune: withRepo({
    count: z.number().int().min(0).max(1_000_000),
    days: z.number().positive().max(100_000).optional(),
  }),
  previewTrailers: z.object({ message: text, coAuthors: z.array(identityParam).max(100) }).strict(),
  initCreate: z
    .object({
      path: absPath,
      bare: flag,
      initialBranch: refText.optional(),
      gitignoreTemplates: z.array(z.string().min(1).max(256)).max(100).optional(),
      licence: z
        .union([
          z.string().min(1).max(256),
          z
            .object({
              id: z.string().min(1).max(256),
              holder: shortText.optional(),
              year: z.number().int().min(1970).max(9999).optional(),
            })
            .strict(),
        ])
        .optional(),
      readme: z.union([z.boolean(), shortText]).optional(),
    })
    .strict(),
  generateGpgKey: z
    .object({
      name: z.string().min(1).max(1024),
      email: z.string().min(1).max(1024),
      comment: z.string().max(1024).optional(),
      algorithm: z.enum(['ed25519', 'rsa3072', 'rsa4096']).optional(),
      expiresInDays: z.number().int().positive().max(36_500).nullable().optional(),
      passphrase: z.string().min(1).max(4096).optional(),
    })
    .strict(),
};

const method = <P extends z.ZodTypeAny, R extends z.ZodTypeAny>(params: P, result: R) =>
  ({ params, result }) as const;

const command = <P extends z.ZodTypeAny>(params: P) => method(params, commandResultSchema);

/** Parameters and results of every method of the group. */
const methodSchemas = {
  'commands.run': command(queryParams.commandsRun),
  'commands.list': method(
    queryParams.commandsList,
    z.object({
      commands: z.array(
        z.object({
          type: z.enum(commandKinds),
          kind: z.enum(['local', 'rewrite', 'network', 'maintenance']),
          undoable: z.boolean(),
          cancellable: z.enum(['queued-only', 'cooperative', 'kill']),
        }),
      ),
    }),
  ),
  'commands.cancel': method(queryParams.commandsCancel, nothing),

  'undo.entries': method(repoOnly, z.object({ entries: z.array(journalEntrySchema) })),
  'undo.undo': command(repoOnly),
  'undo.redo': command(repoOnly),
  'undo.prune': method(queryParams.undoPrune, nothing),

  'staging.stage': command(withRepo(n.stage)),
  'staging.unstage': command(withRepo(n.unstage)),
  'staging.stageHunks': command(withRepo(n.stageHunks)),
  'staging.unstageHunks': command(withRepo(n.unstageHunks)),
  'staging.applyPatch': command(withRepo(n.applyPatch)),
  'staging.discard': command(withRepo(n.discard)),
  'staging.clean': command(withRepo(n.clean)),
  'staging.revertHunk': command(withRepo(n.revertHunkFromCommit)),
  'staging.restore': command(
    withRepo({ oid: n.restoreFromCommit.oid, paths: n.restoreFromCommit.paths }),
  ),

  'commit.create': command(withRepo(n.commit)),
  'commit.amendMessage': command(withRepo({ message: n['commit.amendMessage'].message })),
  'commit.template': method(
    repoOnly,
    z.object({ text: z.string(), source: z.enum(['repo', 'global', 'none']) }),
  ),
  'commit.previewTrailers': method(queryParams.previewTrailers, z.object({ message: z.string() })),

  'branch.create': command(withRepo(n['branch.create'])),
  'branch.delete': command(withRepo(n['branch.delete'])),
  'branch.rename': command(withRepo(n['branch.rename'])),
  'branch.checkout': command(withRepo(n['branch.checkout'])),
  'branch.setUpstream': command(withRepo(n['branch.setUpstream'])),

  'tag.create': command(withRepo(n['tag.create'])),
  'tag.delete': command(withRepo(n['tag.delete'])),
  'tag.rename': command(withRepo(n['tag.rename'])),
  'tag.move': command(withRepo(n['tag.move'])),

  'stash.list': method(repoOnly, z.object({ stashes: z.array(stashSchema) })),
  'stash.push': command(withRepo(n['stash.push'])),
  'stash.apply': command(withRepo(n['stash.apply'])),
  'stash.pop': command(withRepo(n['stash.pop'])),
  'stash.drop': command(withRepo(n['stash.drop'])),
  'stash.applyPaths': command(withRepo(n['stash.applyPaths'])),
  'stash.rename': command(withRepo(n['stash.rename'])),

  'history.reset': command(withRepo(n.reset)),
  'history.revert': command(withRepo(n.revert)),

  'worktree.list': method(repoOnly, z.object({ worktrees: z.array(worktreeSchema) })),
  'worktree.add': command(withRepo(n['worktree.add'])),
  'worktree.remove': command(withRepo(n['worktree.remove'])),
  'worktree.lock': command(withRepo(n['worktree.lock'])),
  'worktree.unlock': command(withRepo(n['worktree.unlock'])),
  'worktree.prune': command(withRepo(n['worktree.prune'])),

  'submodule.list': method(repoOnly, z.object({ submodules: z.array(submoduleSchema) })),
  'submodule.add': command(withRepo(n['submodule.add'])),
  'submodule.init': command(withRepo(n['submodule.init'])),
  'submodule.update': command(withRepo(n['submodule.update'])),
  'submodule.remove': command(withRepo(n['submodule.remove'])),

  'ignore.add': command(withRepo(n['ignore.add'])),
  'ignore.stopTracking': command(withRepo(n['ignore.stopTracking'])),

  'init.create': method(
    queryParams.initCreate,
    z.object({
      info: repositoryInfoResult,
      created: z.array(z.string()),
      skipped: z.array(z.string()),
    }),
  ),
  'init.templates': method(
    z.object({}).strict(),
    z.object({ gitignore: z.array(z.string()), licences: z.array(z.string()) }),
  ),

  'hooks.list': method(repoOnly, hooksViewSchema),
  'hooks.setPath': command(withRepo(n['hooks.setHooksPath'])),
  'hooks.setEnabled': command(withRepo(n['hooks.setEnabled'])),

  'signing.status': method(repoOnly, signingStatusSchema),
  'signing.listGpgKeys': method(z.object({}).strict(), z.object({ keys: z.array(gpgKeySchema) })),
  'signing.generateGpgKey': method(queryParams.generateGpgKey, gpgKeySchema),
  'signing.listSshKeys': method(z.object({}).strict(), z.object({ keys: z.array(sshKeySchema) })),
  'signing.configure': command(withRepo(n['signing.configure'])),
  'signing.signers.list': method(repoOnly, z.object({ signers: z.array(allowedSignerSchema) })),
  'signing.signers.add': method(
    withRepo({
      name: z.string().max(1024),
      email: z.string().min(1).max(1024),
      key: shortTextMin1,
    }),
    nothing,
  ),
  'signing.signers.remove': method(
    withRepo({ name: z.string().max(1024), email: z.string().min(1).max(1024) }),
    nothing,
  ),
  'signing.verify': method(withRepo({ oid: oidParam }), signatureStatusSchema),
} as const;

// --- events -----------------------------------------------------------------------------------

const progressSchema = z.object({
  phase: z.string(),
  done: z.number().optional(),
  total: z.number().optional(),
  message: messageSchema.optional(),
});

const eventSchemas = {
  'op.started': z.object({
    opId: z.string(),
    repoId: z.string(),
    type: z.string(),
    description: messageSchema,
  }),
  'op.output': z.object({
    opId: z.string(),
    stream: z.enum(['stdout', 'stderr']),
    text: z.string(),
  }),
  'op.progress': z.object({ opId: z.string(), progress: progressSchema }),
  'op.finished': z.object({
    opId: z.string(),
    result: z.enum(['ok', 'error', 'cancelled']),
    error: errorDtoSchema.optional(),
    warnings: z.array(warningSchema),
  }),
  'journal.changed': z.object({ repoId: z.string() }),
} as const;

/** All wire schemas of the group. */
export const localSchemas = {
  /** Parameter schema per command kind (what `commands.run` validates). */
  commands: commandSchemas,
  methods: methodSchemas,
  events: eventSchemas,
} as const;

export type LocalMethodName = keyof typeof methodSchemas;
export type LocalEventName = keyof typeof eventSchemas;

/** Parameter and result types of the group's methods. */
export type LocalMethods = {
  [K in LocalMethodName]: {
    params: z.infer<(typeof methodSchemas)[K]['params']>;
    result: z.infer<(typeof methodSchemas)[K]['result']>;
  };
};

/** Payload types of the group's events. */
export type LocalEvents = { [K in LocalEventName]: z.infer<(typeof eventSchemas)[K]> };

/** The method table of a client of the read, app-state and local groups together. */
export type CoreMethods = ApiMethods & LocalMethods;

/** The event table of a client of the read, app-state and local groups together. */
export type CoreEvents = ApiEvents & LocalEvents;
