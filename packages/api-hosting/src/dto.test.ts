/**
 * Unit tests of the DTO mappers: every record maps field by field, URLs are redacted, optional
 * fields stay absent (not `undefined`), provider-supplied keys stay plain own properties, and
 * nothing that looks like a token survives.
 */
import { describe, expect, it } from 'vitest';

import type {
  HostedCiStatus,
  HostedIssue,
  HostedPullRequest,
  HostedRepo,
  HostingAccount,
  OAuthFlowInfo,
  PrDecorationSnapshot,
  PullRequestCheckoutResult,
} from '@git-averse/application';
import { secret } from '@git-averse/kernel';

import { hostingDto, redactedText } from './dto.js';
import { hostingSchemas, maxDiffChars } from './schemas.js';

const host = 'fake.example';
const id = { host, owner: 'acme', name: 'app' };

const repo: HostedRepo = {
  id,
  description: 'd',
  private: true,
  fork: true,
  parent: { host, owner: 'up', name: 'app' },
  defaultBranch: null,
  webUrl: `https://${host}/acme/app`,
  httpsCloneUrl: `https://me:hunter2pass@${host}/acme/app.git`,
  sshCloneUrl: null,
  updatedAt: 1700000000,
};

const pr: HostedPullRequest = {
  number: 3,
  title: 'T',
  body: 'b ?key=visible-in-body',
  state: 'merged',
  draft: false,
  author: { login: 'ann', name: 'Ann', avatarUrl: `https://u:pw-secret-1@${host}/a.png` },
  webUrl: `https://${host}/acme/app/pull/3`,
  head: { ref: 'h', sha: 'a'.repeat(40), repo: null, cloneUrl: null },
  base: { ref: 'main', sha: 'b'.repeat(40), repo: id, cloneUrl: `https://${host}/acme/app.git` },
  labels: ['x'],
  assignees: [{ login: 'bob' }],
  reviewers: [],
  reviewState: 'approved',
  mergeable: false,
  createdAt: 1,
  updatedAt: 2,
  mergedAt: 3,
};

describe('redactedText', () => {
  it('removes URL credentials and registered secrets', () => {
    expect(redactedText('https://me:hunter2pass@h/x')).not.toContain('hunter2pass');
    const t = secret('fake-registered-token-77');
    expect(redactedText(`see ${t} here`)).toBe('see [REDACTED] here');
    expect(redactedText('plain text')).toBe('plain text');
  });
});

describe('records', () => {
  it('user omits absent optional fields', () => {
    expect(hostingDto.user({ login: 'a' })).toEqual({ login: 'a' });
    expect(Object.keys(hostingDto.user({ login: 'a' }))).toEqual(['login']);
    expect(hostingDto.user({ login: 'a', name: 'N', avatarUrl: 'https://h/a' })).toEqual({
      login: 'a',
      name: 'N',
      avatarUrl: 'https://h/a',
    });
  });

  it('repo maps parents and redacts clone URLs', () => {
    const d = hostingDto.repo(repo);
    expect(d.parent).toEqual({ host, owner: 'up', name: 'app' });
    expect(d.defaultBranch).toBeNull();
    expect(d.sshCloneUrl).toBeNull();
    expect(JSON.stringify(d)).not.toContain('hunter2pass');
    expect(d.httpsCloneUrl).toBe(`https://[REDACTED]@${host}/acme/app.git`);
    expect(hostingDto.repo({ ...repo, parent: null, sshCloneUrl: 'git@h:a/b.git' })).toMatchObject({
      parent: null,
      sshCloneUrl: 'git@h:a/b.git',
    });
  });

  it('pull request maps every field and keeps the body verbatim', () => {
    const d = hostingDto.pullRequest(pr);
    expect(d).toMatchObject({
      number: 3,
      state: 'merged',
      mergeable: false,
      mergedAt: 3,
      head: { repo: null, cloneUrl: null },
      base: { repo: id },
      labels: ['x'],
      assignees: [{ login: 'bob' }],
    });
    expect(d.body).toBe('b ?key=visible-in-body');
    expect(d).not.toHaveProperty('checkoutRef');
    expect(JSON.stringify(d)).not.toContain('pw-secret-1');
    expect(hostingDto.pullRequest({ ...pr, checkoutRef: 'refs/pull/3/head' }).checkoutRef).toBe(
      'refs/pull/3/head',
    );
    // Copies, never aliases of the service's arrays.
    expect(d.labels).not.toBe(pr.labels);
  });

  it('every pull request, issue, repo and CI status DTO satisfies its result schema', () => {
    const m = hostingSchemas.methods;
    expect(() =>
      m['hosting.pull.get'].result.parse({ pullRequest: hostingDto.pullRequest(pr) }),
    ).not.toThrow();
    const issue: HostedIssue = {
      number: 1,
      key: '#1',
      title: 't',
      body: '',
      state: 'open',
      author: { login: 'a' },
      webUrl: 'https://h/1',
      labels: [],
      assignees: [],
      createdAt: 1,
      updatedAt: 2,
    };
    expect(() =>
      m['hosting.issue.get'].result.parse({ issue: hostingDto.issue(issue) }),
    ).not.toThrow();
    expect(() => m['hosting.repo.get'].result.parse({ repo: hostingDto.repo(repo) })).not.toThrow();
  });

  it('ciStatus maps checks and omits an absent description', () => {
    const s: HostedCiStatus = {
      sha: 'a',
      state: 'pending',
      checks: [
        { name: 'x', state: 'pending', url: null },
        { name: 'y', state: 'error', url: 'https://ci/y', description: 'boom' },
      ],
      url: null,
    };
    const d = hostingDto.ciStatus(s);
    expect(d.checks[0]).toEqual({ name: 'x', state: 'pending', url: null });
    expect(d.checks[1]).toEqual({
      name: 'y',
      state: 'error',
      url: 'https://ci/y',
      description: 'boom',
    });
    expect(d.url).toBeNull();
  });

  it('account maps and drops nothing but adds no token field', () => {
    const a: HostingAccount = {
      id: 'x',
      providerId: 'p',
      host,
      baseUrl: 'https://ghe.example/api/v3',
      login: 'ann',
      displayName: 'Ann',
      avatarUrl: 'https://h/a',
      auth: 'oauth',
      scopes: ['repo'],
      owners: ['o'],
      isDefault: false,
      addedAt: 5,
    };
    const d = hostingDto.account(a);
    expect(d).toEqual(a);
    expect(d.scopes).not.toBe(a.scopes);
    const bare = hostingDto.account({
      ...a,
      baseUrl: undefined,
      displayName: undefined,
      avatarUrl: undefined,
    } as unknown as HostingAccount);
    expect(Object.keys(bare)).not.toContain('baseUrl');
    expect(Object.keys(bare)).not.toContain('displayName');
    expect(Object.keys(bare)).not.toContain('avatarUrl');
  });

  it('flowInfo maps both kinds and redacts URLs', () => {
    const pkce: OAuthFlowInfo = {
      flowId: 'f',
      kind: 'pkce',
      providerId: 'p',
      host,
      authorizeUrl: `https://${host}/authorize?client_id=c&access_token=leakme-token-1&state=s`,
      expiresAt: 9,
    };
    const d = hostingDto.flowInfo(pkce);
    expect(d.kind).toBe('pkce');
    expect(JSON.stringify(d)).not.toContain('leakme-token-1');
    const device: OAuthFlowInfo = {
      flowId: 'f',
      kind: 'device',
      providerId: 'p',
      host,
      userCode: 'WDJB-MJHT',
      verificationUri: 'https://h/device',
      expiresAt: 9,
    };
    expect(hostingDto.flowInfo(device)).toEqual(device);
    expect(Object.keys(hostingDto.flowInfo(device))).not.toContain('verificationUriComplete');
    expect(
      hostingDto.flowInfo({ ...device, verificationUriComplete: 'https://h/device?c=1' }),
    ).toMatchObject({ verificationUriComplete: 'https://h/device?c=1' });
  });

  it('hostedRemote maps the account to its id', () => {
    const base = {
      remote: 'origin',
      url: `https://me:hunter2pass@${host}/acme/app.git`,
      providerId: 'p',
      repo: id,
      provider: {} as never,
    };
    expect(hostingDto.hostedRemote({ ...base, account: null })).toMatchObject({ accountId: null });
    const d = hostingDto.hostedRemote({
      ...base,
      account: { id: 'acct' } as unknown as HostingAccount,
    });
    expect(d.accountId).toBe('acct');
    expect(d.url).not.toContain('hunter2pass');
  });

  it('trackerConfig maps all three kinds', () => {
    expect(hostingDto.trackerConfig({ kind: 'none' })).toEqual({ kind: 'none' });
    expect(hostingDto.trackerConfig({ kind: 'remote' })).toEqual({ kind: 'remote' });
    expect(hostingDto.trackerConfig({ kind: 'remote', remote: 'up' })).toEqual({
      kind: 'remote',
      remote: 'up',
    });
    const repoCfg = { kind: 'repository', providerId: 'p', host, owner: 'o', name: 'n' } as const;
    expect(hostingDto.trackerConfig(repoCfg)).toEqual(repoCfg);
  });

  it('provider copies the host list', () => {
    const hosts = ['a'];
    const d = hostingDto.provider({ id: 'x', displayName: 'X', defaultHosts: hosts, oauth: false });
    expect(d).toEqual({ id: 'x', displayName: 'X', defaultHosts: ['a'], oauth: false });
    expect(d.defaultHosts).not.toBe(hosts);
  });
});

describe('decorations', () => {
  const snapshot: PrDecorationSnapshot = {
    providerId: 'p',
    partial: true,
    entries: [{ remote: 'origin', branch: 'h', pullRequest: pr }],
    ci: {},
    issueLinks: {},
  };

  it('maps entries, CI and issue links', () => {
    const d = hostingDto.decorations({
      ...snapshot,
      ci: { abc: { sha: 'abc', state: 'success', checks: [], url: null } },
      issueLinks: {
        'fix/1': {
          providerId: 'p',
          host,
          owner: 'o',
          name: 'n',
          number: 1,
          key: '#1',
          title: 't',
          webUrl: 'https://h/1',
        },
      },
    });
    expect(d.partial).toBe(true);
    expect(d.entries[0]).toMatchObject({
      remote: 'origin',
      branch: 'h',
      pullRequest: { number: 3 },
    });
    expect(d.ci['abc']?.state).toBe('success');
    expect(d.issueLinks['fix/1']?.key).toBe('#1');
  });

  it('keeps provider-supplied keys such as __proto__ as plain own properties', () => {
    const ci = JSON.parse(
      '{"__proto__":{"sha":"x","state":"none","checks":[],"url":null},"constructor":{"sha":"y","state":"none","checks":[],"url":null}}',
    ) as Record<string, HostedCiStatus>;
    const d = hostingDto.decorations({ ...snapshot, ci });
    expect(Object.keys(d.ci).sort()).toEqual(['__proto__', 'constructor']);
    expect(Object.getPrototypeOf(d.ci)).toBe(Object.prototype);
    expect(({} as Record<string, unknown>)['sha']).toBeUndefined();
  });
});

describe('checkout and branch results', () => {
  const result: PullRequestCheckoutResult = {
    pullRequest: pr,
    branch: 'b',
    remote: 'origin',
    addedRemote: false,
    reusedBranch: true,
    tracking: true,
    startPoint: 'origin/b',
    journalEntryIds: ['j'],
  };

  it('checkout omits the worktree path when there is none', () => {
    const d = hostingDto.checkout(result);
    expect(d).not.toHaveProperty('worktreePath');
    expect(d.journalEntryIds).toEqual(['j']);
    expect(d.journalEntryIds).not.toBe(result.journalEntryIds);
    expect(hostingDto.checkout({ ...result, worktreePath: '/w' }).worktreePath).toBe('/w');
  });

  it('branchCreated reports the op id and, when journaled, the entry id', () => {
    const created = { opId: 'o1', value: {}, warnings: [] };
    expect(hostingDto.branchCreated({ branch: 'b', created, linked: true } as never)).toEqual({
      opId: 'o1',
    });
    expect(
      hostingDto.branchCreated({
        branch: 'b',
        created: { ...created, journalEntryId: 'je' },
        linked: false,
      } as never),
    ).toEqual({ opId: 'o1', journalEntryId: 'je' });
  });
});

describe('diff', () => {
  it('passes short diffs through unchanged (CRLF, unicode, empty)', () => {
    for (const t of ['', 'a\r\nb', 'ünï 🚀\n']) {
      expect(hostingDto.diff(t)).toEqual({ diff: t, truncated: false });
    }
  });

  it('cuts at the limit, flags it, and never splits a surrogate pair', () => {
    expect(hostingDto.diff('abcdef', 3)).toEqual({ diff: 'abc', truncated: true });
    expect(hostingDto.diff('abc', 3)).toEqual({ diff: 'abc', truncated: false });
    // 'a' + a pair: a cut after the high surrogate drops it.
    expect(hostingDto.diff('a🚀b', 2)).toEqual({ diff: 'a', truncated: true });
    expect(hostingDto.diff('a🚀b', 3)).toEqual({ diff: 'a🚀', truncated: true });
    expect(hostingDto.diff('x'.repeat(maxDiffChars + 1)).diff).toHaveLength(maxDiffChars);
  });
});
