import * as fc from 'fast-check';
import { describe, expect, it } from 'vitest';

import type { RefName, Revspec } from '@git-averse/domain';
import { secret } from '@git-averse/kernel';
import type { Pathspec, PathspecMagic } from '@git-averse/ports';
import { arb } from '@git-averse/testing';

import { fakeInstallation, fakeRepo } from '../__fixtures__/helpers.js';

import { GitCommandBuilder } from './builder.js';
import { allowedConfigKeys } from './config-keys.js';
import { isAllowlistedEnvKey, pinnedEnv, readOnlyEnv } from './env.js';
import { validateCommand } from './git-command.js';
import { gitSubcommands, supportsEndOfOptions, type GitSubcommand } from './subcommands.js';

/** Strings biased towards the interesting edge cases: leading dashes, spaces, unicode, CR/LF. */
const arbValue = fc.oneof(
  fc.string({ maxLength: 12 }),
  fc.string({ maxLength: 12 }).map((s) => `-${s}`),
  fc.string({ maxLength: 12, unit: 'grapheme' }),
  fc.constantFrom(
    'HEAD',
    'main~2',
    '-n',
    '--all',
    'a b',
    'C:\\x y',
    '\r\n',
    'ünï',
    ':(glob)*',
    '@{-1}',
  ),
);

const arbSub: fc.Arbitrary<GitSubcommand> = fc.constantFrom<GitSubcommand>(
  ...gitSubcommands,
  'stash push',
  'stash apply',
  'worktree add',
);

type Op =
  | { readonly kind: 'flag'; readonly v: string }
  | { readonly kind: 'opt'; readonly n: string; readonly v: string }
  | { readonly kind: 'config'; readonly k: string; readonly v: string }
  | { readonly kind: 'rev'; readonly v: string }
  | { readonly kind: 'ref'; readonly v: string }
  | { readonly kind: 'arg'; readonly v: string }
  | { readonly kind: 'pathspecs'; readonly p: readonly Pathspec[] }
  | { readonly kind: 'env'; readonly k: string; readonly v: string }
  | { readonly kind: 'stdin'; readonly v: string }
  | { readonly kind: 'readOnly' };

function arbOps(secretValue: string): fc.Arbitrary<readonly Op[]> {
  const v = fc.oneof(
    { weight: 4, arbitrary: arbValue },
    { weight: 1, arbitrary: fc.constant(secretValue) },
    {
      weight: 1,
      arbitrary: arbValue.map((x) => `${x}${secretValue}`),
    },
  );
  const op: fc.Arbitrary<Op> = fc.oneof(
    v.map((x) => ({ kind: 'flag' as const, v: `-${x}` })),
    fc
      .tuple(fc.constantFrom('--format', '-n', '--grep', '-m'), v)
      .map(([n, x]) => ({ kind: 'opt' as const, n, v: x })),
    fc
      .tuple(fc.constantFrom(...allowedConfigKeys), v)
      .map(([k, x]) => ({ kind: 'config' as const, k, v: x })),
    v.map((x) => ({ kind: 'rev' as const, v: x })),
    arb.refName.map((x) => ({ kind: 'ref' as const, v: x })),
    v.map((x) => ({ kind: 'arg' as const, v: x })),
    fc
      .array(
        fc.record({
          path: fc.oneof(v, fc.string({ minLength: 1 })),
          magic: fc.option(
            fc.constantFrom<PathspecMagic>('literal', 'glob', 'exclude', 'top', 'icase'),
            {
              nil: undefined,
            },
          ),
        }),
        { maxLength: 4 },
      )
      .map((ps) => ({
        kind: 'pathspecs' as const,
        p: ps.map((x) =>
          x.magic === undefined ? { path: x.path } : { path: x.path, magic: x.magic },
        ),
      })),
    fc
      .tuple(fc.constantFrom('X_EXTRA', 'GIT_INDEX_FILE', 'HOME', 'LANG'), v)
      .map(([k, x]) => ({ kind: 'env' as const, k, v: x })),
    v.map((x) => ({ kind: 'stdin' as const, v: x })),
    fc.constant({ kind: 'readOnly' as const }),
  );
  return fc.array(op, { maxLength: 10 });
}

function apply(b: GitCommandBuilder, op: Op): GitCommandBuilder {
  switch (op.kind) {
    case 'flag':
      return b.flag(op.v as `-${string}`);
    case 'opt':
      return b.opt(op.n as `-${string}`, op.v);
    case 'config':
      return b.config(op.k as (typeof allowedConfigKeys)[number], op.v);
    case 'rev':
      return b.rev(op.v as Revspec);
    case 'ref':
      return b.ref(op.v as RefName);
    case 'arg':
      return b.arg(op.v);
    case 'pathspecs':
      return b.pathspecs(op.p);
    case 'env':
      return b.env({ [op.k]: op.v });
    case 'stdin':
      return b.stdin(op.v);
    case 'readOnly':
      return b.readOnly();
  }
}

const inheritedArb = fc.dictionary(
  fc.oneof(
    fc.constantFrom(
      'PATH',
      'HOME',
      'LANG',
      'GIT_DIR',
      'GIT_WORK_TREE',
      'GIT_INDEX_FILE',
      'GIT_CONFIG_GLOBAL',
      'GIT_TRACE',
      'EDITOR',
      'http_proxy',
      'Path',
    ),
    fc.string({ minLength: 1, maxLength: 8 }),
  ),
  fc.string({ maxLength: 8 }),
  { maxKeys: 12 },
);

let secretCounter = 0;

function hasControl(s: string): boolean {
  for (const ch of s) {
    const c = ch.charCodeAt(0);
    if (c < 0x20 || c === 0x7f) return true;
  }
  return false;
}

describe('GitCommandBuilder safety properties', () => {
  it('a Secret never appears in argv or env; a command using one in argv/env is rejected', () => {
    fc.assert(
      fc.property(
        fc.string({ minLength: 6, maxLength: 16 }).filter((s) => !s.includes('\0')),
        arbSub,
        (raw, sub) => {
          const s = secret(`Zq${String(secretCounter++)}~${raw}`);
          fc.assert(
            fc.property(arbOps(s), (ops) => {
              const cmd = ops
                .reduce(apply, GitCommandBuilder.for(fakeRepo(), fakeInstallation()).sub(sub))
                .build();
              const leaks =
                cmd.args.some((a) => a.includes(s)) ||
                Object.values(cmd.env).some((v) => v.includes(s)) ||
                cmd.redactedArgv.some((a) => a.includes(s));
              if (cmd.rejected === undefined) expect(leaks).toBe(false);
              // redactedArgv never leaks, rejected or not.
              expect(cmd.redactedArgv.some((a) => a.includes(s))).toBe(false);
            }),
            { numRuns: 5 },
          );
        },
      ),
      { numRuns: 20 },
    );
  });

  it('revisions never start with "-" and follow --end-of-options where supported', () => {
    fc.assert(
      fc.property(arbSub, fc.array(arbValue, { minLength: 1, maxLength: 4 }), (sub, revs) => {
        const cmd = revs
          .reduce(
            (b, r) => b.rev(r as Revspec),
            GitCommandBuilder.for(fakeRepo(), fakeInstallation()).sub(sub),
          )
          .build();
        if (cmd.rejected !== undefined) {
          expect(revs.some((r) => r === '' || r.startsWith('-') || hasControl(r))).toBe(true);
          return;
        }
        const tail = cmd.args.slice(cmd.args.length - revs.length);
        expect(tail).toEqual(revs);
        for (const r of tail) expect(r.startsWith('-')).toBe(false);
        if (supportsEndOfOptions(sub)) {
          expect(cmd.args[cmd.args.length - revs.length - 1]).toBe('--end-of-options');
        }
      }),
    );
  });

  it('every pathspec follows "--" (or travels on stdin)', () => {
    fc.assert(
      fc.property(
        arbSub,
        fc.array(fc.record({ path: arbValue.filter((p) => p !== '' && !p.includes('\0')) }), {
          maxLength: 6,
        }),
        fc.array(arbValue, { maxLength: 3 }),
        (sub, specs, flags) => {
          let b = GitCommandBuilder.for(fakeRepo(), fakeInstallation()).sub(sub).pathspecs(specs);
          for (const f of flags) b = b.flag(`-${f}`);
          const cmd = b.build();
          if (cmd.rejected !== undefined) return;
          // A pathspec may itself be '--': locate the separator by position, not by search.
          const dd = cmd.args.length - specs.length - 1;
          expect(cmd.args[dd]).toBe('--');
          expect(cmd.args.slice(dd + 1)).toEqual(specs.map((p) => p.path));
          expect(cmd.args).toContain('--literal-pathspecs');
        },
      ),
    );
  });

  it('env keys ⊆ allowlist ∪ extras ∪ pinned, and the result re-validates', () => {
    fc.assert(
      fc.property(
        inheritedArb,
        fc.dictionary(
          fc.constantFrom('GIT_INDEX_FILE', 'X_ONE', 'X_TWO'),
          fc.string({ maxLength: 6 }),
          { maxKeys: 3 },
        ),
        fc.boolean(),
        fc.constantFrom<'linux' | 'win32' | 'darwin'>('linux', 'win32', 'darwin'),
        (inherited, extras, readOnly, platform) => {
          let b = GitCommandBuilder.for(
            fakeRepo(),
            fakeInstallation({ env: inherited, platform }),
          ).sub('status');
          b = b.env(extras);
          if (readOnly) b = b.readOnly();
          const cmd = b.build();
          if (cmd.rejected !== undefined) {
            expect(Object.values(extras).some((v) => v.includes('\0'))).toBe(true);
            return;
          }
          for (const k of Object.keys(cmd.env)) {
            const ok =
              isAllowlistedEnvKey(k, platform) ||
              k in extras ||
              k in pinnedEnv ||
              (readOnly && k in readOnlyEnv);
            expect(ok, k).toBe(true);
          }
          for (const [k, v] of Object.entries(pinnedEnv)) expect(cmd.env[k]).toBe(v);
          expect(cmd.env['GIT_OPTIONAL_LOCKS'] === '0').toBe(readOnly);
          expect(validateCommand(cmd).ok).toBe(true);
        },
      ),
    );
  });

  it('every non-rejected command passes run-time validation', () => {
    fc.assert(
      fc.property(arbSub, arbOps('never-used-secret-placeholder'), (sub, ops) => {
        const cmd = ops
          .reduce(apply, GitCommandBuilder.for(fakeRepo(), fakeInstallation()).sub(sub))
          .build();
        expect(validateCommand(cmd).ok).toBe(cmd.rejected === undefined);
      }),
    );
  });
});
