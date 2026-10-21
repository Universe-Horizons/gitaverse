/**
 * A stateful in-memory Azure DevOps (REST 7.1) used by the unit tests (through `FakeHttpClient`)
 * and the integration tests (behind undici's MockAgent and a real loopback server). It speaks the
 * JSON shapes recorded from the real service (see `recorded/`), enforces PAT authentication and
 * can inject failures per request.
 */
import type { HttpRequest } from '@git-averse/ports';
import type { FakeHttpResponse } from '@git-averse/testing';

export const org = 'acme';
export const project = 'Web';
export const projectId = '11111111-1111-4111-8111-111111111111';
export const repoId = '22222222-2222-4222-8222-222222222222';
export const forkId = '33333333-3333-4333-8333-333333333333';
export const collectionId = '44444444-4444-4444-8444-444444444444';
export const meId = '55555555-5555-4555-8555-555555555555';
export const otherId = '66666666-6666-4666-8666-666666666666';
export const fakeToken = 'fake-azure-pat-0000';
export const sha = (n: number): string => n.toString(16).padStart(40, '0');

export interface FakeUser {
  id: string;
  uniqueName: string;
  displayName: string;
}
export const me: FakeUser = {
  id: meId,
  uniqueName: 'ada@example.com',
  displayName: 'Ada Lovelace',
};
export const other: FakeUser = {
  id: otherId,
  uniqueName: 'grace@example.com',
  displayName: 'Grace Hopper',
};

export interface FakePr {
  id: number;
  title: string;
  description?: string;
  status: 'active' | 'completed' | 'abandoned';
  isDraft: boolean;
  creator: FakeUser;
  source: string;
  target: string;
  sourceSha: string;
  targetSha: string;
  mergeSha?: string;
  mergeStatus: string;
  reviewers: { user: FakeUser; vote: number; isContainer?: boolean }[];
  labels: string[];
  created: string;
  closed?: string;
  forkRepoId?: string;
  /** Polls of GET before a PATCH-completed PR shows as completed. */
  completionPolls: number;
  pendingPolls: number;
}

export interface FakeWorkItem {
  id: number;
  type: string;
  project: string;
  fields: Record<string, unknown>;
}

export interface FakeRepo {
  id: string;
  name: string;
  defaultBranch: string | null;
  parentId?: string;
  initialized: boolean;
}

export interface Injection {
  match: (method: string, path: string) => boolean;
  respond: () => FakeHttpResponse | undefined;
  once: boolean;
}

export class FakeAzure {
  readonly repos: FakeRepo[] = [
    { id: repoId, name: 'app', defaultBranch: 'refs/heads/main', initialized: true },
    {
      id: forkId,
      name: 'app-fork',
      defaultBranch: 'refs/heads/main',
      parentId: repoId,
      initialized: true,
    },
  ];
  readonly prs: FakePr[] = [];
  readonly workItems: FakeWorkItem[] = [];
  readonly files = new Map<string, string>();
  readonly changes: {
    path: string;
    originalPath?: string;
    changeType: string;
    folder?: boolean;
  }[] = [];
  readonly statuses: {
    state: string;
    genre?: string;
    name: string;
    targetUrl?: string;
    description?: string;
  }[] = [];
  readonly builds: {
    sourceVersion: string;
    status: string;
    result?: string;
    definition: string;
    number: string;
  }[] = [];
  readonly refs = new Map<string, string>([
    ['refs/heads/main', sha(1)],
    ['refs/heads/feature', sha(2)],
  ]);
  readonly identities: FakeUser[] = [me, other];
  readonly threads: {
    id: number;
    prId: number;
    content: string;
    comments: number[];
    deleted: boolean;
    context?: unknown;
  }[] = [];
  readonly templates = new Map<string, string>();
  readonly injections: Injection[] = [];
  readonly log: {
    method: string;
    path: string;
    query: URLSearchParams;
    body: unknown;
    headers: Record<string, string>;
  }[] = [];
  token: string | undefined = fakeToken;
  /** 401 (default) or the 203 HTML sign-in page Azure serves for a bad PAT. */
  signIn: 'status' | 'html203' | 'redirect302' = 'status';
  publicReads = false;
  failPush = false;
  failThreadAt: number | undefined;
  nextThread = 100;
  nextComment = 1;
  nextPr = 100;
  nextItem = 500;
  threadsCreated = 0;
  pageSizeCap = 1000;
  /** When set, repository, fork and ref listings page with `x-ms-continuationtoken`. */
  continuationPageSize: number | undefined;

  constructor() {
    this.prs.push(
      this.makePr({
        id: 7,
        title: 'Add login page',
        source: 'refs/heads/feature',
        target: 'refs/heads/main',
        sourceSha: sha(2),
        targetSha: sha(1),
      }),
      this.makePr({
        id: 8,
        title: 'Old idea',
        status: 'abandoned',
        source: 'refs/heads/old',
        target: 'refs/heads/main',
        sourceSha: sha(3),
        targetSha: sha(1),
        closed: '2024-02-01T10:00:00Z',
      }),
      this.makePr({
        id: 9,
        title: 'Shipped fix',
        status: 'completed',
        source: 'refs/heads/fix',
        target: 'refs/heads/main',
        sourceSha: sha(4),
        targetSha: sha(1),
        mergeSha: sha(5),
        closed: '2024-03-01T10:00:00Z',
      }),
    );
    this.workItems.push(
      this.makeItem(12, 'Issue', {
        'System.Title': 'Crash on start',
        'System.State': 'To Do',
        'System.StateCategory': 'Proposed',
        'System.Description': '<div>It <b>crashes</b><br>always &amp; ever</div>',
        'System.Tags': 'bug; urgent',
        'System.AssignedTo': { displayName: 'Grace Hopper', uniqueName: 'grace@example.com' },
      }),
      this.makeItem(13, 'Issue', {
        'System.Title': 'Old thing',
        'System.State': 'Done',
        'System.StateCategory': 'Completed',
      }),
      this.makeItem(
        14,
        'Issue',
        {
          'System.Title': 'Other project item',
          'System.State': 'To Do',
          'System.StateCategory': 'Proposed',
        },
        'Elsewhere',
      ),
    );
    this.files.set(`${sha(1)}:/src/a.txt`, 'one\ntwo\nthree\n');
    this.files.set(`${sha(2)}:/src/a.txt`, 'one\nTWO\nthree\nfour\n');
    this.files.set(`${sha(2)}:/src/new.txt`, 'fresh\n');
    this.files.set(`${sha(1)}:/src/gone.txt`, 'bye\n');
    this.files.set(`${sha(1)}:/img.bin`, '\u0000\u0001');
    this.files.set(`${sha(2)}:/img.bin`, '\u0000\u0002');
    this.changes.push(
      { path: '/src', changeType: 'edit', folder: true },
      { path: '/src/a.txt', changeType: 'edit' },
      { path: '/src/new.txt', changeType: 'add' },
      { path: '/src/gone.txt', changeType: 'delete' },
      { path: '/img.bin', changeType: 'edit' },
    );
    this.statuses.push({
      state: 'succeeded',
      genre: 'ci',
      name: 'unit',
      targetUrl: 'https://ci.example.com/1',
      description: 'passed',
    });
    this.templates.set('/.azuredevops/pull_request_template.md', '## Summary\n');
  }

  makePr(
    p: Partial<FakePr> &
      Pick<FakePr, 'id' | 'title' | 'source' | 'target' | 'sourceSha' | 'targetSha'>,
  ): FakePr {
    return {
      status: 'active',
      isDraft: false,
      creator: me,
      mergeStatus: 'succeeded',
      reviewers: [{ user: other, vote: 0 }],
      labels: ['ui'],
      created: '2024-01-15T09:30:00.1234567Z',
      completionPolls: 0,
      pendingPolls: 0,
      ...p,
    };
  }

  makeItem(id: number, type: string, f: Record<string, unknown>, proj = project): FakeWorkItem {
    return {
      id,
      type,
      project: proj,
      fields: {
        'System.TeamProject': proj,
        'System.WorkItemType': type,
        'System.CreatedBy': { displayName: me.displayName, uniqueName: me.uniqueName },
        'System.CreatedDate': '2024-01-10T08:00:00Z',
        'System.ChangedDate': `2024-01-1${id % 10}T08:00:00Z`,
        ...f,
      },
    };
  }

  /** Makes the next matching request answer with `res` (once unless `once` is false). */
  inject(
    match: (method: string, path: string) => boolean,
    respond: () => FakeHttpResponse | undefined,
    once = true,
  ): void {
    this.injections.push({ match, respond, once });
  }

  count(method: string, pattern: RegExp): number {
    return this.log.filter((l) => l.method === method && pattern.test(l.path)).length;
  }

  readonly handler = (req: HttpRequest): FakeHttpResponse => {
    const url = new URL(req.url);
    const path = decodeURIComponent(url.pathname);
    const body =
      typeof req.body === 'string' && req.body !== ''
        ? (JSON.parse(req.body) as unknown)
        : undefined;
    const headers: Record<string, string> = {};
    for (const [k, v] of Object.entries(req.headers ?? {})) headers[k.toLowerCase()] = String(v);
    this.log.push({ method: req.method, path, query: url.searchParams, body, headers });
    for (let i = 0; i < this.injections.length; i++) {
      const inj = this.injections[i];
      if (inj?.match(req.method, path) === true) {
        const r = inj.respond();
        if (r === undefined) continue;
        if (inj.once) this.injections.splice(i, 1);
        return r;
      }
    }
    const denied = this.authenticate(headers['authorization'], req.method);
    if (denied !== undefined) return denied;
    return this.route(req.method, path, url.searchParams, body, url.host);
  };

  authenticate(header: string | undefined, method: string): FakeHttpResponse | undefined {
    const expected = this.token === undefined ? undefined : `Basic ${btoa(`:${this.token}`)}`;
    const bearer = this.token === undefined ? undefined : `Bearer ${this.token}`;
    if (header !== undefined && (header === expected || header === bearer)) return undefined;
    if (header === undefined && this.publicReads && method === 'GET') return undefined;
    switch (this.signIn) {
      case 'html203':
        return {
          status: 203,
          headers: { 'content-type': 'text/html' },
          body: '<html><title>Sign In</title></html>',
        };
      case 'redirect302':
        return {
          status: 302,
          headers: {
            location: 'https://spsprodweu1.vssps.visualstudio.com/_signin?realm=dev.azure.com',
          },
        };
      case 'status':
        return json(401, {
          message: 'TF400813: The user is not authorized to access this resource.',
          typeKey: 'UnauthorizedRequestException',
        });
    }
  }

  private repoByName(nameOrId: string): FakeRepo | undefined {
    return this.repos.find(
      (r) => r.id === nameOrId || r.name.toLowerCase() === nameOrId.toLowerCase(),
    );
  }

  repoJson(r: FakeRepo, proj = project): unknown {
    const base = `https://dev.azure.com/${org}/${encodeURIComponent(proj)}/_git/${encodeURIComponent(r.name)}`;
    const parent =
      r.parentId === undefined ? undefined : this.repos.find((x) => x.id === r.parentId);
    return {
      id: r.id,
      name: r.name,
      url: `https://dev.azure.com/${org}/${projectId}/_apis/git/repositories/${r.id}`,
      project: {
        id: projectId,
        name: proj,
        state: 'wellFormed',
        visibility: 'private',
        lastUpdateTime: '2024-02-20T12:00:00.5Z',
      },
      ...(r.defaultBranch === null ? {} : { defaultBranch: r.defaultBranch }),
      size: 1024,
      remoteUrl: `https://${org}@dev.azure.com/${org}/${encodeURIComponent(proj)}/_git/${encodeURIComponent(r.name)}`,
      sshUrl: `git@ssh.dev.azure.com:v3/${org}/${encodeURIComponent(proj)}/${encodeURIComponent(r.name)}`,
      webUrl: base,
      isDisabled: false,
      ...(parent === undefined
        ? {}
        : {
            isFork: true,
            parentRepository: {
              id: parent.id,
              name: parent.name,
              project: { id: projectId, name: proj },
              remoteUrl: `https://${org}@dev.azure.com/${org}/${proj}/_git/${parent.name}`,
            },
          }),
    };
  }

  userJson(u: FakeUser): unknown {
    return {
      id: u.id,
      displayName: u.displayName,
      uniqueName: u.uniqueName,
      url: `https://spsprodweu1.vssps.visualstudio.com/A1/_apis/Identities/${u.id}`,
      imageUrl: `https://dev.azure.com/${org}/_apis/GraphProfile/MemberAvatars/${u.id}`,
    };
  }

  prJson(p: FakePr): unknown {
    const repo = this.repos[0]!;
    const fork =
      p.forkRepoId === undefined ? undefined : this.repos.find((r) => r.id === p.forkRepoId);
    return {
      repository: this.repoJson(repo),
      pullRequestId: p.id,
      codeReviewId: p.id,
      status: p.status,
      createdBy: this.userJson(p.creator),
      creationDate: p.created,
      ...(p.closed === undefined ? {} : { closedDate: p.closed }),
      title: p.title,
      ...(p.description === undefined ? {} : { description: p.description }),
      sourceRefName: p.source,
      targetRefName: p.target,
      mergeStatus: p.mergeStatus,
      isDraft: p.isDraft,
      mergeId: 'x',
      lastMergeSourceCommit: { commitId: p.sourceSha },
      lastMergeTargetCommit: { commitId: p.targetSha },
      ...(p.mergeSha === undefined ? {} : { lastMergeCommit: { commitId: p.mergeSha } }),
      reviewers: p.reviewers.map((r) => ({
        ...(this.userJson(r.user) as object),
        vote: r.vote,
        isRequired: false,
        ...(r.isContainer === true ? { isContainer: true } : {}),
      })),
      labels: p.labels.map((name, i) => ({ id: `l${i}`, name, active: true })),
      ...(fork === undefined
        ? {}
        : { forkSource: { repository: this.repoJson(fork), name: p.source } }),
      url: `https://dev.azure.com/${org}/${projectId}/_apis/git/repositories/${repo.id}/pullRequests/${p.id}`,
      supportsIterations: true,
    };
  }

  itemJson(w: FakeWorkItem): unknown {
    return {
      id: w.id,
      rev: 1,
      fields: { ...w.fields },
      url: `https://dev.azure.com/${org}/_apis/wit/workItems/${w.id}`,
    };
  }

  private route(
    method: string,
    path: string,
    q: URLSearchParams,
    body: unknown,
    host: string,
  ): FakeHttpResponse {
    let m: RegExpExecArray | null;
    if (host === 'vssps.dev.azure.com' && path === `/${org}/_apis/identities`) {
      const f = (q.get('filterValue') ?? '').toLowerCase();
      return json(200, {
        count: 0,
        value: this.identities
          .filter(
            (u) =>
              u.uniqueName.toLowerCase().includes(f) || u.displayName.toLowerCase().includes(f),
          )
          .map((u) => ({
            id: u.id,
            providerDisplayName: u.displayName,
            properties: { Account: { $type: 'System.String', $value: u.uniqueName } },
          })),
      });
    }
    if (host === 'app.vssps.visualstudio.com' && path === '/_apis/accounts')
      return json(200, { count: 1, value: [{ accountId: collectionId, accountName: org }] });
    const stripped = path.startsWith(`/${org}`) ? path.slice(org.length + 1) : path;
    if (stripped === '/_apis/connectionData') {
      return json(200, {
        authenticatedUser: {
          id: meId,
          descriptor: 'aad.xyz',
          providerDisplayName: me.displayName,
          customDisplayName: me.displayName,
          properties: { Account: { $type: 'System.String', $value: me.uniqueName } },
          isActive: true,
        },
        instanceId: collectionId,
      });
    }
    if ((m = /^\/_apis\/projects\/([^/]+)$/.exec(stripped)) !== null) {
      return m[1]?.toLowerCase() === project.toLowerCase()
        ? json(200, { id: projectId, name: project, state: 'wellFormed' })
        : json(404, {
            message: `TF200016: The following project does not exist: ${m[1]}.`,
            typeKey: 'ProjectDoesNotExistWithNameException',
          });
    }
    if (method === 'GET' && stripped === '/_apis/projectCollections')
      return json(200, { count: 1, value: [{ id: collectionId, name: org }] });
    if (
      stripped === '/_apis/git/repositories' ||
      stripped === `/${project}/_apis/git/repositories`
    ) {
      if (method === 'GET')
        return this.continued(
          this.repos.map((r) => this.repoJson(r)),
          q,
        );
      if (method === 'POST') return this.createRepo(body);
    }
    if ((m = /^\/_apis\/wit\/workitemsbatch$/.exec(stripped)) !== null && method === 'POST') {
      const ids = (body as { ids: number[] }).ids;
      return json(200, {
        count: ids.length,
        value: this.workItems
          .filter((w) => ids.includes(w.id))
          .reverse()
          .map((w) => this.itemJson(w)),
      });
    }
    if ((m = /^\/([^/]+)\/_apis\/(.*)$/.exec(stripped)) !== null) {
      const proj = m[1] ?? '';
      const rest = m[2] ?? '';
      if (proj.toLowerCase() !== project.toLowerCase() && !rest.startsWith('wit/'))
        return json(404, {
          message: `TF200016: The following project does not exist: ${proj}.`,
          typeKey: 'ProjectDoesNotExistWithNameException',
        });
      return this.projectRoute(method, proj, rest, q, body);
    }
    return json(404, {
      message: `No route ${method} ${path}`,
      typeKey: 'VssResourceNotFoundException',
    });
  }

  private continued(all: readonly unknown[], q: URLSearchParams): FakeHttpResponse {
    return continuedPage(all, q, this.continuationPageSize);
  }

  private createRepo(body: unknown): FakeHttpResponse {
    const b = body as { name: string; parentRepository?: { id: string } };
    if (this.repos.some((r) => r.name.toLowerCase() === b.name.toLowerCase())) {
      return json(409, {
        message: `TF401025: A Git repository with the name ${b.name} already exists.`,
        typeKey: 'GitRepositoryNameAlreadyExistsException',
      });
    }
    const r: FakeRepo = {
      id: `77777777-7777-4777-8777-${String(this.repos.length).padStart(12, '0')}`,
      name: b.name,
      defaultBranch: null,
      initialized: false,
      ...(b.parentRepository === undefined ? {} : { parentId: b.parentRepository.id }),
    };
    this.repos.push(r);
    return json(201, this.repoJson(r));
  }

  private projectRoute(
    method: string,
    proj: string,
    rest: string,
    q: URLSearchParams,
    body: unknown,
  ): FakeHttpResponse {
    let m: RegExpExecArray | null;
    if ((m = /^git\/repositories\/([^/]+)(?:\/(.*))?$/.exec(rest)) !== null) {
      const repo = this.repoByName(m[1] ?? '');
      if (repo === undefined)
        return json(404, {
          message: `TF401019: The Git repository with name or identifier ${m[1]} does not exist or you do not have permissions for the operation you are attempting.`,
          typeKey: 'GitRepositoryNotFoundException',
        });
      return this.gitRoute(method, repo, m[2] ?? '', q, body, proj);
    }
    if ((m = /^build\/builds$/.exec(rest)) !== null) {
      return json(200, {
        count: this.builds.length,
        value: this.builds.map((b, i) => ({
          id: i + 1,
          buildNumber: b.number,
          status: b.status,
          ...(b.result === undefined ? {} : { result: b.result }),
          sourceVersion: b.sourceVersion,
          definition: { name: b.definition },
          _links: {
            web: {
              href: `https://dev.azure.com/${org}/${project}/_build/results?buildId=${i + 1}`,
            },
          },
        })),
      });
    }
    if (rest === 'wit/workitemtypes')
      return json(200, {
        count: 2,
        value: [{ name: 'Epic' }, { name: 'Issue' }, { name: 'Task' }],
      });
    if ((m = /^wit\/workitemtypes\/([^/]+)\/states$/.exec(rest)) !== null) {
      return json(200, {
        count: 3,
        value: [
          { name: 'To Do', category: 'Proposed' },
          { name: 'Doing', category: 'InProgress' },
          { name: 'Done', category: 'Completed' },
        ],
      });
    }
    if (rest === 'wit/wiql' && method === 'POST')
      return this.wiql((body as { query: string }).query, proj, Number(q.get('$top') ?? '20000'));
    if ((m = /^wit\/workitems\/(\d+)$/.exec(rest)) !== null) {
      const w = this.workItems.find((x) => x.id === Number(m?.[1]));
      if (w === undefined)
        return json(404, {
          message: `TF401232: Work item ${m[1]} does not exist, or you do not have permissions to read it.`,
          typeKey: 'WorkItemDoesNotExistException',
        });
      if (method === 'GET') return json(200, this.itemJson(w));
      if (method === 'PATCH') {
        this.applyPatch(w, body);
        return json(200, this.itemJson(w));
      }
    }
    if ((m = /^wit\/workitems\/\$(.+)$/.exec(rest)) !== null && method === 'POST') {
      const w = this.makeItem(
        this.nextItem++,
        m[1] ?? 'Issue',
        { 'System.State': 'To Do', 'System.StateCategory': 'Proposed' },
        proj,
      );
      if (
        (body as unknown[]).some(
          (o) =>
            (o as { path: string; value: string }).path === '/fields/System.Title' &&
            (o as { value: string }).value === '',
        )
      )
        return json(400, {
          message: 'TF401320: Rule Error for field Title. Error code: Required, InvalidEmpty.',
          typeKey: 'RuleValidationException',
        });
      this.applyPatch(w, body);
      this.workItems.push(w);
      return json(200, this.itemJson(w));
    }
    return json(404, {
      message: `No route ${method} ${rest}`,
      typeKey: 'VssResourceNotFoundException',
    });
  }

  private applyPatch(w: FakeWorkItem, body: unknown): void {
    for (const op of body as { op: string; path: string; value: unknown }[]) {
      const field = op.path.replace('/fields/', '');
      if (field === 'System.AssignedTo')
        w.fields[field] =
          op.value === ''
            ? undefined
            : { displayName: String(op.value), uniqueName: String(op.value) };
      else w.fields[field] = op.value;
      if (field === 'System.State')
        w.fields['System.StateCategory'] =
          op.value === 'Done' ? 'Completed' : op.value === 'To Do' ? 'Proposed' : 'InProgress';
    }
  }

  private wiql(query: string, proj: string, top: number): FakeHttpResponse {
    let items = this.workItems.filter((w) => w.project.toLowerCase() === proj.toLowerCase());
    const cat = /\[System\.StateCategory\] IN \(([^)]*)\)/.exec(query);
    if (cat !== null) {
      const set = (cat[1] ?? '').split(',').map((s) => s.trim().replace(/'/g, ''));
      items = items.filter((w) => set.includes(String(w.fields['System.StateCategory'])));
    }
    for (const t of query.matchAll(/\[System\.Title\] CONTAINS '((?:[^']|'')*)'/g))
      items = items.filter((w) =>
        String(w.fields['System.Title'])
          .toLowerCase()
          .includes((t[1] ?? '').replace(/''/g, "'").toLowerCase()),
      );
    for (const t of query.matchAll(/\[System\.Tags\] CONTAINS '((?:[^']|'')*)'/g))
      items = items.filter((w) =>
        (typeof w.fields['System.Tags'] === 'string' ? w.fields['System.Tags'] : '')
          .split(';')
          .map((x) => x.trim())
          .includes((t[1] ?? '').replace(/''/g, "'")),
      );
    for (const t of query.matchAll(/\[System\.AssignedTo\] = '((?:[^']|'')*)'/g))
      items = items.filter(
        (w) =>
          (w.fields['System.AssignedTo'] as { uniqueName?: string } | undefined)?.uniqueName ===
          (t[1] ?? '').replace(/''/g, "'"),
      );
    items = [...items].sort((a, b) =>
      String(b.fields['System.ChangedDate']).localeCompare(String(a.fields['System.ChangedDate'])),
    );
    return json(200, {
      queryType: 'flat',
      workItems: items.slice(0, top).map((w) => ({
        id: w.id,
        url: `https://dev.azure.com/${org}/_apis/wit/workItems/${w.id}`,
      })),
    });
  }

  private gitRoute(
    method: string,
    repo: FakeRepo,
    rest: string,
    q: URLSearchParams,
    body: unknown,
    proj: string,
  ): FakeHttpResponse {
    let m: RegExpExecArray | null;
    if (rest === '') {
      if (method === 'GET') return json(200, this.repoJson(repo, proj));
      if (method === 'DELETE') {
        this.repos.splice(this.repos.indexOf(repo), 1);
        return { status: 204 };
      }
    }
    if (rest === 'pushes' && method === 'POST') {
      if (this.failPush) return json(500, { message: 'Push failed.' });
      repo.initialized = true;
      repo.defaultBranch = 'refs/heads/main';
      return json(201, { pushId: 1 });
    }
    if ((m = /^forks\/([^/]+)$/.exec(rest)) !== null) {
      return this.continued(
        this.repos.filter((r) => r.parentId === repo.id).map((r) => this.repoJson(r, proj)),
        q,
      );
    }
    if (rest === 'refs') {
      const f = q.get('filter') ?? '';
      return this.continued(
        [...this.refs]
          .filter(([n]) => n.slice(5).startsWith(f))
          .map(([name, objectId]) => ({ name, objectId })),
        q,
      );
    }
    if ((m = /^commits\/([0-9a-f]{40})\/statuses$/.exec(rest)) !== null) {
      const s = m[1] === sha(2) || m[1] === sha(1) ? this.statuses : [];
      return json(200, {
        count: s.length,
        value: s.map((x) => ({
          state: x.state,
          description: x.description,
          targetUrl: x.targetUrl,
          context: { genre: x.genre, name: x.name },
        })),
      });
    }
    if (rest === 'items' && method === 'GET') return this.items(q);
    if (rest === 'pullrequests' && method === 'GET') return this.listPrs(q);
    if (rest === 'pullrequests' && method === 'POST') return this.createPr(body);
    if ((m = /^pullrequests\/(\d+)(?:\/(.*))?$/.exec(rest)) !== null) {
      const pr = this.prs.find((p) => p.id === Number(m?.[1]));
      if (pr === undefined)
        return json(404, {
          message: `TF401180: The requested pull request was not found.`,
          typeKey: 'GitPullRequestNotFoundException',
        });
      return this.prRoute(method, pr, m[2] ?? '', body);
    }
    return json(404, {
      message: `No route ${method} ${rest}`,
      typeKey: 'VssResourceNotFoundException',
    });
  }

  private items(q: URLSearchParams): FakeHttpResponse {
    const scope = q.get('scopePath');
    if (scope !== null) {
      const files = [...this.templates.keys()].filter((p) =>
        p.toLowerCase().startsWith(`${scope.toLowerCase()}/`),
      );
      if (files.length === 0)
        return json(404, {
          message: 'TF401174: The item could not be found.',
          typeKey: 'GitItemNotFoundException',
        });
      return json(200, {
        count: files.length,
        value: [
          { path: scope, isFolder: true },
          ...files.map((path) => ({ path, gitObjectType: 'blob' })),
        ],
      });
    }
    const path = q.get('path') ?? '';
    const version = q.get('versionDescriptor.version');
    const content =
      version === null
        ? (this.templates.get(path) ??
          [...this.templates].find(([k]) => k.toLowerCase() === path.toLowerCase())?.[1])
        : this.files.get(`${version}:${path}`);
    if (content === undefined)
      return json(404, {
        message: `TF401174: The item '${path}' could not be found.`,
        typeKey: 'GitItemNotFoundException',
      });
    return { status: 200, headers: { 'content-type': 'application/octet-stream' }, body: content };
  }

  private listPrs(q: URLSearchParams): FakeHttpResponse {
    const status = q.get('searchCriteria.status') ?? 'active';
    let list = this.prs.filter((p) => status === 'all' || p.status === status);
    const src = q.get('searchCriteria.sourceRefName');
    if (src !== null) list = list.filter((p) => p.source === src);
    const tgt = q.get('searchCriteria.targetRefName');
    if (tgt !== null) list = list.filter((p) => p.target === tgt);
    const creator = q.get('searchCriteria.creatorId');
    if (creator !== null) list = list.filter((p) => p.creator.id === creator);
    const reviewer = q.get('searchCriteria.reviewerId');
    if (reviewer !== null)
      list = list.filter((p) => p.reviewers.some((r) => r.user.id === reviewer));
    list = [...list].sort((a, b) => b.id - a.id);
    const skip = Number(q.get('$skip') ?? '0');
    const top = Math.min(this.pageSizeCap, Number(q.get('$top') ?? '100'));
    return json(200, {
      count: Math.min(top, list.length - skip),
      value: list.slice(skip, skip + top).map((p) => this.prJson(p)),
    });
  }

  private createPr(body: unknown): FakeHttpResponse {
    const b = body as {
      sourceRefName: string;
      targetRefName: string;
      title: string;
      description: string;
      isDraft: boolean;
      reviewers?: { id: string }[];
      labels?: { name: string }[];
      forkSource?: { repository: { id: string } };
    };
    if (
      this.prs.some(
        (p) =>
          p.status === 'active' && p.source === b.sourceRefName && p.target === b.targetRefName,
      )
    ) {
      return json(409, {
        message:
          'TF401179: An active pull request for the source and target branch already exists.',
        typeKey: 'GitPullRequestExistsException',
      });
    }
    const sourceSha = this.refs.get(b.sourceRefName) ?? sha(9);
    const pr = this.makePr({
      id: this.nextPr++,
      title: b.title,
      description: b.description,
      isDraft: b.isDraft,
      source: b.sourceRefName,
      target: b.targetRefName,
      sourceSha,
      targetSha: sha(1),
      reviewers: (b.reviewers ?? []).map((r) => ({
        user: this.identities.find((u) => u.id === r.id) ?? other,
        vote: 0,
      })),
      labels: (b.labels ?? []).map((l) => l.name),
      ...(b.forkSource === undefined ? {} : { forkRepoId: b.forkSource.repository.id }),
    });
    this.prs.push(pr);
    return json(201, this.prJson(pr));
  }

  private prRoute(method: string, pr: FakePr, rest: string, body: unknown): FakeHttpResponse {
    let m: RegExpExecArray | null;
    if (rest === '') {
      if (method === 'GET') {
        if (pr.pendingPolls > 0 && --pr.pendingPolls === 0) this.complete(pr);
        return json(200, this.prJson(pr));
      }
      if (method === 'PATCH') {
        const b = body as { status?: string; lastMergeSourceCommit?: { commitId: string } };
        if (b.status === 'completed') {
          if (b.lastMergeSourceCommit?.commitId !== pr.sourceSha)
            return json(400, {
              message:
                'TF401181: The pull request source branch has changed (lastMergeSourceCommit).',
              typeKey: 'GitPullRequestUpdateException',
            });
          if (pr.mergeStatus === 'conflicts')
            return json(200, {
              ...(this.prJson(pr) as object),
              mergeStatus: 'conflicts',
              mergeFailureMessage: 'Merge conflicts',
            });
          if (pr.completionPolls > 0) {
            pr.pendingPolls = pr.completionPolls;
            return json(200, { ...(this.prJson(pr) as object), mergeStatus: 'queued' });
          }
          this.complete(pr);
        } else if (b.status === 'abandoned') {
          pr.status = 'abandoned';
        }
        return json(200, this.prJson(pr));
      }
    }
    if (rest === 'iterations')
      return json(200, {
        count: 1,
        value: [
          {
            id: 1,
            commonRefCommit: { commitId: pr.targetSha },
            sourceRefCommit: { commitId: pr.sourceSha },
          },
          {
            id: 2,
            commonRefCommit: { commitId: sha(1) },
            sourceRefCommit: { commitId: pr.sourceSha },
          },
        ],
      });
    if ((m = /^iterations\/(\d+)\/changes$/.exec(rest)) !== null) {
      const all = this.changes.map((c, i) => ({
        changeTrackingId: i,
        changeId: i,
        item: { path: c.path, ...(c.folder === true ? { isFolder: true } : {}) },
        changeType: c.changeType,
        ...(c.originalPath === undefined ? {} : { originalPath: c.originalPath }),
      }));
      return json(200, { changeEntries: all });
    }
    if (rest === 'threads' && method === 'POST') {
      this.threadsCreated++;
      if (this.failThreadAt !== undefined && this.threadsCreated >= this.failThreadAt)
        return json(500, { message: 'thread failed' });
      const content = (body as { comments: { content: string }[] }).comments[0]?.content ?? '';
      const t = {
        id: this.nextThread++,
        prId: pr.id,
        content,
        comments: [this.nextComment++],
        deleted: false,
        context: (body as { threadContext?: unknown }).threadContext,
      };
      this.threads.push(t);
      return json(201, { id: t.id, comments: [{ id: t.comments[0], content }] });
    }
    if ((m = /^threads\/(\d+)\/comments\/(\d+)$/.exec(rest)) !== null && method === 'DELETE') {
      const t = this.threads.find((x) => x.id === Number(m?.[1]));
      if (t !== undefined) t.deleted = true;
      return { status: 204 };
    }
    if ((m = /^reviewers\/([^/]+)$/.exec(rest)) !== null && method === 'PUT') {
      const user = this.identities.find((u) => u.id === m?.[1]) ?? me;
      const vote = (body as { vote: number }).vote;
      const existing = pr.reviewers.find((r) => r.user.id === user.id);
      if (existing === undefined) pr.reviewers.push({ user, vote });
      else existing.vote = vote;
      return json(200, { ...(this.userJson(user) as object), vote });
    }
    return json(404, {
      message: `No route ${method} ${rest}`,
      typeKey: 'VssResourceNotFoundException',
    });
  }

  private complete(pr: FakePr): void {
    pr.status = 'completed';
    pr.mergeSha = sha(0xabc);
    pr.closed = '2024-04-01T10:00:00Z';
  }
}

/** A `{ count, value }` listing, one page of it when `size` is set (opaque `ct-<offset>` tokens). */
function continuedPage(
  all: readonly unknown[],
  q: URLSearchParams,
  size: number | undefined,
): FakeHttpResponse {
  if (size === undefined) return json(200, { count: all.length, value: all });
  const token = q.get('continuationToken');
  const start = token === null ? 0 : Number(/^ct-(\d+)$/.exec(token)?.[1] ?? NaN);
  if (!Number.isInteger(start))
    return json(400, { message: 'Invalid continuation token.', typeKey: 'ArgumentException' });
  const value = all.slice(start, start + size);
  const res = json(200, { count: value.length, value });
  const next = start + size;
  return next < all.length
    ? { ...res, headers: { ...res.headers, 'x-ms-continuationtoken': `ct-${next}` } }
    : res;
}

function json(status: number, body: unknown): FakeHttpResponse {
  return {
    status,
    headers: { 'content-type': 'application/json; charset=utf-8' },
    body: JSON.stringify(body),
  };
}
