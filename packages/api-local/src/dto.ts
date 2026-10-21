/**
 * DTO mappers (Mapper pattern) of the local group: domain and application records to the plain
 * JSON of the wire schemas. Everything that can carry user data (journal parameters and results,
 * command values) goes through `redact`, so credentials in URLs or secret-looking keys never
 * reach a client (coding-standards section 4).
 */
import type { JsonValue } from '@git-averse/api';
import type {
  AllowedSigner,
  CommandResult,
  HooksView,
  JournalEntry,
  SigningStatus,
  SshPublicKey,
  Warning,
} from '@git-averse/application';
import type { SignatureStatus, StashRef, Submodule, Worktree } from '@git-averse/domain';
import { redact, type Message } from '@git-averse/kernel';
import type { GpgKey, HookInfo } from '@git-averse/ports';

import type {
  AllowedSignerDto,
  CommandResultDto,
  GpgKeyDto,
  HookInfoDto,
  HooksViewDto,
  JournalEntryDto,
  SignatureStatusDto,
  SigningStatusDto,
  SshKeyDto,
  StashEntryDto,
  SubmoduleDto,
  WarningDto,
  WorktreeDto,
} from './schemas.js';

const maxDepth = 32;

/**
 * Any value as JSON: `undefined` becomes `null` at the top and in arrays and is dropped from
 * objects; non-finite numbers and bigints become strings, `-0` becomes `0`; deeper than 32 levels is cut off.
 */
export function toJson(value: unknown, depth = 0): JsonValue {
  switch (typeof value) {
    case 'string':
    case 'boolean':
      return value;
    case 'number':
      // JSON has no negative zero: `JSON.stringify(-0)` is `0`, so normalise it here.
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

function warning(w: Warning): WarningDto {
  return {
    code: w.code,
    message: {
      key: w.message.key,
      fallback: w.message.fallback,
      ...(w.message.params === undefined ? {} : { params: { ...w.message.params } }),
    },
    ...(w.details === undefined ? {} : { details: { ...w.details } }),
  };
}

function message(m: Message): JournalEntryDto['description'] {
  return {
    key: m.key,
    fallback: m.fallback,
    ...(m.params === undefined ? {} : { params: { ...m.params } }),
  };
}

function journalEntry(e: JournalEntry): JournalEntryDto {
  return {
    id: e.id,
    at: e.at,
    type: e.type,
    params: redactedJson(e.params),
    description: message(e.description),
    touches: [...e.touches],
    snapshot: e.snapshot,
    result: redactedJson(e.result),
    status: e.status,
    undoable: e.after !== null && e.snapshot !== null,
  };
}

function commandResult(r: CommandResult): CommandResultDto {
  return {
    opId: r.opId,
    value: redactedJson(r.value),
    warnings: r.warnings.map(warning),
    ...(r.journalEntryId === undefined ? {} : { journalEntryId: r.journalEntryId }),
  };
}

function hookInfo(h: HookInfo): HookInfoDto {
  return { name: h.name, path: h.path, enabled: h.enabled };
}

function hooksView(v: HooksView): HooksViewDto {
  return { path: v.path, configured: v.configured, hooks: v.hooks.map(hookInfo) };
}

function signingStatus(s: SigningStatus): SigningStatusDto {
  return {
    format: s.format,
    signingKey: s.signingKey,
    signCommits: s.signCommits,
    signTags: s.signTags,
    program: s.program,
    allowedSignersFile: s.allowedSignersFile,
    gpg: { available: s.gpg.available, version: s.gpg.version },
    problems: s.problems.map((p) => ({ code: p.code, message: p.message })),
  };
}

function gpgKey(k: GpgKey): GpgKeyDto {
  return {
    keyId: k.keyId,
    fingerprint: k.fingerprint,
    userIds: [...k.userIds],
    algorithm: k.algorithm,
    created: k.created,
    ...(k.expires === undefined ? {} : { expires: k.expires }),
    canSign: k.canSign,
    validity: k.validity,
  };
}

function sshKey(k: SshPublicKey): SshKeyDto {
  return {
    path: k.path,
    name: k.name,
    type: k.type,
    key: k.key,
    comment: k.comment,
    publicKey: k.publicKey,
  };
}

function allowedSigner(s: AllowedSigner): AllowedSignerDto {
  return {
    principals: [...s.principals],
    ...(s.options === undefined ? {} : { options: s.options }),
    keyType: s.keyType,
    key: s.key,
    ...(s.comment === undefined ? {} : { comment: s.comment }),
    line: s.line,
  };
}

function stash(s: StashRef): StashEntryDto {
  return { index: s.index, oid: s.oid, baseOid: s.baseOid, message: s.message, time: s.time };
}

function worktree(w: Worktree): WorktreeDto {
  return {
    path: w.path,
    ...(w.head === undefined ? {} : { head: w.head }),
    ...(w.branch === undefined ? {} : { branch: w.branch }),
    isBare: w.isBare,
    isDetached: w.isDetached,
    isMain: w.isMain,
    ...(w.locked === undefined
      ? {}
      : { locked: w.locked.reason === undefined ? {} : { reason: w.locked.reason } }),
    ...(w.prunable === undefined
      ? {}
      : { prunable: w.prunable.reason === undefined ? {} : { reason: w.prunable.reason } }),
  };
}

/**
 * Redacts a string (registered secrets, URL credentials, authorization headers): submodule URLs
 * and the raw process output of `op.output`, which hooks and git may echo credentials into.
 */
export function redactedText(text: string): string {
  const r = redact(text);
  // `redact` maps a string to a string; anything else would be a kernel defect.
  return typeof r === 'string' ? r : '';
}

function submodule(s: Submodule): SubmoduleDto {
  return {
    name: s.name,
    path: s.path,
    ...(s.url === undefined ? {} : { url: redactedText(s.url) }),
    ...(s.head === undefined ? {} : { head: s.head }),
    state: s.state,
  };
}

function signature(s: SignatureStatus): SignatureStatusDto {
  return {
    state: s.state,
    ...(s.signer === undefined ? {} : { signer: s.signer }),
    ...(s.key === undefined ? {} : { key: s.key }),
  };
}

/** The mappers of the group. */
export const localDto = {
  journalEntry,
  commandResult,
  warning,
  message,
  hookInfo,
  hooksView,
  signingStatus,
  gpgKey,
  sshKey,
  allowedSigner,
  signature,
  stash,
  worktree,
  submodule,
} as const;
