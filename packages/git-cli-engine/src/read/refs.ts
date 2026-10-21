/**
 * `RefsCli`: `RefsPort` over `git for-each-ref` (cheap pass and enrichment), `git rev-list
 * --left-right --count` (ahead/behind fallback before git 2.41) and `git stash list`.
 */
import type {
  AheadBehind,
  Ref,
  RefName,
  RepositoryInfo,
  Revspec,
  StashRef,
} from '@git-averse/domain';
import type { GitCommandBuilder } from '@git-averse/git-cli-exec';
import { ForEachRefParser, FormatSpec, StashListParser } from '@git-averse/git-cli-parsers';
import { ok, type AsyncResult, type CallOptions } from '@git-averse/kernel';
import type { RefEnrichField, RefListOptions, RefsPort } from '@git-averse/ports';

import { validPattern } from './internal/args.js';
import {
  abortedResult,
  decodeText,
  engineErr,
  isAbort,
  mapLimit,
  readCommand,
  runGit,
  type ReadContext,
} from './internal/context.js';

/** Namespace of Git-Averse's own refs (undo chain); never returned. */
export const internalRefPrefix = 'refs/git-averse/';

/** Concurrency of the lazy `rev-list` ahead/behind fallback. */
const aheadBehindConcurrency = 4;

/**
 * Above this many requested refs, `enrich` lists everything and filters, rather than passing
 * every name in argv (Windows limits a command line to 32 767 characters).
 */
const maxPatternArgs = 200;

const enrichFields: ReadonlySet<string> = new Set<RefEnrichField>([
  'annotation',
  'aheadBehindHead',
]);

function isInternal(name: string): boolean {
  return name.startsWith(internalRefPrefix);
}

/**
 * Refs: the cheap pass (`list`), lazy enrichment and stash entries.
 *
 * - `list`: one `for-each-ref` with the base atoms (name, object, peeled object, HEAD marker,
 *   upstream and tracking, worktree); `refs/git-averse/*` is filtered out.
 * - `enrich`: `annotation` from the tag atoms; `aheadBehindHead` from `%(ahead-behind:HEAD)`
 *   when `capabilities.aheadBehindFormat` (git 2.41+), otherwise one `rev-list --left-right
 *   --count <ref>...HEAD` per ref at `background` priority, at most 4 at a time. With an unborn
 *   HEAD there is nothing to compare with and `aheadBehindHead` stays absent.
 * - `stashes`: `stash list -z`; a bare repository has none.
 */
export class RefsCli implements RefsPort {
  readonly #ctx: ReadContext;

  constructor(ctx: ReadContext) {
    this.#ctx = ctx;
  }

  async list(
    repo: RepositoryInfo,
    opts: RefListOptions = {},
    o?: CallOptions,
  ): AsyncResult<readonly Ref[]> {
    const patterns = opts.patterns ?? [];
    for (const p of patterns) {
      const bad = validPattern('ref pattern', p);
      if (bad !== undefined) return bad;
    }
    return this.#forEachRef(repo, patterns, [], o);
  }

  async enrich(
    repo: RepositoryInfo,
    refs: readonly RefName[],
    fields: readonly RefEnrichField[],
    o?: CallOptions,
  ): AsyncResult<readonly Ref[]> {
    const aborted = abortedResult(o);
    if (aborted !== undefined) return aborted;
    for (const f of fields) {
      if (!enrichFields.has(f)) {
        return engineErr('InvalidArgument', 'enrich.field', 'Unknown ref field {field}.', {
          field: f,
        });
      }
    }
    for (const r of refs) {
      const bad = validPattern('ref name', r);
      if (bad !== undefined) return bad;
    }
    const wanted = refs.filter((r) => !isInternal(r));
    if (wanted.length === 0) return ok([]);
    const aheadBehind = fields.includes('aheadBehindHead');
    const useFormat = aheadBehind && this.#ctx.caps.aheadBehindFormat;
    let headBorn = true;
    if (aheadBehind) {
      const head = await this.#headBorn(repo, o);
      if (!head.ok) return head;
      headBorn = head.value;
    }
    const enrich: RefEnrichField[] = [];
    if (fields.includes('annotation')) enrich.push('annotation');
    if (useFormat && headBorn) enrich.push('aheadBehindHead');
    const patterns = wanted.length > maxPatternArgs ? [] : wanted;
    const listed = await this.#forEachRef(repo, patterns, enrich, o);
    if (!listed.ok) return listed;
    const byName = new Map<string, Ref>(listed.value.map((r) => [r.name, r]));
    const found: Ref[] = [];
    for (const name of wanted) {
      const ref = byName.get(name);
      if (ref !== undefined) found.push(ref);
    }
    if (!aheadBehind || useFormat || !headBorn) return ok(found);
    const counted = await mapLimit(found, aheadBehindConcurrency, (ref) =>
      this.#aheadBehind(repo, ref, o),
    );
    if (!counted.ok) return counted;
    return ok(
      found.map((ref, i) => {
        const ab = counted.value[i];
        return ab === undefined ? ref : { ...ref, aheadBehindHead: ab };
      }),
    );
  }

  async stashes(repo: RepositoryInfo, o?: CallOptions): AsyncResult<readonly StashRef[]> {
    const aborted = abortedResult(o);
    if (aborted !== undefined) return aborted;
    // git refuses `stash` outside a work tree; a bare repository has no stash entries.
    if (repo.isBare) return ok([]);
    const b = readCommand(this.#ctx, repo)
      .sub('stash list')
      .flag('-z')
      .opt('--format', FormatSpec.stashList().format);
    const run = await runGit(this.#ctx, b, o);
    if (!run.ok) return run;
    return new StashListParser().parseAll(run.value.stdout);
  }

  /** The `for-each-ref` command of a listing and the atoms its parser needs. */
  #forEachRefCommand(
    repo: RepositoryInfo,
    patterns: readonly string[],
    enrich: readonly RefEnrichField[],
  ): { readonly builder: GitCommandBuilder; readonly atoms: readonly string[] } {
    const spec = FormatSpec.forEachRef(this.#ctx.caps, { enrich });
    let b = readCommand(this.#ctx, repo).sub('for-each-ref').opt('--format', spec.format);
    for (const p of patterns) b = b.arg(p);
    return { builder: b, atoms: spec.atoms };
  }

  async #forEachRef(
    repo: RepositoryInfo,
    patterns: readonly string[],
    enrich: readonly RefEnrichField[],
    o: CallOptions | undefined,
  ): AsyncResult<readonly Ref[]> {
    const { builder, atoms } = this.#forEachRefCommand(repo, patterns, enrich);
    const run = await runGit(this.#ctx, builder, o);
    if (!run.ok) return run;
    const parsed = new ForEachRefParser(atoms).parseAll(run.value.stdout);
    if (!parsed.ok) return parsed;
    return ok(parsed.value.filter((r) => !isInternal(r.name)));
  }

  /** True when HEAD resolves to a commit (false for an unborn branch). */
  async #headBorn(repo: RepositoryInfo, o: CallOptions | undefined): AsyncResult<boolean> {
    const b = readCommand(this.#ctx, repo)
      .sub('rev-parse')
      .flag('--verify')
      .flag('-q')
      .rev(headCommit)
      .expectExit(0, 1);
    const run = await runGit(this.#ctx, b, o);
    return run.ok ? ok(run.value.exitCode === 0) : run;
  }

  /**
   * `rev-list --left-right --count <ref>^{commit}...HEAD`: left = commits only in the ref
   * (ahead), right = commits only in HEAD (behind). A ref that does not peel to a commit (a tag
   * of a tree or blob) has no ahead/behind (`undefined`); aborts and timeouts propagate.
   */
  async #aheadBehind(
    repo: RepositoryInfo,
    ref: Ref,
    o: CallOptions | undefined,
  ): AsyncResult<AheadBehind | undefined> {
    const b = readCommand(this.#ctx, repo)
      .sub('rev-list')
      .flag('--left-right')
      .flag('--count')
      // A full ref name plus `^{commit}...HEAD` is a valid revision; the builder re-validates.
      .rev(`${ref.name}^{commit}...HEAD` as Revspec);
    const run = await runGit(this.#ctx, b, { ...o, priority: 'background' });
    if (!run.ok) return isAbort(run.error) ? run : ok(undefined);
    const m = /^(\d+)\s+(\d+)\s*$/.exec(decodeText(run.value.stdout));
    if (m === null) return ok(undefined);
    return ok({ ahead: Number(m[1]), behind: Number(m[2]) });
  }
}

// 'HEAD^{commit}' satisfies the Revspec invariant.
const headCommit = 'HEAD^{commit}' as Revspec;
