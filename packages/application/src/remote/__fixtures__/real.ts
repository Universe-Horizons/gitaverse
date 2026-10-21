/**
 * Integration stack of the remote services: the local operations stack of
 * `@git-averse/application-testing` (real git, real pipeline) plus the real remote engine and
 * askpass bridge (M-25), with every remote handler registered.
 */
import { mkdir, writeFile } from 'node:fs/promises';
import { dirname, join } from 'node:path';

import {
  nodeFileSystem,
  openLocalStack,
  realClock,
  realRemoteEngine,
  type LocalStack,
  type RepoBuilder,
} from '@git-averse/application-testing';
import type { Repo } from '@git-averse/git-fixtures';

import type { RemotePort } from '../ports.js';
import { createRemoteServices, type RemoteServices } from '../remote-services.js';

/** The stack. */
export interface RemoteStack extends LocalStack {
  readonly remote: RemoteServices;
  readonly port: RemotePort;
  /** `git` in the fixture environment, in `cwd` (default the repository), trimmed stdout. */
  git(args: readonly string[], cwd?: string): Promise<string>;
}

/** Options of {@link openRemoteStack}. */
export interface RemoteStackOptions {
  readonly credentialTimeoutMs?: number;
  readonly stallTimeoutMs?: number;
}

const dec = new TextDecoder();

/** Opens the stack on the repository `builder` makes. */
export async function openRemoteStack(
  builder: RepoBuilder,
  o: RemoteStackOptions = {},
): Promise<RemoteStack> {
  const local = await openLocalStack(builder);
  const engine = realRemoteEngine(local.engines, {
    ...(o.stallTimeoutMs === undefined ? {} : { stallTimeoutMs: o.stallTimeoutMs }),
  });
  const remote = createRemoteServices({
    executor: local.executor,
    remote: engine.remote,
    clock: realClock,
    logger: local.session.logger,
    fs: nodeFileSystem,
    askpass: { start: (h) => engine.startAskpass(h) },
    ...(o.credentialTimeoutMs === undefined ? {} : { credentialTimeoutMs: o.credentialTimeoutMs }),
  });
  for (const h of remote.handlers) local.registry.register(h);
  const repo: Repo = local.repo;
  return {
    ...local,
    remote,
    port: engine.remote,
    git: async (args: readonly string[], cwd?: string) => {
      const r = await repo.git(args, cwd === undefined ? {} : { cwd });
      return dec.decode(r.stdout).trim();
    },
    dispose: async () => {
      remote.dispose();
      await local.dispose();
    },
  };
}

let clones = 0;

/**
 * A second working clone of `bare` (another developer), for moving the remote on.
 * Returns helpers that commit and push there.
 */
export async function otherClone(s: RemoteStack, bare: string, name = 'other') {
  clones++;
  const dir = join(s.repo.path, '..', `${name}-${String(clones)}`);
  await s.git(['clone', '-q', bare, dir]);
  let n = 0;
  return {
    dir,
    /** Commits `files` and pushes `branch` (default the current branch). */
    async commitAndPush(files: Readonly<Record<string, string>>, branch?: string): Promise<string> {
      n++;
      for (const [p, c] of Object.entries(files)) {
        await mkdir(dirname(join(dir, p)), { recursive: true });
        await writeFile(join(dir, p), c);
        await s.git(['add', '--', p], dir);
      }
      await s.git(['commit', '-q', '-m', `other ${String(n)}`], dir);
      await s.git(['push', '-q', 'origin', branch === undefined ? 'HEAD' : `HEAD:${branch}`], dir);
      return s.git(['rev-parse', 'HEAD'], dir);
    },
    git: (args: readonly string[]) => s.git(args, dir),
  };
}
