/**
 * `HooksCli`: client hooks in `core.hooksPath` (default `<common git dir>/hooks`), enabled and
 * disabled by renaming to and from `<name>.sample` (F-065, F-047).
 */
import type { RepositoryInfo } from '@git-averse/domain';
import { err, ok, type AsyncResult, type CallOptions } from '@git-averse/kernel';
import type { DirEntry, HookInfo, HooksPort, Platform } from '@git-averse/ports';

import { engineError, invalidArgument, text, type WriteContext } from './internal/context.js';

/** Every hook name git runs (githooks(5), git 2.39–2.47). */
export const gitHookNames: readonly string[] = [
  'applypatch-msg',
  'pre-applypatch',
  'post-applypatch',
  'pre-commit',
  'pre-merge-commit',
  'prepare-commit-msg',
  'commit-msg',
  'post-commit',
  'pre-rebase',
  'post-checkout',
  'post-merge',
  'pre-push',
  'pre-receive',
  'update',
  'proc-receive',
  'post-receive',
  'post-update',
  'reference-transaction',
  'push-to-checkout',
  'pre-auto-gc',
  'post-rewrite',
  'sendemail-validate',
  'fsmonitor-watchman',
  'p4-changelist',
  'p4-prepare-changelist',
  'p4-post-changelist',
  'p4-pre-submit',
  'post-index-change',
];

const hookNameSet: ReadonlySet<string> = new Set(gitHookNames);
const sampleSuffix = '.sample';

/**
 * True when `name` is a single, harmless path component: no separator, no `..`, no NUL or
 * other control character, no leading `.` and not empty.
 */
export function isSafeHookName(name: string): boolean {
  return (
    typeof name === 'string' &&
    name.length > 0 &&
    !name.startsWith('.') &&
    !name.includes('/') &&
    !name.includes('\\') &&
    !name.includes('..') &&
    // eslint-disable-next-line no-control-regex
    !/[\u0000-\u001f\u007f]/.test(name)
  );
}

/**
 * An executable bit is set, or the platform has no permission bits: git on Windows runs any
 * hook file, and `FileStat.mode` is 0 there (checked by platform too, so a port that reports
 * Windows' nominal `0o666` cannot hide every hook).
 */
function isExecutable(mode: number, platform: Platform): boolean {
  return platform === 'win32' || mode === 0 || (mode & 0o111) !== 0;
}

/** Git CLI + file system implementation of {@link HooksPort}. */
export class HooksCli implements HooksPort {
  readonly #ctx: WriteContext;

  constructor(ctx: WriteContext) {
    this.#ctx = ctx;
  }

  /**
   * `core.hooksPath` (`git config --type=path`, so `~/` is expanded) resolved against the
   * worktree root (the git directory of a bare repository), or `<common dir>/hooks`.
   */
  async hooksPath(repo: RepositoryInfo, o?: CallOptions): AsyncResult<string> {
    const r = await this.#ctx.run(
      this.#ctx
        .git(repo)
        .sub('config')
        .flag('--type=path')
        .flag('--get')
        .arg('core.hooksPath')
        .expectExit(0, 1),
      o,
    );
    if (!r.ok) return r;
    const p = this.#ctx.path;
    const configured = r.value.exitCode === 0 ? text(r.value.stdout).replace(/\r?\n$/, '') : '';
    if (configured === '') return ok(p.join(repo.commonDir, 'hooks'));
    if (p.isAbsolute(configured)) return ok(p.normalize(configured));
    return ok(p.resolve(repo.worktree ?? repo.gitDir, configured));
  }

  /** Known hooks present in the hooks directory, sorted by name (empty when it is missing). */
  async list(repo: RepositoryInfo, o?: CallOptions): AsyncResult<readonly HookInfo[]> {
    const dir = await this.hooksPath(repo, o);
    if (!dir.ok) return dir;
    const entries = await this.#ctx.fs.readDir(dir.value, o);
    if (!entries.ok) return entries.error.code === 'NotFound' ? ok([]) : entries;
    const names = new Map<string, { active?: DirEntry; sample?: DirEntry }>();
    for (const e of entries.value) {
      if (e.kind === 'directory') continue;
      const isSample = e.name.endsWith(sampleSuffix);
      const name = isSample ? e.name.slice(0, -sampleSuffix.length) : e.name;
      if (!hookNameSet.has(name)) continue;
      const slot = names.get(name) ?? {};
      if (isSample) slot.sample = e;
      else slot.active = e;
      names.set(name, slot);
    }
    const out: HookInfo[] = [];
    for (const name of [...names.keys()].sort()) {
      const slot = names.get(name);
      if (slot === undefined) continue;
      if (slot.active !== undefined) {
        const path = this.#ctx.path.join(dir.value, slot.active.name);
        const st = await this.#ctx.fs.stat(path, o);
        if (!st.ok) return st;
        // A dangling symbolic link reads as missing: git cannot run it either.
        if (st.value !== null) {
          out.push({
            name,
            path,
            enabled:
              st.value.kind === 'file' &&
              isExecutable(st.value.mode, this.#ctx.deps.installation.platform),
          });
          continue;
        }
      }
      if (slot.sample !== undefined) {
        out.push({ name, path: this.#ctx.path.join(dir.value, slot.sample.name), enabled: false });
      }
    }
    return ok(out);
  }

  /**
   * Renames `<name>.sample` to `<name>` (enable) or back (disable). Idempotent: enabling an
   * active hook or disabling a hook that only exists as a sample does nothing. Disabling a hook
   * when a sample of the same name exists replaces that sample (git's stock samples are inert).
   */
  async setEnabled(
    repo: RepositoryInfo,
    name: string,
    enabled: boolean,
    o?: CallOptions,
  ): AsyncResult<void> {
    if (!isSafeHookName(name)) {
      return err(invalidArgument('hookName', 'A hook name must be a single file name.'));
    }
    const dir = await this.hooksPath(repo, o);
    if (!dir.ok) return dir;
    const active = this.#ctx.path.join(dir.value, name);
    const sample = active + sampleSuffix;
    const hasActive = await this.#ctx.fs.exists(active, o);
    const hasSample = await this.#ctx.fs.exists(sample, o);
    if (!hasActive && !hasSample) {
      return err(
        engineError('NotFound', 'hookMissing', 'The hook {name} does not exist.', undefined, {
          name,
        }),
      );
    }
    if (enabled) {
      if (hasActive) return ok(undefined);
      return this.#ctx.fs.rename(sample, active, o);
    }
    if (!hasActive) return ok(undefined);
    return this.#ctx.fs.rename(active, sample, o);
  }
}
