/**
 * Maintenance and diagnostics (module M-49, milestone 1.0): `MaintenanceService` runs
 * `maintenance run`, `gc`, commit-graph write and LFS prune with structured results (F-070);
 * `DiagnosticsService` exports a redacted diagnostics bundle (F-148).
 *
 * Deviations from the plan's interface sketch (implementation-plan.md, M-49), kept minimal:
 *
 * 1. Command. `run` goes through the pipeline as the `maintenance.run` command (kind
 *    `maintenance`, not undoable, `kill` cancellation, touches `objects` and `refs`), registered
 *    from `createMaintenanceServices(...).handlers`. Like the remote kinds it is outside M-18's
 *    closed `commandKinds`; the service casts the spec once. `MaintenanceService` is built with
 *    `{ executor, extras? }` (the sketch has no constructor); `run`'s options extend `RunOptions`
 *    with the task options (`gc`, `commitGraph`).
 * 2. Tasks beyond the engine. `MaintenancePort` covers `gc` and the commit-graph only. `git
 *    maintenance run` and `git lfs prune` are optional injected `MaintenanceExtrasPort` members
 *    (`lfs` is not in the git-cli-exec allowlist, as noted by M-27); without them the task is
 *    reported `skipped` with reason `unsupported`, never an error. Shallow repositories skip the
 *    commit-graph (`shallow`).
 * 3. Results. One task failing does not stop the others (`partial`); cancellation is an `Ok`
 *    report with `status: 'cancelled'` and the unreached tasks `skipped: cancelled`, so the
 *    caller learns what completed (`Err(Cancelled)` only when it was cancelled before starting).
 *    `objectsBytesBefore/After` come from walking `objects/` when an `fs` is injected.
 *    "Pools disposed first" is done by the engine's `MaintenancePort` itself (`MaintenanceCli`).
 * 4. Diagnostics. Sources are injected (`logs` is a `RingBufferSink`-compatible `snapshot()`,
 *    `doctor` is the host's `doctorChecks`, `scheduler`/`governor`/`sessions` expose `stats`),
 *    because `application` may not import adapter-node, git-cli-exec or host-node. The log ring
 *    buffer itself is `RingBufferSink` (adapter-node). Everything is sanitised (`sanitize`);
 *    `serializeBundle` caps the JSON size. `MaintenanceService.capabilities` is additive.
 */
export * from './types.js';
export * from './ports.js';
export { isValidPrune, maintenanceParamsSchema, normalizeTasks, overallStatus } from './tasks.js';
export {
  maintenanceRunHandler,
  executeMaintenance,
  type MaintenanceHandlerDeps,
} from './handler.js';
export {
  MaintenanceService,
  createMaintenanceServices,
  type MaintenanceCapabilities,
  type MaintenanceRunOptions,
  type MaintenanceServices,
  type MaintenanceServicesDeps,
} from './maintenance-service.js';
export {
  DiagnosticsService,
  diagnosticsSchemaVersion,
  serializeBundle,
  type BundleLogRecord,
  type DiagnosticSession,
  type DiagnosticsBundle,
  type DiagnosticsCheck,
  type DiagnosticsDeps,
  type DiagnosticsOptions,
  type StatsSource,
} from './diagnostics.js';
export { homeScrubber, sanitize, truncate, type Safe, type SanitizeLimits } from './sanitize.js';
