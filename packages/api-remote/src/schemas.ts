/**
 * Wire schemas of the remote method group: parameters and results of every method and the
 * payloads of the events. zod is the single source of the wire types.
 *
 * Two layers of validation, on purpose (like `api-local`):
 * - these schemas check shapes, limits and cheap syntax (control characters, a leading `-` that
 *   a command line would take for an option, lengths), so a bad request fails at the boundary;
 * - the services re-validate semantics (ref and remote names, URLs, depths) and answer
 *   `InvalidArgument` themselves.
 *
 * No transforms and no defaults: input and output types coincide and the services apply the
 * defaults.
 */
import { z } from 'zod';

import { errorDtoSchema, jsonValueSchema, type ApiEvents, type ApiMethods } from '@git-averse/api';
import { remoteCommandKinds } from '@git-averse/application';
import { parseRepoId, parseRepoPath } from '@git-averse/domain';

// --- primitives -------------------------------------------------------------------------------

/** True when `s` contains a control character (C0, DEL): never valid in names, URLs or paths. */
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

/** A remote name: bounded, no control characters, never an option. */
const remoteName = z
  .string()
  .min(1)
  .max(255)
  .refine((s) => !hasControl(s), 'control character in name')
  .refine((s) => !s.startsWith('-'), 'a name cannot start with a dash');

/** A branch, tag or full ref name (the service validates it fully). */
const refText = z
  .string()
  .min(1)
  .max(1024)
  .refine((s) => !hasControl(s), 'control character in name')
  .refine((s) => !s.startsWith('-'), 'a name cannot start with a dash');

/** A remote URL or local path: bounded, no control characters, never an option. */
const urlText = z
  .string()
  .min(1)
  .max(8192)
  .refine((s) => !hasControl(s), 'control character in URL')
  .refine((s) => !s.startsWith('-'), 'a URL cannot start with a dash');

/** An absolute path on the host (POSIX or Windows style): nothing resolves against the cwd. */
const absPath = z
  .string()
  .min(1)
  .max(4096)
  .refine((s) => !hasControl(s), 'control character in path')
  .refine((s) => parseRepoPath(s).ok, 'an absolute path is required');

const noNul = (s: string): boolean => !s.includes('\0');

const flag = z.boolean().optional();
const depthParam = z.number().int().min(1).max(2_147_483_647);
const outputText = z.string().max(100_000);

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

export const remoteSchema = z.object({
  name: z.string(),
  fetchUrl: z.string().nullable(),
  pushUrls: z.array(z.string()),
  fetchRefspecs: z.array(z.string()),
  credentialsInUrl: z.boolean(),
});
export type RemoteDto = z.infer<typeof remoteSchema>;

const removedRefSchema = z.object({ ref: z.string(), oid: z.string() });
const removedUpstreamSchema = z.object({ branch: z.string(), upstream: z.string() });

const removeResultSchema = z.object({
  remote: remoteSchema,
  url: z.string().nullable(),
  pushUrl: z.string().optional(),
  noTags: z.boolean(),
  refs: z.array(removedRefSchema),
  upstreams: z.array(removedUpstreamSchema),
});
export type RemoteRemoveResultDto = z.infer<typeof removeResultSchema>;

const setUrlResultSchema = z.object({
  remote: remoteSchema,
  previous: z.string().nullable().optional(),
});
export type RemoteSetUrlResultDto = z.infer<typeof setUrlResultSchema>;

const refChangeSchema = z.object({
  ref: z.string(),
  kind: z.enum(['created', 'updated', 'deleted']),
  from: z.string().nullable(),
  to: z.string().nullable(),
});
export type RefChangeDto = z.infer<typeof refChangeSchema>;

const remoteRefSchema = z.object({
  name: z.string(),
  oid: z.string(),
  peeled: z.string().optional(),
  symref: z.string().optional(),
});
export type RemoteRefDto = z.infer<typeof remoteRefSchema>;

const fetchValueSchema = z.object({
  remotes: z.union([z.literal('all'), z.array(z.string())]),
  updates: z.array(refChangeSchema),
});
export type FetchValueDto = z.infer<typeof fetchValueSchema>;

const pullValueSchema = z.object({
  branch: z.string(),
  upstream: z.string(),
  strategy: z.enum(['ffOnly', 'merge', 'rebase']),
  status: z.enum(['upToDate', 'fastForward', 'merged', 'rebased', 'conflicts']),
  before: z.string(),
  after: z.string(),
  fetched: z.array(refChangeSchema),
  conflicts: z.number().int().min(0),
  autostash: z.enum(['applied', 'conflicted']).optional(),
});
export type PullValueDto = z.infer<typeof pullValueSchema>;

const pushRefUpdateSchema = z.object({
  src: z.string().nullable(),
  dst: z.string(),
  status: z.enum(['fastForward', 'forced', 'created', 'deleted', 'upToDate', 'rejected']),
  summary: z.string(),
  rejection: z
    .enum(['staleInfo', 'nonFastForward', 'fetchFirst', 'alreadyExists', 'remoteRejected', 'other'])
    .optional(),
  reason: z.string().optional(),
});
export type PushRefUpdateDto = z.infer<typeof pushRefUpdateSchema>;

const pushValueSchema = z.object({
  remote: z.string(),
  branch: z.string(),
  remoteBranch: z.string(),
  updates: z.array(pushRefUpdateSchema),
  forced: z.boolean(),
  upstreamSet: z.boolean(),
});
export type PushValueDto = z.infer<typeof pushValueSchema>;

const pushRefsValueSchema = z.object({
  remote: z.string(),
  updates: z.array(pushRefUpdateSchema),
});
export type PushRefsValueDto = z.infer<typeof pushRefsValueSchema>;

const pushPlanSchema = z.object({
  remote: z.string(),
  branch: z.string(),
  remoteBranch: z.string(),
  force: z.union([z.literal('lease'), z.literal(false)]),
  expect: z.string().nullable().optional(),
  setUpstream: z.boolean(),
  followTags: z.boolean(),
  noVerify: z.boolean(),
});
export type PushPlanDto = z.infer<typeof pushPlanSchema>;

const proxySettingsSchema = z
  .object({
    url: z.string().min(1).max(2048).refine(noNul, 'NUL in URL').optional(),
    noProxy: z.string().max(4096).refine(noNul, 'NUL in list').optional(),
    caInfo: z.string().min(1).max(4096).refine(noNul, 'NUL in path').optional(),
  })
  .strict();
export type ProxySettingsDto = z.infer<typeof proxySettingsSchema>;

const stepOutcomeSchema = z.discriminatedUnion('status', [
  z.object({ name: z.string(), status: z.literal('ok'), value: commandResultOf(jsonValueSchema) }),
  z.object({ name: z.string(), status: z.literal('failed'), error: errorDtoSchema }),
  z.object({ name: z.string(), status: z.literal('skipped') }),
]);

const commitAndPushValueSchema = z.object({
  status: z.enum(['completed', 'partial']),
  steps: z.array(stepOutcomeSchema),
});
export type CommitAndPushDto = z.infer<typeof commitAndPushValueSchema>;

const credentialRequestSchema = z.object({
  requestId: z.string(),
  kind: z.enum(['username', 'password', 'passphrase', 'hostKey', 'other']),
  prompt: z.string(),
  url: z.string().optional(),
  host: z.string().optional(),
  username: z.string().optional(),
  keyPath: z.string().optional(),
  operation: z.string(),
  repoId: z.string().optional(),
  expiresAt: z.number(),
});
export type CredentialRequestDto = z.infer<typeof credentialRequestSchema>;

// --- parameters -------------------------------------------------------------------------------

const withRepo = <S extends z.ZodRawShape>(shape: S) =>
  z.object({ repoId: repoIdParam, ...shape }).strict();

const repoOnly = withRepo({});
const empty = z.object({}).strict();
const nothing = z.null();

const identityParam = z
  .object({ name: z.string().max(1024), email: z.string().min(1).max(1024) })
  .strict();

const commitParam = z
  .object({
    message: z.string().min(1).max(1_000_000).refine(noNul, 'NUL in message'),
    amend: flag,
    noVerify: flag,
    sign: flag,
    coAuthors: z.array(identityParam).max(100).optional(),
    allowEmpty: flag,
  })
  .strict();

const setUpstreamParam = z.union([
  z.boolean(),
  z.object({ remote: remoteName, branch: refText }).strict(),
]);

const pushShape = {
  branch: refText.optional(),
  force: z.union([z.literal('lease'), z.literal(false)]).optional(),
  expect: z
    .string()
    .max(1024)
    .refine((s) => !hasControl(s), 'control character in value')
    .nullable()
    .optional(),
  setUpstream: setUpstreamParam.optional(),
  followTags: flag,
  noVerify: flag,
} as const;

const cloneFilter = z.union([
  z.literal('blob:none'),
  z.literal('tree:0'),
  z.object({ blobLimitBytes: z.number().int().min(0).max(Number.MAX_SAFE_INTEGER) }).strict(),
]);

const answerParam = z.union([
  z
    .object({
      username: z
        .string()
        .max(1024)
        .refine((s) => !hasControl(s), 'control character in user name')
        .optional(),
      // The value is branded `Secret` by the handler; the refinement message never echoes it.
      password: z.string().max(8192).optional(),
      remember: z.enum(['session', 'never']).optional(),
    })
    .strict(),
  z.object({ accept: z.boolean() }).strict(),
  z.null(),
]);

const methodSchemas = {
  'remote.list': { params: repoOnly, result: z.object({ remotes: z.array(remoteSchema) }) },
  'remote.add': {
    params: withRepo({ name: remoteName, url: urlText, noTags: flag }),
    result: commandResultOf(remoteSchema),
  },
  'remote.remove': {
    params: withRepo({ name: remoteName }),
    result: commandResultOf(removeResultSchema),
  },
  'remote.rename': {
    params: withRepo({ from: remoteName, to: remoteName }),
    result: commandResultOf(remoteSchema),
  },
  'remote.setUrl': {
    params: withRepo({ name: remoteName, url: urlText, push: flag }),
    result: commandResultOf(setUrlResultSchema),
  },
  'remote.refs': {
    params: z
      .object({
        repoId: repoIdParam.optional(),
        remote: urlText,
        heads: flag,
        tags: flag,
        patterns: z.array(refText).max(1000).optional(),
      })
      .strict(),
    result: z.object({ refs: z.array(remoteRefSchema), head: z.string().nullable() }),
  },

  'fetch.run': {
    params: withRepo({
      remotes: z.union([z.literal('all'), z.array(remoteName).min(1).max(1000)]).optional(),
      prune: flag,
      pruneTags: flag,
      tags: flag,
      depth: depthParam.optional(),
      unshallow: flag,
      record: flag,
    }),
    result: commandResultOf(fetchValueSchema),
  },

  'autoFetch.configure': {
    params: withRepo({ intervalMin: z.number().min(0).max(60), immediate: flag }),
    result: nothing,
  },
  'autoFetch.status': {
    params: repoOnly,
    result: z.object({
      configured: z.boolean(),
      intervalMin: z.number().optional(),
      running: z.boolean().optional(),
      due: z.boolean().optional(),
      failures: z.number().int().optional(),
      nextAt: z.number().nullable().optional(),
      pauses: z.array(z.string()),
    }),
  },
  'autoFetch.pause': {
    params: z.object({ reason: z.string().min(1).max(256) }).strict(),
    result: z.object({ pauses: z.array(z.string()) }),
  },
  'autoFetch.resume': {
    params: z.object({ reason: z.string().min(1).max(256).optional() }).strict(),
    result: z.object({ pauses: z.array(z.string()) }),
  },

  'pull.run': {
    params: withRepo({
      mode: z.enum(['auto', 'ff-only', 'merge', 'rebase']).optional(),
      autostash: flag,
    }),
    result: commandResultOf(pullValueSchema),
  },

  'push.run': { params: withRepo(pushShape), result: commandResultOf(pushValueSchema) },
  'push.preview': { params: withRepo(pushShape), result: pushPlanSchema },
  'push.tags': {
    params: withRepo({
      remote: remoteName.optional(),
      tags: z.union([z.literal('all'), z.array(refText).min(1).max(100_000)]),
    }),
    result: commandResultOf(pushRefsValueSchema),
  },
  'push.deleteRefs': {
    params: withRepo({
      remote: remoteName,
      branches: z.array(refText).max(10_000).optional(),
      tags: z.array(refText).max(10_000).optional(),
    }),
    result: commandResultOf(pushRefsValueSchema),
  },
  'push.commitAndPush': {
    params: withRepo({ commit: commitParam, push: z.object(pushShape).strict().optional() }),
    result: commitAndPushValueSchema,
  },

  'clone.run': {
    params: z
      .object({
        url: urlText,
        dest: absPath,
        depth: depthParam.optional(),
        since: z.number().int().min(0).max(Number.MAX_SAFE_INTEGER).optional(),
        singleBranch: flag,
        branch: refText.optional(),
        filter: cloneFilter.optional(),
        sparsePaths: z
          .array(
            z
              .string()
              .min(1)
              .max(4096)
              .refine((s) => !hasControl(s), 'control character'),
          )
          .max(10_000)
          .optional(),
        recurseSubmodules: flag,
        bare: flag,
        noCheckout: flag,
        origin: remoteName.optional(),
        noTags: flag,
        lfsSkipSmudge: flag,
      })
      .strict(),
    result: z.object({
      path: z.string(),
      kinds: z.array(z.enum(['full', 'shallow', 'partial', 'sparse', 'bare'])),
    }),
  },

  'credential.respond': {
    params: z
      .object({
        requestId: z
          .string()
          .min(1)
          .max(128)
          .regex(/^[A-Za-z0-9_-]+$/),
        answer: answerParam,
      })
      .strict(),
    result: nothing,
  },
  'credential.pending': {
    params: empty,
    result: z.object({ requests: z.array(credentialRequestSchema) }),
  },
  'credential.remembered': { params: empty, result: z.object({ keys: z.array(z.string()) }) },
  'credential.forgetSession': {
    params: z.object({ host: z.string().min(1).max(1024).optional() }).strict(),
    result: nothing,
  },
  'credential.forgetAll': { params: empty, result: nothing },

  'proxy.get': { params: empty, result: z.object({ settings: proxySettingsSchema.nullable() }) },
  'proxy.set': {
    params: z.object({ settings: proxySettingsSchema.nullable() }).strict(),
    result: nothing,
  },
  'proxy.readConfig': {
    params: repoOnly,
    result: z.object({ proxy: z.string().nullable(), caInfo: z.string().nullable() }),
  },
  'proxy.writeConfig': {
    params: withRepo({
      proxy: z.string().min(1).max(2048).refine(noNul, 'NUL in URL').nullable().optional(),
      caInfo: z.string().min(1).max(4096).refine(noNul, 'NUL in path').nullable().optional(),
      scope: z.enum(['global', 'local']),
    }),
    result: nothing,
  },

  'lfs.status': {
    params: repoOnly,
    result: z.object({
      installed: z.boolean(),
      tracked: z.boolean(),
      patterns: z.array(z.string()),
    }),
  },
  'lfs.track': {
    params: withRepo({
      patterns: z
        .array(
          z
            .string()
            .min(1)
            .max(4096)
            .refine((s) => !hasControl(s), 'control character'),
        )
        .min(1)
        .max(1000),
    }),
    result: z.object({ added: z.array(z.string()) }),
  },
  'lfs.untrack': {
    params: withRepo({
      patterns: z
        .array(
          z
            .string()
            .min(1)
            .max(4096)
            .refine((s) => !hasControl(s), 'control character'),
        )
        .min(1)
        .max(1000),
    }),
    result: z.object({ removed: z.array(z.string()) }),
  },
} as const;

// --- events -----------------------------------------------------------------------------------

const progressEventSchema = z.discriminatedUnion('kind', [
  z.object({
    kind: z.literal('progress'),
    opId: z.string(),
    operation: z.string(),
    repoId: z.string().optional(),
    source: z.enum(['local', 'remote']),
    phase: z.string(),
    title: z.string(),
    current: z.number(),
    total: z.number().nullable(),
    percent: z.number().nullable(),
    bytes: z.number().nullable(),
    bytesPerSecond: z.number().nullable(),
    done: z.boolean(),
  }),
  z.object({
    kind: z.literal('message'),
    opId: z.string(),
    operation: z.string(),
    repoId: z.string().optional(),
    source: z.enum(['local', 'remote']),
    text: outputText,
  }),
]);

const eventSchemas = {
  'network.progress': progressEventSchema,
  'credential.requested': credentialRequestSchema,
  'credential.resolved': z.object({
    requestId: z.string(),
    outcome: z.enum(['answered', 'declined', 'timedOut', 'cancelled']),
  }),
  'autoFetch.started': z.object({ repoId: z.string() }),
  'autoFetch.finished': z.object({ repoId: z.string(), updates: z.number().int().min(0) }),
  'autoFetch.failed': z.object({
    repoId: z.string(),
    error: errorDtoSchema,
    retryInMs: z.number(),
  }),
} as const;

/** All wire schemas of the group. */
export const remoteSchemas = { methods: methodSchemas, events: eventSchemas } as const;

export type RemoteMethodName = keyof typeof methodSchemas;
export type RemoteEventName = keyof typeof eventSchemas;

/** Parameter and result types of the group's methods. */
export type RemoteMethods = {
  [K in RemoteMethodName]: {
    params: z.infer<(typeof methodSchemas)[K]['params']>;
    result: z.infer<(typeof methodSchemas)[K]['result']>;
  };
};

/** Payload types of the group's events. */
export type RemoteEvents = { [K in RemoteEventName]: z.infer<(typeof eventSchemas)[K]> };

/** The method table of a client of the read and remote groups together. */
export type RemoteCoreMethods = ApiMethods & RemoteMethods;

/** The event table of a client of the read and remote groups together. */
export type RemoteCoreEvents = ApiEvents & RemoteEvents;

/** The remote command kinds (from the application module), for the coverage map. */
export { remoteCommandKinds };
