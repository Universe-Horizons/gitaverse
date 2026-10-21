/**
 * Shared plumbing of the remote engine: the dependency bundle, command construction, local
 * command execution with stderr refinement, and small helpers.
 */
import { posix, win32 } from 'node:path';

import type { RepositoryInfo } from '@git-averse/domain';
import {
  GitCommandBuilder,
  StderrClassifier,
  type GitInstallation,
  type GitOutput,
  type GitRunner,
} from '@git-averse/git-cli-exec';
import {
  AppError,
  abortReason,
  err,
  ok,
  type AsyncResult,
  type CallOptions,
  type ErrorCode,
  type Logger,
  type Result,
} from '@git-averse/kernel';
import type { ClockPort, FileSystemPort } from '@git-averse/ports';

import type { PoolRegistry } from '../../write/index.js';

/** When the repository's `cat-file` pools are closed before a fetch (pack files get rewritten). */
export type PoolDisposalPolicy = 'always' | 'win32' | 'never';

/** Dependencies of `createGitCliRemoteEngine`. */
export interface GitCliRemoteEngineDeps {
  readonly installation: GitInstallation;
  /** A `GitExecutor`, or any decorated `GitRunner` around one. */
  readonly executor: GitRunner;
  readonly fs: FileSystemPort;
  readonly clock: ClockPort;
  readonly logger: Logger;
  /** Closes the read engine's `cat-file` pools of a repository. */
  readonly pools: PoolRegistry;
  /** Classifies push failures that git reports per ref (default: the default chain). */
  readonly classifier?: StderrClassifier;
  /** Default network watchdog (ms without output); default 120 000. */
  readonly stallTimeoutMs?: number;
  /**
   * Default `'win32'`: Windows keeps open pack files locked, so pools are closed before a
   * fetch there (a fetch may repack or run `gc --auto`); elsewhere they keep running.
   */
  readonly poolDisposal?: PoolDisposalPolicy;
  /** Upper bound of buffered stdout of a network command (default 256 MiB). */
  readonly maxOutputBytes?: number;
}

/** A local stderr pattern that refines an error the shared classifier left generic. */
export interface Refinement {
  readonly id: string;
  readonly pattern: RegExp;
  readonly code: ErrorCode;
  readonly fallback: string;
  readonly reason?: string;
  /** Codes this rule may replace (default: only `GitFailed`). */
  readonly from?: readonly ErrorCode[];
}

const utf8 = new TextDecoder('utf-8', { fatal: false });

/** UTF-8 (lossy) text of git output. */
export function text(bytes: Uint8Array): string {
  return utf8.decode(bytes);
}

/** The redacted stderr tail an executor error carries ('' when none). */
export function stderrOf(error: AppError): string {
  const tail = error.details.stderrTail;
  return typeof tail === 'string' ? tail : '';
}

/** Re-labels `error` with `code`, keeping its diagnostics and adding `extra` details. */
export function recode(
  error: AppError,
  code: ErrorCode,
  id: string,
  fallback: string,
  extra: Readonly<Record<string, unknown>> = {},
): AppError {
  return AppError.create({
    code,
    message: { key: `error.git.${id}`, fallback },
    details: { ...error.details, matcher: id, ...extra },
    ...(error.cause === undefined ? {} : { cause: error.cause }),
  });
}

/** Applies the first matching refinement to `error`; unchanged when none matches. */
export function refine(error: AppError, rules: readonly Refinement[]): AppError {
  const stderr = stderrOf(error);
  for (const rule of rules) {
    const from = rule.from ?? ['GitFailed'];
    if (!from.includes(error.code)) continue;
    rule.pattern.lastIndex = 0;
    if (!rule.pattern.test(stderr)) continue;
    return recode(
      error,
      rule.code,
      rule.id,
      rule.fallback,
      rule.reason === undefined ? {} : { reason: rule.reason },
    );
  }
  return error;
}

/** `Err(Cancelled|Timeout)` when the call was aborted, else undefined. */
export function aborted(o?: CallOptions): Result<never> | undefined {
  const signal = o?.signal;
  return signal?.aborted === true ? err(abortReason(signal)) : undefined;
}

/** An error of `code` raised by the engine itself (no git output involved). */
export function engineError(
  code: ErrorCode,
  key: string,
  fallback: string,
  details?: Readonly<Record<string, unknown>>,
  params?: Readonly<Record<string, string | number>>,
): AppError {
  return AppError.create({
    code,
    message: { key: `error.remote.${key}`, fallback, ...(params === undefined ? {} : { params }) },
    ...(details === undefined ? {} : { details }),
  });
}

/** Only the `CallOptions` fields (network extras removed) for the executor. */
export function callOptions(o: CallOptions | undefined, signal?: AbortSignal): CallOptions {
  return {
    ...(o?.priority === undefined ? {} : { priority: o.priority }),
    ...(o?.timeoutMs === undefined ? {} : { timeoutMs: o.timeoutMs }),
    ...(o?.correlationId === undefined ? {} : { correlationId: o.correlationId }),
    ...(signal === undefined ? {} : { signal }),
  };
}

/** The runtime shared by the remote engine's parts. */
export class RemoteContext {
  readonly deps: GitCliRemoteEngineDeps;
  readonly classifier: StderrClassifier;

  constructor(deps: GitCliRemoteEngineDeps) {
    this.deps = deps;
    this.classifier = deps.classifier ?? new StderrClassifier();
  }

  get logger(): Logger {
    return this.deps.logger;
  }

  get fs(): FileSystemPort {
    return this.deps.fs;
  }

  get clock(): ClockPort {
    return this.deps.clock;
  }

  /** Native path functions of the host platform. */
  get path(): typeof posix {
    return this.deps.installation.platform === 'win32' ? win32 : posix;
  }

  /** A command builder for `repo` (`null`: outside any repository). */
  git(repo: RepositoryInfo | null): GitCommandBuilder {
    return GitCommandBuilder.for(repo, this.deps.installation);
  }

  /** Runs a local command, refining a generic failure with `rules`. */
  async run(
    b: GitCommandBuilder,
    o?: CallOptions,
    rules: readonly Refinement[] = [],
  ): AsyncResult<GitOutput> {
    const stop = aborted(o);
    if (stop !== undefined) return stop;
    const r = await this.deps.executor.run(b.build(), callOptions(o, o?.signal));
    if (r.ok || rules.length === 0) return r;
    return err(refine(r.error, rules));
  }

  /** Runs a local command for its effect only. */
  async exec(
    b: GitCommandBuilder,
    o?: CallOptions,
    rules: readonly Refinement[] = [],
  ): AsyncResult<void> {
    const r = await this.run(b, o, rules);
    return r.ok ? ok(undefined) : r;
  }
}
