/**
 * `FakeRepo`: the remote, fetch, branch and worktree facades PR checkout uses, over an
 * in-memory ref list, with a call log and failure injection. Remote branches appear on fetch
 * from `serverBranches` (what each remote URL would serve).
 */
import { unsafeOid, unsafeRefName, type Ref } from '@git-averse/domain';
import { AppError, err, ok, type AsyncResult, type Result } from '@git-averse/kernel';

import type { CommandResult } from '../../commands/index.js';
import type { CheckoutPolicy, CheckoutResult, WorktreeAddResult } from '../../local/index.js';
import type { FetchOutcome, Remote } from '../../remote/index.js';
import type { RepositorySession } from '../../session/index.js';
import type { PullRequestServiceDeps } from '../pull-requests.js';

import { fakeSession } from './fakes.js';

const oid = (c: string) => unsafeOid(c.repeat(40).slice(0, 40));

let entries = 0;
const result = <T>(value: T): CommandResult<T> => ({
  opId: 'op',
  value,
  warnings: [],
  journalEntryId: `j-${String(++entries)}`,
});

/** In-memory repository with remotes. */
export class FakeRepo {
  readonly remotes: Remote[] = [];
  readonly refs: Ref[] = [];
  /** URL → branches the server has (name → sha char). */
  readonly serverBranches = new Map<string, Record<string, string>>();
  readonly calls: string[] = [];
  readonly fail = new Map<string, AppError>();
  readonly session: RepositorySession;
  dirty = false;

  constructor() {
    this.session = fakeSession({ refs: () => this.refs });
  }

  addRemote(name: string, url: string): this {
    this.remotes.push({
      name,
      fetchUrl: url,
      pushUrls: [url],
      fetchRefspecs: [],
      credentialsInUrl: false,
    });
    return this;
  }

  addBranch(name: string, upstream?: string): this {
    this.refs.push({
      name: unsafeRefName(`refs/heads/${name}`),
      oid: oid('1'),
      objectType: 'commit',
      isHead: false,
      ...(upstream === undefined
        ? {}
        : {
            upstream: unsafeRefName(`refs/remotes/${upstream}`),
            upstreamRemote: upstream.split('/')[0] ?? '',
          }),
    });
    return this;
  }

  has(ref: string): boolean {
    return this.refs.some((r) => r.name === ref);
  }

  #failure(op: string): Result<never> | undefined {
    const e = this.fail.get(op);
    if (e === undefined) return undefined;
    this.fail.delete(op);
    return err(e);
  }

  /** The PR service's dependencies (without the matcher). */
  get prDeps(): Omit<PullRequestServiceDeps, 'matcher'> {
    const d = this.deps;
    return { remotes: d.remotes, fetch: d.fetch, branches: d.branches, worktrees: d.worktrees };
  }

  get deps(): Omit<PullRequestServiceDeps, 'matcher'> & {
    readonly remoteList: { list(s: RepositorySession): AsyncResult<readonly Remote[]> };
  } {
    return {
      remoteList: {
        list: () => Promise.resolve(this.#failure('list') ?? ok(this.remotes.slice())),
      },
      remotes: {
        list: () => Promise.resolve(this.#failure('list') ?? ok(this.remotes.slice())),
        add: (_s, req) => {
          this.calls.push(`remote add ${req.name} ${req.url}`);
          const f = this.#failure('add');
          if (f !== undefined) return Promise.resolve(f);
          if (this.remotes.some((r) => r.name === req.name)) {
            return Promise.resolve(
              err(
                AppError.create({
                  code: 'PreconditionFailed',
                  message: { key: 'k', fallback: 'exists' },
                }),
              ),
            );
          }
          this.addRemote(req.name, req.url);
          const r = this.remotes[this.remotes.length - 1];
          if (r === undefined) throw new Error('unreachable');
          return Promise.resolve(ok(result(r)));
        },
        remove: (_s, name) => {
          this.calls.push(`remote remove ${name}`);
          const i = this.remotes.findIndex((r) => r.name === name);
          if (i >= 0) this.remotes.splice(i, 1);
          for (let j = this.refs.length - 1; j >= 0; j--) {
            if (this.refs[j]?.name.startsWith(`refs/remotes/${name}/`) === true)
              this.refs.splice(j, 1);
          }
          return Promise.resolve(ok(result(undefined)));
        },
      },
      fetch: {
        fetch: (_s, req) => {
          this.calls.push(`fetch ${req.remotes.join(',')}`);
          const f = this.#failure('fetch');
          if (f !== undefined) return Promise.resolve(f);
          const outcome: { ref: string }[] = [];
          for (const name of req.remotes) {
            const remote = this.remotes.find((r) => r.name === name);
            if (remote === undefined) {
              return Promise.resolve(
                err(
                  AppError.create({
                    code: 'NotFound',
                    message: { key: 'k', fallback: 'no remote' },
                  }),
                ),
              );
            }
            for (const [b, c] of Object.entries(
              this.serverBranches.get(remote.fetchUrl ?? '') ?? {},
            )) {
              const ref = `refs/remotes/${name}/${b}`;
              if (this.has(ref)) continue;
              this.refs.push({
                name: unsafeRefName(ref),
                oid: oid(c),
                objectType: 'commit',
                isHead: false,
              });
              outcome.push({ ref });
            }
          }
          const value: FetchOutcome = {
            remotes: req.remotes,
            updates: outcome.map((o) => ({
              ref: o.ref,
              kind: 'created',
              from: null,
              to: oid('2'),
            })),
            warnings: [],
            ...(outcome.length > 0 ? { journalEntryId: 'j-fetch' } : {}),
          };
          return Promise.resolve(ok(value));
        },
      },
      branches: {
        checkout: (
          _s,
          target,
          opts: { readonly policy: CheckoutPolicy; readonly createBranch?: string },
        ) => {
          this.calls.push(
            `checkout ${target}${opts.createBranch === undefined ? '' : ` -b ${opts.createBranch}`} ${opts.policy}`,
          );
          const f = this.#failure('checkout');
          if (f !== undefined) return Promise.resolve(f);
          if (this.dirty && opts.policy === 'refuse') {
            return Promise.resolve(
              err(
                AppError.create({
                  code: 'UnstagedChanges',
                  message: { key: 'k', fallback: 'dirty' },
                }),
              ),
            );
          }
          if (opts.createBranch !== undefined) this.addBranch(opts.createBranch);
          const value: CheckoutResult = {
            head: {
              kind: 'branch',
              ref: `refs/heads/${opts.createBranch ?? target}`,
              oid: '1'.repeat(40),
            },
            ...(opts.createBranch === undefined ? {} : { created: opts.createBranch }),
          };
          return Promise.resolve(ok(result(value)));
        },
        setUpstream: (_s, branch, upstream) => {
          this.calls.push(`upstream ${branch} ${upstream ?? '-'}`);
          const f = this.#failure('upstream');
          if (f !== undefined) return Promise.resolve(f);
          const i = this.refs.findIndex((r) => r.name === `refs/heads/${branch}`);
          const cur = this.refs[i];
          if (cur !== undefined && upstream !== null) {
            this.refs[i] = {
              ...cur,
              upstream: unsafeRefName(`refs/remotes/${upstream}`),
              upstreamRemote: upstream.split('/')[0] ?? '',
            };
          }
          return Promise.resolve(ok(result(undefined)));
        },
      },
      worktrees: {
        add: (_s, opts) => {
          this.calls.push(
            `worktree add ${opts.path}${opts.branch === undefined ? '' : ` ${opts.branch}`}${opts.newBranch === undefined ? '' : ` -b ${opts.newBranch} ${opts.commitish ?? ''}`}`,
          );
          const f = this.#failure('worktree');
          if (f !== undefined) return Promise.resolve(f);
          if (opts.newBranch !== undefined) this.addBranch(opts.newBranch);
          const value: WorktreeAddResult = {
            path: opts.path,
            branch: opts.branch ?? opts.newBranch,
            ...(opts.newBranch === undefined ? {} : { createdBranch: opts.newBranch }),
          };
          return Promise.resolve(ok(result(value)));
        },
      },
    };
  }
}
