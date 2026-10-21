/**
 * The integration stack of the rewrite services: `openLocalStack` (real git engine, command
 * pipeline, local services) plus the real M-29 rewrite engine (`realRewriteEngine` of
 * `@git-averse/application-testing`), the rewrite handlers and services.
 */
import {
  openLocalStack,
  nodeFileSystem,
  realRewriteEngine,
  type LocalStack,
} from '@git-averse/application-testing';
import type { RepoFixtureBuilder } from '@git-averse/git-fixtures';

import {
  createRewriteHandlers,
  createRewriteServices,
  type RewritePorts,
  type RewriteServices,
} from '../index.js';

/** A rewrite engine: the ports plus disposal of its object pools. */
export type RewriteEngine = RewritePorts & { dispose(): Promise<void> };

/** The real M-29 engine over the stack's installation, executor and Node adapters. */
export function rewriteEngineFor(engines: LocalStack['engines']): Promise<RewriteEngine> {
  return Promise.resolve(realRewriteEngine(engines));
}

/** The local stack with the rewrite engine, handlers and services. */
export interface RewriteStack extends LocalStack {
  readonly rewrite: RewriteEngine;
  readonly rw: RewriteServices;
  /** `git <args>` in the fixture repository, stdout trimmed. */
  git(args: readonly string[]): Promise<string>;
  /** Commit id of a revision. */
  oid(rev: string): Promise<string>;
}

/** Builds the repository and wires the full rewrite stack on it. */
export async function openRewriteStack(builder: RepoFixtureBuilder): Promise<RewriteStack> {
  const s = await openLocalStack(builder);
  let rewrite: RewriteEngine;
  try {
    rewrite = await rewriteEngineFor(s.engines);
  } catch (e: unknown) {
    await s.dispose();
    throw e;
  }
  for (const h of createRewriteHandlers({ ports: rewrite, fs: nodeFileSystem })) {
    s.registry.register(h);
  }
  const rw = createRewriteServices({
    executor: s.executor,
    journal: s.journal,
    ports: rewrite,
    fs: nodeFileSystem,
  });
  const git = async (args: readonly string[]): Promise<string> =>
    new TextDecoder().decode((await s.repo.git(args)).stdout).trim();
  return {
    ...s,
    rewrite,
    rw,
    git,
    oid: (rev: string) => git(['rev-parse', '--verify', `${rev}^{commit}`]),
    async dispose() {
      await rewrite.dispose();
      await s.dispose();
    },
  };
}
