/** Plain data describing a repository, served by {@link InMemoryReadModel}. */
import type {
  Commit,
  ConfigEntry,
  Ref,
  RepoRelativePath,
  RepositoryInfo,
  StashRef,
  Worktree,
  WorkingTreeStatus,
} from '@git-averse/domain';

/**
 * Everything the in-memory read model knows about a repository. Fields are mutable so tests
 * can change the scenario through `InMemoryReadModel.mutate`.
 *
 * File content is keyed by revision and path:
 * - `blobs["<commitOid>:<path>"]` is `<path>` in commit `<commitOid>` (every file of a commit
 *   must be listed; a missing key means the file does not exist in that commit);
 * - `index[path]` is the staged content (defaults to HEAD's files);
 * - `worktreeFiles[path]` is the working tree content (defaults to `index`).
 *
 * `modes` (same keys as `blobs`, `index` and `worktreeFiles`) overrides the default file mode
 * `100644` (e.g. `100755`, `120000`).
 */
export interface ScenarioData {
  repo: RepositoryInfo;
  /** Every commit, any order (ties in walks follow this order). */
  commits: Commit[];
  refs: Ref[];
  stashes: StashRef[];
  status: WorkingTreeStatus;
  blobs: Record<string, Uint8Array>;
  config: ConfigEntry[];
  worktrees: Worktree[];
  index?: Record<string, Uint8Array>;
  worktreeFiles?: Record<string, Uint8Array>;
  modes?: Record<string, string>;
}

/** Key of `path` in commit `oid` in {@link ScenarioData.blobs}. */
export function blobKey(oid: string, path: string): string {
  return `${oid}:${path}`;
}

/**
 * Brands a path taken from scenario keys. Scenario authors write repository-relative paths;
 * the fake reports them back unchanged, as git reports what is in its trees.
 */
export function scenarioPath(path: string): RepoRelativePath {
  // Scenario keys are repository-relative paths by the ScenarioData contract.
  return path as RepoRelativePath;
}
