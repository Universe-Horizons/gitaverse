/** `createGitCliBlame`: the blame port over the git CLI with its cache (Facade). */
import type { GitInstallation, GitRunner } from '@git-averse/git-cli-exec';
import { invariant, type Logger } from '@git-averse/kernel';
import type { ClockPort, FileSystemPort, GitCapabilities } from '@git-averse/ports';

import type { ReadContext } from '../read/internal/context.js';

import { BlameCli } from './blame-cli.js';
import { BlameCache, CachingBlamePort } from './cache.js';
import type { BlamePort } from './types.js';

/** Dependencies of {@link createGitCliBlame} (the same objects the read engine receives). */
export interface GitCliBlameDeps {
  readonly installation: GitInstallation;
  /** A `GitExecutor` (or any decorated `GitRunner`). */
  readonly executor: GitRunner;
  readonly fs: FileSystemPort;
  readonly clock: ClockPort;
  readonly logger: Logger;
  /** Overrides of the installation's capabilities. */
  readonly capabilitiesOverride?: Partial<GitCapabilities>;
  /** Cache capacity in estimated bytes; `0` disables caching. Default 32 MiB. */
  readonly cacheMaxBytes?: number;
}

/** The blame port plus control of its cache. */
export interface GitCliBlame extends BlamePort {
  readonly cache: BlameCache;
}

/**
 * Creates the blame port: `git blame --porcelain` streamed through
 * {@link BlamePorcelainParser}, wrapped in a (repository, commit, path, options) cache unless
 * `cacheMaxBytes` is 0. Cancelling a call kills git; a failed or cancelled run is never cached.
 */
export function createGitCliBlame(deps: GitCliBlameDeps): GitCliBlame {
  const ctx: ReadContext = {
    installation: deps.installation,
    caps: Object.freeze({ ...deps.installation.capabilities, ...deps.capabilitiesOverride }),
    executor: deps.executor,
    fs: deps.fs,
    clock: deps.clock,
    logger: deps.logger,
    pool() {
      invariant(false, 'the blame module does not use object pools');
    },
  };
  const cli = new BlameCli(ctx);
  const cache = new BlameCache(deps.cacheMaxBytes);
  if (deps.cacheMaxBytes === 0) {
    return { cache, blame: (...a) => cli.blame(...a) };
  }
  const cached = new CachingBlamePort(cli, cache);
  return { cache, blame: (...a) => cached.blame(...a) };
}
