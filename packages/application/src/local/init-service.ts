/**
 * `InitService` (F-028): creates a repository and writes the chosen templates (`.gitignore`
 * sets, a licence, a README). Template method: validate → `git init` → write each file.
 * Existing files are never overwritten (they are reported as skipped). Initialising is not a
 * journaled command: there is no repository (and so no session) before it.
 */
import {
  joinRepoPath,
  parseRepoRelativePath,
  type RepoPath,
  type RepositoryInfo,
} from '@git-averse/domain';
import { ok, type AsyncResult, type CallOptions, type Result } from '@git-averse/kernel';
import type { ClockPort, FileSystemPort, RepositoryDiscoveryPort } from '@git-averse/ports';

import { initTemplates, renderGitignore, renderLicence } from './init-templates.js';
import { localFail, must } from './internal/support.js';

/** Dependencies of {@link InitService}. */
export interface InitServiceDeps {
  /** Runs `git init` (any engine's discovery port). */
  readonly discovery: Pick<RepositoryDiscoveryPort, 'init'>;
  readonly fs: FileSystemPort;
  /** The licence year. */
  readonly clock: Pick<ClockPort, 'now'>;
}

/** A licence by SPDX id, with the copyright line's values. */
export interface LicenceChoice {
  readonly id: string;
  /** Default: `the authors`. */
  readonly holder?: string;
  /** Default: the current year. */
  readonly year?: number;
}

/** Options of {@link InitService.init}. */
export interface InitOptions {
  readonly bare?: boolean;
  readonly initialBranch?: string;
  /** `.gitignore` sets (names of `initTemplates.gitignore`), concatenated in this order. */
  readonly gitignoreTemplates?: readonly string[];
  /** A licence id (`MIT`) or a choice with holder and year. */
  readonly licence?: string | LicenceChoice;
  /** `true`: a README titled with the directory name; a string: titled with it. */
  readonly readme?: boolean | string;
}

/** What {@link InitService.init} did. */
export interface InitResult {
  readonly info: RepositoryInfo;
  /** Repository-relative files written. */
  readonly created: readonly string[];
  /** Template files that already existed (left untouched). */
  readonly skipped: readonly string[];
}

/** The calendar year (UTC) of `ms` since the epoch (no `Date` in application code). */
export function yearOf(ms: number): number {
  // Civil-from-days (Howard Hinnant), valid for the whole proleptic Gregorian calendar.
  const days = Math.floor(ms / 86_400_000) + 719_468;
  const era = Math.floor(days / 146_097);
  const doe = days - era * 146_097;
  const yoe = Math.floor(
    (doe - Math.floor(doe / 1460) + Math.floor(doe / 36_524) - Math.floor(doe / 146_096)) / 365,
  );
  const doy = doe - (365 * yoe + Math.floor(yoe / 4) - Math.floor(yoe / 100));
  const mp = Math.floor((5 * doy + 2) / 153);
  const month = mp < 10 ? mp + 3 : mp - 9;
  return yoe + era * 400 + (month <= 2 ? 1 : 0);
}

function baseName(path: string): string {
  const parts = path.split(/[\\/]+/).filter((p) => p !== '');
  return parts[parts.length - 1] ?? path;
}

interface PlannedFile {
  readonly name: string;
  readonly content: string;
}

/** Creates repositories from the template catalogue. */
export class InitService {
  readonly #deps: InitServiceDeps;

  constructor(deps: InitServiceDeps) {
    this.#deps = deps;
  }

  /** The names in the catalogue. */
  templates(): { readonly gitignore: readonly string[]; readonly licences: readonly string[] } {
    return {
      gitignore: [...initTemplates.gitignore.keys()],
      licences: [...initTemplates.licences.keys()],
    };
  }

  /**
   * Initialises a repository at `path` (created when missing) and writes the templates into its
   * worktree. A bare repository gets no files.
   *
   * @returns the repository and the files written; Err with `InvalidArgument` for an unknown
   * template (checked before anything is created), the init or file system error otherwise.
   */
  async init(path: string, opts: InitOptions = {}, o?: CallOptions): AsyncResult<InitResult> {
    const planned = this.#plan(path, opts);
    if (!planned.ok) return planned;
    const info = await this.#deps.discovery.init(
      path,
      {
        ...(opts.bare === undefined ? {} : { bare: opts.bare }),
        ...(opts.initialBranch === undefined ? {} : { initialBranch: opts.initialBranch }),
      },
      o,
    );
    if (!info.ok) return info;
    const root = info.value.worktree;
    if (root === null || info.value.isBare)
      return ok({ info: info.value, created: [], skipped: [] });
    const created: string[] = [];
    const skipped: string[] = [];
    for (const f of planned.value) {
      const written = await this.#writeNew(root, f, o);
      if (!written.ok) return written;
      (written.value ? created : skipped).push(f.name);
    }
    return ok({ info: info.value, created, skipped });
  }

  #plan(path: string, opts: InitOptions): Result<readonly PlannedFile[]> {
    const files: PlannedFile[] = [];
    const sets = opts.gitignoreTemplates ?? [];
    const unknownSet = sets.find((s) => !initTemplates.gitignore.has(s));
    if (unknownSet !== undefined) {
      return localFail('InvalidArgument', 'init.unknownGitignore', 'Unknown .gitignore template.', {
        name: unknownSet,
      });
    }
    if (sets.length > 0)
      files.push({ name: '.gitignore', content: renderGitignore([...new Set(sets)]) });
    if (opts.licence !== undefined) {
      const choice: LicenceChoice =
        typeof opts.licence === 'string' ? { id: opts.licence } : opts.licence;
      const text = initTemplates.licences.get(choice.id);
      if (text === undefined) {
        return localFail('InvalidArgument', 'init.unknownLicence', 'Unknown licence.', {
          id: choice.id,
        });
      }
      const holder = choice.holder?.trim() ?? '';
      files.push({
        name: 'LICENSE',
        content: renderLicence(text, {
          year: choice.year ?? yearOf(this.#deps.clock.now()),
          holder: holder === '' ? 'the authors' : holder,
        }),
      });
    }
    if (opts.readme !== undefined && opts.readme !== false) {
      const title = typeof opts.readme === 'string' ? opts.readme : baseName(path);
      files.push({ name: 'README.md', content: initTemplates.readme(title) });
    }
    return ok(files);
  }

  /** Writes `f` unless it exists; `true` when written. */
  async #writeNew(root: RepoPath, f: PlannedFile, o?: CallOptions): AsyncResult<boolean> {
    const target = joinRepoPath(root, must(parseRepoRelativePath(f.name)));
    const existing = await this.#deps.fs.stat(target, o);
    if (!existing.ok) return existing;
    if (existing.value !== null) return ok(false);
    const w = await this.#deps.fs.writeFileAtomic(target, f.content, o);
    return w.ok ? ok(true) : w;
  }
}
