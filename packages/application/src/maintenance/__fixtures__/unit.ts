/** Unit-test support: a recording `MaintenancePort`, a command context over it, a fake clock. */
import { createTestSession } from '@git-averse/application-testing';
import { AppError, err, ok, type AsyncResult, type CallOptions } from '@git-averse/kernel';
import type { MaintenancePort, ReadEngine, WriteEngine } from '@git-averse/ports';
import { scenarioBuilder } from '@git-averse/testing';

import type { CommandContext, Progress } from '../../commands/index.js';
import type { MaintenanceExtrasPort } from '../ports.js';

/** One recorded call. */
export interface Call {
  readonly method: string;
  readonly args: readonly unknown[];
  readonly options?: CallOptions | undefined;
}

/** A scriptable port: `failures[method]` makes that method answer an error. */
export class FakeMaintenance implements MaintenancePort {
  readonly calls: Call[] = [];
  readonly failures = new Map<string, AppError>();
  graph = { present: true, changedPaths: true };
  /** Awaited inside every call (to interleave cancellation). */
  gate: (() => Promise<void>) | undefined;

  async #call(method: string, args: readonly unknown[], o?: CallOptions): AsyncResult<void> {
    this.calls.push({ method, args, options: o });
    if (this.gate !== undefined) await this.gate();
    const f = this.failures.get(method);
    return f === undefined ? ok(undefined) : err(f);
  }

  writeCommitGraph(
    repo: unknown,
    opts: { readonly changedPaths: boolean },
    o?: CallOptions,
  ): AsyncResult<void> {
    return this.#call('writeCommitGraph', [opts], o);
  }

  async hasCommitGraph(
    _repo: unknown,
    o?: CallOptions,
  ): AsyncResult<{ readonly present: boolean; readonly changedPaths: boolean }> {
    this.calls.push({ method: 'hasCommitGraph', args: [], options: o });
    const f = this.failures.get('hasCommitGraph');
    return f === undefined ? ok(this.graph) : err(f);
  }

  gc(
    _repo: unknown,
    opts: { readonly prune?: string; readonly auto?: boolean },
    o?: CallOptions,
  ): AsyncResult<void> {
    return this.#call('gc', [opts], o);
  }

  methods(): string[] {
    return this.calls.map((c) => c.method);
  }
}

/** Fake extras recording calls. */
export class FakeExtras implements MaintenanceExtrasPort {
  readonly calls: string[] = [];
  failure: AppError | undefined;
  runMaintenance(): ReturnType<NonNullable<MaintenanceExtrasPort['runMaintenance']>> {
    this.calls.push('runMaintenance');
    return Promise.resolve(this.failure === undefined ? ok({}) : err(this.failure));
  }
  lfsPrune(): ReturnType<NonNullable<MaintenanceExtrasPort['lfsPrune']>> {
    this.calls.push('lfsPrune');
    return Promise.resolve(
      this.failure === undefined ? ok({ details: { pruned: 3 } }) : err(this.failure),
    );
  }
}

/** A deterministic monotonic clock advancing 10 ms per read. */
export function steppingClock(): { monotonic(): number } {
  let t = 0;
  return { monotonic: () => (t += 10) };
}

/** `AppError` with a given code. */
export function appError(code: AppError['code'], fallback: string = code): AppError {
  return AppError.create({ code, message: { key: `fake.${code}`, fallback } });
}

/** A port whose every method answers `Err(Unsupported)` (the executor's Null object). */
export function unsupportedMaintenance(): FakeMaintenance {
  const p = new FakeMaintenance();
  for (const m of ['gc', 'writeCommitGraph', 'hasCommitGraph']) {
    p.failures.set(m, appError('Unsupported'));
  }
  return p;
}

/** A context whose `engine.maintenance` is `port` (or absent). */
export async function maintenanceContext(
  port: MaintenancePort | undefined,
  o: { readonly signal?: AbortSignal; readonly shallow?: boolean } = {},
): Promise<{
  readonly ctx: CommandContext;
  readonly progress: Progress[];
  dispose(): Promise<void>;
}> {
  const session = await createTestSession({
    readModel: scenarioBuilder({ path: '/repo' })
      .commit('a', { files: { 'a.txt': 'a\n' } })
      .build(),
  });
  const base = session.engine as ReadEngine & WriteEngine;
  const engine = { ...base, maintenance: port } as unknown as ReadEngine & WriteEngine;
  // Like the executor's `commandEngine`: `ctx.engine` has every write port, a missing one being
  // a Null object answering `Err(Unsupported)`; only the session engine shows it is absent.
  const ctxEngine = { ...engine, maintenance: port ?? unsupportedMaintenance() } as ReadEngine &
    WriteEngine;
  const progress: Progress[] = [];
  const info = o.shallow === true ? { ...session.info, isShallow: true } : session.info;
  const ctx: CommandContext = {
    session: { ...session, info, engine } as unknown as CommandContext['session'],
    engine: ctxEngine,
    signal: o.signal ?? new AbortController().signal,
    output: () => undefined,
    progress: (p) => progress.push(p),
    logger: session.logger,
  };
  return { ctx, progress, dispose: () => session.dispose() };
}
