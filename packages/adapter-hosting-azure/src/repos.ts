/** Repository, fork and repository-creation operations of the Azure DevOps provider. */
import {
  AppError,
  err,
  ok,
  type AsyncResult,
  type CallOptions,
  type Result,
} from '@git-averse/kernel';

import { badResponse, invalid, sliceByCursor, type AzureApi } from './api.js';
import type {
  HostedForkSpec,
  HostedPage,
  HostedPageQuery,
  HostedRepo,
  HostedRepoId,
  HostedRepoQuery,
  HostedRepoSpec,
  HostingProviderPort,
} from './hosting-types.js';
import { obj, str, type JsonObject } from './json.js';
import { mapRepo } from './mappers.js';
import { repoApiUrl, splitOwner, trimBase, type AzureLocation } from './remote-path.js';

const zeroOid = '0'.repeat(40);
/** Organisations enumerated when a listing names no owner. */
const maxOrganizations = 50;
const forbiddenNameChars = /[\\/:*?"<>|;#$*{},+=[\]]/;

/**
 * Validates a repository name against Azure's rules: not empty, no reserved characters, no
 * leading or trailing space or period, at most 64 characters, not `.`/`..`.
 */
export function validateRepoName(name: string): AppError | undefined {
  const bad =
    name.trim() === '' ||
    name.length > 64 ||
    forbiddenNameChars.test(name) ||
    /^[\s.]|[\s.]$/.test(name) ||
    // eslint-disable-next-line no-control-regex -- control characters are not allowed in names
    /[\u0000-\u001f]/.test(name);
  return bad
    ? invalid('hosting.azure.repoName', 'The repository name is not valid on Azure DevOps.', {
        name,
      })
    : undefined;
}

/** Implements the repository half of `HostingProviderPort`. */
export function repoApi(
  api: AzureApi,
): Pick<HostingProviderPort, 'repos' | 'repo' | 'forks' | 'createRepo'> {
  const mapAll = (values: readonly JsonObject[], org: string): HostedRepo[] => {
    const out: HostedRepo[] = [];
    for (const j of values) {
      const r = mapRepo(j, org, api.env);
      if (r !== undefined) out.push(r);
    }
    return out;
  };

  /** Organisations (collections) the user belongs to; cloud: accounts API, server: collections. */
  const organizations = async (c: CallOptions): AsyncResult<readonly string[]> => {
    const me = await api.connection(api.root, c);
    if (!me.ok) return me;
    if (api.cloud) {
      const r = await api.values(
        {
          method: 'GET',
          url: 'https://app.vssps.visualstudio.com/_apis/accounts',
          query: { memberId: me.value.userId },
        },
        c,
      );
      if (!r.ok) return r;
      return ok(
        r.value
          .map((a) => str(a, 'accountName'))
          .filter((n): n is string => n !== undefined)
          .slice(0, maxOrganizations),
      );
    }
    const r = await api.values({ method: 'GET', url: `${api.root}/_apis/projectCollections` }, c);
    if (!r.ok) return r;
    return ok(
      r.value
        .map((a) => str(a, 'name'))
        .filter((n): n is string => n !== undefined)
        .slice(0, maxOrganizations),
    );
  };

  const repos = (query: HostedRepoQuery, o?: CallOptions): AsyncResult<HostedPage<HostedRepo>> =>
    api.scope(o, async (c) => {
      const owner = query.owner?.trim();
      let all: HostedRepo[] = [];
      if (owner !== undefined && owner !== '') {
        const parts = owner.split('/');
        if (parts.length > 2 || parts.some((p) => p.trim() === '')) {
          return err(
            invalid(
              'hosting.azure.owner',
              'The owner must be "<organization>" or "<organization>/<project>".',
              { owner },
            ),
          );
        }
        const [org, project] = parts as [string, string?]; // Invariant: 1 or 2 non-empty parts.
        const base = `${api.root}/${encodeURIComponent(org)}`;
        const url =
          project === undefined
            ? `${base}/_apis/git/repositories`
            : `${base}/${encodeURIComponent(project)}/_apis/git/repositories`;
        const r = await api.values({ method: 'GET', url }, c);
        if (!r.ok) return r;
        all = mapAll(r.value, org);
      } else {
        const orgs = await organizations(c);
        if (!orgs.ok) return orgs;
        for (const org of orgs.value) {
          const r = await api.values(
            { method: 'GET', url: `${api.root}/${encodeURIComponent(org)}/_apis/git/repositories` },
            c,
          );
          if (!r.ok) {
            // An organisation the token cannot read (other tenant, narrow scope) is skipped.
            if (r.error.code === 'AuthFailed' || r.error.code === 'NotFound') continue;
            return r;
          }
          all.push(...mapAll(r.value, org));
        }
      }
      const needle = query.search?.trim().toLowerCase();
      if (needle !== undefined && needle !== '') {
        all = all.filter((r) => r.id.name.toLowerCase().includes(needle));
      }
      all.sort((a, b) =>
        `${a.id.owner}/${a.id.name}`
          .toLowerCase()
          .localeCompare(`${b.id.owner}/${b.id.name}`.toLowerCase()),
      );
      return sliceByCursor(all, query);
    });

  const fetchRepo = async (loc: AzureLocation, c: CallOptions): AsyncResult<HostedRepo> => {
    const r = await api.object({ method: 'GET', url: repoApiUrl(loc) }, c);
    if (!r.ok) return r;
    const repo = mapRepo(r.value, loc.org, api.env);
    return repo === undefined ? err(badResponse('repository')) : ok(repo);
  };

  const repo = (id: HostedRepoId, o?: CallOptions): AsyncResult<HostedRepo> =>
    api.scope(o, async (c) => {
      const loc = api.loc(id);
      return loc.ok ? fetchRepo(loc.value, c) : loc;
    });

  const forkList = (
    id: HostedRepoId,
    page: HostedPageQuery = {},
    o?: CallOptions,
  ): AsyncResult<HostedPage<HostedRepo>> =>
    api.scope(o, async (c) => {
      const loc = api.loc(id);
      if (!loc.ok) return loc;
      const conn = await api.connection(loc.value.collectionUrl, c);
      if (!conn.ok) return conn;
      const cid = conn.value.instanceId;
      const r = await api.values(
        { method: 'GET', url: `${repoApiUrl(loc.value)}/forks/${encodeURIComponent(cid)}` },
        c,
      );
      if (!r.ok) return r;
      return sliceByCursor(mapAll(r.value, loc.value.org), page);
    });

  /** Target project of a fork or new repository: `<org>/<project>` or `<project>` of the same org. */
  const targetProject = (
    owner: string | undefined,
    org: string,
    fallback: string | undefined,
  ): Result<string> => {
    if (owner === undefined || owner.trim() === '') {
      return fallback === undefined
        ? err(
            invalid(
              'hosting.azure.owner',
              'Azure DevOps repositories live in a project; name it as "<organization>/<project>".',
            ),
          )
        : ok(fallback);
    }
    const split = splitOwner(owner);
    if (split !== undefined) {
      return split.org.toLowerCase() === org.toLowerCase()
        ? ok(split.project)
        : err(
            invalid('hosting.azure.crossOrg', 'A fork must stay in the same organization.', {
              owner,
            }),
          );
    }
    return owner.includes('/')
      ? err(
          invalid(
            'hosting.azure.owner',
            'The owner must be "<organization>/<project>" or a project name.',
            { owner },
          ),
        )
      : ok(owner);
  };

  const forkCreate = (
    id: HostedRepoId,
    spec: HostedForkSpec,
    o?: CallOptions,
  ): AsyncResult<HostedRepo> =>
    api.scope(o, async (c) => {
      const loc = api.loc(id);
      if (!loc.ok) return loc;
      const name = spec.name ?? loc.value.repo;
      const nameError = validateRepoName(name);
      if (nameError !== undefined) return err(nameError);
      const project = targetProject(spec.owner, loc.value.org, loc.value.project);
      if (!project.ok) return project;
      const src = await api.object({ method: 'GET', url: repoApiUrl(loc.value) }, c);
      if (!src.ok) return src;
      const srcId = str(src.value, 'id');
      const srcProjectId = str(obj(src.value, 'project'), 'id');
      if (srcId === undefined) return err(badResponse('repository'));
      const pid = await api.projectId(loc.value.collectionUrl, project.value, c);
      if (!pid.ok) return pid;
      const r = await api.object(
        {
          method: 'POST',
          url: `${loc.value.collectionUrl}/_apis/git/repositories`,
          json: {
            name,
            project: { id: pid.value },
            parentRepository: {
              id: srcId,
              ...(srcProjectId === undefined ? {} : { project: { id: srcProjectId } }),
            },
          },
          idempotent: false,
        },
        c,
      );
      if (!r.ok) return r;
      const created = mapRepo(r.value, loc.value.org, api.env);
      return created === undefined ? err(badResponse('repository')) : ok(created);
    });

  const createRepo = (spec: HostedRepoSpec, o?: CallOptions): AsyncResult<HostedRepo> =>
    api.scope(o, async (c) => {
      const nameError = validateRepoName(spec.name);
      if (nameError !== undefined) return err(nameError);
      const split = spec.owner === undefined ? undefined : splitOwner(spec.owner);
      if (split === undefined) {
        return err(
          invalid(
            'hosting.azure.owner',
            'Creating a repository needs an owner of the form "<organization>/<project>".',
            { owner: spec.owner ?? '' },
          ),
        );
      }
      const loc: AzureLocation = {
        collectionUrl: `${trimBase(api.root)}/${encodeURIComponent(split.org)}`,
        org: split.org,
        project: split.project,
        repo: spec.name,
      };
      const pid = await api.projectId(loc.collectionUrl, split.project, c);
      if (!pid.ok) return pid;
      // Azure repositories have no description or visibility of their own (the project decides).
      const made = await api.object(
        {
          method: 'POST',
          url: `${loc.collectionUrl}/${encodeURIComponent(split.project)}/_apis/git/repositories`,
          json: { name: spec.name, project: { id: pid.value } },
          idempotent: false,
        },
        c,
      );
      if (!made.ok) return made;
      const repoId = str(made.value, 'id');
      if (repoId === undefined) return err(badResponse('repository'));
      if (spec.initialize === true) {
        const readme = `# ${spec.name}\n${spec.description === undefined || spec.description === '' ? '' : `\n${spec.description}\n`}`;
        const pushed = await api.object(
          {
            method: 'POST',
            url: `${repoApiUrl({ ...loc, repo: repoId })}/pushes`,
            json: {
              refUpdates: [{ name: 'refs/heads/main', oldObjectId: zeroOid }],
              commits: [
                {
                  comment: 'Initial commit',
                  changes: [
                    {
                      changeType: 'add',
                      item: { path: '/README.md' },
                      newContent: { content: readme, contentType: 'rawtext' },
                    },
                  ],
                },
              ],
            },
            idempotent: false,
          },
          c,
        );
        if (!pushed.ok) {
          // Roll back: a half-initialised repository the caller never saw would be orphaned.
          const undo = await api.send({
            method: 'DELETE',
            url: repoApiUrl({ ...loc, repo: repoId }),
          });
          return err(
            AppError.create({
              code: pushed.error.code,
              retryable: pushed.error.retryable,
              message: pushed.error.message,
              details: { ...pushed.error.details, rolledBack: undo.ok },
            }),
          );
        }
      }
      return fetchRepo({ ...loc, repo: repoId }, c);
    });

  return { repos, repo, forks: { list: forkList, create: forkCreate }, createRepo };
}
