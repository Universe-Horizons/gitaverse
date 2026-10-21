/**
 * DTO mappers (Mapper pattern) of the remote group: application records to the plain JSON of the
 * wire schemas. Every string that can carry user data (URLs, prompts, git output, error texts)
 * goes through `redact`, so credentials in URLs or secret-looking values never reach a client,
 * and no `Secret` value is ever mapped (credential events carry none by construction).
 */
import type { JsonValue } from '@git-averse/api';
import { dto as apiDto } from '@git-averse/api';
import type {
  CommandResult,
  CompositeResult,
  CredentialRequestEvent,
  FetchOutcome,
  GitProxyConfig,
  LfsStatus,
  LsRemoteResult,
  ProgressEvent,
  PullResult,
  PushOutcome,
  PushParams,
  PushRefUpdate,
  RefChange,
  Remote,
  RemoteRemoveResult,
  RemoteSetUrlResult,
  ProxySettings,
  Warning,
} from '@git-averse/application';
import { redact } from '@git-averse/kernel';

import type {
  CommitAndPushDto,
  CredentialRequestDto,
  FetchValueDto,
  PullValueDto,
  PushPlanDto,
  PushRefUpdateDto,
  PushRefsValueDto,
  PushValueDto,
  ProxySettingsDto,
  RefChangeDto,
  RemoteDto,
  RemoteRefDto,
  RemoteRemoveResultDto,
  RemoteSetUrlResultDto,
  WarningDto,
} from './schemas.js';

const maxDepth = 32;

/**
 * Any value as JSON: `undefined` becomes `null` at the top and in arrays and is dropped from
 * objects; non-finite numbers and bigints become strings; deeper than 32 levels is cut off.
 */
export function toJson(value: unknown, depth = 0): JsonValue {
  switch (typeof value) {
    case 'string':
    case 'boolean':
      return value;
    case 'number':
      return Number.isFinite(value) ? (Object.is(value, -0) ? 0 : value) : String(value);
    case 'bigint':
      return value.toString();
    case 'undefined':
    case 'function':
    case 'symbol':
      return null;
    case 'object':
      break;
  }
  if (value === null) return null;
  if (depth >= maxDepth) return '[Truncated]';
  if (Array.isArray(value)) return value.map((v: unknown) => toJson(v, depth + 1));
  const out: Record<string, JsonValue> = {};
  for (const [k, v] of Object.entries(value)) {
    if (v === undefined || typeof v === 'function' || typeof v === 'symbol') continue;
    out[k] = toJson(v, depth + 1);
  }
  return out;
}

/** Redacted JSON of an arbitrary value. */
export function redactedJson(value: unknown): JsonValue {
  return toJson(redact(value));
}

/** Redacts a string (registered secrets, URL credentials, authorization headers). */
export function redactedText(text: string): string {
  const r = redact(text);
  // `redact` maps a string to a string; anything else would be a kernel defect.
  return typeof r === 'string' ? r : '';
}

const opt = <K extends string, V>(key: K, value: V | undefined): Partial<Record<K, V>> =>
  // An empty object or a one-key object: safe under `exactOptionalPropertyTypes`.
  // The computed key is `K`, so the object has the declared shape.
  (value === undefined ? {} : { [key]: value }) as Partial<Record<K, V>>;

/** A flat record with its string values redacted (warning params and details can carry URLs). */
function redactedRecord<V>(r: Readonly<Record<string, V>>): Record<string, V> {
  const out: Record<string, V> = {};
  for (const [k, v] of Object.entries(r)) {
    // A string maps to a string, so the value keeps its type `V`.
    out[k] = typeof v === 'string' ? (redactedText(v) as V) : v;
  }
  return out;
}

function warning(w: Warning): WarningDto {
  return {
    code: w.code,
    message: {
      key: w.message.key,
      fallback: redactedText(w.message.fallback),
      ...(w.message.params === undefined ? {} : { params: redactedRecord(w.message.params) }),
    },
    ...(w.details === undefined ? {} : { details: redactedRecord(w.details) }),
  };
}

function remote(r: Remote): RemoteDto {
  return {
    name: r.name,
    fetchUrl: r.fetchUrl === null ? null : redactedText(r.fetchUrl),
    pushUrls: r.pushUrls.map(redactedText),
    fetchRefspecs: [...r.fetchRefspecs],
    credentialsInUrl: r.credentialsInUrl,
  };
}

function refChange(c: RefChange): RefChangeDto {
  return { ref: c.ref, kind: c.kind, from: c.from, to: c.to };
}

function pushUpdate(u: PushRefUpdate): PushRefUpdateDto {
  return {
    src: u.src,
    dst: u.dst,
    status: u.status,
    summary: redactedText(u.summary),
    ...opt('rejection', u.rejection),
    ...(u.reason === undefined ? {} : { reason: redactedText(u.reason) }),
  };
}

function remoteRemoveResult(r: RemoteRemoveResult): RemoteRemoveResultDto {
  return {
    remote: remote(r.remote),
    url: r.url === null ? null : redactedText(r.url),
    ...(r.pushUrl === undefined ? {} : { pushUrl: redactedText(r.pushUrl) }),
    noTags: r.noTags,
    refs: r.refs.map((x) => ({ ref: x.ref, oid: x.oid })),
    upstreams: r.upstreams.map((x) => ({ branch: x.branch, upstream: x.upstream })),
  };
}

function setUrlResult(r: RemoteSetUrlResult): RemoteSetUrlResultDto {
  return {
    remote: remote(r.remote),
    ...(r.previous === undefined
      ? {}
      : { previous: r.previous === null ? null : redactedText(r.previous) }),
  };
}

function fetchValue(o: FetchOutcome): FetchValueDto {
  return {
    remotes: o.remotes === 'all' ? 'all' : [...o.remotes],
    updates: o.updates.map(refChange),
  };
}

function pullValue(r: PullResult): PullValueDto {
  return {
    branch: r.branch,
    upstream: r.upstream,
    strategy: r.strategy,
    status: r.status,
    before: r.before,
    after: r.after,
    fetched: r.fetched.map(refChange),
    conflicts: r.conflicts,
    ...opt('autostash', r.autostash),
  };
}

function pushValue(o: PushOutcome): PushValueDto {
  return {
    remote: o.remote,
    branch: o.branch,
    remoteBranch: o.remoteBranch,
    updates: o.updates.map(pushUpdate),
    forced: o.forced,
    upstreamSet: o.upstreamSet,
  };
}

function pushRefsValue(o: {
  readonly remote: string;
  readonly updates: readonly PushRefUpdate[];
}): PushRefsValueDto {
  return { remote: o.remote, updates: o.updates.map(pushUpdate) };
}

function pushPlan(p: PushParams): PushPlanDto {
  return {
    remote: p.remote,
    branch: p.branch,
    remoteBranch: p.remoteBranch,
    force: p.force,
    ...(p.expect === undefined ? {} : { expect: p.expect }),
    setUpstream: p.setUpstream,
    followTags: p.followTags,
    noVerify: p.noVerify,
  };
}

function remoteRef(r: LsRemoteResult['refs'][number]): RemoteRefDto {
  return {
    name: r.name,
    oid: r.oid,
    ...opt('peeled', r.peeled),
    ...(r.symref === undefined ? {} : { symref: redactedText(r.symref) }),
  };
}

function proxySettings(s: ProxySettings | undefined): ProxySettingsDto | null {
  if (s === undefined) return null;
  return {
    ...(s.url === undefined ? {} : { url: redactedText(s.url) }),
    ...opt('noProxy', s.noProxy),
    ...opt('caInfo', s.caInfo),
  };
}

function credentialRequest(e: CredentialRequestEvent): CredentialRequestDto {
  return {
    requestId: e.requestId,
    kind: e.kind,
    prompt: redactedText(e.prompt),
    ...(e.url === undefined ? {} : { url: redactedText(e.url) }),
    ...opt('host', e.host),
    ...opt('username', e.username),
    ...opt('keyPath', e.keyPath),
    operation: e.operation,
    ...opt('repoId', e.repoId),
    expiresAt: e.expiresAt,
  };
}

/** The wire event of a progress meter or message of one operation. */
export function progressEvent(
  base: { readonly opId: string; readonly operation: string; readonly repoId?: string | undefined },
  e: ProgressEvent,
) {
  const common = {
    opId: base.opId,
    operation: base.operation,
    ...opt('repoId', base.repoId),
    source: e.source,
  };
  if (e.kind === 'message') {
    return { kind: 'message' as const, ...common, text: redactedText(e.text).slice(0, 100_000) };
  }
  return {
    kind: 'progress' as const,
    ...common,
    phase: e.phase,
    title: redactedText(e.title),
    current: e.current,
    total: e.total,
    percent: e.percent,
    bytes: e.bytes,
    bytesPerSecond: e.bytesPerSecond,
    done: e.done,
  };
}

/** A command result with its value mapped by `map`. */
function commandResult<V, W>(r: CommandResult<V>, map: (v: V) => W) {
  return {
    opId: r.opId,
    value: map(r.value),
    warnings: r.warnings.map(warning),
    ...(r.journalEntryId === undefined ? {} : { journalEntryId: r.journalEntryId }),
  };
}

function commitAndPushValue(r: CompositeResult): CommitAndPushDto {
  return {
    status: r.status,
    steps: r.steps.map((s) => {
      switch (s.status) {
        case 'ok': {
          // The steps of commit-and-push are command results (commit, push).
          const v = s.value as CommandResult;
          return {
            name: s.name,
            status: 'ok' as const,
            value: {
              opId: v.opId,
              value: redactedJson(v.value),
              warnings: v.warnings.map(warning),
              ...(v.journalEntryId === undefined ? {} : { journalEntryId: v.journalEntryId }),
            },
          };
        }
        case 'failed':
          return { name: s.name, status: 'failed' as const, error: apiDto.error(s.error) };
        case 'skipped':
          return { name: s.name, status: 'skipped' as const };
      }
    }),
  };
}

function gitProxyConfig(c: GitProxyConfig): { proxy: string | null; caInfo: string | null } {
  return {
    proxy: c.proxy === null ? null : redactedText(c.proxy),
    caInfo: c.caInfo,
  };
}

function lfsStatus(s: LfsStatus) {
  return { installed: s.installed, tracked: s.tracked, patterns: [...s.patterns] };
}

/** The mappers of the group. */
export const remoteDto = {
  warning,
  remote,
  refChange,
  pushUpdate,
  remoteRemoveResult,
  setUrlResult,
  fetchValue,
  pullValue,
  pushValue,
  pushRefsValue,
  pushPlan,
  remoteRef,
  proxySettings,
  credentialRequest,
  progressEvent,
  commandResult,
  commitAndPushValue,
  gitProxyConfig,
  lfsStatus,
} as const;
