/**
 * Decorators over a {@link GitRunner}: timing metrics and structured logging, added without
 * changing the executor (architecture.md §5, "Decorator").
 */
import type {
  AppError,
  AsyncResult,
  CallOptions,
  Logger,
  Metrics,
  Result,
} from '@git-averse/kernel';
import type { ClockPort } from '@git-averse/ports';

import type { GitCommand } from '../command/git-command.js';

import type { GitOutput, GitOutputMeta, GitRunner, GitStream, RunOptions } from './executor.js';

function outcome(r: Result<unknown>): string {
  return r.ok ? 'ok' : r.error.code;
}

/**
 * Records `git.duration_ms` (histogram) and `git.calls` (counter) per subcommand and outcome
 * (`ok` or the `ErrorCode`), measured on the monotonic clock around the whole call
 * (queueing included). For streams the duration ends when `done` settles.
 */
export class TimingGitExecutor implements GitRunner {
  readonly #inner: GitRunner;
  readonly #clock: Pick<ClockPort, 'monotonic'>;
  readonly #metrics: Metrics;

  constructor(
    inner: GitRunner,
    deps: { readonly clock: Pick<ClockPort, 'monotonic'>; readonly metrics: Metrics },
  ) {
    this.#inner = inner;
    this.#clock = deps.clock;
    this.#metrics = deps.metrics;
  }

  async run(cmd: GitCommand, o?: RunOptions): AsyncResult<GitOutput> {
    const t0 = this.#clock.monotonic();
    const r = await this.#inner.run(cmd, o);
    this.#record(cmd, r, t0, 'run');
    return r;
  }

  stream(cmd: GitCommand, o?: CallOptions): GitStream {
    const t0 = this.#clock.monotonic();
    const s = this.#inner.stream(cmd, o);
    void s.done.then((r) => {
      this.#record(cmd, r, t0, 'stream');
    });
    return s;
  }

  #record(cmd: GitCommand, r: Result<unknown>, t0: number, mode: 'run' | 'stream'): void {
    const tags = { subcommand: cmd.subcommand, outcome: outcome(r), mode };
    this.#metrics
      .histogram('git.duration_ms', tags)
      .observe(Math.max(0, this.#clock.monotonic() - t0));
    this.#metrics.counter('git.calls', tags).inc();
  }
}

/**
 * Logs every call once it settles: `debug` for successes, `warn` for failures other than
 * `Cancelled` (which is `debug`), always with the redacted argv, never with stdin, stdout or
 * unredacted stderr. A `correlationId` from the call options is bound to the record.
 */
export class LoggingGitExecutor implements GitRunner {
  readonly #inner: GitRunner;
  readonly #logger: Logger;

  constructor(inner: GitRunner, logger: Logger) {
    this.#inner = inner;
    this.#logger = logger;
  }

  async run(cmd: GitCommand, o?: RunOptions): AsyncResult<GitOutput> {
    const r = await this.#inner.run(cmd, o);
    this.#log(
      cmd,
      o,
      r.ok ? { exitCode: r.value.exitCode, durationMs: r.value.durationMs } : r.error,
    );
    return r;
  }

  stream(cmd: GitCommand, o?: CallOptions): GitStream {
    const s = this.#inner.stream(cmd, o);
    void s.done.then((r: Result<GitOutputMeta>) => {
      this.#log(
        cmd,
        o,
        r.ok ? { exitCode: r.value.exitCode, durationMs: r.value.durationMs } : r.error,
      );
    });
    return s;
  }

  #log(
    cmd: GitCommand,
    o: CallOptions | undefined,
    r: AppError | { readonly exitCode: number; readonly durationMs: number },
  ): void {
    const log =
      o?.correlationId === undefined
        ? this.#logger
        : this.#logger.child({ correlationId: o.correlationId });
    if ('code' in r) {
      const fields = {
        command: cmd.redactedArgv,
        code: r.code,
        ...(r.details.exitCode === undefined ? {} : { exitCode: r.details.exitCode }),
        ...(r.details.stderrTail === undefined ? {} : { stderrTail: r.details.stderrTail }),
      };
      if (r.code === 'Cancelled') log.debug('git.cancelled', fields);
      else log.warn('git.failed', fields);
      return;
    }
    log.debug('git.ok', {
      command: cmd.redactedArgv,
      exitCode: r.exitCode,
      durationMs: r.durationMs,
    });
  }
}
