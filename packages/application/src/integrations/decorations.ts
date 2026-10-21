/**
 * PR/CI decorations of the graph's ref labels (F-004 plug-in point, F-119 merged-PR pill and CI
 * status, F-124 tracker icon). `PrDecorationProvider` is synchronous and pure over a snapshot,
 * as `DecorationProvider` requires; `PrDecorationLoader` builds the snapshot from the provider
 * (open and recently merged pull requests, CI of their heads) and the branch → issue links.
 */
import type { Decoration, DecorationProvider, Ref } from '@git-averse/domain';
import { EventBus, ok, type AsyncResult, type CallOptions } from '@git-averse/kernel';

import type { RepositorySession } from '../session/index.js';

import { isCircuitOpen } from './circuit-breaker.js';
import type { HostedCiStatus, HostedPullRequest } from './ports.js';
import type { RemoteMatcher } from './remote-matcher.js';
import { sameRepo } from './remote-url.js';
import type { DefaultTrackerService, IssueLink } from './trackers.js';

/** One pull request placed on a remote branch (`remote/branch`). */
export interface PrBranchEntry {
  readonly remote: string;
  readonly branch: string;
  readonly pullRequest: HostedPullRequest;
}

/** What the provider decorates with. */
export interface PrDecorationSnapshot {
  readonly providerId: string;
  readonly entries: readonly PrBranchEntry[];
  /** CI status by commit sha. */
  readonly ci: Readonly<Record<string, HostedCiStatus>>;
  /** Branch → issue links (local short names). */
  readonly issueLinks: Readonly<Record<string, IssueLink>>;
  /** Some data could not be loaded (CI of some heads, merged PRs). */
  readonly partial: boolean;
}

/** Events of {@link PrDecorationProvider}. */
export interface PrDecorationEvents {
  'decorations.changed': { readonly entries: number };
}

const emptySnapshot: PrDecorationSnapshot = {
  providerId: '',
  entries: [],
  ci: {},
  issueLinks: {},
  partial: false,
};

function rank(pr: HostedPullRequest): number {
  return pr.state === 'open' ? 2 : pr.state === 'merged' ? 1 : 0;
}

/** Badges for PRs, CI and issues on branch labels (a `DecorationProvider`). */
export class PrDecorationProvider implements DecorationProvider {
  readonly events = new EventBus<PrDecorationEvents>();
  #snapshot: PrDecorationSnapshot = emptySnapshot;
  #byRemoteBranch = new Map<string, HostedPullRequest>();

  /** The current snapshot. */
  get snapshot(): PrDecorationSnapshot {
    return this.#snapshot;
  }

  /** Replaces the snapshot and emits `decorations.changed` (the graph re-labels). */
  update(snapshot: PrDecorationSnapshot): void {
    const map = new Map<string, HostedPullRequest>();
    for (const e of snapshot.entries) {
      const key = `${e.remote}/${e.branch}`;
      const prev = map.get(key);
      if (
        prev === undefined ||
        rank(e.pullRequest) > rank(prev) ||
        (rank(e.pullRequest) === rank(prev) && e.pullRequest.updatedAt > prev.updatedAt)
      ) {
        map.set(key, e.pullRequest);
      }
    }
    this.#snapshot = snapshot;
    this.#byRemoteBranch = map;
    try {
      this.events.emit('decorations.changed', { entries: snapshot.entries.length });
    } catch {
      // A failing listener must not undo the update; listeners report their own defects.
    }
  }

  /** Drops every decoration (account disconnected, repository closed). */
  clear(): void {
    this.update(emptySnapshot);
  }

  decorationsFor(ref: Ref): readonly Decoration[] {
    const name: string = ref.name;
    let pr: HostedPullRequest | undefined;
    let localBranch: string | undefined;
    if (name.startsWith('refs/remotes/')) {
      pr = this.#byRemoteBranch.get(name.slice('refs/remotes/'.length));
    } else if (name.startsWith('refs/heads/')) {
      localBranch = name.slice('refs/heads/'.length);
      const upstream: string | undefined = ref.upstream;
      if (upstream?.startsWith('refs/remotes/') === true) {
        pr = this.#byRemoteBranch.get(upstream.slice('refs/remotes/'.length));
      }
    } else {
      return [];
    }
    const out: Decoration[] = [];
    if (pr !== undefined) out.push(prDecoration(pr, this.#snapshot.providerId));
    // CI of the ref's own commit (an open PR's head is the same commit when it is current).
    const ci = Object.prototype.hasOwnProperty.call(this.#snapshot.ci, ref.oid)
      ? this.#snapshot.ci[ref.oid]
      : undefined;
    if (ci !== undefined && ci.state !== 'none') {
      out.push({
        kind: 'ci',
        text: ci.state,
        data: { state: ci.state, sha: ci.sha, ...(ci.url === null ? {} : { url: ci.url }) },
      });
    }
    if (
      localBranch !== undefined &&
      Object.prototype.hasOwnProperty.call(this.#snapshot.issueLinks, localBranch)
    ) {
      const link = this.#snapshot.issueLinks[localBranch];
      if (link !== undefined) {
        out.push({
          kind: 'issue',
          text: link.key,
          data: { number: link.number, url: link.webUrl, provider: link.providerId },
        });
      }
    }
    return out;
  }
}

function prDecoration(pr: HostedPullRequest, providerId: string): Decoration {
  const text = `#${String(pr.number)}`;
  if (pr.state === 'merged') {
    return {
      kind: 'mergedPr',
      text,
      data: { number: pr.number, url: pr.webUrl, provider: providerId },
    };
  }
  return {
    kind: 'pr',
    text,
    data: {
      number: pr.number,
      url: pr.webUrl,
      state: pr.state,
      draft: pr.draft,
      review: pr.reviewState,
      provider: providerId,
    },
  };
}

/** Dependencies of {@link PrDecorationLoader}. */
export interface PrDecorationLoaderDeps {
  readonly matcher: Pick<RemoteMatcher, 'primary' | 'match'>;
  readonly trackers?: Pick<DefaultTrackerService, 'links'>;
  /** Open PRs whose CI is fetched (default 20). */
  readonly maxCiLookups?: number;
  /** Merged PRs loaded for the merged pill (default 30; 0 disables). */
  readonly mergedLimit?: number;
}

/** Loads decoration snapshots for a repository. */
export class PrDecorationLoader {
  readonly #deps: PrDecorationLoaderDeps;

  constructor(deps: PrDecorationLoaderDeps) {
    this.#deps = deps;
  }

  /**
   * Builds the snapshot. Open PRs are required; merged PRs, CI and issue links are best
   * effort (`partial` tells). Stops querying CI once the provider's circuit opens.
   *
   * @returns Err with `NotFound` (no hosted remote) and the provider's errors for open PRs.
   */
  async load(session: RepositorySession, o?: CallOptions): AsyncResult<PrDecorationSnapshot> {
    const primary = await this.#deps.matcher.primary(session, undefined, o);
    if (!primary.ok) return primary;
    const base = primary.value;
    const hosted = await this.#deps.matcher.match(session, o);
    if (!hosted.ok) return hosted;
    const open = await base.provider.pullRequests.list(
      base.repo,
      { state: 'open', perPage: 100 },
      o,
    );
    if (!open.ok) return open;
    let partial = false;
    const prs: HostedPullRequest[] = [...open.value.items];
    const mergedLimit = this.#deps.mergedLimit ?? 30;
    if (mergedLimit > 0) {
      const merged = await base.provider.pullRequests.list(
        base.repo,
        { state: 'merged', perPage: Math.min(100, mergedLimit) },
        o,
      );
      if (merged.ok) prs.push(...merged.value.items.slice(0, mergedLimit));
      else partial = true;
    }
    const entries: PrBranchEntry[] = [];
    for (const pr of prs) {
      const headRepo = pr.head.repo;
      if (headRepo === null) continue;
      for (const r of hosted.value) {
        if (sameRepo(r.repo, headRepo))
          entries.push({ remote: r.remote, branch: pr.head.ref, pullRequest: pr });
      }
    }
    const ci: Record<string, HostedCiStatus> = {};
    const max = this.#deps.maxCiLookups ?? 20;
    for (const pr of open.value.items.slice(0, max)) {
      if (o?.signal?.aborted === true) {
        partial = true;
        break;
      }
      if (Object.prototype.hasOwnProperty.call(ci, pr.head.sha)) continue;
      const status = await base.provider.ciStatus(base.repo, pr.head.sha, o);
      if (status.ok) {
        ci[pr.head.sha] = status.value;
        continue;
      }
      partial = true;
      if (isCircuitOpen(status.error) || status.error.code === 'Cancelled') break;
    }
    let issueLinks: Readonly<Record<string, IssueLink>> = {};
    if (this.#deps.trackers !== undefined) {
      const links = await this.#deps.trackers.links(session.id, o);
      if (links.ok) issueLinks = links.value;
      else partial = true;
    }
    return ok({ providerId: base.providerId, entries, ci, issueLinks, partial });
  }
}
