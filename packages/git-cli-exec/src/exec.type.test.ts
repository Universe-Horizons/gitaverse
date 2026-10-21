/**
 * Type-level tests of the public surface (checked by `tsc` through tsconfig.test.json; the
 * runtime assertions only make Vitest report the file).
 */
import { describe, expect, expectTypeOf, it } from 'vitest';

import { unsafeRevspec, type RefName, type Revspec } from '@git-averse/domain';
import {
  secret,
  type AppError,
  type AsyncResult,
  type Release,
  type Secret,
} from '@git-averse/kernel';

import { fakeInstallation, fakeRepo } from './__fixtures__/helpers.js';

import {
  type CatFileBatchPool,
  GitCommandBuilder,
  type GitExecutor,
  type LoggingGitExecutor,
  type ProcessScheduler,
  type StderrClassifier,
  type TimingGitExecutor,
  type AllowedConfigKey,
  type GitCommand,
  type GitInstallation,
  type GitOutput,
  type GitRunner,
  type GitSubcommand,
  type NonSecret,
  type ObjectContent,
} from './index.js';

describe('public types', () => {
  it('NonSecret excludes the Secret brand', () => {
    expectTypeOf<NonSecret<string>>().toEqualTypeOf<string>();
    expectTypeOf<NonSecret<Secret>>().toBeNever();
  });

  it('the builder refuses Secrets, unknown subcommands and config keys at compile time', () => {
    const s: Secret = secret('type-test-secret');
    const b = GitCommandBuilder.for(fakeRepo(), fakeInstallation()).sub('log');
    // @ts-expect-error a Secret is not a NonSecret option value
    b.opt('--grep', s);
    // @ts-expect-error a Secret is not a NonSecret positional argument
    b.arg(s);
    // @ts-expect-error unknown subcommand
    GitCommandBuilder.for(null, fakeInstallation()).sub('daemon');
    // @ts-expect-error unknown family action
    GitCommandBuilder.for(null, fakeInstallation()).sub('stash frobnicate');
    // @ts-expect-error -c key outside the allowlist
    b.config('core.sshCommand', 'x');
    // @ts-expect-error flags must start with "-"
    b.flag('status');
    // @ts-expect-error a plain string is not a Revspec
    b.rev('HEAD');
    // @ts-expect-error a plain string is not a RefName
    b.ref('refs/heads/main');
    // Secrets are fine on stdin.
    b.stdin(s);
    expectTypeOf(b.rev(unsafeRevspec('HEAD'))).toEqualTypeOf<GitCommandBuilder>();
    expectTypeOf<Parameters<GitCommandBuilder['rev']>[0]>().toEqualTypeOf<Revspec>();
    expectTypeOf<Parameters<GitCommandBuilder['ref']>[0]>().toEqualTypeOf<RefName>();
    expectTypeOf<'stash push'>().toExtend<GitSubcommand>();
    expectTypeOf<'diff.renames'>().toExtend<AllowedConfigKey>();
    expect(b.build().subcommand).toBe('log');
  });

  it('commands and installations are readonly data', () => {
    expectTypeOf<GitCommand['args']>().toEqualTypeOf<readonly string[]>();
    expectTypeOf<GitInstallation['executable']>().toEqualTypeOf<string>();
    expectTypeOf<GitCommand['env']>().toEqualTypeOf<Readonly<Record<string, string>>>();
  });

  it('executor, decorators and pool share the GitRunner surface', () => {
    expectTypeOf<GitExecutor>().toExtend<GitRunner>();
    expectTypeOf<TimingGitExecutor>().toExtend<GitRunner>();
    expectTypeOf<LoggingGitExecutor>().toExtend<GitRunner>();
    expectTypeOf<GitRunner['run']>().returns.toEqualTypeOf<AsyncResult<GitOutput>>();
    expectTypeOf<CatFileBatchPool['read']>().returns.toEqualTypeOf<AsyncResult<ObjectContent>>();
    expectTypeOf<ProcessScheduler['acquire']>().returns.toEqualTypeOf<Promise<Release>>();
    expectTypeOf<StderrClassifier['classify']>().returns.toEqualTypeOf<AppError>();
  });
});
