/**
 * Wire schemas of the hosting method group: parameters and results of every method and the
 * payloads of the events. zod is the single source of the wire types.
 *
 * Two layers of validation, on purpose (like `api-local` and `api-remote`):
 * - these schemas check shapes, limits and cheap syntax (control characters, whitespace in
 *   tokens, URLs with embedded credentials, lengths), so a bad request fails at the boundary;
 * - the services re-validate semantics (branch names, numbers, titles, base URLs) and answer
 *   `InvalidArgument` themselves.
 *
 * No transforms and no defaults: input and output types coincide and the services apply the
 * defaults. Tokens are plain strings on the wire (`hosting.account.connect`) and are branded
 * `Secret` by the handler; no result or event schema has a field that could carry one.
 */
import { z } from 'zod';

import { type ApiEvents, type ApiMethods } from '@git-averse/api';
import { parseRepoId } from '@git-averse/domain';

// --- primitives -------------------------------------------------------------------------------

/** True when `s` contains a control character (C0, DEL): never valid in names, URLs or tokens. */
export function hasControl(s: string): boolean {
  for (let i = 0; i < s.length; i++) {
    const c = s.charCodeAt(i);
    if (c < 0x20 || c === 0x7f) return true;
  }
  return false;
}

/** True when `s` has a control character other than tab, LF and CR (free text may span lines). */
function hasBadControl(s: string): boolean {
  for (let i = 0; i < s.length; i++) {
    const c = s.charCodeAt(i);
    if ((c < 0x20 && c !== 0x09 && c !== 0x0a && c !== 0x0d) || c === 0x7f) return true;
  }
  return false;
}

/** Largest text of a pull request or issue body (characters). */
export const maxBodyChars = 1_000_000;
/** Largest diff the group returns inline (characters); longer diffs are cut and flagged. */
export const maxDiffChars = 8_000_000;
/** Most items of a label, assignee or reviewer list. */
export const maxListItems = 100;

/** A repository id as issued by `repos.open`. */
export const repoIdParam = z
  .string()
  .min(1)
  .max(4096)
  .refine((s) => parseRepoId(s).ok, 'invalid repository id');

/** A short single-line text without control characters. */
const line = (max: number) =>
  z
    .string()
    .min(1)
    .max(max)
    .refine((s) => !hasControl(s), 'control character in text');

/** A name that a command line or URL path would take for an option when it starts with `-`. */
const noDash = (s: string): boolean => !s.startsWith('-');

const providerId = z
  .string()
  .min(1)
  .max(64)
  .regex(/^[A-Za-z][A-Za-z0-9_-]*$/, 'invalid provider id');

const accountIdParam = line(512);

/** A host name with optional port or an IPv6 literal; never a URL, path or credentials. */
const hostParam = z
  .string()
  .min(1)
  .max(255)
  .regex(/^[A-Za-z0-9._:[\]-]+$/, 'invalid host');

/** An http(s) base URL of a self-hosted instance, without embedded credentials. */
const baseUrlParam = z
  .string()
  .min(1)
  .max(2048)
  .refine((s) => !hasControl(s) && !/\s/.test(s), 'whitespace in URL')
  .refine((s) => {
    try {
      const u = new URL(s);
      return (
        (u.protocol === 'https:' || u.protocol === 'http:') &&
        u.username === '' &&
        u.password === ''
      );
    } catch {
      return false;
    }
  }, 'an http(s) URL without credentials is required');

/** An access token: printable, no whitespace, at least 8 characters (shorter would mask text). */
const tokenParam = z
  .string()
  .min(8)
  .max(4096)
  .refine((s) => !hasControl(s) && !/\s/.test(s), 'whitespace or control character in token');

/** A user, organisation, group path or project key. */
const ownerName = line(512);

/** A repository name on the provider (no path separators). */
const repoName = line(255).refine((s) => !/[/\\]/.test(s) && s !== '.' && s !== '..', 'bad name');

/** A login or user handle. */
const login = line(255);

/** A branch name or ref (the services validate it fully). */
const refText = line(1024).refine(noDash, 'a name cannot start with a dash');

/** A git remote name. */
const remoteName = line(255).refine(noDash, 'a name cannot start with a dash');

/** Free text (titles, descriptions): control characters other than tab and line breaks refused. */
const freeText = (max: number) =>
  z
    .string()
    .max(max)
    .refine((s) => !hasBadControl(s), 'control character in text');

const titleText = freeText(1024);
const bodyText = freeText(maxBodyChars);
const searchText = freeText(1024);

const labelList = z.array(line(255)).max(maxListItems);
const loginList = z.array(login).max(maxListItems);

const issueNumber = z.number().int().min(1).max(Number.MAX_SAFE_INTEGER);
const cursor = line(2048);
const perPage = z.number().int().min(1).max(100);

const pageParams = { cursor: cursor.optional(), perPage: perPage.optional() };

const optionalRemote = { remote: remoteName.optional() };

/** `{ repoId, ...rest }`. */
const withRepo = <S extends z.ZodRawShape>(shape: S) => z.object({ repoId: repoIdParam, ...shape });

const repoOnly = z.object({ repoId: repoIdParam });
const noParams = z.object({});

/** `{ accountId, owner, name }`: a repository on the account's host. */
const accountRepo = {
  accountId: accountIdParam,
  owner: ownerName,
  name: repoName,
};

// --- shared records ---------------------------------------------------------------------------

const userSchema = z.object({
  login: z.string(),
  name: z.string().optional(),
  avatarUrl: z.string().optional(),
});
export type HostedUserDto = z.infer<typeof userSchema>;

const repoIdSchema = z.object({ host: z.string(), owner: z.string(), name: z.string() });
export type HostedRepoIdDto = z.infer<typeof repoIdSchema>;

const hostedRepoSchema = z.object({
  id: repoIdSchema,
  description: z.string(),
  private: z.boolean(),
  fork: z.boolean(),
  parent: repoIdSchema.nullable(),
  defaultBranch: z.string().nullable(),
  webUrl: z.string(),
  httpsCloneUrl: z.string(),
  sshCloneUrl: z.string().nullable(),
  updatedAt: z.number(),
});
export type HostedRepoDto = z.infer<typeof hostedRepoSchema>;

const pageOf = <T extends z.ZodTypeAny>(item: T) =>
  z.object({ items: z.array(item), nextCursor: z.string().nullable() });

const ciState = z.enum(['success', 'failure', 'pending', 'error', 'none']);
const ciStatusSchema = z.object({
  sha: z.string(),
  state: ciState,
  checks: z.array(
    z.object({
      name: z.string(),
      state: ciState,
      url: z.string().nullable(),
      description: z.string().optional(),
    }),
  ),
  url: z.string().nullable(),
});
export type HostedCiStatusDto = z.infer<typeof ciStatusSchema>;

const prSideSchema = z.object({
  ref: z.string(),
  sha: z.string(),
  repo: repoIdSchema.nullable(),
  cloneUrl: z.string().nullable(),
});

const pullRequestSchema = z.object({
  number: z.number(),
  title: z.string(),
  body: z.string(),
  state: z.enum(['open', 'closed', 'merged']),
  draft: z.boolean(),
  author: userSchema,
  webUrl: z.string(),
  head: prSideSchema,
  base: prSideSchema,
  checkoutRef: z.string().optional(),
  labels: z.array(z.string()),
  assignees: z.array(userSchema),
  reviewers: z.array(userSchema),
  reviewState: z.enum(['approved', 'changesRequested', 'reviewRequired', 'none']),
  mergeable: z.boolean().nullable(),
  createdAt: z.number(),
  updatedAt: z.number(),
  mergedAt: z.number().nullable(),
});
export type HostedPullRequestDto = z.infer<typeof pullRequestSchema>;

const issueSchema = z.object({
  number: z.number(),
  key: z.string(),
  title: z.string(),
  body: z.string(),
  state: z.enum(['open', 'closed']),
  author: userSchema,
  webUrl: z.string(),
  labels: z.array(z.string()),
  assignees: z.array(userSchema),
  createdAt: z.number(),
  updatedAt: z.number(),
});
export type HostedIssueDto = z.infer<typeof issueSchema>;

/** A connected account: never a token. */
export const accountSchema = z.object({
  id: z.string(),
  providerId: z.string(),
  host: z.string(),
  baseUrl: z.string().optional(),
  login: z.string(),
  displayName: z.string().optional(),
  avatarUrl: z.string().optional(),
  auth: z.enum(['oauth', 'pat']),
  scopes: z.array(z.string()),
  owners: z.array(z.string()),
  isDefault: z.boolean(),
  addedAt: z.number(),
});
export type HostingAccountDto = z.infer<typeof accountSchema>;

const flowInfoSchema = z.discriminatedUnion('kind', [
  z.object({
    kind: z.literal('pkce'),
    flowId: z.string(),
    providerId: z.string(),
    host: z.string(),
    authorizeUrl: z.string(),
    expiresAt: z.number(),
  }),
  z.object({
    kind: z.literal('device'),
    flowId: z.string(),
    providerId: z.string(),
    host: z.string(),
    userCode: z.string(),
    verificationUri: z.string(),
    verificationUriComplete: z.string().optional(),
    expiresAt: z.number(),
  }),
]);
export type OAuthFlowInfoDto = z.infer<typeof flowInfoSchema>;

const hostedRemoteSchema = z.object({
  remote: z.string(),
  url: z.string(),
  providerId: z.string(),
  repo: repoIdSchema,
  /** The matched account's id; `null`: anonymous access. */
  accountId: z.string().nullable(),
});
export type HostedRemoteDto = z.infer<typeof hostedRemoteSchema>;

const trackerConfigSchema = z.discriminatedUnion('kind', [
  z.object({ kind: z.literal('remote'), remote: remoteName.optional() }),
  z.object({
    kind: z.literal('repository'),
    providerId,
    host: hostParam,
    owner: ownerName,
    name: repoName,
  }),
  z.object({ kind: z.literal('none') }),
]);
export type TrackerConfigDto = z.infer<typeof trackerConfigSchema>;

const issueLinkSchema = z.object({
  providerId: z.string(),
  host: z.string(),
  owner: z.string(),
  name: z.string(),
  number: z.number(),
  key: z.string(),
  title: z.string(),
  webUrl: z.string(),
});
export type IssueLinkDto = z.infer<typeof issueLinkSchema>;

const checkoutPolicy = z.enum(['refuse', 'autostash', 'force']);

const checkoutResultSchema = z.object({
  pullRequest: pullRequestSchema,
  branch: z.string(),
  remote: z.string(),
  addedRemote: z.boolean(),
  reusedBranch: z.boolean(),
  tracking: z.boolean(),
  startPoint: z.string(),
  worktreePath: z.string().optional(),
  journalEntryIds: z.array(z.string()),
});
export type PullRequestCheckoutDto = z.infer<typeof checkoutResultSchema>;

const decorationsSchema = z.object({
  providerId: z.string(),
  partial: z.boolean(),
  entries: z.array(
    z.object({ remote: z.string(), branch: z.string(), pullRequest: pullRequestSchema }),
  ),
  ci: z.record(ciStatusSchema),
  issueLinks: z.record(issueLinkSchema),
});
export type DecorationsDto = z.infer<typeof decorationsSchema>;

// --- methods ----------------------------------------------------------------------------------

const prListParams = withRepo({
  ...optionalRemote,
  state: z.enum(['open', 'closed', 'merged', 'all']).optional(),
  filter: z.enum(['all', 'mine', 'reviewRequested', 'assigned']).optional(),
  author: login.optional(),
  assignee: login.optional(),
  reviewer: login.optional(),
  head: refText.optional(),
  base: refText.optional(),
  search: searchText.optional(),
  ...pageParams,
});

const issueListParams = withRepo({
  state: z.enum(['open', 'closed', 'all']).optional(),
  assignee: login.optional(),
  author: login.optional(),
  labels: labelList.optional(),
  search: searchText.optional(),
  ...pageParams,
});

const branchNameOptions = {
  template: line(512).optional(),
  maxLength: z.number().int().min(8).max(255).optional(),
  lowercase: z.boolean().optional(),
  separator: z.enum(['-', '_', '.']).optional(),
};

const methodSchemas = {
  // --- providers and accounts (F-102, F-103, F-111) ---
  'hosting.provider.list': {
    params: noParams,
    result: z.object({
      providers: z.array(
        z.object({
          id: z.string(),
          displayName: z.string(),
          defaultHosts: z.array(z.string()),
          /** Whether the provider can sign in with OAuth on its default host. */
          oauth: z.boolean(),
        }),
      ),
    }),
  },
  'hosting.account.list': {
    params: noParams,
    result: z.object({ accounts: z.array(accountSchema) }),
  },
  'hosting.account.connect': {
    params: z.object({
      providerId,
      host: hostParam.optional(),
      baseUrl: baseUrlParam.optional(),
      token: tokenParam,
      scopes: z.array(line(255)).max(100).optional(),
      owners: z.array(ownerName).max(100).optional(),
      makeDefault: z.boolean().optional(),
    }),
    result: z.object({ account: accountSchema }),
  },
  'hosting.account.update': {
    params: z.object({
      accountId: accountIdParam,
      owners: z.array(ownerName).max(100).optional(),
      displayName: line(255).optional(),
    }),
    result: z.object({ account: accountSchema }),
  },
  'hosting.account.setDefault': {
    params: z.object({ accountId: accountIdParam }),
    result: z.object({ account: accountSchema }),
  },
  'hosting.account.disconnect': {
    params: z.object({ accountId: accountIdParam }),
    result: z.null(),
  },
  'hosting.account.user': {
    params: z.object({ accountId: accountIdParam }),
    result: z.object({ user: userSchema }),
  },

  // --- OAuth (F-102, F-103); the outcome arrives as oauth.* events ---
  'hosting.oauth.start': {
    params: z.object({
      providerId,
      host: hostParam.optional(),
      baseUrl: baseUrlParam.optional(),
      flow: z.enum(['pkce', 'device', 'auto']).optional(),
      owners: z.array(ownerName).max(100).optional(),
      makeDefault: z.boolean().optional(),
    }),
    result: z.object({ flow: flowInfoSchema }),
  },
  'hosting.oauth.cancel': {
    params: z.object({ flowId: line(256) }),
    result: z.object({ cancelled: z.boolean() }),
  },
  'hosting.oauth.active': {
    params: noParams,
    result: z.object({ flows: z.array(flowInfoSchema) }),
  },

  // --- repositories of an account (F-102, F-103, F-112) ---
  'hosting.repo.list': {
    params: z.object({
      accountId: accountIdParam,
      affiliation: z.enum(['mine', 'member']).optional(),
      owner: ownerName.optional(),
      search: searchText.optional(),
      ...pageParams,
    }),
    result: pageOf(hostedRepoSchema),
  },
  'hosting.repo.get': {
    params: z.object(accountRepo),
    result: z.object({ repo: hostedRepoSchema }),
  },
  'hosting.repo.create': {
    params: z.object({
      accountId: accountIdParam,
      name: repoName,
      owner: ownerName.optional(),
      description: freeText(4096).optional(),
      private: z.boolean(),
      initialize: z.boolean().optional(),
    }),
    result: z.object({ repo: hostedRepoSchema }),
  },
  'hosting.fork.list': {
    params: z.object({ ...accountRepo, ...pageParams }),
    result: pageOf(hostedRepoSchema),
  },
  'hosting.fork.create': {
    params: z.object({
      ...accountRepo,
      forkOwner: ownerName.optional(),
      forkName: repoName.optional(),
    }),
    result: z.object({ repo: hostedRepoSchema }),
  },
  'hosting.sshKey.upload': {
    params: z.object({
      accountId: accountIdParam,
      title: line(255),
      publicKey: z
        .string()
        .min(1)
        .max(16_384)
        .regex(/^[A-Za-z0-9@._-]+ [A-Za-z0-9+/=]+( .*)?$/, 'an OpenSSH public key is required')
        .refine((s) => !hasControl(s), 'an OpenSSH public key is on one line'),
    }),
    result: z.object({ id: z.string(), title: z.string() }),
  },

  // --- hosted remotes of a repository ---
  'hosting.remote.list': {
    params: repoOnly,
    result: z.object({ remotes: z.array(hostedRemoteSchema) }),
  },

  // --- pull requests (F-104, F-105, F-106, F-113, F-114, F-115, F-116) ---
  'hosting.pull.list': { params: prListParams, result: pageOf(pullRequestSchema) },
  'hosting.pull.get': {
    params: withRepo({ number: issueNumber, ...optionalRemote }),
    result: z.object({ pullRequest: pullRequestSchema }),
  },
  'hosting.pull.forBranch': {
    params: withRepo({ branch: refText }),
    result: z.object({ pullRequest: pullRequestSchema.nullable() }),
  },
  'hosting.pull.templates': {
    params: repoOnly,
    result: z.object({
      templates: z.array(z.object({ name: z.string(), body: z.string() })),
    }),
  },
  'hosting.pull.create': {
    params: withRepo({
      title: titleText,
      body: bodyText.optional(),
      template: line(255).optional(),
      branch: refText,
      headRemote: remoteName.optional(),
      base: refText.optional(),
      draft: z.boolean().optional(),
      reviewers: loginList.optional(),
      assignees: loginList.optional(),
      labels: labelList.optional(),
      ...optionalRemote,
    }),
    result: z.object({ pullRequest: pullRequestSchema }),
  },
  'hosting.pull.merge': {
    params: withRepo({
      number: issueNumber,
      method: z.enum(['merge', 'squash', 'rebase']),
      expectedHeadSha: z
        .string()
        .regex(/^(?:[0-9a-fA-F]{40}|[0-9a-fA-F]{64})$/, 'a full object id is required')
        .optional(),
      title: titleText.optional(),
      message: bodyText.optional(),
      deleteBranch: z.boolean().optional(),
    }),
    result: z.object({ merged: z.boolean(), sha: z.string().nullable() }),
  },
  'hosting.pull.review': {
    params: withRepo({
      number: issueNumber,
      event: z.enum(['approve', 'requestChanges', 'comment']),
      body: bodyText,
      comments: z
        .array(
          z.object({
            path: line(4096),
            line: z.number().int().min(1).max(Number.MAX_SAFE_INTEGER),
            side: z.enum(['left', 'right']),
            body: bodyText,
            suggestion: bodyText.optional(),
          }),
        )
        .max(500),
    }),
    result: z.object({
      id: z.string(),
      state: z.enum(['approve', 'requestChanges', 'comment']),
      webUrl: z.string().nullable(),
    }),
  },
  'hosting.pull.diff': {
    params: withRepo({ number: issueNumber }),
    result: z.object({ diff: z.string(), truncated: z.boolean() }),
  },
  'hosting.pull.checkout': {
    params: withRepo({
      number: issueNumber,
      mode: z.enum(['branch', 'worktree']).optional(),
      worktreePath: line(4096).optional(),
      branchName: refText.optional(),
      policy: checkoutPolicy.optional(),
      ...optionalRemote,
    }),
    result: z.object({
      opId: z.string(),
      journalEntryIds: z.array(z.string()),
      checkout: checkoutResultSchema,
    }),
  },

  // --- CI (F-119) and decorations ---
  'hosting.ci.status': {
    params: withRepo({ ref: refText, ...optionalRemote }),
    result: z.object({ status: ciStatusSchema }),
  },
  'hosting.decorations.refresh': {
    params: repoOnly,
    result: decorationsSchema,
  },
  'hosting.decorations.get': { params: repoOnly, result: decorationsSchema },

  // --- issue tracker (F-123, F-125) ---
  'hosting.tracker.get': {
    params: repoOnly,
    result: z.object({
      config: trackerConfigSchema,
      source: z.enum(['repository', 'global', 'default']),
    }),
  },
  'hosting.tracker.set': {
    params: z.object({
      /** Absent: the setting applies to every repository. */
      repoId: repoIdParam.optional(),
      config: trackerConfigSchema,
    }),
    result: z.null(),
  },
  'hosting.tracker.clear': { params: repoOnly, result: z.null() },
  'hosting.issue.list': { params: issueListParams, result: pageOf(issueSchema) },
  'hosting.issue.get': {
    params: withRepo({ number: issueNumber }),
    result: z.object({ issue: issueSchema }),
  },
  'hosting.issue.create': {
    params: withRepo({
      title: titleText,
      body: bodyText.optional(),
      labels: labelList.optional(),
      assignees: loginList.optional(),
    }),
    result: z.object({ issue: issueSchema }),
  },
  'hosting.issue.update': {
    params: withRepo({
      number: issueNumber,
      title: titleText.optional(),
      body: bodyText.optional(),
      state: z.enum(['open', 'closed']).optional(),
      labels: labelList.optional(),
      assignees: loginList.optional(),
    }),
    result: z.object({ issue: issueSchema }),
  },
  'hosting.issue.branchName': {
    params: withRepo({ number: issueNumber, ...branchNameOptions }),
    result: z.object({ name: z.string() }),
  },
  'hosting.issue.createBranch': {
    params: withRepo({
      number: issueNumber,
      name: refText.optional(),
      startPoint: refText.optional(),
      checkout: checkoutPolicy.optional(),
      ...branchNameOptions,
    }),
    result: z.object({
      opId: z.string(),
      journalEntryId: z.string().optional(),
      branch: z.string(),
      linked: z.boolean(),
      issue: issueSchema,
    }),
  },
} as const;

// --- events -----------------------------------------------------------------------------------

const eventSchemas = {
  'oauth.started': z.object({ info: flowInfoSchema }),
  'oauth.completed': z.object({ flowId: z.string(), accountId: z.string() }),
  'oauth.failed': z.object({
    flowId: z.string(),
    code: z.string(),
    reason: z.string().optional(),
  }),
  'account.connected': z.object({ account: accountSchema }),
  'account.updated': z.object({ account: accountSchema }),
  'account.disconnected': z.object({
    id: z.string(),
    providerId: z.string(),
    host: z.string(),
  }),
  'circuit.opened': z.object({ name: z.string(), retryAt: z.number(), reason: z.string() }),
  'circuit.halfOpened': z.object({ name: z.string() }),
  'circuit.closed': z.object({ name: z.string() }),
} as const;

/** All wire schemas of the group. */
export const hostingSchemas = { methods: methodSchemas, events: eventSchemas } as const;

export type HostingMethodName = keyof typeof methodSchemas;
export type HostingEventName = keyof typeof eventSchemas;

/** Parameter and result types of the group's methods. */
export type HostingMethods = {
  [K in HostingMethodName]: {
    params: z.infer<(typeof methodSchemas)[K]['params']>;
    result: z.infer<(typeof methodSchemas)[K]['result']>;
  };
};

/** Payload types of the group's events. */
export type HostingEvents = { [K in HostingEventName]: z.infer<(typeof eventSchemas)[K]> };

/** The method table of a client of the read and hosting groups together. */
export type HostingCoreMethods = ApiMethods & HostingMethods;

/** The event table of a client of the read and hosting groups together. */
export type HostingCoreEvents = ApiEvents & HostingEvents;
