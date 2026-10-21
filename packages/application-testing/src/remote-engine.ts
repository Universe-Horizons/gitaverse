/**
 * Additive (Round 2, requested by M-27 remote-services): the production remote engine (M-25)
 * and askpass bridge over a {@link RealGitEngineFactory}'s executor, so the application's
 * integration tests drive fetch, pull, push and clone against real git and local bare remotes
 * (testing.md §8.1: extend the shared stack instead of writing a test-only engine).
 *
 * `application` may not import `git-cli-engine`; the remote port is handed to its services as a
 * dependency, exactly like `host-node` does.
 */
import { tmpdir } from 'node:os';

import {
  AskpassBridge,
  createGitCliRemoteEngine,
  type AskpassHandler,
  type AskpassSession,
  type RemotePort,
} from '@git-averse/git-cli-engine';
import type { AsyncResult } from '@git-averse/kernel';
import type { Platform } from '@git-averse/ports';

import type { RealGitEngineFactory } from './git-engine.js';

/** Options of {@link realRemoteEngine}. */
export interface RealRemoteEngineOptions {
  /** Network watchdog default in ms (engine default 120 000). */
  readonly stallTimeoutMs?: number;
  /** How long one askpass prompt may wait for the handler (bridge default 5 minutes). */
  readonly askpassTimeoutMs?: number;
  /** Parent of the askpass helper directories (default the OS temporary directory). */
  readonly tmpDir?: string;
}

/** The real remote port plus an askpass starter. */
export interface RealRemoteEngine {
  readonly remote: RemotePort;
  /** `AskpassBridge.start`: a helper environment whose prompts go to `handler`. */
  startAskpass(handler: AskpassHandler): AsyncResult<AskpassSession>;
}

function platformOf(p: string): Platform {
  return p === 'win32' || p === 'darwin' ? p : 'linux';
}

/** Builds the remote engine on `factory`'s installation, executor and OS ports. */
export function realRemoteEngine(
  factory: RealGitEngineFactory,
  o: RealRemoteEngineOptions = {},
): RealRemoteEngine {
  const { remote } = createGitCliRemoteEngine({
    installation: factory.installation,
    executor: factory.executor,
    fs: factory.fs,
    clock: factory.clock,
    logger: factory.logger,
    // Read engines of the factory reopen their pools lazily; nothing to close on POSIX.
    pools: { disposeFor: () => Promise.resolve() },
    ...(o.stallTimeoutMs === undefined ? {} : { stallTimeoutMs: o.stallTimeoutMs }),
  });
  const bridge = new AskpassBridge({
    tmpDir: o.tmpDir ?? tmpdir(),
    runtime: { executable: process.execPath },
    platform: platformOf(process.platform),
    clock: factory.clock,
    logger: factory.logger,
    ...(o.askpassTimeoutMs === undefined ? {} : { requestTimeoutMs: o.askpassTimeoutMs }),
  });
  return { remote, startAskpass: (handler) => bridge.start(handler) };
}
