/**
 * @git-averse/host-node (module M-23): the Node composition root and the developer CLI.
 * `createCore()` wires locator, scheduler and executor, the read and write engines (one
 * composite per repository), registry and governor, query services and app state, the command
 * pipeline (local and signing handlers, undo journal, local services, `GpgCli`), and an
 * `ApiServer` with the read, app-state and local (`api-local`) method groups plus
 * caller-supplied groups (`CoreOptions.groups`). `runCli()` is `git-averse-core`
 * (`doctor`, `open <path> <view>`, `serve --message-port`). Features F-149, F-150, F-019.
 *
 * Deviations from and additions to the plan's interface sketch (implementation-plan.md, M-23),
 * kept minimal:
 *
 * 1. `CoreOptions` adds `env` (as in the module spec) and `overrides` (test seams that replace
 *    the OS ports: fs, spawner, watcher, clock, store, metrics). `Core` adds `limits` and
 *    `recentLogs` (the in-memory log ring). `QueryServices` is the api package's `ReadServices`
 *    (the plan names the type but defines none). `CoreLimits` is defined here (scheduler budget,
 *    cache bytes, cat-file pools, shutdown grace and the API limits); defaults come from the CPU
 *    count (`defaultMaxConcurrent`). The log level defaults to `GIT_AVERSE_LOG`, else `warn`.
 * 2. `runCli(argv, io, options?)` takes an optional third argument (abort signal, environment and
 *    test seams). Exit codes: 0 success, 1 failure, 2 usage error, 130 cancelled. `serve
 *    --message-port` starts the core in a worker thread, prints one JSON line when it is ready
 *    and runs until aborted; `--once` shuts down right after (smoke test).
 * 3. `package.json` has no `bin` entry (scaffold-owned): the entry is `src/bin.ts`; the lead adds
 *    `"bin": { "git-averse-core": "dist/bin.js" }`.
 * 4. Each repository gets its own read engine (so closing a session stops only its `cat-file`
 *    pools) composed with a write engine; one more read engine serves discovery and
 *    `config.list` without a repository. The `ResourceGovernor` is created and shared with the
 *    registry (byte budgets), but the pools are sized by `limits.catFilePerRepo`, not yet by the
 *    governor's global `cat-file` tokens (the git-cli-exec pool has no hook for them).
 * 5. Avatars: Gravatar is wired but disabled (no setting exists in 0.1), so the core makes no
 *    network request.
 * 6. `dispose()` order is server (cancels in-flight requests, which kills their git children),
 *    registry, object pools, scheduler drain (bounded by `limits.shutdownGraceMs`), services,
 *    log sinks flush.
 * 7. (Lead integration) `createCore` registers the `api-local` group itself, after the read and
 *    app-state groups: one `CommandRegistry` (local + signing handlers), `UndoJournal` (on the
 *    core's document store), `SnapshotStore` with `UndoBackupStrategy` and `CommandExecutor`
 *    serve every session. `CoreDeps.commands` (additive) exposes them to later groups.
 * 8. `CoreOptions.inheritGitTrace` (additive, default false) is the diagnostics opt-in of the
 *    ADR-0002 amendment of 2026-10-21: inherited `GIT_TRACE*` variables reach git, with
 *    `GIT_TRACE_REDACT=1` pinned.
 * 9. (Lead integration, Round 2) `createCore` also wires the remote, rewrite, hosting,
 *    productivity and maintenance stacks (`features.ts`): one remote engine with the askpass
 *    bridge, one rewrite engine (merge and rebase also serve pull), the cached blame port, the
 *    credential store (`GitCredentialStore`, shared by git credentials and hosting tokens), the
 *    six hosting providers, settings, profiles (tabs from app state), notifications,
 *    workspaces, search, authors, working files, the terminal (`NodePty`, `selectShell`) and
 *    maintenance. Their handlers join the one `CommandRegistry`, so they are journaled like local
 *    commands; their groups follow the local group (remote, rewrite, hosting, productivity,
 *    maintenance). `CoreDeps.features` exposes the services; `CoreOptions.features` configures
 *    providers, OAuth clients, the loopback listener, the shell and network timeouts;
 *    `CorePortOverrides` adds `credentialStore`, `pty` and `random`. A closed repository
 *    unregisters auto-fetch, forgets PR decorations and author groups and closes its terminals.
 * 10. (Lead integration, Round 2) M-49 has no API group, so host-node serves
 *    `maintenance.capabilities`, `maintenance.run` and `diagnostics.export`
 *    (`maintenance-methods.ts`); `HostMethods`/`HostEvents` type a client of every group.
 * 11. (Lead integration, Round 2, F-155) Without `gitPath`, `BundledGitStrategy` (M-50) is tried
 *    first (`CoreOptions.bundledGit`, else `GIT_AVERSE_BUNDLED_GIT`); no or an unusable bundle
 *    falls back to the system git.
 */
export {
  coreVersion,
  createCore,
  disposeSteps,
  type Core,
  type CoreCommands,
  type CoreDeps,
  type CoreOptions,
  type CorePortOverrides,
  type QueryServices,
} from './core.js';
export {
  appName,
  defaultCoreLimits,
  defaultLogLevel,
  logLevelEnvVar,
  resolveCoreConfig,
  type ConfigInput,
  type CoreConfig,
  type CoreLimits,
  type CoreLimitsInput,
} from './config.js';
export { doctorChecks, type DoctorInputs } from './doctor.js';
export {
  createFeatures,
  defaultHostingProviders,
  type CoreFeatures,
  type FeatureDeps,
  type FeatureOptions,
  type FeatureOverrides,
  type FeatureStack,
  type ProductivityStack,
} from './features.js';
export {
  maintenanceMethodNames,
  maintenanceMethods,
  maintenanceSchemas,
  type MaintenanceMethods,
  type MaintenanceMethodsDeps,
} from './maintenance-methods.js';
export type { HostEvents, HostMethods } from './methods.js';
export { exitCodes, runCli, type CliIo, type RunCliOptions, type TextSink } from './cli/run.js';
export { formatError, formatErrorJson, renderMessage, type PrintableError } from './cli/format.js';
export {
  serveOnPort,
  startCoreWorker,
  type CoreWorker,
  type CoreWorkerOptions,
  type WorkerCoreOptions,
} from './cli/serve.js';
