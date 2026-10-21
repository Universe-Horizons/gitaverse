/** `SubmoduleCli`: list, add, init, update, deinit and a complete removal flow (F-067). */
import type { RepoRelativePath, RepositoryInfo, Submodule } from '@git-averse/domain';
import { SubmoduleStatusParser } from '@git-averse/git-cli-parsers';
import { err, ok, type AsyncResult, type CallOptions } from '@git-averse/kernel';
import type { SubmoduleAddOptions, SubmodulePort, SubmoduleUpdateOptions } from '@git-averse/ports';

import {
  aborted,
  engineError,
  invalidArgument,
  stderrOf,
  type Refinement,
  type WriteContext,
} from './internal/context.js';

const submoduleRules: readonly Refinement[] = [
  {
    id: 'submoduleExists',
    pattern: /^fatal: '[^']*' already exists in the index/m,
    code: 'PreconditionFailed',
    reason: 'alreadyExists',
    fallback: 'A submodule or file already exists at that path.',
  },
  {
    id: 'submoduleCloneFailed',
    pattern: /^fatal: clone of '[^']*' into submodule path '[^']*' failed/m,
    code: 'Io',
    fallback: 'The submodule could not be cloned.',
  },
  {
    id: 'submoduleNoPathspecMatch',
    pattern: /^error: pathspec '[^']*' did not match any file\(s\) known to git/m,
    code: 'NotFound',
    fallback: 'No submodule at that path.',
  },
];

/** `submodule.<name>.*` keys: `<name>` must not let the key escape the section. */
function isSafeSubmoduleName(name: string): boolean {
  return name !== '' && !name.includes('\0') && !/[\r\n]/.test(name);
}

/** Git CLI implementation of {@link SubmodulePort}. */
export class SubmoduleCli implements SubmodulePort {
  readonly #ctx: WriteContext;

  constructor(ctx: WriteContext) {
    this.#ctx = ctx;
  }

  /**
   * `git submodule status` joined with `git config -z --file .gitmodules --list` (names and
   * URLs). Empty for a bare repository or without `.gitmodules`.
   */
  async list(repo: RepositoryInfo, o?: CallOptions): AsyncResult<readonly Submodule[]> {
    if (repo.worktree === null) return ok([]);
    const status = await this.#ctx.run(this.#ctx.git(repo).sub('submodule status'), o);
    if (!status.ok) return status;
    const gitmodules = this.#ctx.path.join(repo.worktree, '.gitmodules');
    if (!(await this.#ctx.fs.exists(gitmodules, o))) {
      return new SubmoduleStatusParser().parseAll(status.value.stdout, new Uint8Array());
    }
    const config = await this.#ctx.run(
      this.#ctx
        .git(repo)
        .sub('config')
        .flag('-z')
        .opt('--file', '.gitmodules')
        .flag('--list')
        // 1: the file is missing or empty.
        .expectExit(0, 1),
      o,
    );
    if (!config.ok) return config;
    const declared = config.value.exitCode === 0 ? config.value.stdout : new Uint8Array();
    return new SubmoduleStatusParser().parseAll(status.value.stdout, declared);
  }

  async #find(
    repo: RepositoryInfo,
    path: RepoRelativePath,
    o?: CallOptions,
  ): AsyncResult<Submodule> {
    const all = await this.list(repo, o);
    if (!all.ok) return all;
    const found = all.value.find((s) => s.path === path);
    if (found !== undefined) return ok(found);
    return err(
      engineError('NotFound', 'submoduleMissing', 'No submodule at {path}.', { path }, { path }),
    );
  }

  /** `git submodule add [-b <branch>] [--name <name>] -- <url> <path>`. */
  async add(
    repo: RepositoryInfo,
    opts: SubmoduleAddOptions,
    o?: CallOptions,
  ): AsyncResult<Submodule> {
    if (typeof opts.url !== 'string' || opts.url === '' || opts.url.startsWith('-')) {
      return err(
        invalidArgument('submoduleUrl', 'A submodule URL must not be empty or start with "-".'),
      );
    }
    if (opts.name !== undefined && !isSafeSubmoduleName(opts.name)) {
      return err(invalidArgument('submoduleName', 'Invalid submodule name.'));
    }
    if (opts.branch?.startsWith('-') === true) {
      return err(invalidArgument('submoduleBranch', 'A branch must not start with "-".'));
    }
    let b = this.#ctx.git(repo).sub('submodule add').flag('--quiet');
    if (opts.branch !== undefined) b = b.opt('-b', opts.branch);
    // git-submodule.sh accepts `--name <name>`, not `--name=<name>`; a name starting with `-`
    // is refused by the builder (no --end-of-options for submodule).
    if (opts.name !== undefined) b = b.flag('--name').arg(opts.name);
    // `submodule add` takes no --end-of-options; `--` ends its options, so the URL and path go
    // after it (rendered verbatim: literal pathspecs).
    b = b.pathspecs([{ path: opts.url }, { path: opts.path }]);
    const r = await this.#ctx.exec(b, o, submoduleRules);
    if (!r.ok) return r;
    return this.#find(repo, opts.path, o);
  }

  /** `git submodule init [-- paths]`. */
  init(
    repo: RepositoryInfo,
    paths?: readonly RepoRelativePath[],
    o?: CallOptions,
  ): AsyncResult<void> {
    let b = this.#ctx.git(repo).sub('submodule init').flag('--quiet');
    if (paths !== undefined && paths.length > 0) b = b.pathspecs(paths.map((path) => ({ path })));
    return this.#ctx.exec(b, o, submoduleRules);
  }

  /** `git submodule update [--init] [--recursive] [-- paths]` (no default deadline: clones). */
  update(repo: RepositoryInfo, opts: SubmoduleUpdateOptions, o?: CallOptions): AsyncResult<void> {
    let b = this.#ctx
      .git(repo)
      .sub('submodule update')
      .flag('--quiet')
      .timeout(Number.POSITIVE_INFINITY);
    if (opts.init === true) b = b.flag('--init');
    if (opts.recursive === true) b = b.flag('--recursive');
    if (opts.paths !== undefined && opts.paths.length > 0) {
      b = b.pathspecs(opts.paths.map((path) => ({ path })));
    }
    return this.#ctx.exec(b, o, submoduleRules);
  }

  /** `git submodule deinit [-f] -- <path>`. */
  deinit(
    repo: RepositoryInfo,
    path: RepoRelativePath,
    opts: { readonly force: boolean },
    o?: CallOptions,
  ): AsyncResult<void> {
    let b = this.#ctx.git(repo).sub('submodule deinit').flag('--quiet');
    if (opts.force) b = b.flag('-f');
    return this.#ctx.exec(b.pathspecs([{ path }]), o, submoduleRules);
  }

  /**
   * Removal flow: `submodule deinit -f`, `git rm -f` (drops the gitlink and the `.gitmodules`
   * section, staged), `config --remove-section submodule.<name>` when still present, and the
   * module's git directory under `<common dir>/modules/<name>`.
   */
  async remove(repo: RepositoryInfo, path: RepoRelativePath, o?: CallOptions): AsyncResult<void> {
    const sub = await this.#find(repo, path, o);
    if (!sub.ok) return sub;
    const name = sub.value.name;
    if (sub.value.state !== 'uninitialized' && sub.value.state !== 'missing') {
      const d = await this.deinit(repo, path, { force: true }, o);
      if (!d.ok) return d;
    }
    const stop = aborted(o);
    if (stop !== undefined) return stop;
    const rm = await this.#ctx.exec(
      this.#ctx
        .git(repo)
        .sub('rm')
        .flag('-f')
        .flag('-q')
        .flag('--ignore-unmatch')
        .pathspecs([{ path }]),
      o,
      submoduleRules,
    );
    if (!rm.ok) return rm;
    const section = await this.#ctx.run(
      this.#ctx
        .git(repo)
        .sub('config')
        .flag('--local')
        .flag('--remove-section')
        .arg(`submodule.${name}`),
      o,
    );
    if (!section.ok && !stderrOf(section.error).includes('no such section')) return section;
    if (!isSafeSubmoduleName(name) || name.split(/[\\/]/).includes('..')) {
      this.#ctx.logger.warn('submodule.remove.unsafeModuleDir', { name });
      return ok(undefined);
    }
    const modules = this.#ctx.path.join(repo.commonDir, 'modules');
    const dir = this.#ctx.path.join(modules, ...name.split('/'));
    if (!dir.startsWith(modules + this.#ctx.path.sep)) return ok(undefined);
    return this.#ctx.fs.remove(dir, { recursive: true }, o);
  }
}
