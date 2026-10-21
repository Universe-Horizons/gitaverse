/**
 * Gitflow configuration (F-069), stored in git config the way git-flow AVH does
 * (`gitflow.branch.master`, `gitflow.branch.develop`, `gitflow.prefix.<kind>`,
 * `gitflow.prefix.versiontag`), so repositories set up with the CLI are recognised.
 */
import type { RepositoryInfo } from '@git-averse/domain';
import { ok, type AsyncResult, type CallOptions } from '@git-averse/kernel';
import type { ConfigPort } from '@git-averse/ports';

import type { GitflowConfig, GitflowKind } from '../types.js';

/** Every gitflow branch kind. */
export const gitflowKinds: readonly GitflowKind[] = [
  'feature',
  'bugfix',
  'release',
  'hotfix',
  'support',
];

/** The AVH default prefixes. */
export const defaultGitflowPrefixes: Readonly<Record<GitflowKind, string>> = {
  feature: 'feature/',
  bugfix: 'bugfix/',
  release: 'release/',
  hotfix: 'hotfix/',
  support: 'support/',
};

/** Config key of every setting, in write order. */
export function gitflowKeys(): readonly string[] {
  return [
    'gitflow.branch.master',
    'gitflow.branch.develop',
    ...gitflowKinds.map((k) => `gitflow.prefix.${k}`),
    'gitflow.prefix.versiontag',
  ];
}

/** The config values of `cfg`, by key. */
export function gitflowValues(cfg: GitflowConfig): ReadonlyMap<string, string> {
  const m = new Map<string, string>([
    ['gitflow.branch.master', cfg.main],
    ['gitflow.branch.develop', cfg.develop],
  ]);
  for (const k of gitflowKinds) m.set(`gitflow.prefix.${k}`, cfg.prefixes[k]);
  m.set('gitflow.prefix.versiontag', cfg.versionTagPrefix);
  return m;
}

/**
 * The configuration from config entries (last value wins, keys compared case-insensitively),
 * or `null` when the repository is not initialised (no main or develop branch name).
 */
export function gitflowFromEntries(
  entries: readonly { readonly key: string; readonly value: string }[],
): GitflowConfig | null {
  const values = new Map<string, string>();
  for (const e of entries) values.set(e.key.toLowerCase(), e.value);
  const main = values.get('gitflow.branch.master') ?? values.get('gitflow.branch.main');
  const develop = values.get('gitflow.branch.develop');
  if (main === undefined || develop === undefined || main === '' || develop === '') return null;
  const prefixes: Record<GitflowKind, string> = { ...defaultGitflowPrefixes };
  for (const k of gitflowKinds) {
    const v = values.get(`gitflow.prefix.${k}`);
    if (v !== undefined) prefixes[k] = v;
  }
  return {
    main,
    develop,
    prefixes,
    versionTagPrefix: values.get('gitflow.prefix.versiontag') ?? '',
  };
}

/** Reads the configuration of `repo` (`null` when not initialised). */
export async function readGitflowConfig(
  config: Pick<ConfigPort, 'list'>,
  repo: RepositoryInfo,
  o?: CallOptions,
): AsyncResult<GitflowConfig | null> {
  const r = await config.list(repo, o);
  if (!r.ok) return r;
  return ok(gitflowFromEntries(r.value));
}

/** The branch a kind starts from by default. */
export function gitflowBase(cfg: GitflowConfig, kind: GitflowKind): string {
  return kind === 'hotfix' || kind === 'support' ? cfg.main : cfg.develop;
}

/** The branches a finished branch merges into, in order (release/hotfix: main, then develop). */
export function gitflowFinishTargets(cfg: GitflowConfig, kind: GitflowKind): readonly string[] {
  switch (kind) {
    case 'feature':
    case 'bugfix':
      return [cfg.develop];
    case 'release':
    case 'hotfix':
      return [cfg.main, cfg.develop];
    case 'support':
      return [];
  }
}

/** Whether finishing a kind tags the main branch. */
export function gitflowTags(kind: GitflowKind): boolean {
  return kind === 'release' || kind === 'hotfix';
}
