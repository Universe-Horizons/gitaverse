/**
 * `createCore`: the composition root (Facade) that wires the headless core for Node hosts:
 * locator, scheduler and executor, read and write engines (one composite per repository),
 * registry and governor, query services and app state, the command pipeline (local handlers,
 * signing, undo journal), the Round 2 features (remote, rewrite, hosting, productivity and
 * maintenance; see `features.ts`) and an `ApiServer` with its method groups (read, app state,
 * local, remote, rewrite, hosting, productivity) plus an in-process `ApiClient`.
 */
import { BundledGitStrategy, type BundledGitOptions } from '@git-averse/adapter-git-bundled';
import { GpgCli } from '@git-averse/adapter-gpg';
import {
  JsonFileDocumentStore,
  NodeEnv,
  NodeFileSystem,
  NodeFileWatcher,
  NodeHttpClient,
  NodeProcessSpawner,
  RingBufferSink,
  ConsoleLoggerSink,
  SystemClock,
} from '@git-averse/adapter-node';
import {
  ApiClient,
  ApiServer,
  InProcessTransport,
  LogEventSink,
  appStateMethods,
  readMethods,
  type MethodGroup,
  type ReadServices,
} from '@git-averse/api';
import { localMethods } from '@git-averse/api-local';
import {
  AppStateService,
  AvatarService,
  CommitDetailsService,
  CommitGraphMaintenance,
  CommitGraphService,
  CommitSearchService,
  DiffService,
  DomainGraphLayout,
  BlobService,
  FileHistoryService,
  GravatarProvider,
  RefsService,
  RepositoryRegistry,
  ResourceGovernor,
  StatusService,
  createCompositeEngine,
  CommandExecutor,
  CommandRegistry,
  DiagnosticsService,
  SigningService,
  SnapshotStore,
  UndoBackupStrategy,
  UndoJournal,
  createLocalServices,
  localHandlers,
  signingHandlers,
  type EngineFactory,
  type LocalServices,
} from '@git-averse/application';
import type { RepositoryInfo } from '@git-averse/domain';
import {
  createGitCliReadEngine,
  createGitCliWriteEngine,
  type GitCliReadEngine,
} from '@git-averse/git-cli-engine';
import {
  CatFileBatchPool,
  GitExecutor,
  GitLocator,
  LoggingGitExecutor,
  ProcessScheduler,
  StderrClassifier,
  TimingGitExecutor,
  type GitInstallation,
} from '@git-averse/git-cli-exec';
import {
  AppError,
  createLogger,
  err,
  noopMetrics,
  ok,
  redact,
  type AsyncResult,
  type CallOptions,
  type LogLevel,
  type Logger,
  type LoggerSink,
  type Metrics,
} from '@git-averse/kernel';
import type {
  ClockPort,
  DocumentStorePort,
  EnvPort,
  FileSystemPort,
  FileWatcherPort,
  GitEngine,
  HttpClientPort,
  ProcessSpawnerPort,
} from '@git-averse/ports';

import { appName, resolveCoreConfig, type CoreLimits, type CoreLimitsInput } from './config.js';
import { doctorChecks } from './doctor.js';
import {
  createFeatures,
  type CoreFeatures,
  type FeatureOptions,
  type FeatureOverrides,
} from './features.js';
import { maintenanceMethods } from './maintenance-methods.js';

/** Name and version reported by `app.version`. */
export const coreVersion = '0.1.0';

/** The query services the read method group uses. */
export type QueryServices = ReadServices;

/** The command pipeline and the services over it (served by the `api-local` group). */
export interface CoreCommands {
  readonly executor: CommandExecutor;
  readonly registry: CommandRegistry;
  readonly journal: UndoJournal;
  readonly services: LocalServices;
  readonly signing: SigningService;
}

/** Everything the method groups of later waves need (`groups` receive it). */
export interface CoreDeps {
  readonly installation: GitInstallation;
  readonly executor: GitExecutor;
  readonly scheduler: ProcessScheduler;
  readonly registry: RepositoryRegistry;
  readonly governor: ResourceGovernor;
  readonly queries: QueryServices;
  readonly appState: AppStateService;
  readonly store: DocumentStorePort;
  readonly clock: ClockPort;
  readonly logger: Logger;
  readonly metrics: Metrics;
  /** Additive: the command pipeline (registered with the local and signing handlers). */
  readonly commands: CoreCommands;
  /**
   * Additive (Round 2): the remote, rewrite, hosting, productivity and maintenance services,
   * whose handlers are registered on `commands.registry`.
   */
  readonly features: CoreFeatures;
}

/**
 * Replacements for the OS ports (test seams; production hosts leave them out). Anything given
 * is used as is and is not disposed by the core.
 */
export interface CorePortOverrides extends FeatureOverrides {
  readonly fs?: FileSystemPort;
  readonly spawner?: ProcessSpawnerPort;
  readonly watcher?: FileWatcherPort;
  readonly clock?: ClockPort;
  readonly store?: DocumentStorePort;
  readonly metrics?: Metrics;
  readonly http?: HttpClientPort;
}

/** Options of {@link createCore}. */
export interface CoreOptions {
  /** Preferred git executable (an explicit choice never falls back to another git). */
  readonly gitPath?: string;
  /** Per-user data directory (default: the environment's, `~/.config/git-averse`, ...). */
  readonly appDataDir?: string;
  /** Default: `GIT_AVERSE_LOG`, else `warn`. */
  readonly logLevel?: LogLevel;
  /**
   * Additive: diagnostics opt-in; inherited `GIT_TRACE*` variables reach git, with
   * `GIT_TRACE_REDACT=1` pinned (ADR-0002 amendment 2026-10-21). Default false.
   */
  readonly inheritGitTrace?: boolean;
  /** Log destinations (default: the console on stderr). Flushed by `dispose()`. */
  readonly sinks?: readonly LoggerSink[];
  /**
   * Method groups added after the built-in ones (read, app state, local, remote, rewrite,
   * hosting, productivity), in order.
   */
  readonly groups?: readonly ((deps: CoreDeps) => MethodGroup)[];
  readonly limits?: CoreLimitsInput;
  /** Default: `NodeEnv('git-averse')`. */
  readonly env?: EnvPort;
  /** Additive: replacements for the OS ports. */
  readonly overrides?: CorePortOverrides;
  /** Additive (Round 2): hosting providers, OAuth clients, terminal shell, network timeouts. */
  readonly features?: FeatureOptions;
  /**
   * Additive (Round 2, F-155): the bundled git, tried before the system git when `gitPath` is
   * not given. Its root defaults to `GIT_AVERSE_BUNDLED_GIT`; without a root, or with a
   * missing or unusable bundle, the system git is used.
   */
  readonly bundledGit?: BundledGitOptions;
}

/** A running core. */
export interface Core {
  readonly server: ApiServer;
  /** A client connected to `server` in process. */
  readonly client: ApiClient;
  readonly deps: CoreDeps;
  /** Additive: the effective limits. */
  readonly limits: CoreLimits;
  /** Additive: where the in-memory log ring (last 500 records) is read, e.g. by diagnostics. */
  readonly recentLogs: RingBufferSink;
  /**
   * Stops everything: cancels in-flight requests (killing their git processes), closes the
   * repositories, stops the object pools, waits for the scheduler to drain and flushes the
   * log sinks. Idempotent; concurrent calls share one run; never rejects.
   */
  dispose(): Promise<void>;
}

/** Steps of `dispose()`, in order (logged as `core.dispose.step`). */
export const disposeSteps = [
  'server',
  'registry',
  'pools',
  'scheduler',
  'services',
  'sinks',
] as const;

const logRingCapacity = 500;
const drainPollMs = 10;

function internal(e: unknown): AppError {
  return AppError.create({
    code: 'Internal',
    message: { key: 'error.host.startup', fallback: 'The core could not start.' },
    details: { error: redact(String(e)) },
    cause: e,
  });
}

/** Resolves when the scheduler has no running or queued request, or after `graceMs`. */
async function drainScheduler(
  scheduler: ProcessScheduler,
  clock: ClockPort,
  graceMs: number,
): Promise<boolean> {
  const idle = (): boolean => scheduler.stats.running === 0 && scheduler.stats.queued === 0;
  if (idle()) return true;
  const deadline = clock.monotonic() + graceMs;
  return new Promise<boolean>((resolve) => {
    const poll = (): void => {
      if (idle()) {
        resolve(true);
        return;
      }
      if (clock.monotonic() >= deadline) {
        resolve(false);
        return;
      }
      clock.setTimeout(poll, drainPollMs);
    };
    poll();
  });
}

/**
 * Wires and starts the core.
 *
 * @returns Err `GitNotFound` / `GitVersionUnsupported` when no usable git exists, `InvalidArgument`
 *   for an invalid option, `Internal` when a component fails to start (everything already
 *   created is stopped first).
 */
export async function createCore(options: CoreOptions = {}): AsyncResult<Core> {
  const undo: (() => Promise<void> | void)[] = [];
  let sinks: readonly LoggerSink[] = [];
  const rollback = async (): Promise<void> => {
    for (const fn of undo.splice(0).reverse()) {
      try {
        await fn();
      } catch {
        // Best effort: the original failure is what the caller needs.
      }
    }
  };
  try {
    const env = options.env ?? new NodeEnv(appName);
    const config = resolveCoreConfig(options, env);
    if (!config.ok) return config;
    const { limits, logLevel } = config.value;
    const ov = options.overrides ?? {};
    const clock = ov.clock ?? new SystemClock();
    const metrics = ov.metrics ?? noopMetrics;

    const ring = new RingBufferSink(logRingCapacity);
    const logSink = new LogEventSink('warn');
    const userSinks = options.sinks ?? [new ConsoleLoggerSink({ level: logLevel })];
    sinks = userSinks;
    const logger = createLogger([...userSinks, ring, logSink], logLevel, { clock });

    const fs = ov.fs ?? new NodeFileSystem();
    const spawner = ov.spawner ?? new NodeProcessSpawner();
    const locatorDeps = {
      env,
      fs,
      spawner,
      logger,
      envPolicy: { inheritTrace: options.inheritGitTrace === true },
    };
    // An explicit `gitPath` never falls back; otherwise a usable bundled git comes first.
    const bundled =
      options.gitPath === undefined
        ? await new BundledGitStrategy(locatorDeps, options.bundledGit).locate()
        : ok(null);
    const located =
      bundled.ok && bundled.value !== null
        ? ok(bundled.value)
        : bundled.ok
          ? await new GitLocator(locatorDeps).locate(options.gitPath)
          : bundled;
    if (!located.ok) {
      await flushSinks(userSinks, logger);
      return located;
    }
    const installation = located.value;

    const scheduler = new ProcessScheduler({
      maxConcurrent: limits.maxConcurrentGit,
      reservedInteractive: limits.reservedInteractive,
      perRepoMax: limits.perRepoMax,
      clock,
      metrics,
    });
    const executor = new GitExecutor({
      spawner,
      scheduler,
      clock,
      logger,
      metrics,
      classifier: new StderrClassifier(),
    });
    const runner = new LoggingGitExecutor(
      new TimingGitExecutor(executor, { clock, metrics }),
      logger,
    );

    const readEngineFor = (): GitCliReadEngine =>
      createGitCliReadEngine({
        installation,
        executor: runner,
        pool: (repo: RepositoryInfo) =>
          new CatFileBatchPool(runner, repo, {
            max: limits.catFilePerRepo,
            idleMs: limits.catFileIdleMs,
            inlineMaxBytes: limits.catFileInlineMaxBytes,
            installation,
            clock,
          }),
        fs,
        clock,
        logger,
      });

    // Discovery and the repository-less `config.list` use one engine without sessions.
    const sharedRead = readEngineFor();
    undo.push(() => sharedRead.dispose());
    const sessionEngines = new Set<GitCliReadEngine>();
    // The read engine of each open repository, so network and rewrite commands can close its
    // `cat-file` pools first (Windows keeps pack files locked).
    const readByRepo = new Map<string, GitCliReadEngine>();

    const engineFactory: EngineFactory = {
      discover: (path, o) => sharedRead.discovery.discover(path, o),
      create: (repo) => {
        const read = readEngineFor();
        sessionEngines.add(read);
        readByRepo.set(repo.id, read);
        const write = createGitCliWriteEngine({
          installation,
          executor: runner,
          fs,
          clock,
          logger,
          // The pools of a repository are its read engine's: stopping them before `gc` or
          // `commit-graph write` lets Windows delete pack files; they restart lazily.
          pools: { disposeFor: () => read.dispose() },
        });
        const composite = createCompositeEngine([read, write], read.capabilities);
        const engine: GitEngine = {
          ...composite,
          dispose: async () => {
            sessionEngines.delete(read);
            if (readByRepo.get(repo.id) === read) readByRepo.delete(repo.id);
            await composite.dispose();
          },
        };
        return Promise.resolve(ok(engine));
      },
    };

    const watcher = ov.watcher ?? new NodeFileWatcher(logger);
    const store = ov.store ?? new JsonFileDocumentStore(config.value.stateDir, fs, watcher);
    const governor = new ResourceGovernor(
      {
        totalBytes: limits.cacheBytes,
        maxCatFileProcesses: limits.maxCatFileProcesses,
        backgroundAfterMs: limits.backgroundAfterMs,
      },
      clock,
    );
    const registry = new RepositoryRegistry({
      engineFactory,
      watcher,
      fs,
      clock,
      logger,
      metrics,
      governor,
    });
    undo.push(() => registry.dispose());

    const common = { clock, logger };
    const refs = new RefsService(common);
    const status = new StatusService(common);
    const diff = new DiffService(common);
    const graph = new CommitGraphService({
      layout: DomainGraphLayout.factory(clock),
      maintenance: new CommitGraphMaintenance(),
      clock,
      logger,
      refs,
      status,
    });
    const queries: QueryServices = {
      graph,
      refs,
      status,
      diff,
      details: new CommitDetailsService({ ...common, refs, diffs: diff }),
      search: new CommitSearchService(common),
      history: new FileHistoryService(common),
      blob: new BlobService(common),
    };

    undo.push(() => {
      graph.dispose();
    });
    const appState = new AppStateService(store, clock, logger);
    undo.push(() => {
      appState.dispose();
    });
    const loaded = await appState.load();
    if (!loaded.ok) {
      // Unusable documents leave the other keys working (the service reports why).
      logger.warn('core.appState.loadFailed', { code: loaded.error.code });
    }
    // Only a client the core created is the core's to close.
    let http: HttpClientPort;
    let ownedHttp: NodeHttpClient | undefined;
    if (ov.http === undefined) {
      ownedHttp = new NodeHttpClient({ userAgent: `git-averse/${coreVersion}` });
      http = ownedHttp;
    } else {
      http = ov.http;
    }
    undo.push(() => ownedHttp?.dispose());
    const avatars = new AvatarService(
      [new GravatarProvider({ enabled: () => false, clock })],
      store,
      http,
      logger,
    );

    // The command pipeline: one registry, journal and executor serve every session.
    const commandRegistry = new CommandRegistry();
    for (const h of localHandlers({ fs })) commandRegistry.register(h);
    for (const h of signingHandlers) commandRegistry.register(h);
    const journal = new UndoJournal(store, clock, fs, { logger });
    const commandExecutor = new CommandExecutor({
      registry: commandRegistry,
      journal,
      snapshots: new SnapshotStore(clock, { backup: new UndoBackupStrategy(fs) }),
      clock,
      logger,
      metrics,
      fs,
    });
    const commands: CoreCommands = {
      executor: commandExecutor,
      registry: commandRegistry,
      journal,
      services: createLocalServices({
        executor: commandExecutor,
        fs,
        env,
        init: { discovery: sharedRead.discovery, clock },
      }),
      signing: new SigningService({
        gpg: new GpgCli(spawner, env, { clock }),
        fs,
        env,
        executor: commandExecutor,
      }),
    };

    const featureStack = await createFeatures({
      installation,
      runner,
      env,
      fs,
      spawner,
      clock,
      logger,
      store,
      http,
      limits,
      registry,
      commandRegistry,
      executor: commandExecutor,
      journal,
      local: commands.services,
      appState,
      refs,
      disposePools: (repo) => readByRepo.get(repo.id)?.dispose() ?? Promise.resolve(),
      ...(options.features === undefined ? {} : { options: options.features }),
      overrides: ov,
    });
    undo.push(() => featureStack.dispose());

    const deps: CoreDeps = {
      installation,
      executor,
      scheduler,
      registry,
      governor,
      queries,
      appState,
      store,
      clock,
      logger,
      metrics,
      commands,
      features: featureStack.features,
    };

    const doctor = (o?: CallOptions): ReturnType<typeof doctorChecks> =>
      doctorChecks(
        {
          installation,
          limits,
          watcher,
          env,
          fs,
          appDataDir: config.value.appDataDir,
        },
        o,
      );
    const diagnostics = new DiagnosticsService({
      clock,
      logs: ring,
      doctor,
      scheduler,
      governor,
      sessions: () =>
        registry
          .list()
          .map((s) => registry.get(s.id))
          .filter((s) => s !== undefined),
      app: { name: appName, version: coreVersion, platform: env.platform },
      homeDir: env.homeDir,
    });

    const groups: MethodGroup[] = [
      readMethods({
        registry,
        clock,
        logger,
        app: { name: appName, version: coreVersion },
        services: queries,
        avatars,
        config: sharedRead.config,
        doctor,
        logs: logSink,
      }),
      appStateMethods({ appState }),
      localMethods({ ...commands, sessions: registry }),
      ...featureStack.groups,
      maintenanceMethods({
        maintenance: featureStack.features.maintenance.maintenance,
        diagnostics,
        sessions: registry,
      }),
      ...(options.groups ?? []).map((make) => make(deps)),
    ];
    const server = new ApiServer({ groups, logger, clock, limits: limits.api });
    const [clientEnd, serverEnd] = InProcessTransport.pair();
    server.attach(serverEnd);
    const client = new ApiClient(clientEnd, { clock });

    let disposing: Promise<void> | undefined;
    const step = async (
      name: (typeof disposeSteps)[number],
      fn: () => Promise<void> | void,
    ): Promise<void> => {
      try {
        // Announced first: the last step flushes the sinks, so nothing may be logged after it.
        logger.debug('core.dispose.step', { step: name });
      } catch {
        // A sink that throws must not stop the shutdown.
      }
      try {
        await fn();
      } catch (e: unknown) {
        // dispose() never rejects: a failing step is logged and the others still run.
        try {
          logger.error('core.dispose.stepFailed', { step: name, error: String(e) });
        } catch {
          // A sink that throws must not stop the shutdown.
        }
      }
    };
    const dispose = (): Promise<void> => {
      disposing ??= (async () => {
        await step('server', async () => {
          client.dispose();
          await server.dispose();
        });
        await step('registry', () => registry.dispose());
        await step('pools', async () => {
          await Promise.all([
            featureStack.dispose(),
            sharedRead.dispose(),
            ...[...sessionEngines].map((e) => e.dispose()),
          ]);
        });
        await step('scheduler', async () => {
          const drained = await drainScheduler(scheduler, clock, limits.shutdownGraceMs);
          if (!drained) logger.warn('core.dispose.schedulerNotDrained', { ...scheduler.stats });
        });
        await step('services', async () => {
          graph.dispose();
          appState.dispose();
          await ownedHttp?.dispose();
        });
        await step('sinks', () => flushSinks(userSinks, logger));
      })();
      return disposing;
    };
    return ok({ server, client, deps, limits, recentLogs: ring, dispose });
  } catch (e: unknown) {
    await rollback();
    await flushSinks(sinks);
    return err(internal(e));
  }
}

/** Flushes every sink that can; a failing flush is ignored (logging is best effort). */
async function flushSinks(sinks: readonly LoggerSink[], logger?: Logger): Promise<void> {
  await Promise.all(
    sinks.map(async (s) => {
      try {
        await s.flush?.();
      } catch (e: unknown) {
        try {
          logger?.error('core.sink.flushFailed', { error: String(e) });
        } catch {
          // Ignored: the sink that failed may be the one logging.
        }
      }
    }),
  );
}
