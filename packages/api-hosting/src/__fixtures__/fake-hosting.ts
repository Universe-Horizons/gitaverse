/**
 * `FakeHostingWorld` and `fakeProviderFactory`: an in-memory hosting service (users and
 * tokens, repositories, forks, pull requests, issues, CI, templates, SSH keys) behind real
 * `HostingProviderPort` connections, with failure injection (`failNext`, `failAll`,
 * `rateLimit`) and a call log. Used by unit tests, the contract suite and the end-to-end tests.
 */
import {
  genericRepoId,
  sameRepo,
  type HostedCiStatus,
  type HostedIssue,
  type HostedPage,
  type HostedPageQuery,
  type HostedPrTemplate,
  type HostedPullRequest,
  type HostedRepo,
  type HostedRepoId,
  type HostedUser,
  type HostingProviderPort,
  type OAuthEndpoints,
  type ProviderContext,
  type ProviderFactory,
  type RemotePathInput,
} from '@git-averse/application';
import {
  AppError,
  abortReason,
  err,
  ok,
  type AsyncResult,
  type CallOptions,
  type ErrorCode,
  type Result,
} from '@git-averse/kernel';

/** One recorded provider call. */
export interface FakeCall {
  readonly method: string;
  readonly token: string | null;
  readonly args: readonly unknown[];
}

interface Failure {
  /** A method name, or `*` for any. */
  readonly method: string;
  readonly error: AppError;
  remaining: number;
}

const fail = (
  code: ErrorCode,
  key: string,
  details: Record<string, unknown> = {},
  retryable?: boolean,
) =>
  AppError.create({
    code,
    message: { key: `fake.${key}`, fallback: key },
    details,
    ...(retryable === undefined ? {} : { retryable }),
  });

function key(id: HostedRepoId): string {
  return `${id.owner}/${id.name}`.toLowerCase();
}

/** The in-memory hosting service. */
export class FakeHostingWorld {
  readonly host: string;
  readonly users = new Map<string, HostedUser>();
  /** token → login */
  readonly tokens = new Map<string, string>();
  readonly repos = new Map<string, HostedRepo>();
  readonly pulls = new Map<string, HostedPullRequest[]>();
  readonly issues = new Map<string, HostedIssue[]>();
  readonly ci = new Map<string, HostedCiStatus>();
  readonly templates = new Map<string, HostedPrTemplate[]>();
  readonly diffs = new Map<string, string>();
  readonly sshKeys: { login: string; title: string; key: string }[] = [];
  readonly calls: FakeCall[] = [];
  readonly #failures: Failure[] = [];
  /** Wait for this promise before answering (to test cancellation and concurrency). */
  gate: Promise<void> | undefined;
  #seq = 1;
  #now = 1_700_000_000;

  constructor(host = 'fake.example') {
    this.host = host;
  }

  addUser(login: string, token: string, name?: string): this {
    this.users.set(login.toLowerCase(), { login, ...(name === undefined ? {} : { name }) });
    this.tokens.set(token, login);
    return this;
  }

  addRepo(owner: string, name: string, o: Partial<HostedRepo> = {}): HostedRepo {
    const id = { host: this.host, owner, name };
    const repo: HostedRepo = {
      id,
      description: '',
      private: false,
      fork: false,
      parent: null,
      defaultBranch: 'main',
      webUrl: `https://${this.host}/${owner}/${name}`,
      httpsCloneUrl: `https://${this.host}/${owner}/${name}.git`,
      sshCloneUrl: `git@${this.host}:${owner}/${name}.git`,
      updatedAt: this.#now,
      ...o,
    };
    this.repos.set(key(id), repo);
    return repo;
  }

  addPull(
    repo: HostedRepoId,
    pr: Partial<HostedPullRequest> & { head: HostedPullRequest['head'] },
  ): HostedPullRequest {
    const list = this.pulls.get(key(repo)) ?? [];
    const number = pr.number ?? this.#seq++;
    const full: HostedPullRequest = {
      number,
      title: `PR ${String(number)}`,
      body: '',
      state: 'open',
      draft: false,
      author: { login: 'ann' },
      webUrl: `https://${this.host}/${repo.owner}/${repo.name}/pull/${String(number)}`,
      base: { ref: 'main', sha: '0'.repeat(40), repo, cloneUrl: null },
      checkoutRef: `refs/pull/${String(number)}/head`,
      labels: [],
      assignees: [],
      reviewers: [],
      reviewState: 'none',
      mergeable: true,
      createdAt: this.#now,
      updatedAt: this.#now + number,
      mergedAt: null,
      ...pr,
    };
    list.push(full);
    this.pulls.set(key(repo), list);
    return full;
  }

  addIssue(repo: HostedRepoId, issue: Partial<HostedIssue> = {}): HostedIssue {
    const list = this.issues.get(key(repo)) ?? [];
    const number = issue.number ?? this.#seq++;
    const full: HostedIssue = {
      number,
      key: `#${String(number)}`,
      title: `Issue ${String(number)}`,
      body: '',
      state: 'open',
      author: { login: 'ann' },
      webUrl: `https://${this.host}/${repo.owner}/${repo.name}/issues/${String(number)}`,
      labels: [],
      assignees: [],
      createdAt: this.#now,
      updatedAt: this.#now,
      ...issue,
    };
    list.push(full);
    this.issues.set(key(repo), list);
    return full;
  }

  /** The next `times` calls of `method` (`*`: any) fail with `error`. */
  failNext(method: string, error: AppError, times = 1): this {
    this.#failures.push({ method, error, remaining: times });
    return this;
  }

  /** Every call fails with `error` until `heal()`. */
  failAll(error: AppError): this {
    return this.failNext('*', error, Number.POSITIVE_INFINITY);
  }

  /** The next calls answer as rate limited. */
  rateLimit(retryAfterMs: number, times = 1): this {
    return this.failNext(
      '*',
      fail('Io', 'rateLimited', { reason: 'rateLimited', retryAfterMs }, true),
      times,
    );
  }

  heal(): void {
    this.#failures.length = 0;
  }

  callsOf(method: string): readonly FakeCall[] {
    return this.calls.filter((c) => c.method === method);
  }

  /** Runs one call: records it, applies the gate, cancellation, injected failures and auth. */
  async run<T>(
    method: string,
    ctx: ProviderContext,
    o: CallOptions | undefined,
    args: readonly unknown[],
    auth: 'required' | 'optional',
    body: (login: string | null) => Result<T>,
  ): AsyncResult<T> {
    if (o?.signal?.aborted === true) return err(abortReason(o.signal));
    const t = await ctx.token(o);
    if (!t.ok) return t;
    const token = t.value;
    this.calls.push({ method, token, args });
    if (this.gate !== undefined) {
      const signal = o?.signal;
      const aborted = new Promise<'aborted'>((resolve) => {
        signal?.addEventListener('abort', () => {
          resolve('aborted');
        });
      });
      const r = await Promise.race([this.gate.then(() => 'open' as const), aborted]);
      if (r === 'aborted' && signal !== undefined) return err(abortReason(signal));
    }
    const f = this.#failures.find((x) => x.method === '*' || x.method === method);
    if (f !== undefined) {
      f.remaining--;
      if (f.remaining <= 0) this.#failures.splice(this.#failures.indexOf(f), 1);
      return err(f.error);
    }
    const login = token === null ? null : (this.tokens.get(token) ?? undefined);
    if (login === undefined) return err(fail('AuthFailed', 'badToken', { status: 401 }));
    if (auth === 'required' && login === null)
      return err(fail('AuthFailed', 'anonymous', { status: 401 }));
    return body(login);
  }

  repoOf(id: HostedRepoId): Result<HostedRepo> {
    const r = this.repos.get(key(id));
    return r === undefined ? err(fail('NotFound', 'repo', { repo: key(id) })) : ok(r);
  }

  pullsOf(id: HostedRepoId): HostedPullRequest[] {
    return this.pulls.get(key(id)) ?? [];
  }

  issuesOf(id: HostedRepoId): HostedIssue[] {
    return this.issues.get(key(id)) ?? [];
  }

  nextNumber(): number {
    return this.#seq++;
  }

  now(): number {
    return this.#now;
  }
}

function page<T>(items: readonly T[], q: HostedPageQuery): Result<HostedPage<T>> {
  const per = Math.min(100, Math.max(1, q.perPage ?? 30));
  const start = q.cursor === undefined ? 0 : Number(q.cursor);
  if (!Number.isSafeInteger(start) || start < 0) return err(fail('InvalidArgument', 'cursor'));
  const slice = items.slice(start, start + per);
  return ok({ items: slice, nextCursor: start + per < items.length ? String(start + per) : null });
}

function checkNumber(n: number): Result<number> {
  return Number.isSafeInteger(n) && n > 0 ? ok(n) : err(fail('InvalidArgument', 'number'));
}

/** A connection to the world (what an adapter's `create(ctx)` returns). */
export function fakeConnection(
  world: FakeHostingWorld,
  id: string,
  ctx: ProviderContext,
): HostingProviderPort {
  const run = world.run.bind(world);
  const findPull = (repo: HostedRepoId, n: number): Result<HostedPullRequest> => {
    const r = world.repoOf(repo);
    if (!r.ok) return r;
    const pr = world.pullsOf(repo).find((p) => p.number === n);
    return pr === undefined ? err(fail('NotFound', 'pull', { number: n })) : ok(pr);
  };
  const findIssue = (repo: HostedRepoId, n: number): Result<HostedIssue> => {
    const r = world.repoOf(repo);
    if (!r.ok) return r;
    const is = world.issuesOf(repo).find((p) => p.number === n);
    return is === undefined ? err(fail('NotFound', 'issue', { number: n })) : ok(is);
  };
  return {
    id,
    matches: (host) => host === world.host,
    currentUser: (o) =>
      run('currentUser', ctx, o, [], 'required', (login) => {
        const u = world.users.get((login ?? '').toLowerCase());
        return u === undefined ? err(fail('AuthFailed', 'noUser')) : ok(u);
      }),
    repos: (q, o) =>
      run('repos', ctx, o, [q], 'required', (login) => {
        const all = [...world.repos.values()].filter(
          (r) =>
            (q.owner === undefined || r.id.owner.toLowerCase() === q.owner.toLowerCase()) &&
            (q.affiliation !== 'mine' ||
              r.id.owner.toLowerCase() === (login ?? '').toLowerCase()) &&
            (q.search === undefined || r.id.name.includes(q.search)),
        );
        return page(all, q);
      }),
    repo: (repoId, o) => run('repo', ctx, o, [repoId], 'optional', () => world.repoOf(repoId)),
    forks: {
      list: (repoId, q = {}, o) =>
        run('forks.list', ctx, o, [repoId], 'optional', () => {
          const r = world.repoOf(repoId);
          if (!r.ok) return r;
          return page(
            [...world.repos.values()].filter(
              (x) => x.parent !== null && sameRepo(x.parent, repoId),
            ),
            q,
          );
        }),
      create: (repoId, spec, o) =>
        run('forks.create', ctx, o, [repoId, spec], 'required', (login) => {
          const r = world.repoOf(repoId);
          if (!r.ok) return r;
          const owner = spec.owner ?? login ?? '';
          const name = spec.name ?? repoId.name;
          if (world.repos.has(`${owner}/${name}`.toLowerCase())) {
            return err(fail('PreconditionFailed', 'exists', { reason: 'alreadyExists' }));
          }
          return ok(world.addRepo(owner, name, { fork: true, parent: r.value.id }));
        }),
    },
    createRepo: (spec, o) =>
      run('createRepo', ctx, o, [spec], 'required', (login) => {
        if (spec.name.length === 0 || /[\s/]/.test(spec.name))
          return err(fail('InvalidArgument', 'name'));
        const owner = spec.owner ?? login ?? '';
        if (world.repos.has(`${owner}/${spec.name}`.toLowerCase())) {
          return err(fail('PreconditionFailed', 'exists', { reason: 'alreadyExists' }));
        }
        return ok(
          world.addRepo(owner, spec.name, {
            private: spec.private,
            description: spec.description ?? '',
            defaultBranch: spec.initialize === true ? 'main' : null,
          }),
        );
      }),
    pullRequests: {
      list: (repoId, q, o) =>
        run('pullRequests.list', ctx, o, [repoId, q], 'optional', () => {
          const r = world.repoOf(repoId);
          if (!r.ok) return r;
          const state = q.state ?? 'open';
          const all = world
            .pullsOf(repoId)
            .filter(
              (p) =>
                (state === 'all' || p.state === state) &&
                (q.author === undefined || p.author.login === q.author) &&
                (q.assignee === undefined || p.assignees.some((a) => a.login === q.assignee)) &&
                (q.reviewer === undefined || p.reviewers.some((a) => a.login === q.reviewer)) &&
                (q.head === undefined ||
                  p.head.ref === q.head ||
                  `${p.head.repo?.owner ?? ''}:${p.head.ref}` === q.head) &&
                (q.base === undefined || p.base.ref === q.base) &&
                (q.search === undefined || p.title.includes(q.search)),
            );
          return page(all, q);
        }),
      get: (repoId, n, o) =>
        run('pullRequests.get', ctx, o, [repoId, n], 'optional', () => {
          const c = checkNumber(n);
          return c.ok ? findPull(repoId, n) : c;
        }),
      create: (repoId, spec, o) =>
        run('pullRequests.create', ctx, o, [repoId, spec], 'required', (login) => {
          const r = world.repoOf(repoId);
          if (!r.ok) return r;
          if (spec.title.trim().length === 0) return err(fail('InvalidArgument', 'title'));
          const headRepo = spec.head.repo ?? repoId;
          if (
            world
              .pullsOf(repoId)
              .some(
                (p) =>
                  p.state === 'open' &&
                  p.head.ref === spec.head.branch &&
                  p.head.repo !== null &&
                  sameRepo(p.head.repo, headRepo),
              )
          ) {
            return err(fail('PreconditionFailed', 'exists', { reason: 'alreadyExists' }));
          }
          const head = world.repoOf(headRepo);
          if (!head.ok) return head;
          return ok(
            world.addPull(repoId, {
              title: spec.title,
              body: spec.body,
              draft: spec.draft,
              author: { login: login ?? '' },
              head: {
                ref: spec.head.branch,
                sha: 'f'.repeat(40),
                repo: headRepo,
                cloneUrl: head.value.httpsCloneUrl,
              },
              base: {
                ref: spec.base,
                sha: '0'.repeat(40),
                repo: repoId,
                cloneUrl: r.value.httpsCloneUrl,
              },
              labels: [...spec.labels],
              assignees: spec.assignees.map((a) => ({ login: a })),
              reviewers: spec.reviewers.map((a) => ({ login: a })),
            }),
          );
        }),
      merge: (repoId, n, spec, o) =>
        run('pullRequests.merge', ctx, o, [repoId, n, spec], 'required', () => {
          const pr = findPull(repoId, n);
          if (!pr.ok) return pr;
          if (pr.value.state !== 'open')
            return err(fail('PreconditionFailed', 'notOpen', { reason: 'notMergeable' }));
          if (spec.expectedHeadSha !== undefined && spec.expectedHeadSha !== pr.value.head.sha) {
            return err(fail('PreconditionFailed', 'headChanged', { reason: 'headChanged' }));
          }
          const list = world.pullsOf(repoId);
          const merged: HostedPullRequest = { ...pr.value, state: 'merged', mergedAt: world.now() };
          list.splice(list.indexOf(pr.value), 1, merged);
          return ok({ merged: true, sha: 'a'.repeat(40) });
        }),
      review: (repoId, n, spec, o) =>
        run('pullRequests.review', ctx, o, [repoId, n, spec], 'required', () => {
          const pr = findPull(repoId, n);
          if (!pr.ok) return pr;
          return ok({ id: `r${String(world.nextNumber())}`, state: spec.event, webUrl: null });
        }),
      diff: (repoId, n, o) =>
        run('pullRequests.diff', ctx, o, [repoId, n], 'optional', () => {
          const pr = findPull(repoId, n);
          if (!pr.ok) return pr;
          return ok(
            world.diffs.get(`${key(repoId)}#${String(n)}`) ?? 'diff --git a/a.txt b/a.txt\n',
          );
        }),
    },
    issues: {
      list: (repoId, q, o) =>
        run('issues.list', ctx, o, [repoId, q], 'optional', () => {
          const r = world.repoOf(repoId);
          if (!r.ok) return r;
          const state = q.state ?? 'open';
          return page(
            world
              .issuesOf(repoId)
              .filter(
                (i) =>
                  (state === 'all' || i.state === state) &&
                  (q.assignee === undefined || i.assignees.some((a) => a.login === q.assignee)) &&
                  (q.author === undefined || i.author.login === q.author) &&
                  (q.labels === undefined || q.labels.every((l) => i.labels.includes(l))) &&
                  (q.search === undefined || i.title.includes(q.search)),
              ),
            q,
          );
        }),
      get: (repoId, n, o) =>
        run('issues.get', ctx, o, [repoId, n], 'optional', () => {
          const c = checkNumber(n);
          return c.ok ? findIssue(repoId, n) : c;
        }),
      create: (repoId, spec, o) =>
        run('issues.create', ctx, o, [repoId, spec], 'required', (login) => {
          const r = world.repoOf(repoId);
          if (!r.ok) return r;
          if (spec.title.trim().length === 0) return err(fail('InvalidArgument', 'title'));
          return ok(
            world.addIssue(repoId, {
              title: spec.title,
              body: spec.body,
              labels: [...spec.labels],
              assignees: spec.assignees.map((a) => ({ login: a })),
              author: { login: login ?? '' },
            }),
          );
        }),
      update: (repoId, n, patch, o) =>
        run('issues.update', ctx, o, [repoId, n, patch], 'required', () => {
          const is = findIssue(repoId, n);
          if (!is.ok) return is;
          const list = world.issuesOf(repoId);
          const next: HostedIssue = {
            ...is.value,
            ...(patch.title === undefined ? {} : { title: patch.title }),
            ...(patch.body === undefined ? {} : { body: patch.body }),
            ...(patch.state === undefined ? {} : { state: patch.state }),
            ...(patch.labels === undefined ? {} : { labels: [...patch.labels] }),
            ...(patch.assignees === undefined
              ? {}
              : { assignees: patch.assignees.map((a) => ({ login: a })) }),
          };
          list.splice(list.indexOf(is.value), 1, next);
          return ok(next);
        }),
    },
    ciStatus: (repoId, ref, o) =>
      run('ciStatus', ctx, o, [repoId, ref], 'optional', () => {
        const r = world.repoOf(repoId);
        if (!r.ok) return r;
        return ok(world.ci.get(ref) ?? { sha: ref, state: 'none', checks: [], url: null });
      }),
    templates: (repoId, o) =>
      run('templates', ctx, o, [repoId], 'optional', () => {
        const r = world.repoOf(repoId);
        if (!r.ok) return r;
        return ok(world.templates.get(key(repoId)) ?? []);
      }),
    uploadSshKey: (title, publicKey, o) =>
      run('uploadSshKey', ctx, o, [title], 'required', (login) => {
        if (!/^(ssh-|ecdsa-|sk-)\S+ \S+/.test(publicKey))
          return err(fail('InvalidArgument', 'key'));
        if (world.sshKeys.some((k) => k.key === publicKey)) {
          return err(fail('PreconditionFailed', 'exists', { reason: 'alreadyExists' }));
        }
        world.sshKeys.push({ login: login ?? '', title, key: publicKey });
        return ok({ id: String(world.sshKeys.length), title });
      }),
  };
}

/** Options of {@link fakeProviderFactory}. */
export interface FakeFactoryOptions {
  readonly id?: string;
  readonly defaultHosts?: readonly string[];
  readonly oauth?: OAuthEndpoints;
  readonly parseRemotePath?: (input: RemotePathInput) => HostedRepoId | undefined;
}

/** A `ProviderFactory` over `world` (records each created context in `contexts`). */
export function fakeProviderFactory(
  world: FakeHostingWorld,
  o: FakeFactoryOptions = {},
): ProviderFactory & { readonly contexts: ProviderContext[] } {
  const id = o.id ?? 'fake';
  const contexts: ProviderContext[] = [];
  const defaultHosts = o.defaultHosts ?? [world.host];
  return {
    id,
    displayName: `Fake ${id}`,
    defaultHosts,
    contexts,
    matches: (host) => defaultHosts.includes(host),
    parseRemotePath: o.parseRemotePath ?? ((input) => genericRepoId(input)),
    ...(o.oauth === undefined ? {} : { oauth: () => o.oauth }),
    create: (ctx) => {
      contexts.push(ctx);
      return fakeConnection(world, id, ctx);
    },
  };
}
