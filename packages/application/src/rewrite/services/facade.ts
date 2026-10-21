/** The base of the rewrite services: running commands through the pipeline (Template method). */
import { err, type AsyncResult, type Result } from '@git-averse/kernel';
import type { FileSystemPort } from '@git-averse/ports';

import type {
  CommandExecutor,
  CommandResult,
  CommandSpec,
  RunOptions,
} from '../../commands/index.js';
import type { RepositorySession } from '../../session/index.js';
import { rewritePortsOf, type RewritePorts, type RewritePortsSource } from '../ports.js';
import type { RewriteCommandKind, RewriteCommandParams, RewriteCommandResults } from '../types.js';

/** What every rewrite service needs. */
export interface RewriteServiceDeps {
  readonly executor: CommandExecutor;
  /** Where the rewrite ports come from for reads (default: the session's engine). */
  readonly ports?: RewritePortsSource;
  /** Reads conflicted files (`ConflictService.parse`). */
  readonly fs?: FileSystemPort;
}

/** Runs rewrite commands; subclasses convert their arguments into parameters. */
export abstract class RewriteFacade {
  protected readonly executor: CommandExecutor;
  protected readonly source: RewritePortsSource | undefined;

  constructor(deps: RewriteServiceDeps) {
    this.executor = deps.executor;
    this.source = deps.ports;
  }

  /** The rewrite ports of `session` (for reads that do not go through the pipeline). */
  protected ports(session: RepositorySession): Result<RewritePorts> {
    return rewritePortsOf(session, this.source);
  }

  protected async command<K extends RewriteCommandKind>(
    session: RepositorySession,
    type: K,
    params: RewriteCommandParams[K],
    o?: RunOptions,
  ): AsyncResult<CommandResult<RewriteCommandResults[K]>> {
    // The rewrite kinds are registered under their type strings (`createRewriteHandlers`) but
    // are not in the pipeline's closed `CommandKind` union yet (see `rewrite/index.ts`).
    const spec = { type, params } as unknown as CommandSpec;
    const r = await this.executor.run(session, spec, o);
    // The value comes from the handler registered for `type`, whose execute returns
    // `RewriteCommandResults[K]`; the pipeline's own result map is `unknown` for it.
    return r as Result<CommandResult<RewriteCommandResults[K]>>;
  }

  /** Runs after a conversion; conversion errors are returned without running anything. */
  protected commandWith<K extends RewriteCommandKind, T>(
    converted: Result<T>,
    session: RepositorySession,
    type: K,
    build: (value: T) => RewriteCommandParams[K],
    o?: RunOptions,
  ): AsyncResult<CommandResult<RewriteCommandResults[K]>> {
    if (!converted.ok) return Promise.resolve(err(converted.error));
    return this.command(session, type, build(converted.value), o);
  }
}
