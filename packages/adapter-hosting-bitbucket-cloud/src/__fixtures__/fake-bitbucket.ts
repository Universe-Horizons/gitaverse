/**
 * A stateful in-memory imitation of the Bitbucket Cloud 2.0 REST API (the subset the adapter
 * uses), speaking real response shapes: `values`/`next` pagination, `error.message` bodies,
 * 12-character commit hashes in pull requests, 202 merge tasks. Serves `FakeHttpClient` routes
 * and a local HTTP server (integration tests). Never touches the network.
 */
import { secret, type Secret } from '@git-averse/kernel';
import type { ClockPort, HttpRequest } from '@git-averse/ports';
import type { FakeHttpResponse } from '@git-averse/testing';

export const API = 'https://api.bitbucket.org/2.0';

export interface FakeUser {
  readonly nickname: string;
  readonly accountId: string;
  readonly uuid: string;
  readonly display: string;
  readonly appPassword: string;
  readonly oauthToken: string;
}

type J = Record<string, unknown>;

export const ann: FakeUser = {
  nickname: 'ann',
  accountId: '557058:aaaaaaaa-1111-2222-3333-444444444444',
  uuid: '{11111111-2222-3333-4444-555555555555}',
  display: 'Ann Example',
  appPassword: 'fake-app-password',
  oauthToken: 'fake-oauth-access-token',
};
export const bob: FakeUser = {
  nickname: 'bob',
  accountId: '557058:bbbbbbbb-1111-2222-3333-444444444444',
  uuid: '{22222222-2222-3333-4444-555555555555}',
  display: 'Bob Builder',
  appPassword: 'fake-bob-password',
  oauthToken: 'fake-bob-oauth',
};

export function userJson(u: FakeUser): J {
  return {
    type: 'user',
    nickname: u.nickname,
    display_name: u.display,
    account_id: u.accountId,
    uuid: u.uuid,
    links: { avatar: { href: `https://secure.gravatar.com/avatar/${u.nickname}` } },
  };
}

const hex = (seed: string, len: number): string => {
  let out = '';
  let h = 0;
  for (let i = 0; out.length < len; i++) {
    h = (h * 31 + seed.charCodeAt(i % seed.length) + i) >>> 0;
    out += h.toString(16).padStart(8, '0');
  }
  return out.slice(0, len);
};

export const fullSha = (seed: string): string => hex(seed, 40);

export interface FakeRequest {
  readonly method: string;
  readonly path: string;
  readonly query: URLSearchParams;
  readonly body: unknown;
  readonly auth: string | undefined;
}

export class FakeBitbucket {
  readonly users: FakeUser[] = [ann, bob];
  readonly repos = new Map<string, J>();
  readonly prs = new Map<string, J[]>();
  readonly issues = new Map<string, J[]>();
  readonly comments = new Map<string, J[]>();
  readonly statuses = new Map<string, J[]>();
  readonly branches = new Map<string, string>();
  readonly sshKeys: J[] = [];
  readonly log: FakeRequest[] = [];
  /** Answer 429 with this `Retry-After` (seconds) while `rateLimit > 0`; decremented per call. */
  rateLimit = 0;
  retryAfter: string | undefined = '30';
  /** Statuses to answer instead of serving the next requests (consumed in order). */
  readonly failures: FakeHttpResponse[] = [];
  /** Merge answers 202 and completes after this many task polls. */
  asyncMergePolls: number | undefined;
  trackerEnabled = true;
  /** API root used in absolute links the server hands out (redirects, task links). */
  apiBase = API;
  /** Hook for tests that need to alter a response. */
  onRequest: ((r: FakeRequest) => FakeHttpResponse | undefined) | undefined;
  #nextPr = 1;
  #nextIssue = 1;
  #nextComment = 100;
  #mergePolls = new Map<string, number>();

  addRepo(owner: string, name: string, extra: J = {}): J {
    const full = `${owner}/${name}`;
    const repo: J = {
      type: 'repository',
      full_name: full,
      name,
      slug: name,
      description: 'A repository',
      is_private: true,
      updated_on: '2024-05-01T10:00:00.000000+00:00',
      mainbranch: { type: 'branch', name: 'main' },
      links: {
        html: { href: `https://bitbucket.org/${full}` },
        clone: [
          { name: 'https', href: `https://${owner}@bitbucket.org/${full}.git` },
          { name: 'ssh', href: `git@bitbucket.org:${full}.git` },
        ],
      },
      ...extra,
    };
    this.repos.set(full, repo);
    this.prs.set(full, []);
    this.issues.set(full, []);
    this.branches.set(`${full}#main`, fullSha(`${full}#main`));
    return repo;
  }

  addPull(full: string, over: J = {}): J {
    const id = this.#nextPr++;
    const pr: J = {
      type: 'pullrequest',
      id,
      title: `PR ${id}`,
      description: 'PR body',
      state: 'OPEN',
      draft: false,
      author: userJson(ann),
      source: {
        branch: { name: `feature-${id}` },
        commit: { hash: fullSha(`pr${id}`).slice(0, 12) },
        repository: { full_name: full },
      },
      destination: {
        branch: { name: 'main' },
        commit: { hash: fullSha(`${full}#main`).slice(0, 12) },
        repository: { full_name: full },
      },
      reviewers: [],
      participants: [],
      created_on: '2024-05-01T10:00:00.000000+00:00',
      updated_on: '2024-05-02T10:00:00.000000+00:00',
      links: { html: { href: `https://bitbucket.org/${full}/pull-requests/${id}` } },
      ...over,
    };
    this.prs.get(full)?.push(pr);
    return pr;
  }

  addIssue(full: string, over: J = {}): J {
    const id = this.#nextIssue++;
    const issue: J = {
      type: 'issue',
      id,
      title: `Issue ${id}`,
      content: { raw: 'issue body' },
      state: 'new',
      reporter: userJson(ann),
      created_on: '2024-05-01T10:00:00.000000+00:00',
      updated_on: '2024-05-02T10:00:00.000000+00:00',
      links: { html: { href: `https://bitbucket.org/${full}/issues/${id}` } },
      ...over,
    };
    this.issues.get(full)?.push(issue);
    return issue;
  }

  /** The user a credential belongs to, `'bad'` when presented but unknown, else `undefined`. */
  #authenticate(auth: string | undefined): FakeUser | 'bad' | undefined {
    if (auth === undefined) return undefined;
    if (auth.startsWith('Basic ')) {
      const text = new TextDecoder().decode(
        Uint8Array.from(atob(auth.slice(6)), (c) => c.charCodeAt(0)),
      );
      const cut = text.indexOf(':');
      const found = this.users.find(
        (u) => u.nickname === text.slice(0, cut) && u.appPassword === text.slice(cut + 1),
      );
      return found ?? 'bad';
    }
    if (auth.startsWith('Bearer ')) {
      return this.users.find((u) => u.oauthToken === auth.slice(7)) ?? 'bad';
    }
    return 'bad';
  }

  /** `FakeHttpClient` route function. */
  handle = (req: HttpRequest): FakeHttpResponse => this.respond(req);

  respond(req: HttpRequest): FakeHttpResponse {
    const url = new URL(req.url);
    const rawAuth = req.headers?.['authorization'];
    const auth: string | undefined = rawAuth;
    let body: unknown;
    if (typeof req.body === 'string' && req.body !== '') {
      const type = req.headers?.['content-type'];
      body = type === 'application/json' ? (JSON.parse(req.body) as unknown) : req.body;
    }
    const rec: FakeRequest = {
      method: req.method,
      path: url.pathname,
      query: url.searchParams,
      body,
      auth,
    };
    this.log.push(rec);
    const injected = this.failures.shift();
    if (injected !== undefined) return injected;
    if (this.rateLimit > 0) {
      this.rateLimit--;
      return {
        status: 429,
        headers: this.retryAfter === undefined ? {} : { 'Retry-After': this.retryAfter },
        body: JSON.stringify({
          type: 'error',
          error: { message: 'Rate limit for this resource has been exceeded' },
        }),
      };
    }
    const hook = this.onRequest?.(rec);
    if (hook !== undefined) return hook;
    if (!url.pathname.startsWith('/2.0/')) return err(404, 'Not found');
    const me = this.#authenticate(auth);
    if (me === 'bad') return err(401, 'Invalid credentials');
    return this.#route(rec, url, me);
  }

  #page(values: J[], url: URL): FakeHttpResponse {
    const pagelen = Number(url.searchParams.get('pagelen') ?? '10');
    const page = Number(url.searchParams.get('page') ?? '1');
    const slice = values.slice((page - 1) * pagelen, page * pagelen);
    const out: J = { pagelen, page, size: values.length, values: slice };
    if (page * pagelen < values.length) {
      const next = new URL(url.href);
      next.searchParams.set('page', String(page + 1));
      out['next'] = next.href;
    }
    return json(200, out);
  }

  #route(rec: FakeRequest, url: URL, me: FakeUser | undefined): FakeHttpResponse {
    const p = rec.path.slice('/2.0'.length);
    const m = rec.method;
    const q = url.searchParams;
    let r: RegExpMatchArray | null;
    if (p === '/user')
      return me === undefined ? err(401, 'Authentication required') : json(200, userJson(me));
    if ((r = /^\/users\/([^/]+)\/ssh-keys$/.exec(p)) && m === 'POST') {
      if (me === undefined) return err(401, 'Authentication required');
      const b = rec.body as J;
      if (!String(b['key']).startsWith('ssh-')) return err(400, 'Key is invalid');
      if (this.sshKeys.some((k) => k['key'] === b['key']))
        return err(400, 'This key is already in use');
      const key = { uuid: `{key-${this.sshKeys.length + 1}}`, label: b['label'], key: b['key'] };
      this.sshKeys.push(key);
      return json(201, key);
    }
    if ((r = /^\/workspaces\/([^/]+)\/members$/.exec(p))) {
      return this.#page(
        this.users.map((u) => ({ user: userJson(u) })),
        url,
      );
    }
    if (p === '/repositories' || (r = /^\/repositories\/([^/]+)$/.exec(p))) {
      if (me === undefined && q.get('role') !== null) return err(401, 'Authentication required');
      const owner = r?.[1] === undefined ? undefined : decodeURIComponent(r[1]);
      let list = [...this.repos.values()].filter(
        (x) => owner === undefined || String(x['full_name']).startsWith(`${owner}/`),
      );
      if (q.get('role') === 'owner' && me !== undefined)
        list = list.filter((x) => String(x['full_name']).startsWith(`${me.nickname}/`));
      const name = /name ~ "([^"]*)"/.exec(q.get('q') ?? '')?.[1];
      if (name !== undefined) list = list.filter((x) => String(x['name']).includes(name));
      return this.#page(list, url);
    }
    r = /^\/repositories\/([^/]+)\/([^/]+)(\/.*)?$/.exec(p);
    if (r === null) return err(404, 'Not found');
    const full = `${decodeURIComponent(r[1] ?? '')}/${decodeURIComponent(r[2] ?? '')}`;
    const rest = r[3] ?? '';
    if (rest === '' && m === 'POST') {
      if (me === undefined) return err(401, 'Authentication required');
      if (this.repos.has(full))
        return err(400, 'Repository with this Slug and Owner already exists');
      const b = rec.body as J;
      const repo = this.addRepo(full.split('/')[0] ?? '', full.split('/')[1] ?? '', {
        is_private: b['is_private'],
        description: b['description'],
      });
      return json(200, repo);
    }
    const repo = this.repos.get(full);
    if (repo === undefined) return err(404, `${full} not found`);
    if (repo['is_private'] === true && me === undefined) return err(401, 'Authentication required');
    if (rest === '') return json(200, repo);
    if (rest === '/forks') {
      if (m === 'GET')
        return this.#page(
          [...this.repos.values()].filter(
            (x) => (x['parent'] as J | undefined)?.['full_name'] === full,
          ),
          url,
        );
      if (me === undefined) return err(401, 'Authentication required');
      const b = rec.body as J;
      const target = (b['workspace'] as { slug?: string } | undefined)?.slug ?? me.nickname;
      const name = (b['name'] as string | undefined) ?? String(repo['name']);
      const fork = this.addRepo(target, name, { parent: { full_name: full } });
      return json(201, fork);
    }
    if (rest === '/src' && m === 'POST') {
      this.branches.set(`${full}#main`, fullSha(`${full}#init`));
      return { status: 201 };
    }
    if ((r = /^\/commit\/([^/]+)$/.exec(rest))) {
      const wanted = decodeURIComponent(r[1] ?? '');
      for (const pr of this.prs.get(full) ?? []) {
        if (fullSha(`pr${String(pr['id'])}`).startsWith(wanted) && wanted.length <= 40)
          return json(200, { hash: fullSha(`pr${String(pr['id'])}`) });
      }
      if (/^[0-9a-f]{40}$/.test(wanted)) return json(200, { hash: wanted });
      return err(404, 'Commit not found');
    }
    if ((r = /^\/commit\/([^/]+)\/statuses$/.exec(rest))) {
      return this.#page(this.statuses.get(`${full}#${decodeURIComponent(r[1] ?? '')}`) ?? [], url);
    }
    if ((r = /^\/refs\/(branches|tags)\/(.+)$/.exec(rest))) {
      const hash = this.branches.get(`${full}#${decodeURIComponent(r[2] ?? '')}`);
      return hash === undefined || r[1] === 'tags'
        ? err(404, 'No such ref')
        : json(200, { name: r[2], target: { hash } });
    }
    if (rest.startsWith('/diff/')) return { status: 200, body: this.diffText };
    if (rest === '/pullrequests') return this.#pulls(rec, url, full, me);
    if ((r = /^\/pullrequests\/(\d+)(\/.*)?$/.exec(rest)))
      return this.#pull(rec, url, full, Number(r[1]), r[2] ?? '', me);
    if (rest === '/issues' || rest.startsWith('/issues/'))
      return this.#issueRoute(rec, url, full, rest, me);
    return err(404, 'Not found');
  }

  #pulls(rec: FakeRequest, url: URL, full: string, me: FakeUser | undefined): FakeHttpResponse {
    const list = this.prs.get(full) ?? [];
    if (rec.method === 'GET') {
      const states = url.searchParams.getAll('state');
      const wanted = states.length === 0 ? ['OPEN'] : states;
      let out = list.filter((x) => wanted.includes(String(x['state'])));
      const qq = url.searchParams.get('q');
      const branch = qq === null ? undefined : /source\.branch\.name = "([^"]*)"/.exec(qq)?.[1];
      if (branch !== undefined)
        out = out.filter((x) => ((x['source'] as J)['branch'] as J)['name'] === branch);
      return this.#page(out, url);
    }
    if (me === undefined) return err(401, 'Authentication required');
    const b = rec.body as J;
    const src = b['source'] as J;
    const dst = b['destination'] as J;
    const sourceName = (src['branch'] as J)['name'];
    const dup = list.some(
      (x) =>
        x['state'] === 'OPEN' &&
        ((x['source'] as J)['branch'] as J)['name'] === sourceName &&
        ((x['destination'] as J)['branch'] as J)['name'] === (dst['branch'] as J)['name'],
    );
    if (dup)
      return err(
        400,
        'There is already an open pull request for this source and destination branches',
      );
    if (sourceName === (dst['branch'] as J)['name'])
      return err(400, 'Source and destination are the same', { fields: {} });
    const reviewers = (b['reviewers'] as J[]).map((ref) => {
      const u = this.users.find((x) => x.accountId === ref['account_id'] || x.uuid === ref['uuid']);
      return u === undefined ? undefined : userJson(u);
    });
    const pr = this.addPull(full, {
      title: b['title'],
      description: b['description'],
      draft: b['draft'],
      reviewers: reviewers.filter((x) => x !== undefined),
      source: {
        branch: { name: sourceName },
        commit: { hash: fullSha(`pr${this.#nextPr}`).slice(0, 12) },
        repository: {
          full_name:
            ((src['repository'] as J | undefined)?.['full_name'] as string | undefined) ?? full,
        },
      },
      destination: {
        branch: dst['branch'],
        commit: { hash: '0123456789ab' },
        repository: { full_name: full },
      },
      author: userJson(me),
    });
    return json(201, pr);
  }

  #pull(
    rec: FakeRequest,
    url: URL,
    full: string,
    id: number,
    rest: string,
    me: FakeUser | undefined,
  ): FakeHttpResponse {
    const pr = (this.prs.get(full) ?? []).find((x) => x['id'] === id);
    if (pr === undefined) return err(404, 'No pull request');
    if (rest === '') return json(200, pr);
    if (rest === '/diff') {
      return {
        status: 302,
        headers: {
          location: `${this.apiBase}/repositories/${full}/diff/${full.split('/')[0]}:abc..def`,
        },
      };
    }
    if (me === undefined) return err(401, 'Authentication required');
    if (rest === '/approve' || rest === '/request-changes') {
      const state = rest === '/approve' ? 'approved' : 'changes_requested';
      (pr['participants'] as J[]).push({
        user: userJson(me),
        role: 'REVIEWER',
        approved: state === 'approved',
        state,
      });
      return json(200, { approved: true });
    }
    if (rest === '/comments' && rec.method === 'POST') {
      const b = rec.body as J;
      if (this.commentFailures > 0 && (b['inline'] !== undefined) === this.failInline) {
        this.commentFailures--;
        return err(500, 'boom');
      }
      const c: J = {
        id: this.#nextComment++,
        content: b['content'],
        inline: b['inline'],
        links: {
          html: {
            href: `https://bitbucket.org/${full}/pull-requests/${id}/_/diff#comment-${this.#nextComment - 1}`,
          },
        },
      };
      const key = `${full}#${id}`;
      this.comments.set(key, [...(this.comments.get(key) ?? []), c]);
      return json(201, c);
    }
    let r: RegExpMatchArray | null;
    if ((r = /^\/comments\/(\d+)$/.exec(rest)) && rec.method === 'DELETE') {
      const key = `${full}#${id}`;
      this.comments.set(
        key,
        (this.comments.get(key) ?? []).filter((c) => c['id'] !== Number(r?.[1])),
      );
      return { status: 204 };
    }
    if (rest === '/merge' && rec.method === 'POST') {
      if (this.mergeConflict) return err(409, 'Merge conflicts');
      const done = (): FakeHttpResponse => {
        pr['state'] = 'MERGED';
        pr['merge_commit'] = { hash: fullSha(`merge${id}`).slice(0, 12) };
        return json(200, pr);
      };
      if (this.asyncMergePolls === undefined) return done();
      this.#mergePolls.set(`${full}#${id}`, this.asyncMergePolls);
      return {
        status: 202,
        headers: {
          location: `${this.apiBase}/repositories/${full}/pullrequests/${id}/merge/task-status/t1`,
        },
      };
    }
    if ((r = /^\/merge\/task-status\/(.+)$/.exec(rest))) {
      const key = `${full}#${id}`;
      const left = this.#mergePolls.get(key) ?? 0;
      if (left > 0) {
        this.#mergePolls.set(key, left - 1);
        return json(202, { task_status: 'PENDING' });
      }
      return json(200, {
        task_status: this.asyncMergeFails ? 'FAILED' : 'SUCCESS',
        merge_result: done2(pr, id),
      });
    }
    return err(404, 'Not found');
  }

  diffText = 'diff --git a/a.txt b/a.txt\n--- a/a.txt\n+++ b/a.txt\n@@ -1 +1 @@\n-a\n+b\n';
  commentFailures = 0;
  failInline = false;
  mergeConflict = false;
  asyncMergeFails = false;

  #issueRoute(
    rec: FakeRequest,
    url: URL,
    full: string,
    rest: string,
    me: FakeUser | undefined,
  ): FakeHttpResponse {
    if (!this.trackerEnabled) return err(404, 'Repository has no issue tracker.');
    const list = this.issues.get(full) ?? [];
    if (rest === '/issues' && rec.method === 'GET') {
      const qq = url.searchParams.get('q');
      let out = list;
      if (qq !== null) {
        const states = [...qq.matchAll(/state = "([^"]*)"/g)].map((x) => x[1]);
        if (states.length > 0) out = out.filter((x) => states.includes(String(x['state'])));
        const title = /title ~ "([^"]*)"/.exec(qq)?.[1];
        if (title !== undefined) out = out.filter((x) => String(x['title']).includes(title));
      }
      return this.#page(out, url);
    }
    if (me === undefined && rec.method !== 'GET') return err(401, 'Authentication required');
    if (rest === '/issues' && rec.method === 'POST') {
      const b = rec.body as J;
      if (String(b['title']).trim() === '') return err(400, 'title: required');
      const a = b['assignee'] as J | undefined;
      const u =
        a === undefined
          ? undefined
          : this.users.find((x) => x.accountId === a['account_id'] || x.uuid === a['uuid']);
      return json(
        201,
        this.addIssue(full, {
          title: b['title'],
          content: b['content'],
          ...(u === undefined ? {} : { assignee: userJson(u) }),
        }),
      );
    }
    const id = Number(rest.split('/')[2]);
    const issue = list.find((x) => x['id'] === id);
    if (issue === undefined) return err(404, 'No issue');
    if (rec.method === 'GET') return json(200, issue);
    if (rec.method === 'PUT') {
      const b = rec.body as J;
      for (const k of ['title', 'content', 'state']) if (k in b) issue[k] = b[k];
      if ('assignee' in b) {
        const a = b['assignee'] as J | null;
        const u =
          a === null
            ? undefined
            : this.users.find((x) => x.accountId === a['account_id'] || x.uuid === a['uuid']);
        if (u === undefined) delete issue['assignee'];
        else issue['assignee'] = userJson(u);
      }
      return json(200, issue);
    }
    return err(404, 'Not found');
  }
}

function done2(pr: J, id: number): J {
  pr['state'] = 'MERGED';
  pr['merge_commit'] = { hash: fullSha(`merge${id}`).slice(0, 12) };
  return pr;
}

export function json(
  status: number,
  body: unknown,
  headers: Record<string, string> = {},
): FakeHttpResponse {
  return {
    status,
    headers: { 'content-type': 'application/json', ...headers },
    body: JSON.stringify(body),
  };
}

export function err(status: number, message: string, extra: J = {}): FakeHttpResponse {
  return json(status, { type: 'error', error: { message, ...extra } });
}

interface VirtualTimer {
  readonly at: number;
  readonly seq: number;
  readonly fn: () => void;
  live: boolean;
}

/**
 * A virtual clock that records requested delays. Pending timers fire one at a time, earliest due
 * first, on the next macrotask turn (after the fake HTTP round trips, which settle on microtasks),
 * and each firing advances `now()` to the timer's due time. A short sleep therefore fires before a
 * longer operation deadline, exactly as on a real clock, without the test waiting.
 */
export class InstantClock implements ClockPort {
  readonly waits: number[] = [];
  #now = 1_700_000_000_000;
  #seq = 0;
  #pending: VirtualTimer[] = [];
  #scheduled = false;
  now(): number {
    return this.#now;
  }
  monotonic(): number {
    return this.#now;
  }
  setTimeout(fn: () => void, ms: number): { release(): void } {
    this.waits.push(ms);
    const timer = { at: this.#now + ms, seq: this.#seq++, fn, live: true };
    this.#pending.push(timer);
    this.#schedule();
    return {
      release: () => {
        timer.live = false;
      },
    };
  }
  setInterval(): { release(): void } {
    return { release: () => undefined };
  }
  #schedule(): void {
    if (this.#scheduled) return;
    this.#scheduled = true;
    globalThis.setTimeout(() => {
      this.#scheduled = false;
      this.#pending = this.#pending.filter((t) => t.live);
      const next = this.#pending.reduce<VirtualTimer | undefined>(
        (best, t) =>
          best === undefined || t.at < best.at || (t.at === best.at && t.seq < best.seq) ? t : best,
        undefined,
      );
      if (next === undefined) return;
      this.#pending = this.#pending.filter((t) => t !== next);
      next.live = false;
      this.#now = Math.max(this.#now, next.at);
      next.fn();
      if (this.#pending.length > 0) this.#schedule();
    }, 0);
  }
}

export const token = (u: FakeUser, kind: 'app' | 'oauth'): Secret =>
  secret(kind === 'app' ? `${u.nickname}:${u.appPassword}` : u.oauthToken);
