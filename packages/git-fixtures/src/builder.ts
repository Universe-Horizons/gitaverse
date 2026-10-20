import { mkdir, rm, writeFile, chmod } from 'node:fs/promises';
import { join } from 'node:path';

import type { ObjectFormat } from '@git-averse/domain';

import { deterministicBytes, hashString, toCrlf } from './bytes.js';
import { DateSequence } from './dates.js';
import { envRoot, type IsolatedGitEnv } from './env.js';
import { keepTemporaryFiles, removeWithRetry } from './fs-utils.js';
import { text } from './git-runner.js';
import { buildHookScript, hookFileMode } from './hooks.js';
import { RepoImpl, safeJoin } from './repo.js';
import type { Person, Repo } from './types.js';

export type FileContent = string | Uint8Array;

export interface CommitOptions {
  readonly files?: Readonly<Record<string, FileContent>>;
  readonly remove?: readonly string[];
  readonly message?: string;
  readonly author?: Person;
  readonly allowEmpty?: boolean;
  readonly amend?: boolean;
}

export interface ConflictSpec {
  /** File both sides edit. Default `conflict.txt`. */
  readonly path?: string;
  readonly base?: string;
  readonly ours?: string;
  readonly theirs?: string;
  /** Name of the branch that holds "theirs". Default `conflict-theirs`. */
  readonly theirsBranch?: string;
  /** Prefix of the three commit labels `<label>-base`, `-ours`, `-theirs`. Default `conflict`. */
  readonly label?: string;
}

/**
 * Fluent description of a repository; nothing runs until `build()`. Every step runs with the next
 * counter date and `GIT_LITERAL_PATHSPECS=1` (file names with glob characters are literal).
 * Revisions (`at`, `target`, `source`) are commit labels or anything git accepts; names and
 * revisions must not start with `-`.
 */
export interface RepoFixtureBuilder {
  /** Writes/removes files, stages exactly those paths and commits; `label` names the commit. */
  commit(label: string, o?: CommitOptions): RepoFixtureBuilder;
  /** `git branch <name> [<at>]`, optionally checked out. */
  branch(name: string, o?: { at?: string; checkout?: boolean }): RepoFixtureBuilder;
  /** `git checkout <target>`; a label target detaches HEAD. */
  checkout(target: string, o?: { detach?: boolean }): RepoFixtureBuilder;
  /** Merges one source (or several at once: octopus); `label` names the resulting commit. */
  merge(
    source: string | readonly string[],
    o?: { noFf?: boolean; squash?: boolean; label?: string },
  ): RepoFixtureBuilder;
  /** Lightweight tag, or annotated when `message` is given; `sign` needs a configured key. */
  tag(name: string, o?: { at?: string; message?: string; sign?: boolean }): RepoFixtureBuilder;
  /** Writes `files` then `git stash push`; throws when nothing was stashed. */
  stash(o?: {
    message?: string;
    files?: Readonly<Record<string, FileContent>>;
    includeUntracked?: boolean;
  }): RepoFixtureBuilder;
  /** Linked worktree outside the main worktree, on `branch` (default: a new branch `name`). */
  worktree(name: string, o?: { branch?: string; detach?: boolean }): RepoFixtureBuilder;
  /** Clones `from` (a sibling builder or a repository path) as an initialised submodule. */
  submodule(
    name: string,
    o: { from: RepoFixtureBuilder | string; path?: string },
  ): RepoFixtureBuilder;
  /** Bare remote on disk with everything pushed and the current branch tracking it, or a plain url. */
  remote(name: string, o?: { from?: 'bare'; url?: string }): RepoFixtureBuilder;
  /** `git config <key> <value>` in the repository. */
  config(key: string, value: string): RepoFixtureBuilder;
  /** Writes an executable `sh` hook (LF-only) that ends with `exit <exit>`. */
  hook(name: string, script: string, o?: { exit?: number }): RepoFixtureBuilder;
  /** Creates `index.lock`. */
  lock(): RepoFixtureBuilder;
  /** Removes `index.lock` (idempotent). */
  unlock(): RepoFixtureBuilder;
  /** Leaves a merge in progress with an unmerged file (labels `<label>-base/-ours/-theirs`). */
  conflict(spec?: ConflictSpec): RepoFixtureBuilder;
  /** Detaches HEAD at `at` (default: the current commit). */
  detach(at?: string): RepoFixtureBuilder;
  /** `git checkout --orphan <name>` with an emptied index and worktree. */
  orphan(name: string): RepoFixtureBuilder;
  /** Writes files into the worktree; does not stage them. */
  files(map: Readonly<Record<string, FileContent>>): RepoFixtureBuilder;
  /** Additive: deletes files from the worktree without staging the deletion. */
  deleteFiles(...paths: string[]): RepoFixtureBuilder;
  /** Writes raw bytes into the worktree; does not stage them. */
  binary(path: string, bytes: Uint8Array): RepoFixtureBuilder;
  /** Writes `text` with every line ending converted to CRLF. */
  crlf(path: string, text: string): RepoFixtureBuilder;
  /** Writes `bytes` deterministic pseudo-random bytes. */
  largeFile(path: string, bytes: number): RepoFixtureBuilder;
  /** Escape hatch: runs `git <args>` with the step's counter date; prefer a named step. */
  exec(args: readonly string[]): RepoFixtureBuilder;
  /** Additive: repository creation options; may be called at any point before `build()`. */
  init(o: { bare?: boolean; objectFormat?: ObjectFormat }): RepoFixtureBuilder;
  /** Additive: a new builder in the same isolated environment (for submodule sources). */
  sibling(o?: RepoFixtureOptions): RepoFixtureBuilder;
  /** Additive: turns the repository shallow by cutting history below `depth` commits of HEAD. */
  shallow(depth: number): RepoFixtureBuilder;
  /** Runs every step in order; on failure nothing is left on disk and the error propagates. */
  build(): Promise<Repo>;
}

export interface RepoFixtureOptions {
  readonly name?: string;
  readonly bare?: boolean;
  readonly objectFormat?: ObjectFormat;
}

interface Ctx {
  readonly repo: RepoImpl;
  readonly fx: IsolatedGitEnv;
  readonly parent: string;
  readonly repoName: string;
  /** Date of the current step; every object created by the step uses it. */
  date: string;
  run(
    args: readonly string[],
    o?: { allowFail?: boolean; extraEnv?: Record<string, string>; cwd?: string },
  ): ReturnType<RepoImpl['run']>;
  rev(x: string): string;
}

type Step = (c: Ctx) => Promise<void>;

let repoCounter = 0;
const validName = /^[^/\\:*?"<>|\0]+$/;

function validateLabel(label: string): void {
  if (label === '') throw new RangeError('label must not be empty');
}

/**
 * Names and revisions are placed in argv after git options; a leading `-` would be parsed as an
 * option (git has no `--end-of-options` for `checkout`), so it is refused before spawning.
 */
function safeArg(kind: string, value: string): string {
  if (value === '' || value.startsWith('-')) {
    throw new RangeError(
      `invalid ${kind} ${JSON.stringify(value)}: must not be empty or start with -`,
    );
  }
  return value;
}

/** Entry point of the DSL. */
// A class with a static factory is the public shape the plan mandates (`RepoFixture.in`).
// eslint-disable-next-line @typescript-eslint/no-extraneous-class
export class RepoFixture {
  static in(env: IsolatedGitEnv, opts: RepoFixtureOptions = {}): RepoFixtureBuilder {
    return new Builder(env, opts);
  }
}

class Builder implements RepoFixtureBuilder {
  readonly #steps: Step[] = [];
  readonly #fx: IsolatedGitEnv;
  #opts: { name?: string; bare: boolean; objectFormat: ObjectFormat };

  constructor(fx: IsolatedGitEnv, o: RepoFixtureOptions) {
    this.#fx = fx;
    this.#opts = {
      ...(o.name === undefined ? {} : { name: o.name }),
      bare: o.bare ?? false,
      objectFormat: o.objectFormat ?? 'sha1',
    };
  }

  #add(step: Step): this {
    this.#steps.push(step);
    return this;
  }

  sibling(o: RepoFixtureOptions = {}): RepoFixtureBuilder {
    return new Builder(this.#fx, o);
  }

  init(o: { bare?: boolean; objectFormat?: ObjectFormat }): this {
    this.#opts = {
      ...this.#opts,
      bare: o.bare ?? this.#opts.bare,
      objectFormat: o.objectFormat ?? this.#opts.objectFormat,
    };
    return this;
  }

  commit(label: string, o: CommitOptions = {}): this {
    validateLabel(label);
    return this.#add(async (c) => {
      if (!o.amend && c.repo.labels.has(label)) throw new RangeError(`duplicate label ${label}`);
      const touched: string[] = [];
      for (const [p, content] of Object.entries(o.files ?? {})) {
        await c.repo.writeFile(p, content);
        touched.push(p);
      }
      for (const p of o.remove ?? []) {
        await c.repo.deleteFile(p);
        touched.push(p);
      }
      if (touched.length > 0) await c.run(['add', '-A', '--', ...touched]);
      const args = ['commit', '-q', '-m', o.message ?? label];
      if (o.allowEmpty === true) args.push('--allow-empty');
      if (o.amend === true) args.push('--amend');
      const extraEnv: Record<string, string> =
        o.author === undefined
          ? {}
          : { GIT_AUTHOR_NAME: o.author.name, GIT_AUTHOR_EMAIL: o.author.email };
      await c.run(args, { extraEnv });
      c.repo.labels.set(label, text(await c.run(['rev-parse', 'HEAD'])));
    });
  }

  branch(name: string, o: { at?: string; checkout?: boolean } = {}): this {
    safeArg('branch name', name);
    return this.#add(async (c) => {
      await c.run(['branch', name, ...(o.at === undefined ? [] : [c.rev(o.at)])]);
      if (o.checkout === true) await c.run(['checkout', '-q', name]);
    });
  }

  checkout(target: string, o: { detach?: boolean } = {}): this {
    return this.#add(async (c) => {
      await c.run(['checkout', '-q', ...(o.detach === true ? ['--detach'] : []), c.rev(target)]);
    });
  }

  merge(
    source: string | readonly string[],
    o: { noFf?: boolean; squash?: boolean; label?: string } = {},
  ): this {
    const sources = typeof source === 'string' ? [source] : [...source];
    return this.#add(async (c) => {
      const revs = sources.map((s) => c.rev(s));
      if (o.squash === true) {
        await c.run(['merge', '--squash', ...revs]);
        await c.run(['commit', '-q', '-m', `Squashed ${sources.join(' ')}`, '--allow-empty']);
      } else {
        const args = ['merge', '-q', '-m', `Merge ${sources.join(' ')}`];
        if (o.noFf === true) args.push('--no-ff');
        await c.run([...args, ...revs]);
      }
      if (o.label !== undefined)
        c.repo.labels.set(o.label, text(await c.run(['rev-parse', 'HEAD'])));
    });
  }

  tag(name: string, o: { at?: string; message?: string; sign?: boolean } = {}): this {
    safeArg('tag name', name);
    return this.#add(async (c) => {
      const args = ['tag'];
      if (o.sign === true) args.push('-s', '-m', o.message ?? name);
      else if (o.message !== undefined) args.push('-a', '-m', o.message);
      args.push(name);
      if (o.at !== undefined) args.push(c.rev(o.at));
      await c.run(args);
    });
  }

  stash(
    o: {
      message?: string;
      files?: Readonly<Record<string, FileContent>>;
      includeUntracked?: boolean;
    } = {},
  ): this {
    return this.#add(async (c) => {
      for (const [p, content] of Object.entries(o.files ?? {})) await c.repo.writeFile(p, content);
      const args = ['stash', 'push', '-q', '-m', o.message ?? 'stash'];
      if (o.includeUntracked === true) args.push('--include-untracked');
      const before = await c.run(['rev-parse', '-q', '--verify', 'refs/stash'], {
        allowFail: true,
      });
      // git 2.43 loses untracked files when `stash -u` runs with literal pathspecs.
      await c.run(args, { extraEnv: { GIT_LITERAL_PATHSPECS: '0' } });
      const after = await c.run(['rev-parse', '-q', '--verify', 'refs/stash'], { allowFail: true });
      // `git stash push` exits 0 with "No local changes to save"; a fixture step must not.
      if (after.code !== 0 || text(after) === text(before)) {
        throw new Error(
          'stash(): nothing was stashed (no local changes; untracked files need includeUntracked)',
        );
      }
    });
  }

  worktree(name: string, o: { branch?: string; detach?: boolean } = {}): this {
    if (!validName.test(name) || name.startsWith('-') || name === '.' || name === '..') {
      throw new RangeError(`invalid worktree name ${JSON.stringify(name)}`);
    }
    if (o.branch !== undefined) safeArg('branch name', o.branch);
    return this.#add(async (c) => {
      const dir = join(c.parent, `${c.repoName}-worktrees`);
      if (!c.repo.ownedDirs.includes(dir)) c.repo.ownedDirs.push(dir);
      await mkdir(dir, { recursive: true });
      const path = join(dir, name);
      if (o.detach === true) {
        await c.run(['worktree', 'add', '-q', '--detach', path]);
        return;
      }
      const branch = o.branch ?? name;
      const exists = await c.run(['show-ref', '--verify', '--quiet', `refs/heads/${branch}`], {
        allowFail: true,
      });
      if (exists.code === 0) await c.run(['worktree', 'add', '-q', path, branch]);
      else await c.run(['worktree', 'add', '-q', '-b', branch, path]);
    });
  }

  submodule(name: string, o: { from: RepoFixtureBuilder | string; path?: string }): this {
    return this.#add(async (c) => {
      // The name is also the directory under `.git/modules`, so `.`/`..` and a leading `-` are out.
      if (!/^[A-Za-z0-9_][A-Za-z0-9._-]*$/.test(name) || name === '..') {
        throw new RangeError(`invalid submodule name ${JSON.stringify(name)}`);
      }
      let source: string;
      if (typeof o.from === 'string') source = safeArg('submodule source', o.from);
      else {
        const child = await o.from.build();
        c.repo.children.push(child);
        source = child.path;
      }
      const path = o.path ?? name;
      safeJoin(c.repo.path, path);
      const modulesDir = join(c.repo.commonDir, 'modules', name);
      await mkdir(join(c.repo.commonDir, 'modules'), { recursive: true });
      await c.run(['clone', '-q', '--separate-git-dir', modulesDir, source, path]);
      await c.run(['add', '--', path]);
      // The recorded URL is a stable placeholder so the superproject's object ids do not depend
      // on the temporary location; the real location lives in the local config, as after
      // `git submodule init`.
      await c.run(['config', '-f', '.gitmodules', `submodule.${name}.path`, path]);
      await c.run([
        'config',
        '-f',
        '.gitmodules',
        `submodule.${name}.url`,
        `https://example.invalid/${name}.git`,
      ]);
      await c.run(['add', '--', '.gitmodules']);
      await c.run(['config', `submodule.${name}.url`, source]);
      await c.run(['config', `submodule.${name}.active`, 'true']);
      await c.run(['commit', '-q', '-m', `Add submodule ${name}`]);
      c.repo.labels.set(`submodule:${name}`, text(await c.run(['rev-parse', 'HEAD'])));
    });
  }

  remote(name: string, o: { from?: 'bare'; url?: string } = {}): this {
    safeArg('remote name', name);
    if (o.url !== undefined) safeArg('remote url', o.url);
    return this.#add(async (c) => {
      if (o.url !== undefined) {
        await c.run(['remote', 'add', name, o.url]);
        return;
      }
      const path = join(c.parent, `${c.repoName}.remote-${name}.git`);
      c.repo.ownedDirs.push(path);
      const fmt = c.repo.objectFormat === 'sha256' ? ['--object-format=sha256'] : [];
      await c.run(['init', '-q', '--bare', ...fmt, path]);
      await c.run(['remote', 'add', name, path]);
      c.repo.remotes[name] = path;
      const head = await c.run(['rev-parse', '--verify', '-q', 'HEAD'], { allowFail: true });
      if (head.code !== 0) return;
      await c.run(['push', '-q', name, '--all']);
      await c.run(['push', '-q', name, '--tags']);
      const branch = await c.run(['symbolic-ref', '-q', '--short', 'HEAD'], { allowFail: true });
      if (branch.code === 0) await c.run(['push', '-q', '--set-upstream', name, text(branch)]);
    });
  }

  config(key: string, value: string): this {
    safeArg('config key', key);
    return this.#add(async (c) => {
      await c.run(['config', key, value]);
    });
  }

  hook(name: string, script: string, o: { exit?: number } = {}): this {
    return this.#add(async (c) => {
      if (!/^[a-z][a-z-]*$/.test(name)) throw new RangeError(`invalid hook name ${name}`);
      const dir = join(c.repo.commonDir, 'hooks');
      await mkdir(dir, { recursive: true });
      const file = join(dir, name);
      await writeFile(file, buildHookScript(script, o.exit === undefined ? {} : { exit: o.exit }));
      await chmod(file, hookFileMode());
    });
  }

  lock(): this {
    return this.#add(async (c) => {
      await writeFile(join(c.repo.gitDir, 'index.lock'), '');
    });
  }

  unlock(): this {
    return this.#add(async (c) => {
      await rm(join(c.repo.gitDir, 'index.lock'), { force: true });
    });
  }

  conflict(spec: ConflictSpec = {}): this {
    return this.#add(async (c) => {
      const path = spec.path ?? 'conflict.txt';
      const prefix = spec.label ?? 'conflict';
      const theirsBranch = safeArg('branch name', spec.theirsBranch ?? 'conflict-theirs');
      const base = spec.base ?? 'line 1\nbase\nline 3\n';
      const ours = spec.ours ?? 'line 1\nours\nline 3\n';
      const theirs = spec.theirs ?? 'line 1\ntheirs\nline 3\n';
      const commit = async (label: string, content: string): Promise<void> => {
        await c.repo.writeFile(path, content);
        await c.run(['add', '--', path]);
        await c.run(['commit', '-q', '-m', label]);
        c.repo.labels.set(label, text(await c.run(['rev-parse', 'HEAD'])));
      };
      await commit(`${prefix}-base`, base);
      const original = await c.run(['symbolic-ref', '-q', '--short', 'HEAD'], { allowFail: true });
      const returnTo =
        original.code === 0 ? text(original) : text(await c.run(['rev-parse', 'HEAD']));
      await c.run(['checkout', '-q', '-b', theirsBranch]);
      await commit(`${prefix}-theirs`, theirs);
      await c.run(['checkout', '-q', returnTo]);
      await commit(`${prefix}-ours`, ours);
      const r = await c.run(['merge', '--no-edit', theirsBranch], { allowFail: true });
      if (r.code !== 1) {
        throw new Error(
          `conflict(): expected a merge conflict, git exited ${String(r.code)}: ${r.stderr}`,
        );
      }
    });
  }

  detach(at?: string): this {
    return this.#add(async (c) => {
      await c.run(['checkout', '-q', '--detach', ...(at === undefined ? [] : [c.rev(at)])]);
    });
  }

  orphan(name: string): this {
    safeArg('branch name', name);
    return this.#add(async (c) => {
      await c.run(['checkout', '-q', '--orphan', name]);
      await c.run(['rm', '-rfq', '--ignore-unmatch', '.']);
      await c.run(['clean', '-fdxq']);
    });
  }

  files(map: Readonly<Record<string, FileContent>>): this {
    return this.#add(async (c) => {
      for (const [p, content] of Object.entries(map)) await c.repo.writeFile(p, content);
    });
  }

  deleteFiles(...paths: string[]): this {
    return this.#add(async (c) => {
      for (const p of paths) await c.repo.deleteFile(p);
    });
  }

  binary(path: string, bytes: Uint8Array): this {
    return this.#add((c) => c.repo.writeFile(path, bytes));
  }

  crlf(path: string, content: string): this {
    return this.#add((c) => c.repo.writeFile(path, toCrlf(content)));
  }

  largeFile(path: string, bytes: number): this {
    return this.#add((c) => c.repo.writeFile(path, deterministicBytes(bytes, hashString(path))));
  }

  exec(args: readonly string[]): this {
    return this.#add(async (c) => {
      await c.run(args);
    });
  }

  shallow(depth: number): this {
    return this.#add(async (c) => {
      if (!Number.isInteger(depth) || depth < 1) throw new RangeError('depth must be >= 1');
      const list = text(await c.run(['rev-list', `--max-count=${String(depth)}`, 'HEAD']));
      const oldest = list.split('\n').pop();
      if (oldest === undefined || oldest === '')
        throw new Error('shallow(): repository has no commits');
      await writeFile(join(c.repo.commonDir, 'shallow'), `${oldest}\n`);
    });
  }

  async build(): Promise<Repo> {
    const fx = this.#fx;
    const parent = join(envRoot(fx), 'repos');
    await mkdir(parent, { recursive: true });
    repoCounter += 1;
    const repoName = this.#opts.name ?? `repo-${String(repoCounter)}`;
    if (!validName.test(repoName) || repoName === '.' || repoName === '..') {
      throw new RangeError(`invalid repository name ${JSON.stringify(repoName)}`);
    }
    const { bare, objectFormat } = this.#opts;
    // Bare repositories are staged in a work repository and cloned bare at the end, so that the
    // whole step vocabulary (commit, merge, ...) is available for them.
    const stagePath = join(parent, bare ? `${repoName}.work` : repoName);
    const finalPath = join(parent, repoName);
    await mkdir(stagePath); // fails when the name is already in use: names must be unique
    const labels = new Map<string, string>();
    const repo = new RepoImpl({
      fixtureEnv: fx,
      path: stagePath,
      bare: false,
      objectFormat,
      labels,
      dates: new DateSequence(),
      ownedDirs: [],
      children: [],
      remotes: {},
    });
    try {
      const init = ['init', '-q', ...(objectFormat === 'sha256' ? ['--object-format=sha256'] : [])];
      await repo.run([...init, '.']);
      await repo.resolveDirs();
      const ctx: Ctx = {
        repo,
        fx,
        parent,
        repoName,
        date: repo.dates.peek(),
        run: (args, o = {}) =>
          repo.run(args, {
            ...(o.cwd === undefined ? {} : { cwd: o.cwd }),
            ...(o.allowFail === undefined ? {} : { allowFail: o.allowFail }),
            extraEnv: {
              GIT_AUTHOR_DATE: ctx.date,
              GIT_COMMITTER_DATE: ctx.date,
              GIT_LITERAL_PATHSPECS: '1',
              ...o.extraEnv,
            },
          }),
        rev: (x) => labels.get(x) ?? safeArg('revision', x),
      };
      for (const step of this.#steps) {
        ctx.date = repo.dates.next();
        await step(ctx);
      }
      if (!bare) return repo;
      const bareRepo = new RepoImpl({
        fixtureEnv: fx,
        path: finalPath,
        bare: true,
        objectFormat,
        labels,
        dates: repo.dates,
        ownedDirs: [stagePath, ...repo.ownedDirs],
        children: repo.children,
        remotes: repo.remotes,
      });
      await repo.run(['clone', '-q', '--bare', '.', finalPath]);
      await bareRepo.resolveDirs();
      return bareRepo;
    } catch (e) {
      await repo.dispose();
      if (bare && !keepTemporaryFiles()) await removeWithRetry(finalPath);
      throw e;
    }
  }
}
