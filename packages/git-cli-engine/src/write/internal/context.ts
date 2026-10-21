/**
 * Shared plumbing of the write engine: the dependency bundle every `*Cli` class receives, git
 * invocation with local stderr refinement, and small readers (HEAD, one ref, stash list) that
 * several ports need after they changed something.
 */
import { posix, win32 } from 'node:path';

import {
  parseOid,
  type HeadState,
  type Oid,
  type Ref,
  type RefName,
  type RepositoryInfo,
  type Revspec,
  type StashRef,
} from '@git-averse/domain';
import {
  GitCommandBuilder,
  type GitInstallation,
  type GitOutput,
  type GitRunner,
} from '@git-averse/git-cli-exec';
import { FormatSpec, ForEachRefParser, StashListParser } from '@git-averse/git-cli-parsers';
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

/**
 * Closes long-lived readers of a repository (the read engine's `cat-file --batch-command`
 * pools) so that `gc` and `maintenance` can rewrite and delete pack files (Windows keeps open
 * files locked). Implementations resolve once every pool of `repo` has exited; they never
 * reject. A later read simply starts a fresh pool.
 */
export interface PoolRegistry {
  disposeFor(repo: RepositoryInfo): Promise<void>;
}

/** Dependencies of {@link createGitCliWriteEngine} (see the module comment for `executor`). */
export interface GitCliWriteEngineDeps {
  readonly installation: GitInstallation;
  /** A `GitExecutor`, or any decorated `GitRunner` around one. */
  readonly executor: GitRunner;
  readonly fs: FileSystemPort;
  readonly clock: ClockPort;
  readonly logger: Logger;
  /** Disposed for the repository before `gc` and `commit-graph write`. */
  readonly pools: PoolRegistry;
}

/** A local stderr pattern that refines an error the shared classifier left generic. */
export interface Refinement {
  /** Stable id (`details.matcher`, message key `error.git.<id>`). */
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

/** `InvalidArgument` raised by the engine itself before git runs. */
export function invalidArgument(
  key: string,
  fallback: string,
  params?: Readonly<Record<string, string | number>>,
): AppError {
  return AppError.create({
    code: 'InvalidArgument',
    message: {
      key: `error.write.${key}`,
      fallback,
      ...(params === undefined ? {} : { params }),
    },
  });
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
    message: {
      key: `error.write.${key}`,
      fallback,
      ...(params === undefined ? {} : { params }),
    },
    ...(details === undefined ? {} : { details }),
  });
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

/** The redacted stderr tail an executor error carries ('' when none). */
export function stderrOf(error: AppError): string {
  const tail = error.details.stderrTail;
  return typeof tail === 'string' ? tail : '';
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

/** `Err(Cancelled|Timeout)` when the call was aborted, else undefined (checked between steps). */
export function aborted(o?: CallOptions): Result<never> | undefined {
  const signal = o?.signal;
  return signal?.aborted === true ? err(abortReason(signal)) : undefined;
}

/** Parses the first line of git output as an object id. */
export function oidFromOutput(out: GitOutput, what: string): Result<Oid> {
  const line = text(out.stdout).split('\n', 1)[0]?.trim() ?? '';
  const oid = parseOid(line);
  if (oid.ok) return oid;
  return err(
    AppError.create({
      code: 'ParseError',
      message: {
        key: 'error.write.oidOutput',
        fallback: 'git {what} did not print an object id.',
        params: { what },
      },
      details: { output: line.slice(0, 200) },
    }),
  );
}

/** The short name of a ref under `prefix`, or `InvalidArgument` when outside that namespace. */
export function shortName(ref: string, prefix: 'refs/heads/' | 'refs/tags/'): Result<string> {
  if (typeof ref === 'string' && ref.startsWith(prefix) && ref.length > prefix.length) {
    return ok(ref.slice(prefix.length));
  }
  return err(
    invalidArgument('refNamespace', 'The reference {ref} must be a full name under {prefix}.', {
      ref: typeof ref === 'string' ? ref : '',
      prefix,
    }),
  );
}

/** Validates a stash index (a non-negative safe integer). */
export function checkStashIndex(index: number): Result<number> {
  if (Number.isSafeInteger(index) && index >= 0) return ok(index);
  return err(invalidArgument('stashIndex', 'A stash index must be a non-negative integer.'));
}

/** The `stash@{n}` selector of a checked index. */
export function stashSelector(index: number): Revspec {
  // `stash@{<digits>}` is non-empty, has no leading '-' and no control character: a Revspec.
  return `stash@{${String(index)}}` as Revspec;
}

/** `HEAD` as a revision. */
// A fixed, valid revision expression (non-empty, no '-', no control character).
export const headRev = 'HEAD' as Revspec;

/** The commit HEAD resolves to. */
// A fixed, valid revision expression (non-empty, no '-', no control character).
const headCommitRev = 'HEAD^{commit}' as Revspec;

/** An object id as a revision. */
export function oidRev(oid: Oid): Revspec {
  // An Oid is 40 or 64 lowercase hex digits: always a valid Revspec.
  return oid as string as Revspec;
}

/** Call options without the abort signal (for steps that must complete once started). */
export function withoutSignal(o?: CallOptions): CallOptions | undefined {
  if (o === undefined) return undefined;
  const rest: { -readonly [K in keyof CallOptions]: CallOptions[K] } = { ...o };
  delete rest.signal;
  return rest;
}

/**
 * The runtime of every `*Cli` class: builds commands for the repository, runs them, and
 * provides the readers shared between ports.
 */
export class WriteContext {
  readonly deps: GitCliWriteEngineDeps;

  constructor(deps: GitCliWriteEngineDeps) {
    this.deps = deps;
  }

  get logger(): Logger {
    return this.deps.logger;
  }

  get fs(): FileSystemPort {
    return this.deps.fs;
  }

  /** Native path functions of the host platform (for paths given by callers or found on disk). */
  get path(): typeof posix {
    return this.deps.installation.platform === 'win32' ? win32 : posix;
  }

  /** A command builder for `repo`. */
  git(repo: RepositoryInfo): GitCommandBuilder {
    return GitCommandBuilder.for(repo, this.deps.installation);
  }

  /** Runs a built command, refining a generic failure with `rules`. */
  async run(
    b: GitCommandBuilder,
    o?: CallOptions,
    rules: readonly Refinement[] = [],
  ): AsyncResult<GitOutput> {
    const stop = aborted(o);
    if (stop !== undefined) return stop;
    const r = await this.deps.executor.run(b.build(), o);
    if (r.ok || rules.length === 0) return r;
    return err(refine(r.error, rules));
  }

  /** Runs a command for its effect only. */
  async exec(
    b: GitCommandBuilder,
    o?: CallOptions,
    rules: readonly Refinement[] = [],
  ): AsyncResult<void> {
    const r = await this.run(b, o, rules);
    return r.ok ? ok(undefined) : r;
  }

  /**
   * Some commands (`git stash`) fail without a word when `index.lock` exists; a generic
   * failure while the lock file is present is reported as `IndexLocked`.
   */
  async explainSilentLock<T>(repo: RepositoryInfo, r: Result<T>, o?: CallOptions): AsyncResult<T> {
    if (r.ok || r.error.code !== 'GitFailed' || stderrOf(r.error).trim() !== '') return r;
    if (!(await this.fs.exists(this.path.join(repo.gitDir, 'index.lock'), o))) return r;
    return err(
      recode(
        r.error,
        'IndexLocked',
        'indexLockPresent',
        'Another git process holds the index lock.',
      ),
    );
  }

  /** The commit HEAD points at, or `null` when HEAD is unborn. */
  async headOid(repo: RepositoryInfo, o?: CallOptions): AsyncResult<Oid | null> {
    const r = await this.run(
      this.git(repo)
        .sub('rev-parse')
        .flag('-q')
        .flag('--verify')
        .rev(headCommitRev)
        .expectExit(0, 1),
      o,
    );
    if (!r.ok) return r;
    if (r.value.exitCode !== 0) return ok(null);
    return oidFromOutput(r.value, 'rev-parse');
  }

  /** Where HEAD points (branch, detached or unborn). */
  async readHead(repo: RepositoryInfo, o?: CallOptions): AsyncResult<HeadState> {
    const sym = await this.run(
      this.git(repo).sub('symbolic-ref').flag('-q').arg('HEAD').expectExit(0, 1),
      o,
    );
    if (!sym.ok) return sym;
    const oid = await this.headOid(repo, o);
    if (!oid.ok) return oid;
    const refText = sym.value.exitCode === 0 ? text(sym.value.stdout).trim() : '';
    if (refText === '') {
      return ok(oid.value === null ? { kind: 'unborn' } : { kind: 'detached', oid: oid.value });
    }
    // symbolic-ref printed the full name of the branch HEAD points at (validated by git).
    const ref = refText as RefName;
    return ok(
      oid.value === null ? { kind: 'unborn', ref } : { kind: 'branch', ref, oid: oid.value },
    );
  }

  /** One ref as `for-each-ref` reports it (annotation included for tags). */
  async readRef(repo: RepositoryInfo, name: RefName, o?: CallOptions): AsyncResult<Ref> {
    const spec = FormatSpec.forEachRef(this.deps.installation.capabilities, {
      enrich: name.startsWith('refs/tags/') ? ['annotation'] : [],
    });
    const r = await this.run(
      this.git(repo).sub('for-each-ref').opt('--format', spec.format).ref(name),
      o,
    );
    if (!r.ok) return r;
    const parsed = new ForEachRefParser(spec.atoms).parseAll(r.value.stdout);
    if (!parsed.ok) return parsed;
    const ref = parsed.value.find((x) => x.name === name);
    if (ref !== undefined) return ok(ref);
    return err(
      engineError('NotFound', 'refMissing', 'The reference {ref} does not exist.', undefined, {
        ref: name,
      }),
    );
  }

  /** The stash entries, `stash@{0}` first (empty when there is no stash). */
  async stashList(repo: RepositoryInfo, o?: CallOptions): AsyncResult<readonly StashRef[]> {
    const spec = FormatSpec.stashList();
    const r = await this.run(
      this.git(repo).sub('stash list').flag('-z').opt('--format', spec.format),
      o,
    );
    if (!r.ok) return r;
    return new StashListParser().parseAll(r.value.stdout);
  }
}
