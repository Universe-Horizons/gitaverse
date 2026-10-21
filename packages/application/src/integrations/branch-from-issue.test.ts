import { describe, expect, it } from 'vitest';

import { AppError, err, ok } from '@git-averse/kernel';
import { InMemoryDocumentStore } from '@git-averse/testing';

import type { CommandResult } from '../commands/index.js';
import type { BranchCreateResult, CheckoutResult } from '../local/index.js';

import { codeOf, fakeSession, must } from './__fixtures__/fakes.js';
import {
  BranchFromIssue,
  defaultBranchTemplate,
  issueBranchType,
  renderBranchName,
} from './branch-from-issue.js';
import type { HostedIssue } from './ports.js';
import { DefaultTrackerService } from './trackers.js';

const issue = (o: Partial<HostedIssue> = {}): HostedIssue => ({
  number: 42,
  key: '#42',
  title: 'Add dark mode',
  body: '',
  state: 'open',
  author: { login: 'ann' },
  webUrl: 'https://fake.example/acme/app/issues/42',
  labels: [],
  assignees: [],
  createdAt: 0,
  updatedAt: 0,
  ...o,
});

const repo = { host: 'fake.example', owner: 'Acme', name: 'App' };

describe('issueBranchType', () => {
  it.each([
    [['bug'], 'fix'],
    [['Type: Bug'], 'fix'],
    [['kind/bug'], 'fix'],
    [['enhancement'], 'feature'],
    [['Feature Request'], 'feature'],
    [['documentation'], 'docs'],
    [['refactoring'], 'chore'],
    [['tech-debt'], 'chore'],
    [['question'], 'issue'],
    [[], 'issue'],
    [['question', ' bug '], 'fix'],
  ])('%j -> %s', (labels, type) => {
    expect(issueBranchType(labels)).toBe(type);
  });
});

describe('renderBranchName (F-124)', () => {
  it('default template', () => {
    expect(defaultBranchTemplate).toBe('{type}/{number}-{title}');
    expect(must(renderBranchName(issue({ labels: ['enhancement'] })))).toBe(
      'feature/42-add-dark-mode',
    );
  });

  it.each([
    ['{number}-{title}', 'Fix: crash on start!!', {}, '42-fix-crash-on-start'],
    ['{key}_{title}', 'Ünïcödé çhars', { separator: '_' as const }, '42_unicode_chars'],
    ['{login}/{key}', 'x', {}, 'ann-smith/42'],
    ['{owner}/{repo}/{number}', 'x', {}, 'acme/app/42'],
    ['{provider}-{number}', 'x', {}, 'fake-42'],
    ['{type}/{number}-{title}', '日本語のタイトル', {}, 'issue/42-日本語のタイトル'],
    ['{number}-{title}', 'Ends with .lock', {}, '42-ends-with-lock'],
    ['{number}-{title}', 'a..b ~^:?*[\\ @{ c', {}, '42-a-b-c'],
    ['{number}-{title}', 'MiXeD Case', { lowercase: false }, '42-MiXeD-Case'],
    ['feature//{number}..{title}/', 'x', {}, 'feature/42.x'],
    ['.hidden/{number}', 'x', {}, 'hidden/42'],
    ['{number}.lock', 'x', {}, '42'],
    ['prefix @{number}', 'x', {}, 'prefix-42'],
  ])('%s with %j', (template, title, opts, expected) => {
    expect(
      must(
        renderBranchName(
          issue({ title }),
          { login: 'Ann Smith', repo, providerId: 'fake' },
          { template, ...opts },
        ),
      ),
    ).toBe(expected);
  });

  it('truncates at a word boundary within maxLength', () => {
    const name = must(
      renderBranchName(
        issue({ title: 'one two three four five six seven eight nine ten eleven' }),
        {},
        { maxLength: 30 },
      ),
    );
    expect(name.length).toBeLessThanOrEqual(30);
    expect(name).toBe('issue/42-one-two-three-four');
  });

  it('never splits a surrogate pair', () => {
    const name = must(renderBranchName(issue({ title: '😀'.repeat(40) }), {}, { maxLength: 20 }));
    expect(name.length).toBeLessThanOrEqual(20);
    expect(/[\uD800-\uDBFF]$/.test(name)).toBe(false);
  });

  it('falls back to issue-<n> when nothing usable remains', () => {
    expect(must(renderBranchName(issue({ title: '!!!' }), {}, { template: '{title}' }))).toBe(
      'issue-42',
    );
    expect(must(renderBranchName(issue(), {}, { template: '{login}' }))).toBe('issue-42');
    expect(must(renderBranchName(issue(), {}, { template: '@' }))).toBe('issue-42');
  });

  it('rejects unknown tokens, unbalanced braces and empty or huge templates', () => {
    for (const template of ['{nope}', '{number', 'x}', '', 'x'.repeat(513)]) {
      expect(codeOf(renderBranchName(issue(), {}, { template }))).toBe('InvalidArgument');
    }
  });
});

function fakeBranches() {
  const calls: string[] = [];
  const created = (ref: string): CommandResult<BranchCreateResult> => ({
    opId: 'op',
    value: { ref, oid: '1'.repeat(40) },
    warnings: [],
    journalEntryId: 'j1',
  });
  const checked = (ref: string): CommandResult<CheckoutResult> => ({
    opId: 'op',
    value: { head: { kind: 'branch', ref, oid: '1'.repeat(40) }, created: ref },
    warnings: [],
  });
  let fail: AppError | undefined;
  return {
    calls,
    failWith: (e: AppError) => (fail = e),
    branches: {
      create: (_s: unknown, name: string, opts?: { startPoint?: string }) => {
        calls.push(`create ${name} ${opts?.startPoint ?? 'HEAD'}`);
        return Promise.resolve(fail === undefined ? ok(created(name)) : err(fail));
      },
      checkout: (_s: unknown, target: string, opts: { policy: string; createBranch?: string }) => {
        calls.push(`checkout ${target} -b ${opts.createBranch ?? ''} ${opts.policy}`);
        return Promise.resolve(
          fail === undefined ? ok(checked(opts.createBranch ?? target)) : err(fail),
        );
      },
    },
  };
}

describe('BranchFromIssue', () => {
  it('creates the branch and links it to the issue', async () => {
    const store = new InMemoryDocumentStore();
    const trackers = new DefaultTrackerService({ store });
    const f = fakeBranches();
    const b = new BranchFromIssue({ branches: f.branches, trackers });
    const session = fakeSession();
    const r = must(
      await b.create(session, { issue: issue({ labels: ['bug'] }), repo, providerId: 'fake' }),
    );
    expect(r.branch).toBe('fix/42-add-dark-mode');
    expect(r.linked).toBe(true);
    expect(f.calls).toEqual(['create fix/42-add-dark-mode HEAD']);
    expect(must(await trackers.links(session.id))['fix/42-add-dark-mode']).toMatchObject({
      number: 42,
      key: '#42',
      owner: 'Acme',
    });
  });

  it('checkout + start point, explicit names, and name()', async () => {
    const f = fakeBranches();
    const b = new BranchFromIssue({
      branches: f.branches,
      trackers: new DefaultTrackerService({ store: new InMemoryDocumentStore() }),
    });
    const s = fakeSession();
    must(
      await b.create(s, {
        issue: issue(),
        repo,
        providerId: 'fake',
        checkout: 'autostash',
        startPoint: 'origin/main',
      }),
    );
    must(
      await b.create(s, {
        issue: issue(),
        repo,
        providerId: 'fake',
        name: 'my/branch',
        startPoint: 'main',
      }),
    );
    expect(f.calls).toEqual([
      'checkout origin/main -b issue/42-add-dark-mode autostash',
      'create my/branch main',
    ]);
    must(await b.create(s, { issue: issue(), repo, providerId: 'fake', checkout: 'refuse' }));
    expect(f.calls[2]).toBe('checkout HEAD -b issue/42-add-dark-mode refuse');
    expect(
      must(
        b.name({
          issue: issue(),
          repo,
          providerId: 'fake',
          login: 'ann',
          template: '{login}/{number}',
        }),
      ),
    ).toBe('ann/42');
  });

  it('refuses invalid explicit names and templates; branch errors pass through', async () => {
    const f = fakeBranches();
    const b = new BranchFromIssue({
      branches: f.branches,
      trackers: new DefaultTrackerService({ store: new InMemoryDocumentStore() }),
    });
    const s = fakeSession();
    for (const name of ['-evil', 'a..b', 'x y', '']) {
      expect(codeOf(await b.create(s, { issue: issue(), repo, providerId: 'fake', name }))).toBe(
        'InvalidArgument',
      );
    }
    expect(
      codeOf(await b.create(s, { issue: issue(), repo, providerId: 'fake', template: '{bad}' })),
    ).toBe('InvalidArgument');
    f.failWith(
      AppError.create({ code: 'PreconditionFailed', message: { key: 'k', fallback: 'exists' } }),
    );
    expect(codeOf(await b.create(s, { issue: issue(), repo, providerId: 'fake' }))).toBe(
      'PreconditionFailed',
    );
    expect(f.calls).toHaveLength(1);
  });

  it('a link that cannot be recorded is reported, the branch stays', async () => {
    const store = new InMemoryDocumentStore();
    const f = fakeBranches();
    const b = new BranchFromIssue({
      branches: f.branches,
      trackers: new DefaultTrackerService({ store }),
    });
    store.failNext('write', 'Io');
    const ac = new AbortController();
    const r = must(
      await b.create(
        fakeSession(),
        { issue: issue(), repo, providerId: 'fake' },
        { signal: ac.signal },
      ),
    );
    expect(r.linked).toBe(false);
  });
});
