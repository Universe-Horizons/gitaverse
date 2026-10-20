import { mkdir, rm, writeFile } from 'node:fs/promises';
import { dirname, isAbsolute, normalize, resolve, sep } from 'node:path';

import type { ObjectFormat } from '@git-averse/domain';

import { type DateSequence } from './dates.js';
import type { IsolatedGitEnv } from './env.js';
import { keepTemporaryFiles, removeWithRetry } from './fs-utils.js';
import type { GitRun } from './git-runner.js';
import { GitFixtureError, runGit, text } from './git-runner.js';
import { observableState, snapshotOf } from './state.js';
import type {
  GitCallOptions,
  GitCallResult,
  ObservableState,
  Repo,
  ScenarioData,
} from './types.js';

export interface RepoImplInit {
  readonly fixtureEnv: IsolatedGitEnv;
  readonly path: string;
  readonly bare: boolean;
  readonly objectFormat: ObjectFormat;
  readonly labels: Map<string, string>;
  readonly dates: DateSequence;
  /** Directories removed by `dispose()` besides the repository itself. */
  readonly ownedDirs: string[];
  /** Repositories (submodule sources) disposed together with this one. */
  readonly children: Repo[];
  readonly remotes: Record<string, string>;
}

/** Resolves a repository-relative path, refusing anything that escapes the repository. */
export function safeJoin(root: string, rel: string): string {
  if (rel === '' || isAbsolute(rel) || /^[A-Za-z]:/.test(rel)) {
    throw new RangeError(`path must be repository-relative: ${JSON.stringify(rel)}`);
  }
  const abs = resolve(root, ...rel.split('/'));
  const base = normalize(root.endsWith(sep) ? root : root + sep);
  if (!abs.startsWith(base)) throw new RangeError(`path escapes the repository: ${rel}`);
  return abs;
}

/** Real-git repository handle. */
export class RepoImpl implements Repo {
  readonly path: string;
  gitDir = '';
  commonDir = '';
  readonly env: Readonly<Record<string, string>>;
  readonly objectFormat: ObjectFormat;
  readonly bare: boolean;
  readonly remotes: Record<string, string>;
  readonly gitExecutable: string;
  readonly labels: Map<string, string>;
  readonly dates: DateSequence;
  readonly ownedDirs: string[];
  readonly children: Repo[];
  readonly #fixtureEnv: IsolatedGitEnv;
  #disposed = false;

  constructor(init: RepoImplInit) {
    this.#fixtureEnv = init.fixtureEnv;
    this.path = init.path;
    this.bare = init.bare;
    this.objectFormat = init.objectFormat;
    this.labels = init.labels;
    this.dates = init.dates;
    this.ownedDirs = init.ownedDirs;
    this.children = init.children;
    this.remotes = init.remotes;
    this.env = init.fixtureEnv.env;
    this.gitExecutable = init.fixtureEnv.git;
  }

  /** Reads `gitDir` and `commonDir` from git; call once after `init`. */
  async resolveDirs(): Promise<void> {
    const gd = await this.run(['rev-parse', '--absolute-git-dir']);
    const cd = await this.run(['rev-parse', '--path-format=absolute', '--git-common-dir']);
    this.gitDir = normalize(text(gd));
    this.commonDir = normalize(text(cd));
  }

  /** Runs git, throwing on failure unless `allowFail`. `extraEnv` overrides the fixture env. */
  async run(
    args: readonly string[],
    o: {
      readonly cwd?: string;
      readonly stdin?: string;
      readonly extraEnv?: Readonly<Record<string, string>>;
      readonly allowFail?: boolean;
    } = {},
  ): Promise<GitRun> {
    const r = await runGit(this.#fixtureEnv.git, args, {
      cwd: o.cwd ?? this.path,
      env: o.extraEnv === undefined ? this.env : { ...this.env, ...o.extraEnv },
      ...(o.stdin === undefined ? {} : { stdin: o.stdin }),
    });
    if (r.code !== 0 && o.allowFail !== true) {
      throw new GitFixtureError(
        `git ${args.join(' ')} failed with exit code ${String(r.code)} in ${o.cwd ?? this.path}: ${r.stderr.trim()}`,
        args,
        r.code,
        r.stderr,
      );
    }
    return r;
  }

  oid(label: string): string {
    const v = this.labels.get(label);
    if (v === undefined) {
      const known = [...this.labels.keys()].join(', ');
      throw new RangeError(`unknown label ${JSON.stringify(label)} (known: ${known || 'none'})`);
    }
    return v;
  }

  async git(args: readonly string[], o: GitCallOptions = {}): Promise<GitCallResult> {
    return this.run(args, {
      ...(o.cwd === undefined ? {} : { cwd: o.cwd }),
      ...(o.stdin === undefined ? {} : { stdin: o.stdin }),
      allowFail: o.expectFail === true,
    });
  }

  async writeFile(rel: string, content: string | Uint8Array): Promise<void> {
    const abs = safeJoin(this.path, rel);
    await mkdir(dirname(abs), { recursive: true });
    await writeFile(abs, content);
  }

  async deleteFile(rel: string): Promise<void> {
    await rm(safeJoin(this.path, rel), { recursive: true, force: true });
  }

  state(): Promise<ObservableState> {
    return observableState(this);
  }

  snapshot(): Promise<ScenarioData> {
    return snapshotOf(this, Object.fromEntries(this.labels));
  }

  nextDate(): string {
    return this.dates.next();
  }

  /**
   * Removes the repository, its worktrees, bare remotes and submodule sources (EBUSY retry).
   * Best effort: every directory is attempted and the first failure is rethrown at the end.
   */
  async dispose(): Promise<void> {
    if (this.#disposed) return;
    this.#disposed = true;
    let failure: Error | undefined;
    const attempt = async (f: () => Promise<void>): Promise<void> => {
      try {
        await f();
      } catch (e) {
        failure ??= e instanceof Error ? e : new Error(String(e));
      }
    };
    for (const child of this.children) await attempt(() => child.dispose());
    if (!keepTemporaryFiles()) {
      for (const dir of [this.path, ...this.ownedDirs]) await attempt(() => removeWithRetry(dir));
    }
    if (failure !== undefined) throw failure;
  }
}
