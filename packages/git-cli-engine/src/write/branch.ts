/**
 * `BranchCli`: create, delete, rename, checkout and upstream of local branches (F-055, F-056).
 * Checkout policies (plain, force, merge) are a small Strategy table.
 */
import {
  parseRevspec,
  type HeadState,
  type Ref,
  type RefName,
  type RepositoryInfo,
} from '@git-averse/domain';
import { err, ok, type AsyncResult, type CallOptions, type Result } from '@git-averse/kernel';
import type {
  BranchCreateOptions,
  BranchDeleteOptions,
  BranchPort,
  BranchRenameOptions,
  CheckoutOptions,
  UpstreamOptions,
} from '@git-averse/ports';

import {
  invalidArgument,
  shortName,
  stderrOf,
  type Refinement,
  type WriteContext,
} from './internal/context.js';

const branchRules: readonly Refinement[] = [
  {
    id: 'forceCheckedOutBranch',
    pattern: /^fatal: cannot force update the (?:current )?branch '[^']*'/m,
    code: 'PreconditionFailed',
    reason: 'branchCheckedOut',
    fallback: 'The branch is checked out and cannot be reset.',
  },
  {
    id: 'branchNotFound',
    pattern: /^(?:error|fatal): (?:[Nn]o branch named|branch) '[^']*'(?: not found)?/m,
    code: 'NotFound',
    fallback: 'The branch does not exist.',
  },
  {
    id: 'upstreamMissing',
    pattern: /^fatal: the requested upstream branch '[^']*' does not exist/m,
    code: 'NotFound',
    reason: 'upstreamMissing',
    fallback: 'The upstream branch does not exist.',
  },
];

const checkoutRules: readonly Refinement[] = [
  {
    id: 'checkoutOverwrite',
    pattern: /^error: Your local changes to the following files would be overwritten by checkout/m,
    code: 'WouldOverwrite',
    fallback: 'Local changes would be overwritten by the checkout.',
  },
];

/** How local changes are treated by a checkout (Strategy). */
interface CheckoutPolicy {
  readonly flags: readonly ('-f' | '-m')[];
}

const checkoutPolicies: Readonly<Record<'keep' | 'force' | 'merge', CheckoutPolicy>> = {
  /** Refuse when local changes conflict (`WouldOverwrite`). */
  keep: { flags: [] },
  /** Throw local changes away. */
  force: { flags: ['-f'] },
  /** Carry local changes over with a three-way merge. */
  merge: { flags: ['-m'] },
};

function policyFor(opts: CheckoutOptions): Result<CheckoutPolicy> {
  if (opts.force === true && opts.merge === true) {
    return err(invalidArgument('checkoutPolicy', 'Force and merge cannot be combined.'));
  }
  if (opts.force === true) return ok(checkoutPolicies.force);
  if (opts.merge === true) return ok(checkoutPolicies.merge);
  return ok(checkoutPolicies.keep);
}

/** Git CLI implementation of {@link BranchPort}. */
export class BranchCli implements BranchPort {
  readonly #ctx: WriteContext;

  constructor(ctx: WriteContext) {
    this.#ctx = ctx;
  }

  /** `git branch [-f] [--track|--no-track] <name> [<start>]` (then checkout when asked). */
  async create(repo: RepositoryInfo, opts: BranchCreateOptions, o?: CallOptions): AsyncResult<Ref> {
    const name = shortName(opts.name, 'refs/heads/');
    if (!name.ok) return name;
    let b = this.#ctx.git(repo).sub('branch');
    if (opts.force === true) b = b.flag('-f');
    if (opts.track === true) b = b.flag('--track');
    else if (opts.track === false) b = b.flag('--no-track');
    b = b.arg(name.value);
    if (opts.startPoint !== undefined) b = b.rev(opts.startPoint);
    const r = await this.#ctx.exec(b, o, branchRules);
    if (!r.ok) return r;
    if (opts.checkout === true) {
      const c = await this.#ctx.exec(
        this.#ctx.git(repo).sub('checkout').flag('-q').arg(name.value).pathspecs([]),
        o,
        checkoutRules,
      );
      if (!c.ok) return c;
    }
    return this.#ctx.readRef(repo, opts.name, o);
  }

  /** `git branch -d|-D <name>`. */
  async delete(
    repo: RepositoryInfo,
    opts: BranchDeleteOptions,
    o?: CallOptions,
  ): AsyncResult<void> {
    const name = shortName(opts.name, 'refs/heads/');
    if (!name.ok) return name;
    return this.#ctx.exec(
      this.#ctx
        .git(repo)
        .sub('branch')
        .flag(opts.force === true ? '-D' : '-d')
        .arg(name.value),
      o,
      branchRules,
    );
  }

  /** `git branch -m|-M <from> <to>`. */
  async rename(repo: RepositoryInfo, opts: BranchRenameOptions, o?: CallOptions): AsyncResult<Ref> {
    const from = shortName(opts.from, 'refs/heads/');
    if (!from.ok) return from;
    const to = shortName(opts.to, 'refs/heads/');
    if (!to.ok) return to;
    const r = await this.#ctx.exec(
      this.#ctx
        .git(repo)
        .sub('branch')
        .flag(opts.force === true ? '-M' : '-m')
        .arg(from.value)
        .arg(to.value),
      o,
      branchRules,
    );
    if (!r.ok) return r;
    return this.#ctx.readRef(repo, opts.to, o);
  }

  /**
   * `git checkout -q [-f|-m] [--detach] [-b <new>] <target> --`. A full branch name
   * (`refs/heads/x`) is checked out by its short name so HEAD attaches to it; any other target
   * detaches (unless `createBranch`).
   */
  async checkout(
    repo: RepositoryInfo,
    opts: CheckoutOptions,
    o?: CallOptions,
  ): AsyncResult<HeadState> {
    const policy = policyFor(opts);
    if (!policy.ok) return policy;
    if (opts.detach === true && opts.createBranch !== undefined) {
      return err(invalidArgument('checkoutDetachCreate', 'Detach and create cannot be combined.'));
    }
    let b = this.#ctx.git(repo).sub('checkout').flag('-q');
    for (const f of policy.value.flags) b = b.flag(f);
    if (opts.detach === true) b = b.flag('--detach');
    if (opts.createBranch !== undefined) {
      const created = shortName(opts.createBranch, 'refs/heads/');
      if (!created.ok) return created;
      b = b.opt('-b', created.value);
    }
    const branch =
      opts.detach !== true && opts.createBranch === undefined
        ? shortName(opts.target, 'refs/heads/')
        : undefined;
    if (branch?.ok === true) {
      b = b.arg(branch.value);
    } else {
      const target = parseRevspec(opts.target);
      if (!target.ok) return target;
      b = b.rev(target.value);
    }
    const r = await this.#ctx.exec(b.pathspecs([]), o, checkoutRules);
    if (!r.ok) return r;
    return this.#ctx.readHead(repo, o);
  }

  /** `git branch --set-upstream-to=<upstream> <branch>` or `--unset-upstream` (idempotent). */
  async setUpstream(
    repo: RepositoryInfo,
    opts: UpstreamOptions,
    o?: CallOptions,
  ): AsyncResult<void> {
    const name = shortName(opts.branch, 'refs/heads/');
    if (!name.ok) return name;
    if (opts.upstream === null) {
      const r = await this.#ctx.run(
        this.#ctx.git(repo).sub('branch').flag('--unset-upstream').arg(name.value),
        o,
      );
      if (r.ok) return ok(undefined);
      // Unsetting an upstream that is not configured is a no-op for callers.
      return stderrOf(r.error).includes('has no upstream information') ? ok(undefined) : r;
    }
    const upstream: RefName = opts.upstream;
    return this.#ctx.exec(
      this.#ctx.git(repo).sub('branch').opt('--set-upstream-to', upstream).arg(name.value),
      o,
      branchRules,
    );
  }
}
