/**
 * `runCli`: the developer CLI `git-averse-core` (Facade over `createCore` and the API client).
 *
 *   doctor [--json]
 *   open <path> graph|refs|status|diff|history|details [--json] [view options]
 *   serve --message-port [--once]
 *
 * Exit codes: 0 success, 1 failure (an `AppError`, or a failing `doctor` check), 2 usage
 * error, 130 cancelled. Errors are printed redacted on stderr (`error: <Code>: <message>`, or a
 * JSON object with `--json`); stdout carries only the command's output.
 */
import { resolve } from 'node:path';

import { Command, CommanderError, InvalidArgumentError, Option } from 'commander';

import { ConsoleLoggerSink } from '@git-averse/adapter-node';
import { graphRowsFromDto, type ApiClient, type ApiMethods } from '@git-averse/api';
import { logLevels, type AppError, type AsyncResult, type LogLevel } from '@git-averse/kernel';
import type { EnvPort } from '@git-averse/ports';

import { logLevelEnvVar } from '../config.js';
import { createCore, coreVersion, type Core, type CoreOptions } from '../core.js';
import { isOneOf } from '../util.js';

import {
  formatError,
  formatErrorJson,
  renderDetails,
  renderDiff,
  renderDoctor,
  renderGraph,
  renderHistory,
  renderRefs,
  renderStatus,
  type PrintableError,
} from './format.js';
import { startCoreWorker, type CoreWorker, type CoreWorkerOptions } from './serve.js';

/** Where the CLI writes. */
export interface TextSink {
  write(text: string): unknown;
}

/** Output streams of one run. */
export interface CliIo {
  readonly stdout: TextSink;
  readonly stderr: TextSink;
}

/** Process exit codes of the CLI. */
export const exitCodes = Object.freeze({ ok: 0, failure: 1, usage: 2, cancelled: 130 });

/** Seams and extras of {@link runCli}; production callers pass at most `signal`. */
export interface RunCliOptions {
  /** Aborting it cancels the running command (exit code 130). */
  readonly signal?: AbortSignal;
  /** Environment given to `createCore`. */
  readonly env?: EnvPort;
  /** Replaces `createCore` (tests). */
  readonly create?: (options: CoreOptions) => AsyncResult<Core>;
  /** Replaces `startCoreWorker` (tests). */
  readonly startWorker?: (options: CoreWorkerOptions) => AsyncResult<CoreWorker>;
  /** Node flags and entry of the `serve` worker (tests running from TypeScript source). */
  readonly worker?: Pick<CoreWorkerOptions, 'execArgv' | 'workerFile'>;
}

const views = ['graph', 'refs', 'status', 'diff', 'history', 'details'] as const;
type View = (typeof views)[number];

const diffSpecs = ['worktree', 'index', 'head'] as const;

interface Globals {
  readonly git?: string;
  readonly appData?: string;
  readonly logLevel?: LogLevel;
}

interface OpenOptions {
  readonly json?: boolean;
  readonly limit?: number;
  readonly order?: 'topo' | 'date' | 'auto';
  readonly commit?: string;
  readonly spec?: (typeof diffSpecs)[number];
  readonly file?: string;
}

const defaultGraphLimit = 50;

function positiveInt(text: string): number {
  if (!/^\d+$/.test(text) || Number(text) < 1 || !Number.isSafeInteger(Number(text))) {
    throw new InvalidArgumentError('must be a positive integer.');
  }
  return Number(text);
}

function logLevelArg(text: string): LogLevel {
  const level = text.toLowerCase();
  if (level === 'silent' || isOneOf(logLevels, level)) return level;
  throw new InvalidArgumentError(`must be one of ${[...logLevels, 'silent'].join(', ')}.`);
}

function failureCode(error: PrintableError): number {
  return error.code === 'Cancelled' ? exitCodes.cancelled : exitCodes.failure;
}

/** Runs the CLI with `argv` (without the node and script entries); never throws. */
export async function runCli(
  argv: readonly string[],
  io: CliIo,
  options: RunCliOptions = {},
): Promise<number> {
  let code: number = exitCodes.ok;
  const program = new Command();
  program
    .name('git-averse-core')
    .description('Developer CLI of the Git-Averse headless core.')
    .version(coreVersion, '-V, --version')
    .option('--git <path>', 'git executable to use')
    .option('--app-data <dir>', 'per-user data directory')
    .addOption(new Option('--log-level <level>', 'log level on stderr').argParser(logLevelArg))
    .exitOverride()
    .configureOutput({
      writeOut: (s) => io.stdout.write(s),
      writeErr: (s) => io.stderr.write(s),
    });

  const coreOptions = (g: Globals): CoreOptions => ({
    ...(g.git === undefined ? {} : { gitPath: g.git }),
    ...(g.appData === undefined ? {} : { appDataDir: g.appData }),
    ...logLevelOf(g),
    ...(options.env === undefined ? {} : { env: options.env }),
    sinks: [new ConsoleLoggerSink({ stream: io.stderr })],
  });

  /**
   * The CLI is quiet by default (`error`): expected failures such as "not a repository" are
   * reported once, as the command's error. `--log-level` or `GIT_AVERSE_LOG` turns logs on.
   */
  const logLevelOf = (g: Globals): { logLevel?: LogLevel } => {
    if (g.logLevel !== undefined) return { logLevel: g.logLevel };
    // The same environment the core reads: an injected one never falls back to the process's.
    const fromEnv =
      options.env === undefined ? process.env[logLevelEnvVar] : options.env.get(logLevelEnvVar);
    return fromEnv === undefined || fromEnv === '' ? { logLevel: 'error' } : {};
  };

  const report = (error: PrintableError, json: boolean): number => {
    io.stderr.write(`${json ? formatErrorJson(error) : formatError(error)}\n`);
    return failureCode(error);
  };

  /** Starts a core, runs `fn`, and always disposes the core. */
  const withCore = async (
    cmd: Command,
    json: boolean,
    fn: (core: Core) => Promise<number>,
  ): Promise<number> => {
    const globals = cmd.optsWithGlobals<Globals>();
    if (options.signal?.aborted === true) return exitCodes.cancelled;
    const created = await (options.create ?? createCore)(coreOptions(globals));
    if (!created.ok) return report(created.error, json);
    try {
      return await fn(created.value);
    } finally {
      await created.value.dispose();
    }
  };

  const callOpts = options.signal === undefined ? undefined : { signal: options.signal };

  program
    .command('doctor')
    .description(
      'Print the git installation, capabilities, scheduler defaults and watcher backend.',
    )
    .option('--json', 'machine-readable output')
    .action(async (opts: { json?: boolean }, cmd: Command) => {
      const json = opts.json === true;
      code = await withCore(cmd, json, async ({ client }) => {
        const r = await client.call('app.doctor', {}, callOpts);
        if (!r.ok) return report(r.error, json);
        io.stdout.write(json ? `${JSON.stringify(r.value)}\n` : renderDoctor(r.value));
        return r.value.checks.every((c) => c.ok) ? exitCodes.ok : exitCodes.failure;
      });
    });

  program
    .command('open')
    .description('Open a repository and print one view of it.')
    .argument('<path>', 'a path inside the repository')
    .argument('<view>', `one of ${views.join(', ')}`)
    .option('--json', 'machine-readable output')
    .option('--limit <n>', 'graph: commits to print (default 50)', positiveInt)
    .addOption(
      new Option('--order <order>', 'graph: commit order').choices(['topo', 'date', 'auto']),
    )
    .option('--commit <oid>', 'diff, details: the commit (default: HEAD for details)')
    .addOption(
      new Option('--spec <spec>', 'diff: what to compare (default worktree)').choices(diffSpecs),
    )
    .option('--file <path>', 'history: the file; diff: print this file only')
    .action(async (path: string, viewName: string, opts: OpenOptions, cmd: Command) => {
      const json = opts.json === true;
      if (!isOneOf(views, viewName)) {
        io.stderr.write(`error: unknown view "${viewName}" (expected ${views.join(', ')})\n`);
        code = exitCodes.usage;
        return;
      }
      const view = viewName;
      if (view === 'history' && opts.file === undefined) {
        io.stderr.write('error: the history view needs --file <path>\n');
        code = exitCodes.usage;
        return;
      }
      code = await withCore(cmd, json, (core) =>
        runView(core.client, path, view, opts, io, callOpts, report),
      );
    });

  program
    .command('serve')
    .description('Serve the core to an ApiClient over a worker_threads MessagePort (demo).')
    .requiredOption('--message-port', 'serve over a MessagePort')
    .option('--once', 'report readiness and shut down (smoke test)')
    .action(async (opts: { once?: boolean }, cmd: Command) => {
      const g = cmd.optsWithGlobals<Globals>();
      const start = options.startWorker ?? startCoreWorker;
      const started = await start({
        core: {
          ...(g.git === undefined ? {} : { gitPath: g.git }),
          ...(g.appData === undefined ? {} : { appDataDir: g.appData }),
          ...(g.logLevel === undefined ? {} : { logLevel: g.logLevel }),
        },
        ...options.worker,
      });
      if (!started.ok) {
        code = report(started.error, true);
        return;
      }
      const worker = started.value;
      io.stdout.write(
        `${JSON.stringify({ serving: 'message-port', version: worker.version, protocol: worker.protocol })}\n`,
      );
      const outcome =
        opts.once === true
          ? 'done'
          : await Promise.race([
              untilAborted(options.signal).then(() => 'aborted' as const),
              worker.exited.then((exitCode) => ({ exitCode })),
            ]);
      await worker.close();
      if (typeof outcome === 'object') {
        // The worker died on its own: there is nothing left to serve.
        code = report(
          {
            code: 'Internal',
            message: {
              key: 'error.host.workerExited',
              fallback: 'The core worker exited with code {exitCode}.',
              params: { exitCode: outcome.exitCode },
            },
          },
          true,
        );
        return;
      }
      code = options.signal?.aborted === true ? exitCodes.cancelled : exitCodes.ok;
    });

  program.showHelpAfterError(false);
  for (const c of program.commands) {
    c.allowExcessArguments(false)
      .exitOverride()
      .configureOutput({
        writeOut: (s) => io.stdout.write(s),
        writeErr: (s) => io.stderr.write(s),
      });
  }

  try {
    await program.parseAsync([...argv], { from: 'user' });
    return code;
  } catch (e: unknown) {
    if (e instanceof CommanderError) {
      // help and version are successes; everything else is a usage error (already printed).
      return e.exitCode === 0 ? exitCodes.ok : exitCodes.usage;
    }
    // Defensive: an action threw instead of returning a Result (a defect). Print it redacted.
    io.stderr.write(
      `${formatError({
        code: 'Internal',
        message: {
          key: 'error.host.unexpected',
          fallback: 'Unexpected failure: {error}',
          params: { error: String(e) },
        },
      })}\n`,
    );
    return exitCodes.failure;
  }
}

function untilAborted(signal: AbortSignal | undefined): Promise<void> {
  if (signal === undefined) return new Promise<void>(() => undefined);
  if (signal.aborted) return Promise.resolve();
  return new Promise<void>((resolve) => {
    signal.addEventListener(
      'abort',
      () => {
        resolve();
      },
      { once: true },
    );
  });
}

type Reporter = (error: PrintableError | AppError, json: boolean) => number;
type CallOpts = { readonly signal: AbortSignal } | undefined;

type Res<T> = { ok: true; value: T } | { ok: false; error: PrintableError };

/** Opens `path`, prints `view`, closes the repository. */
async function runView(
  client: ApiClient,
  path: string,
  view: View,
  o: OpenOptions,
  io: CliIo,
  callOpts: CallOpts,
  report: Reporter,
): Promise<number> {
  const json = o.json === true;
  const out = (text: string, value: unknown): void => {
    io.stdout.write(json ? `${JSON.stringify(value)}\n` : text);
  };
  // The API wants absolute paths; relative ones (`.`) mean the CLI's working directory.
  const opened = await client.call('repos.open', { path: resolve(path) }, callOpts);
  if (!opened.ok) return report(opened.error, json);
  const repoId = opened.value.repoId;
  try {
    const run = async (): Promise<Res<true>> => {
      switch (view) {
        case 'status': {
          const r = await client.call('status.get', { repoId }, callOpts);
          if (!r.ok) return r;
          out(renderStatus(r.value), r.value);
          return { ok: true, value: true };
        }
        case 'refs': {
          const r = await client.call('refs.list', { repoId }, callOpts);
          if (!r.ok) return r;
          out(renderRefs(r.value), r.value);
          return { ok: true, value: true };
        }
        case 'graph': {
          const limit = o.limit ?? defaultGraphLimit;
          const handle = await client.call(
            'graph.open',
            { repoId, initialLimit: limit, ...(o.order === undefined ? {} : { order: o.order }) },
            callOpts,
          );
          if (!handle.ok) return handle;
          const rows = [];
          const end = Math.min(handle.value.total, limit);
          for (let from = 0; from < end; from += 1000) {
            const w = await client.call(
              'graph.rows',
              { handle: handle.value.id, from, to: Math.min(end, from + 1000) },
              callOpts,
            );
            if (!w.ok) return w;
            rows.push(...graphRowsFromDto(w.value));
          }
          await client.call('graph.close', { handle: handle.value.id });
          out(renderGraph(rows), { handle: handle.value, rows });
          return { ok: true, value: true };
        }
        case 'diff': {
          const spec = diffSpec(o);
          if (o.file !== undefined) {
            const r = await client.call('diff.file', { repoId, spec, path: o.file }, callOpts);
            if (!r.ok) return r;
            out(renderFileDiff(r.value), r.value);
            return { ok: true, value: true };
          }
          const r = await client.call('diff.summary', { repoId, spec }, callOpts);
          if (!r.ok) return r;
          out(renderDiff(r.value), r.value);
          return { ok: true, value: true };
        }
        case 'history': {
          const r = await client.call(
            'history.file',
            {
              repoId,
              path: o.file ?? '',
              ...(o.limit === undefined ? {} : { limit: Math.min(o.limit, 1000) }),
            },
            callOpts,
          );
          if (!r.ok) return r;
          out(renderHistory(r.value.items), r.value);
          return { ok: true, value: true };
        }
        case 'details': {
          const oid = await commitOid(client, repoId, o, callOpts);
          if (!oid.ok) return oid;
          const r = await client.call('commit.details', { repoId, oid: oid.value }, callOpts);
          if (!r.ok) return r;
          out(renderDetails(r.value), r.value);
          return { ok: true, value: true };
        }
      }
    };
    const result = await run();
    return result.ok ? exitCodes.ok : report(result.error, json);
  } finally {
    await client.call('repos.close', { repoId });
  }
}

type DiffSpecParam = ApiMethods['diff.summary']['params']['spec'];

async function commitOid(
  client: ApiClient,
  repoId: string,
  o: OpenOptions,
  callOpts: CallOpts,
): Promise<Res<string>> {
  if (o.commit !== undefined) return { ok: true, value: o.commit };
  const status = await client.call('status.get', { repoId }, callOpts);
  if (!status.ok) return status;
  const oid = status.value.head.oid;
  if (oid === undefined) {
    return {
      ok: false,
      error: {
        code: 'NotFound',
        message: { key: 'error.host.noHead', fallback: 'The repository has no commits yet.' },
      },
    };
  }
  return { ok: true, value: oid };
}

function diffSpec(o: OpenOptions): DiffSpecParam {
  return o.commit !== undefined
    ? { kind: 'commit', oid: o.commit }
    : { kind: o.spec ?? 'worktree' };
}

function renderFileDiff(d: ApiMethods['diff.file']['result']): string {
  const lines: string[] = [];
  for (const h of d.hunks) {
    lines.push(
      `@@ -${String(h.header.oldStart)},${String(h.header.oldLines)} +${String(h.header.newStart)},${String(h.header.newLines)} @@${h.header.section === undefined ? '' : ` ${h.header.section}`}`,
    );
    for (const l of h.lines)
      lines.push(`${l.kind === 'add' ? '+' : l.kind === 'del' ? '-' : ' '}${l.text}`);
  }
  return lines.length === 0 ? '(no textual changes)\n' : `${lines.join('\n')}\n`;
}
