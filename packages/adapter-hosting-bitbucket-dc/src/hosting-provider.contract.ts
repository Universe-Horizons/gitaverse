/**
 * HostingProviderPort contract suite (ADR-0003 layer C): the behaviour every hosting adapter
 * (M-34..M-39) shows, against recorded fixtures or a fake. Imports only vitest, kernel and
 * `ports.ts`, so it can move to `@git-averse/ports/contracts` with the port.
 *
 * The subject names data that exists in its fixtures (a repository with an open pull request
 * and an open issue); mutating cases run only when `mutable` is set.
 */
import { describe, expect, it, onTestFinished } from 'vitest';

import type { Result } from '@git-averse/kernel';

import type { HostedRepoId, HostingProviderPort } from './ports.js';

/** What a binding of the contract provides. */
export interface HostingContractSubject {
  /** Authenticated as `login`. */
  readonly provider: HostingProviderPort;
  /** Unauthenticated connection (public data only). */
  readonly anonymous?: HostingProviderPort;
  /** A connection whose token the server refuses. */
  readonly badToken?: HostingProviderPort;
  /** A connection whose next call is answered as rate limited. */
  readonly rateLimited?: HostingProviderPort;
  readonly host: string;
  readonly login: string;
  /** Exists, with `openPr` and `openIssue` open. */
  readonly repo: HostedRepoId;
  readonly missingRepo: HostedRepoId;
  readonly openPr: number;
  readonly openIssue: number;
  /** Create/update/merge cases may run (fakes, sandboxes). */
  readonly mutable?: boolean;
  /** `none`: the provider has no issue tracker; every `issues.*` call must be `Unsupported`. */
  readonly issues?: 'supported' | 'none';
  dispose?(): Promise<void>;
}

const codeOf = (r: Result<unknown>): string => (r.ok ? 'ok' : r.error.code);
const states = ['open', 'closed', 'merged'];
const ciStates = ['success', 'failure', 'pending', 'error', 'none'];

/** A sha of the same length that differs from `sha`. */
function otherSha(sha: string): string {
  return (sha.startsWith('0') ? '1' : '0').repeat(sha.length);
}

function value<T>(r: Result<T>): T {
  if (!r.ok) throw new Error(`expected Ok, got ${r.error.code}: ${r.error.message.fallback}`);
  return r.value;
}

/** Registers the contract; `make` builds a fresh subject per test. */
export function hostingProviderContract(
  label: string,
  make: () => Promise<HostingContractSubject>,
  opts: { readonly skip?: boolean } = {},
): void {
  describe.skipIf(opts.skip === true)(`HostingProviderPort contract [${label}]`, () => {
    const subject = async (): Promise<HostingContractSubject> => {
      const s = await make();
      if (s.dispose !== undefined) {
        onTestFinished(async () => {
          await s.dispose?.();
        });
      }
      return s;
    };

    it('has an id and matches its own host', async () => {
      const s = await subject();
      expect(s.provider.id.length).toBeGreaterThan(0);
      expect(s.provider.matches(s.host)).toBe(true);
      expect(s.provider.matches('no-such-host.invalid')).toBe(false);
    });

    it('currentUser returns the authenticated login', async () => {
      const s = await subject();
      expect(value(await s.provider.currentUser()).login.toLowerCase()).toBe(s.login.toLowerCase());
    });

    it('a refused token is AuthFailed; anonymous currentUser is AuthFailed', async () => {
      const s = await subject();
      if (s.badToken !== undefined)
        expect(codeOf(await s.badToken.currentUser())).toBe('AuthFailed');
      if (s.anonymous !== undefined)
        expect(codeOf(await s.anonymous.currentUser())).toBe('AuthFailed');
    });

    it('repo maps the repository; a missing one is NotFound', async () => {
      const s = await subject();
      const r = value(await s.provider.repo(s.repo));
      expect(r.id.owner.toLowerCase()).toBe(s.repo.owner.toLowerCase());
      expect(r.id.name.toLowerCase()).toBe(s.repo.name.toLowerCase());
      expect(r.webUrl).toMatch(/^https?:\/\//);
      expect(r.httpsCloneUrl).toMatch(/^https?:\/\//);
      expect(typeof r.private).toBe('boolean');
      expect(codeOf(await s.provider.repo(s.missingRepo))).toBe('NotFound');
    });

    it('lists open pull requests including the known one, all open', async () => {
      const s = await subject();
      const page = value(await s.provider.pullRequests.list(s.repo, { state: 'open' }));
      expect(page.items.some((p) => p.number === s.openPr)).toBe(true);
      for (const p of page.items) {
        expect(p.state).toBe('open');
        expect(p.number).toBeGreaterThan(0);
        expect(p.head.ref.length).toBeGreaterThan(0);
        expect(p.head.sha).toMatch(/^[0-9a-f]{7,64}$/);
      }
    });

    it('paginates with an opaque cursor; pages do not overlap', async () => {
      const s = await subject();
      const first = value(await s.provider.pullRequests.list(s.repo, { state: 'all', perPage: 1 }));
      expect(first.items.length).toBeLessThanOrEqual(1);
      if (first.nextCursor === null) return;
      const second = value(
        await s.provider.pullRequests.list(s.repo, {
          state: 'all',
          perPage: 1,
          cursor: first.nextCursor,
        }),
      );
      const a = first.items.map((p) => p.number);
      expect(second.items.every((p) => !a.includes(p.number))).toBe(true);
    });

    it('gets a pull request with both sides; a missing number is NotFound', async () => {
      const s = await subject();
      const pr = value(await s.provider.pullRequests.get(s.repo, s.openPr));
      expect(pr.number).toBe(s.openPr);
      expect(states).toContain(pr.state);
      expect(pr.base.ref.length).toBeGreaterThan(0);
      expect(pr.webUrl).toMatch(/^https?:\/\//);
      expect(['approved', 'changesRequested', 'reviewRequired', 'none']).toContain(pr.reviewState);
      expect(codeOf(await s.provider.pullRequests.get(s.repo, 999_999_999))).toBe('NotFound');
    });

    it('returns the unified diff of a pull request', async () => {
      const s = await subject();
      expect(value(await s.provider.pullRequests.diff(s.repo, s.openPr))).toContain('diff --git');
    });

    it('lists and gets issues', async () => {
      const s = await subject();
      if (s.issues === 'none') {
        expect(codeOf(await s.provider.issues.list(s.repo, { state: 'open' }))).toBe('Unsupported');
        expect(codeOf(await s.provider.issues.get(s.repo, s.openIssue))).toBe('Unsupported');
        return;
      }
      const page = value(await s.provider.issues.list(s.repo, { state: 'open' }));
      expect(page.items.some((i) => i.number === s.openIssue)).toBe(true);
      const issue = value(await s.provider.issues.get(s.repo, s.openIssue));
      expect(issue.number).toBe(s.openIssue);
      expect(issue.key.length).toBeGreaterThan(0);
      expect(['open', 'closed']).toContain(issue.state);
      expect(codeOf(await s.provider.issues.get(s.repo, 999_999_999))).toBe('NotFound');
    });

    it('reports CI status with a known state', async () => {
      const s = await subject();
      const pr = value(await s.provider.pullRequests.get(s.repo, s.openPr));
      const ci = value(await s.provider.ciStatus(s.repo, pr.head.sha));
      expect(ciStates).toContain(ci.state);
      for (const c of ci.checks) expect(ciStates).toContain(c.state);
    });

    it('lists PR templates (possibly none)', async () => {
      const s = await subject();
      const t = value(await s.provider.templates(s.repo));
      for (const x of t) expect(typeof x.body).toBe('string');
    });

    it('a cancelled signal is Cancelled', async () => {
      const s = await subject();
      const ac = new AbortController();
      ac.abort();
      expect(codeOf(await s.provider.pullRequests.list(s.repo, {}, { signal: ac.signal }))).toBe(
        'Cancelled',
      );
    });

    it('rate limits are retryable Io with reason and retryAfterMs', async () => {
      const s = await subject();
      if (s.rateLimited === undefined) return;
      const r = await s.rateLimited.pullRequests.list(s.repo, {});
      expect(r.ok).toBe(false);
      if (r.ok) return;
      expect(r.error.code).toBe('Io');
      expect(r.error.retryable).toBe(true);
      expect(r.error.details['reason']).toBe('rateLimited');
      expect(typeof r.error.details['retryAfterMs']).toBe('number');
    });

    it('creates a pull request and refuses a duplicate (mutable)', async () => {
      const s = await subject();
      if (s.mutable !== true) return;
      const spec = {
        title: 'Contract PR',
        body: 'body',
        head: { branch: 'contract-branch' },
        base: 'main',
        draft: true,
        reviewers: [],
        assignees: [],
        labels: [],
      };
      const pr = value(await s.provider.pullRequests.create(s.repo, spec));
      expect(pr.title).toBe('Contract PR');
      expect(pr.draft).toBe(true);
      expect(pr.state).toBe('open');
      expect(codeOf(await s.provider.pullRequests.create(s.repo, spec))).toBe('PreconditionFailed');
    });

    it('merges with a head guard (mutable)', async () => {
      const s = await subject();
      if (s.mutable !== true) return;
      const pr = value(await s.provider.pullRequests.get(s.repo, s.openPr));
      expect(
        codeOf(
          await s.provider.pullRequests.merge(s.repo, s.openPr, {
            method: 'squash',
            expectedHeadSha: otherSha(pr.head.sha),
          }),
        ),
      ).toBe('PreconditionFailed');
      const m = value(
        await s.provider.pullRequests.merge(s.repo, s.openPr, {
          method: 'merge',
          expectedHeadSha: pr.head.sha,
        }),
      );
      expect(m.merged).toBe(true);
      expect(value(await s.provider.pullRequests.get(s.repo, s.openPr)).state).toBe('merged');
    });

    it('creates and updates an issue (mutable)', async () => {
      const s = await subject();
      if (s.mutable !== true) return;
      if (s.issues === 'none') {
        const spec = { title: 'x', body: '', labels: [], assignees: [] };
        expect(codeOf(await s.provider.issues.create(s.repo, spec))).toBe('Unsupported');
        expect(codeOf(await s.provider.issues.update(s.repo, 1, { title: 'y' }))).toBe(
          'Unsupported',
        );
        return;
      }
      const created = value(
        await s.provider.issues.create(s.repo, {
          title: 'Contract issue',
          body: 'x',
          labels: [],
          assignees: [],
        }),
      );
      const updated = value(
        await s.provider.issues.update(s.repo, created.number, { state: 'closed', title: 'Done' }),
      );
      expect(updated.state).toBe('closed');
      expect(updated.title).toBe('Done');
      expect(
        codeOf(
          await s.provider.issues.create(s.repo, {
            title: ' ',
            body: '',
            labels: [],
            assignees: [],
          }),
        ),
      ).toBe('InvalidArgument');
    });
  });
}
