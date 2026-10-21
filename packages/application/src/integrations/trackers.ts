/**
 * `DefaultTrackerService`: the issue tracker of each repository (F-125: per repository or for all
 * repositories) and the branch → issue links that "branch from issue" records (F-124: the
 * tracker icon on a branch label).
 */
import { z } from 'zod';

import { ok, type AsyncResult, type CallOptions, type Result } from '@git-averse/kernel';
import type { DocumentStorePort } from '@git-averse/ports';

import { loadDocument, updateDocument } from './internal/documents.js';
import { integrationFail } from './internal/support.js';

/** Name of the trackers document. */
export const trackersDocumentName = 'integrations/trackers';

/** Most branch links kept per repository (the oldest are dropped). */
export const maxIssueLinksPerRepo = 2000;

/**
 * Where a repository's issues live: `remote` (the hosted repository behind a git remote,
 * default the primary one), `repository` (another hosted repository), or `none`.
 */
export type IssueTrackerConfig =
  | { readonly kind: 'remote'; readonly remote?: string }
  | {
      readonly kind: 'repository';
      readonly providerId: string;
      readonly host: string;
      readonly owner: string;
      readonly name: string;
    }
  | { readonly kind: 'none' };

/** Which setting decided a repository's tracker. */
export type IssueTrackerSource = 'repository' | 'global' | 'default';

/** An issue a branch was created from. */
export interface IssueLink {
  readonly providerId: string;
  readonly host: string;
  readonly owner: string;
  readonly name: string;
  readonly number: number;
  readonly key: string;
  readonly title: string;
  readonly webUrl: string;
}

const nameRule = z.string().min(1).max(512);
const configSchema = z.discriminatedUnion('kind', [
  z.object({ kind: z.literal('remote'), remote: nameRule.optional() }).strict(),
  z
    .object({
      kind: z.literal('repository'),
      providerId: nameRule,
      host: nameRule,
      owner: nameRule,
      name: nameRule,
    })
    .strict(),
  z.object({ kind: z.literal('none') }).strict(),
]);

const linkSchema = z
  .object({
    providerId: nameRule,
    host: nameRule,
    owner: nameRule,
    name: nameRule,
    number: z.number().int().nonnegative(),
    key: z.string().max(512),
    title: z.string().max(4096),
    webUrl: z.string().max(4096),
  })
  .strict();

/**
 * The stored document. Maps are entry lists, not objects: repository ids and branch names are
 * arbitrary strings (`__proto__` is a valid branch name) and must never become object keys.
 */
interface TrackersDoc {
  readonly version: 1;
  readonly global: IssueTrackerConfig | null;
  readonly repos: readonly (readonly [string, IssueTrackerConfig])[];
  readonly links: readonly {
    readonly repoId: string;
    readonly branch: string;
    readonly link: IssueLink;
  }[];
}

const docSchema: z.ZodType<TrackersDoc, z.ZodTypeDef, unknown> = z
  .object({
    version: z.literal(1),
    global: configSchema.nullable(),
    repos: z.array(z.tuple([z.string(), configSchema])),
    links: z.array(
      z.object({ repoId: z.string(), branch: z.string().min(1), link: linkSchema }).strict(),
    ),
  })
  .transform((d) => ({
    version: d.version,
    global: d.global === null ? null : toConfig(d.global),
    repos: d.repos.map(([k, v]): readonly [string, IssueTrackerConfig] => [k, toConfig(v)]),
    links: d.links,
  }));

const emptyDoc = (): TrackersDoc => ({ version: 1, global: null, repos: [], links: [] });

function toConfig(c: z.infer<typeof configSchema>): IssueTrackerConfig {
  switch (c.kind) {
    case 'remote':
      return c.remote === undefined ? { kind: 'remote' } : { kind: 'remote', remote: c.remote };
    case 'repository':
      return { ...c };
    case 'none':
      return { kind: 'none' };
  }
}

function validate(config: IssueTrackerConfig): Result<IssueTrackerConfig> {
  const r = configSchema.safeParse(config);
  if (!r.success) {
    return integrationFail('InvalidArgument', 'tracker.invalid', 'Invalid issue tracker setting.');
  }
  return ok(toConfig(r.data));
}

/** Per-repository issue tracker settings and branch → issue links. */
export class DefaultTrackerService {
  readonly #store: DocumentStorePort;

  constructor(deps: { readonly store: DocumentStorePort }) {
    this.#store = deps.store;
  }

  /** The tracker of `repoId`: its own setting, else the global one, else the primary remote. */
  async get(
    repoId: string,
    o?: CallOptions,
  ): AsyncResult<{ readonly config: IssueTrackerConfig; readonly source: IssueTrackerSource }> {
    const d = await this.#load(o);
    if (!d.ok) return d;
    const mine = d.value.repos.find(([k]) => k === repoId);
    if (mine !== undefined) return ok({ config: mine[1], source: 'repository' });
    if (d.value.global !== null) return ok({ config: d.value.global, source: 'global' });
    return ok({ config: { kind: 'remote' }, source: 'default' });
  }

  /**
   * Sets the tracker of one repository, or of all (`'all'`: the global setting, and every
   * per-repository setting is removed so it applies everywhere).
   *
   * @returns Err with `InvalidArgument` for a malformed setting.
   */
  async set(
    scope: { readonly repoId: string } | 'all',
    config: IssueTrackerConfig,
    o?: CallOptions,
  ): AsyncResult<void> {
    const v = validate(config);
    if (!v.ok) return v;
    return this.#update((doc) => {
      if (scope === 'all') return { ...doc, global: v.value, repos: [] };
      return {
        ...doc,
        repos: [...doc.repos.filter(([k]) => k !== scope.repoId), [scope.repoId, v.value] as const],
      };
    }, o);
  }

  /** Removes the repository's own setting (the global or default one applies again). */
  clear(repoId: string, o?: CallOptions): AsyncResult<void> {
    return this.#update((doc) => ({ ...doc, repos: doc.repos.filter(([k]) => k !== repoId) }), o);
  }

  /** Records that `branch` (short name) was created from `link`. */
  link(repoId: string, branch: string, link: IssueLink, o?: CallOptions): AsyncResult<void> {
    const v = linkSchema.safeParse(link);
    if (!v.success || branch.length === 0) {
      return Promise.resolve(
        integrationFail('InvalidArgument', 'tracker.invalidLink', 'Invalid issue link.'),
      );
    }
    return this.#update((doc) => {
      const others = doc.links.filter((l) => !(l.repoId === repoId && l.branch === branch));
      const mine = others.filter((l) => l.repoId === repoId);
      const drop = new Set(mine.slice(0, Math.max(0, mine.length + 1 - maxIssueLinksPerRepo)));
      return {
        ...doc,
        links: [...others.filter((l) => !drop.has(l)), { repoId, branch, link: v.data }],
      };
    }, o);
  }

  /** Forgets the link of `branch` (after the branch was deleted). */
  unlink(repoId: string, branch: string, o?: CallOptions): AsyncResult<void> {
    return this.#update(
      (doc) => ({
        ...doc,
        links: doc.links.filter((l) => !(l.repoId === repoId && l.branch === branch)),
      }),
      o,
    );
  }

  /** Branch → issue links of a repository. */
  async links(repoId: string, o?: CallOptions): AsyncResult<Readonly<Record<string, IssueLink>>> {
    const d = await this.#load(o);
    if (!d.ok) return d;
    // `fromEntries` defines own data properties, so any branch name is a safe key.
    return ok(
      Object.fromEntries(
        d.value.links.filter((l) => l.repoId === repoId).map((l) => [l.branch, l.link]),
      ),
    );
  }

  async #load(o?: CallOptions): AsyncResult<TrackersDoc> {
    const r = await loadDocument(this.#store, trackersDocumentName, docSchema, emptyDoc, o);
    return r.ok ? ok(r.value.value) : r;
  }

  #update(fn: (doc: TrackersDoc) => TrackersDoc, o?: CallOptions): AsyncResult<void> {
    return updateDocument(
      this.#store,
      trackersDocumentName,
      docSchema,
      emptyDoc,
      (doc) => ok({ next: fn(doc), result: undefined }),
      o,
    );
  }
}
