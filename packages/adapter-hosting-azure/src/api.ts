/**
 * Shared plumbing of the Azure DevOps provider: call scopes (deadline + cancellation), location
 * resolution, JSON helpers, paging cursors and the lookups several features need (current user,
 * collection id, project ids, identity resolution).
 */
import {
  AppError,
  abortReason,
  err,
  linkSignals,
  ok,
  timeoutSignal,
  type AsyncResult,
  type CallOptions,
  type Result,
} from '@git-averse/kernel';

import type {
  HostedPageQuery,
  HostedRepoId,
  HostedUser,
  ProviderContext,
} from './hosting-types.js';
import { asObject, obj, objects, str, type JsonObject } from './json.js';
import { mapUser, type MapEnv } from './mappers.js';
import {
  isAzureCloudHost,
  locate,
  normalizeHostName,
  trimBase,
  azureHost,
  type AzureLocation,
} from './remote-path.js';
import {
  AzureTransport,
  type AzureReply,
  type AzureRequest,
  type RetryPolicy,
} from './transport.js';

/** Pages a continuation-token listing may span before it is cut off. */
export const maxContinuationPages = 50;
/** Items a continuation-token listing may collect before it is cut off. */
export const maxContinuationItems = 10_000;

/** Largest page the port allows. */
export const maxPerPage = 100;
/** Page size when the caller does not say. */
export const defaultPerPage = 30;

const guidPattern = /^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/i;

/** Whether `s` is a GUID (Azure identity and repository ids). */
export function isGuid(s: string): boolean {
  return guidPattern.test(s);
}

/** Clamps a requested page size to 1..100 (default 30). */
export function clampPerPage(perPage: number | undefined): number {
  if (perPage === undefined || !Number.isFinite(perPage)) return defaultPerPage;
  return Math.min(maxPerPage, Math.max(1, Math.trunc(perPage)));
}

/** Encodes an offset cursor (`skip:<n>`), opaque to callers. */
export function encodeSkip(n: number): string {
  return `skip:${n}`;
}

/** Decodes a cursor made by {@link encodeSkip}; Err `InvalidArgument` for anything else. */
export function decodeSkip(cursor: string | undefined): Result<number> {
  if (cursor === undefined || cursor === '') return ok(0);
  const m = /^skip:(\d{1,9})$/.exec(cursor);
  if (m?.[1] === undefined)
    return err(invalid('hosting.azure.cursor', 'The page cursor is not valid.', { cursor }));
  return ok(Number(m[1]));
}

/** Slices an in-memory list into one page with an offset cursor. */
export function sliceByCursor<T>(
  all: readonly T[],
  q: HostedPageQuery,
): Result<{ items: readonly T[]; nextCursor: string | null }> {
  const skip = decodeSkip(q.cursor);
  if (!skip.ok) return skip;
  const perPage = clampPerPage(q.perPage);
  const items = all.slice(skip.value, skip.value + perPage);
  const next = skip.value + perPage;
  return ok({ items, nextCursor: next < all.length ? encodeSkip(next) : null });
}

/** `InvalidArgument` with a message key and details. */
export function invalid(
  key: string,
  fallback: string,
  details: Record<string, unknown> = {},
): AppError {
  return AppError.create({ code: 'InvalidArgument', message: { key, fallback }, details });
}

/** `PreconditionFailed` with a machine-readable `reason`. */
export function precondition(
  reason: string,
  fallback: string,
  details: Record<string, unknown> = {},
): AppError {
  return AppError.create({
    code: 'PreconditionFailed',
    message: { key: `hosting.azure.${reason}`, fallback },
    details: { reason, ...details },
  });
}

/** `Unsupported` naming the missing feature. */
export function unsupported(feature: string, fallback: string): AppError {
  return AppError.create({
    code: 'Unsupported',
    message: { key: 'hosting.azure.unsupported', fallback },
    details: { feature },
  });
}

/** `ParseError` for a response that does not have the documented shape. */
export function badResponse(what: string): AppError {
  return AppError.create({
    code: 'ParseError',
    message: {
      key: 'hosting.azure.badResponse',
      fallback: 'Azure DevOps returned an unexpected response ({what}).',
      params: { what },
    },
  });
}

/** `NotFound` for something the response proves does not exist. */
export function notFound(what: string): AppError {
  return AppError.create({
    code: 'NotFound',
    message: { key: 'hosting.azure.notFound', fallback: '{what} was not found.', params: { what } },
    details: { what },
  });
}

/** What `connectionData` tells about the caller and the collection. */
export interface Connection {
  readonly userId: string;
  readonly user: HostedUser;
  readonly instanceId: string;
}

/** Reads `signal.aborted` without the narrowing TypeScript keeps from an earlier check. */
function isAborted(signal: AbortSignal): boolean {
  return signal.aborted;
}

/** The provider's shared state; one per connection. */
export class AzureApi {
  readonly transport: AzureTransport;
  readonly ctx: ProviderContext;
  /** API root: `baseUrl` of a self-hosted server, `https://dev.azure.com` otherwise. */
  readonly root: string;
  readonly env: MapEnv;
  readonly cloud: boolean;
  readonly #me = new Map<string, Connection>();

  constructor(ctx: ProviderContext, retry?: RetryPolicy) {
    this.ctx = ctx;
    this.cloud = isAzureCloudHost(ctx.host) && ctx.baseUrl === undefined;
    this.root = trimBase(ctx.baseUrl ?? `https://${azureHost}`);
    this.env = {
      host: isAzureCloudHost(ctx.host) ? azureHost : normalizeHostName(ctx.host),
      root: this.root,
    };
    this.transport = new AzureTransport({
      http: ctx.http,
      clock: ctx.clock,
      logger: ctx.logger,
      token: (o) => ctx.token(o),
      ...(retry === undefined ? {} : { retry }),
    });
  }

  /**
   * Runs `fn` under one deadline and cancellation scope: `o.timeoutMs` and `o.signal` are linked
   * once, so retries and multi-step operations share the budget.
   */
  async scope<T>(
    o: CallOptions | undefined,
    fn: (o: CallOptions) => AsyncResult<T>,
  ): AsyncResult<T> {
    const timer =
      o?.timeoutMs === undefined ? undefined : timeoutSignal(this.ctx.clock, o.timeoutMs);
    const link = linkSignals(o?.signal, timer?.signal);
    try {
      const inner: CallOptions = {
        signal: link.signal,
        ...(o?.priority === undefined ? {} : { priority: o.priority }),
        ...(o?.correlationId === undefined ? {} : { correlationId: o.correlationId }),
      };
      if (link.signal.aborted) return err(abortReason(link.signal));
      const r = await fn(inner);
      if (!r.ok && isAborted(link.signal)) return err(abortReason(link.signal));
      return r;
    } finally {
      link.release();
      timer?.release();
    }
  }

  /** The location of `id`, or `InvalidArgument` when the owner is not `<org>/<project>`. */
  loc(id: HostedRepoId): Result<AzureLocation> {
    const l = locate(id, this.root);
    if (l === undefined) {
      return err(
        invalid(
          'hosting.azure.owner',
          'An Azure DevOps repository owner must be "<organization>/<project>".',
          {
            owner: id.owner,
          },
        ),
      );
    }
    return ok(l);
  }

  /** Performs a request. */
  send(req: AzureRequest, o?: CallOptions): AsyncResult<AzureReply> {
    return this.transport.request(req, o);
  }

  /** Performs a request and parses a JSON object body; `ParseError` otherwise. */
  async object(req: AzureRequest, o?: CallOptions): AsyncResult<JsonObject> {
    const r = await this.transport.request(req, o);
    if (!r.ok) return r;
    const body = asObject(r.value.json());
    return body === undefined
      ? err(badResponse(`${req.method} ${new URL(req.url).pathname}`))
      : ok(body);
  }

  /**
   * Collects the `value` array of a GET listing that Azure pages with continuation tokens: the
   * next token comes in the `x-ms-continuationtoken` header (or a `continuationToken` body field)
   * and goes back as the `continuationToken` query parameter. Bounded by
   * {@link maxContinuationPages} and {@link maxContinuationItems}; a repeated token ends the walk.
   */
  async values(req: AzureRequest, o?: CallOptions): AsyncResult<readonly JsonObject[]> {
    const out: JsonObject[] = [];
    const seen = new Set<string>();
    let token: string | undefined;
    for (let page = 0; ; page++) {
      const r = await this.transport.request(
        {
          ...req,
          query: { ...req.query, ...(token === undefined ? {} : { continuationToken: token }) },
        },
        o,
      );
      if (!r.ok) return r;
      const body = asObject(r.value.json());
      if (body === undefined) return err(badResponse(`${req.method} ${new URL(req.url).pathname}`));
      for (const e of objects(body, 'value')) out.push(e);
      const next = r.value.headers['x-ms-continuationtoken'] ?? str(body, 'continuationToken');
      if (next === undefined || next === '' || seen.has(next)) break;
      if (page + 1 >= maxContinuationPages || out.length >= maxContinuationItems) {
        this.ctx.logger.warn('azure.paging.truncated', { pages: page + 1, items: out.length });
        break;
      }
      seen.add(next);
      token = next;
    }
    return ok(out.length > maxContinuationItems ? out.slice(0, maxContinuationItems) : out);
  }

  /** The caller's identity and the collection's instance id (cached per collection URL). */
  async connection(collectionUrl: string, o?: CallOptions): AsyncResult<Connection> {
    const cached = this.#me.get(collectionUrl);
    if (cached !== undefined) return ok(cached);
    const t = await this.transport.hasToken(o);
    if (!t.ok) return t;
    if (!t.value) {
      return err(
        AppError.create({
          code: 'AuthFailed',
          message: {
            key: 'hosting.azure.anonymous',
            fallback: 'Azure DevOps needs a personal access token or sign-in.',
          },
        }),
      );
    }
    const r = await this.object(
      { method: 'GET', url: `${collectionUrl}/_apis/connectionData`, apiVersion: '7.1-preview' },
      o,
    );
    if (!r.ok) return r;
    const authenticated = obj(r.value, 'authenticatedUser');
    const id = str(authenticated, 'id');
    const descriptor =
      str(authenticated, 'subjectDescriptor') ?? str(authenticated, 'descriptor') ?? '';
    const account = str(obj(obj(authenticated, 'properties'), 'Account'), '$value');
    const display =
      str(authenticated, 'customDisplayName') ?? str(authenticated, 'providerDisplayName');
    // The anonymous identity (S-1-0-0) comes back for a token the service does not honour.
    if (id === undefined || descriptor.endsWith('S-1-0-0') || /^0{8}-/.test(id)) {
      return err(
        AppError.create({
          code: 'AuthFailed',
          message: {
            key: 'hosting.azure.anonymous',
            fallback: 'Azure DevOps did not accept the credentials.',
          },
        }),
      );
    }
    const user = mapUser({ uniqueName: account ?? display, displayName: display });
    if (user === undefined) return err(badResponse('connectionData'));
    const conn: Connection = { userId: id, user, instanceId: str(r.value, 'instanceId') ?? '' };
    if (this.#me.size > 16) this.#me.clear();
    this.#me.set(collectionUrl, conn);
    return ok(conn);
  }

  /** The id of a project (needed to create and fork repositories). */
  async projectId(collectionUrl: string, project: string, o?: CallOptions): AsyncResult<string> {
    const r = await this.object(
      { method: 'GET', url: `${collectionUrl}/_apis/projects/${encodeURIComponent(project)}` },
      o,
    );
    if (!r.ok) return r;
    const id = str(r.value, 'id');
    return id === undefined ? err(badResponse('project')) : ok(id);
  }

  /**
   * Resolves a reviewer or assignee login to an identity id: a GUID is used as is; anything else
   * must match a sign-in name or display name exactly (case-insensitively) in the identity picker.
   */
  async identityId(
    collectionUrl: string,
    org: string,
    login: string,
    o?: CallOptions,
  ): AsyncResult<string> {
    if (isGuid(login)) return ok(login);
    const base = this.cloud
      ? `https://vssps.dev.azure.com/${encodeURIComponent(org)}`
      : collectionUrl;
    const r = await this.object(
      {
        method: 'GET',
        url: `${base}/_apis/identities`,
        query: { searchFilter: 'General', filterValue: login },
        apiVersion: '7.1-preview.1',
      },
      o,
    );
    if (!r.ok) return r;
    const want = login.toLowerCase();
    for (const e of objects(r.value, 'value')) {
      const account = str(obj(obj(e, 'properties'), 'Account'), '$value');
      const names = [account, str(e, 'providerDisplayName'), str(e, 'customDisplayName')];
      const id = str(e, 'id');
      if (id !== undefined && names.some((n) => n?.toLowerCase() === want)) return ok(id);
    }
    return err(
      AppError.create({
        code: 'InvalidArgument',
        message: {
          key: 'hosting.azure.unknownUser',
          fallback: 'No Azure DevOps user matches "{login}".',
          params: { login },
        },
        details: { login },
      }),
    );
  }
}
