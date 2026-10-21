/** `GitflowService` (F-069): configuration, the prefixed branches, start and finish. */
import { ok, type AsyncResult, type CallOptions } from '@git-averse/kernel';

import type { RunOptions } from '../../commands/index.js';
import type { RepositorySession } from '../../session/index.js';
import { defaultGitflowPrefixes, gitflowKinds, readGitflowConfig } from '../internal/gitflow.js';
import type { GitflowConfig, GitflowFinishParams, GitflowKind } from '../types.js';

import { RewriteFacade } from './facade.js';

/** A branch of the gitflow panel. */
export interface GitflowBranch {
  readonly kind: GitflowKind;
  /** The name without the prefix. */
  readonly name: string;
  /** Full ref name. */
  readonly ref: string;
}

/** Options of {@link GitflowService.finish}. */
export interface GitflowFinishOptions extends RunOptions {
  /** Release/hotfix tag message (a lightweight tag when absent). */
  readonly tagMessage?: string;
  /** Keep the finished branch. */
  readonly keepBranch?: boolean;
  /** Feature/bugfix: rebase onto develop first. */
  readonly rebase?: boolean;
}

/** Gitflow, natively from git config (compatible with git-flow AVH). */
export class GitflowService extends RewriteFacade {
  /** The configuration, or `null` when gitflow is not set up. */
  config(session: RepositorySession, o?: CallOptions): AsyncResult<GitflowConfig | null> {
    return readGitflowConfig(session.engine.config, session.info, o);
  }

  /**
   * A suggested configuration: `main` when that branch exists, else `master` when it exists,
   * else the checked-out branch; `develop`; the AVH prefixes; no tag prefix.
   */
  async defaults(session: RepositorySession, o?: CallOptions): AsyncResult<GitflowConfig> {
    const refs = await session.engine.refs.list(session.info, { patterns: ['refs/heads/'] }, o);
    if (!refs.ok) return refs;
    const names = new Set<string>(refs.value.map((r) => r.name));
    let main = 'main';
    if (!names.has('refs/heads/main')) {
      if (names.has('refs/heads/master')) main = 'master';
      else {
        const head = await session.engine.discovery.head(session.info, o);
        if (!head.ok) return head;
        if (head.value.ref?.startsWith('refs/heads/') === true) {
          main = head.value.ref.slice('refs/heads/'.length);
        }
      }
    }
    return ok({
      main,
      develop: main === 'develop' ? 'dev' : 'develop',
      prefixes: { ...defaultGitflowPrefixes },
      versionTagPrefix: '',
    });
  }

  /** The prefixed branches by kind (the gitflow panel lists only these). */
  async branches(
    session: RepositorySession,
    o?: CallOptions,
  ): AsyncResult<readonly GitflowBranch[]> {
    const cfg = await this.config(session, o);
    if (!cfg.ok) return cfg;
    if (cfg.value === null) return ok([]);
    const refs = await session.engine.refs.list(session.info, { patterns: ['refs/heads/'] }, o);
    if (!refs.ok) return refs;
    const out: GitflowBranch[] = [];
    // Longest prefix first, so `feature/` wins over `f` when both are configured.
    const kinds = [...gitflowKinds]
      .filter((k) => (cfg.value?.prefixes[k] ?? '') !== '')
      .sort((a, b) => (cfg.value?.prefixes[b].length ?? 0) - (cfg.value?.prefixes[a].length ?? 0));
    for (const r of refs.value) {
      const short = r.name.slice('refs/heads/'.length);
      const kind = kinds.find((k) => short.startsWith(cfg.value?.prefixes[k] ?? '\0'));
      if (kind === undefined) continue;
      const name = short.slice(cfg.value.prefixes[kind].length);
      if (name !== '') out.push({ kind, name, ref: r.name });
    }
    return ok(out.sort((a, b) => (a.ref < b.ref ? -1 : a.ref > b.ref ? 1 : 0)));
  }

  /** Writes the configuration and creates missing main/develop branches. */
  init(session: RepositorySession, config: GitflowConfig, o?: RunOptions) {
    return this.command(session, 'gitflow.init', { config }, o);
  }

  /** Starts `<prefix><name>` from its base (or `base`) and checks it out. */
  start(
    session: RepositorySession,
    kind: GitflowKind,
    name: string,
    o: RunOptions & { readonly base?: string } = {},
  ) {
    return this.command(
      session,
      'gitflow.start',
      { kind, name, ...(o.base === undefined ? {} : { base: o.base }) },
      o,
    );
  }

  /**
   * Finishes a feature, bugfix, release or hotfix (all-or-nothing; `Conflict` when a merge
   * would conflict, with nothing changed).
   */
  finish(
    session: RepositorySession,
    kind: GitflowFinishParams['kind'],
    name: string,
    o: GitflowFinishOptions = {},
  ) {
    return this.command(
      session,
      'gitflow.finish',
      {
        kind,
        name,
        ...(o.tagMessage === undefined ? {} : { tagMessage: o.tagMessage }),
        keepBranch: o.keepBranch ?? false,
        rebase: o.rebase ?? false,
      },
      o,
    );
  }
}
