/**
 * The `signing.configure` command (Command pattern) and its strategies (Strategy: openpgp vs
 * ssh). It writes the signing preset into one config scope, remembers the previous values and
 * undoes by restoring them, refusing when someone changed the keys in between (`UndoConflict`).
 */
import { z } from 'zod';

import type { RepositoryInfo } from '@git-averse/domain';
import { err, ok, type AsyncResult, type Result } from '@git-averse/kernel';
import type { ConfigPort } from '@git-averse/ports';

import type { CommandContext, CommandHandler } from '../commands/index.js';

import { parsePublicKey } from './allowed-signers.js';
import { abortedErr, fail, signingError } from './errors.js';
import type { SigningConfig, SigningConfigureOutcome, SigningScope } from './types.js';

/** Config keys in git's canonical spelling (git compares section and name case-insensitively). */
export const signingKeys = {
  format: 'gpg.format',
  signingKey: 'user.signingkey',
  gpgProgram: 'gpg.program',
  sshProgram: 'gpg.ssh.program',
  allowedSigners: 'gpg.ssh.allowedSignersFile',
  commitSign: 'commit.gpgsign',
  tagSign: 'tag.gpgsign',
} as const;

// eslint-disable-next-line no-control-regex -- rejecting control characters is the point
const control = /[\u0000-\u001f\u007f]/;
const text = (max: number) =>
  z
    .string()
    .min(1)
    .max(max)
    .refine((s) => s.trim() === s && !control.test(s), 'no control characters or edge spaces');

const shape = z.object({
  format: z.enum(['openpgp', 'ssh']),
  key: text(4096),
  program: text(1024).optional(),
  signCommits: z.boolean(),
  signTags: z.boolean(),
  scope: z.enum(['local', 'global']),
  allowedSignersFile: text(1024).optional(),
});

const schema = shape.transform((d): SigningConfig => ({
  format: d.format,
  key: d.key,
  ...(d.program === undefined ? {} : { program: d.program }),
  signCommits: d.signCommits,
  signTags: d.signTags,
  scope: d.scope,
  ...(d.allowedSignersFile === undefined ? {} : { allowedSignersFile: d.allowedSignersFile }),
}));

/** True for a literal public key line (`type base64 [comment]`) that still lacks `key::`. */
function needsKeyPrefix(key: string): boolean {
  return !key.startsWith('key::') && parsePublicKey(key).ok;
}

/** The key/value pairs of a preset, in write order (Strategy per format). */
export function presetEntries(cfg: SigningConfig): readonly (readonly [string, string])[] {
  const entries: [string, string][] = [[signingKeys.format, cfg.format]];
  // git needs `key::` for a literal SSH key; a path (or an openpgp key id) is written as is.
  const key = cfg.format === 'ssh' && needsKeyPrefix(cfg.key) ? `key::${cfg.key}` : cfg.key;
  entries.push([signingKeys.signingKey, key]);
  if (cfg.program !== undefined) {
    entries.push([
      cfg.format === 'ssh' ? signingKeys.sshProgram : signingKeys.gpgProgram,
      cfg.program,
    ]);
  }
  if (cfg.format === 'ssh' && cfg.allowedSignersFile !== undefined) {
    entries.push([signingKeys.allowedSigners, cfg.allowedSignersFile]);
  }
  entries.push([signingKeys.commitSign, String(cfg.signCommits)]);
  entries.push([signingKeys.tagSign, String(cfg.signTags)]);
  return entries;
}

/** The last value of each of `keys` in `scope` (`null`: not set there). */
export async function readScope(
  config: ConfigPort,
  info: RepositoryInfo,
  scope: SigningScope,
  keys: readonly string[],
  signal?: AbortSignal,
): Promise<Result<Record<string, string | null>>> {
  const listed = await config.list(info, signal === undefined ? undefined : { signal });
  if (!listed.ok) return listed;
  const out: Record<string, string | null> = Object.fromEntries(keys.map((k) => [k, null]));
  const byLower = new Map(keys.map((k) => [k.toLowerCase(), k]));
  for (const e of listed.value) {
    const k = byLower.get(e.key.toLowerCase());
    if (e.scope === scope && k !== undefined) out[k] = e.value;
  }
  return ok(out);
}

async function writeAll(
  config: ConfigPort,
  info: RepositoryInfo,
  scope: SigningScope,
  values: Readonly<Record<string, string | null>>,
  signal?: AbortSignal,
): AsyncResult<void> {
  const o = signal === undefined ? undefined : { signal };
  for (const [k, v] of Object.entries(values)) {
    const r =
      v === null ? await config.unset(info, k, scope, o) : await config.set(info, k, v, scope, o);
    if (!r.ok) return r;
  }
  return ok(undefined);
}

/**
 * Applies `cfg` and returns what was there before. A failure part-way restores the keys
 * already written (best effort) before the error is returned.
 */
export async function applyPreset(
  engine: { readonly config: ConfigPort },
  info: RepositoryInfo,
  cfg: SigningConfig,
  signal?: AbortSignal,
): AsyncResult<SigningConfigureOutcome> {
  const aborted = abortedErr(signal);
  if (aborted !== undefined) return aborted;
  const entries = presetEntries(cfg);
  const prev = await readScope(
    engine.config,
    info,
    cfg.scope,
    entries.map(([k]) => k),
    signal,
  );
  if (!prev.ok) return prev;
  const written: Record<string, string> = {};
  for (const [k, v] of entries) {
    const r = await writeAll(engine.config, info, cfg.scope, { [k]: v }, signal);
    if (!r.ok) {
      // Roll back without the caller's signal: a half-applied preset must not stay.
      const back: Record<string, string | null> = {};
      for (const done of Object.keys(written)) back[done] = prev.value[done] ?? null;
      await writeAll(engine.config, info, cfg.scope, back);
      return r;
    }
    written[k] = v;
  }
  return ok({ scope: cfg.scope, previous: prev.value, written });
}

function conflict(what: string): Result<never> {
  return err(
    signingError('UndoConflict', 'configChanged', 'The signing configuration changed since.', {
      what,
    }),
  );
}

/** Checks that `scope` still holds `expected`, so a blind restore cannot clobber newer edits. */
async function expectScope(
  ctx: CommandContext,
  scope: SigningScope,
  expected: Readonly<Record<string, string | null>>,
): AsyncResult<void> {
  const now = await readScope(
    ctx.engine.config,
    ctx.session.info,
    scope,
    Object.keys(expected),
    ctx.signal,
  );
  if (!now.ok) return now;
  for (const [k, v] of Object.entries(expected)) {
    if (now.value[k] !== v) return conflict(k);
  }
  return ok(undefined);
}

/**
 * Params arrive as `unknown` (`CommandParams` is not narrowed by declaration merging: the
 * executor is generic over every kind and breaks when kinds are narrowed one by one). The
 * executor has validated them against `schema` before any handler method runs.
 */
function paramsOf(p: unknown): SigningConfig {
  // Validated by `schema` in the executor before this handler is called.
  return p as SigningConfig;
}

/** The `signing.configure` handler. */
export const signingConfigureHandler: CommandHandler<'signing.configure', SigningConfigureOutcome> =
  {
    type: 'signing.configure',
    kind: 'local',
    undoable: true,
    cancellable: 'queued-only',
    schema,
    // Changing the signing preset is harmless in the middle of a merge or rebase.
    allowDuringOperation: true,
    describe(raw) {
      const p = paramsOf(raw);
      return {
        key: 'signing.configure.describe',
        fallback: `Configure ${p.format === 'ssh' ? 'SSH' : 'GPG'} signing (${p.scope})`,
        params: { format: p.format, scope: p.scope },
      };
    },
    touches: () => ['config'],
    refsTouched: () => [],
    discardsWorktree: () => false,
    preconditions: () => Promise.resolve(ok([])),
    execute: (ctx, p) => applyPreset(ctx.engine, ctx.session.info, paramsOf(p), ctx.signal),
    async undo(ctx, _p, _snap, result) {
      const same = await expectScope(ctx, result.scope, result.written);
      if (!same.ok) return same;
      return writeAll(
        ctx.engine.config,
        ctx.session.info,
        result.scope,
        result.previous,
        ctx.signal,
      );
    },
    async redo(ctx, p, _snap, result) {
      const same = await expectScope(ctx, result.scope, result.previous);
      if (!same.ok) return same;
      return applyPreset(ctx.engine, ctx.session.info, paramsOf(p), ctx.signal);
    },
  };

/** Handlers registered by the signing module. */
export const signingHandlers: readonly CommandHandler[] = [signingConfigureHandler];

/** Parses `signing.configure` params directly (used when no executor is wired). */
export function parseSigningConfig(params: unknown): Result<SigningConfig> {
  const parsed = schema.safeParse(params);
  if (!parsed.success) {
    return fail('InvalidArgument', 'invalidConfig', 'The signing configuration is invalid.', {
      issues: parsed.error.issues.map((i) => ({ path: i.path.join('.'), message: i.message })),
    });
  }
  return ok(parsed.data);
}
