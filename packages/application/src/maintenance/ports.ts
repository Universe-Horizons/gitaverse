/**
 * Consumer-side ports of the maintenance service. `MaintenancePort` (ports package) covers `gc`
 * and the commit-graph; `git maintenance run` and `git lfs prune` have no engine port yet
 * (`lfs` is not in the git-cli-exec allowlist), so a host may inject them here. Without them
 * those tasks are reported as `skipped: unsupported`.
 */
import type { RepositoryInfo } from '@git-averse/domain';
import type { AsyncResult, CallOptions } from '@git-averse/kernel';

/** What an extra task reports. */
export interface ExtraTaskOutcome {
  readonly details?: Readonly<Record<string, string | number | boolean>>;
}

/** Optional tasks the engine ports do not cover. */
export interface MaintenanceExtrasPort {
  /** `git maintenance run` (without `--auto`). */
  runMaintenance?(repo: RepositoryInfo, o?: CallOptions): AsyncResult<ExtraTaskOutcome>;
  /** `git lfs prune`. */
  lfsPrune?(repo: RepositoryInfo, o?: CallOptions): AsyncResult<ExtraTaskOutcome>;
}
