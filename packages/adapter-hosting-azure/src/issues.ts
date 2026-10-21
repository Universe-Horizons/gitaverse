/**
 * Issue operations of the Azure DevOps provider, backed by Azure Boards work items: WIQL for
 * listing, the work item batch API for details, JSON Patch for create and update.
 *
 * Mapping: issue number = work item id; state from the work item's state category; labels =
 * `System.Tags`; one assignee (`System.AssignedTo`); the description is rich text (HTML) on the
 * wire and plain text in the port.
 */
import { err, ok, type AsyncResult, type CallOptions, type Result } from '@git-averse/kernel';

import {
  badResponse,
  clampPerPage,
  decodeSkip,
  encodeSkip,
  invalid,
  notFound,
  precondition,
  type AzureApi,
} from './api.js';
import type {
  HostedIssue,
  HostedIssuePatch,
  HostedIssueQuery,
  HostedIssueSpec,
  HostedPage,
  HostedRepoId,
  HostingProviderPort,
} from './hosting-types.js';
import { num, objects, str, textToHtml, type JsonObject } from './json.js';
import { mapWorkItem } from './mappers.js';
import { projectUrl, type AzureLocation } from './remote-path.js';

/** Work item types tried, in order, when creating an issue (Basic, Agile, Scrum, CMMI). */
export const preferredIssueTypes = [
  'Issue',
  'User Story',
  'Product Backlog Item',
  'Requirement',
] as const;
const maxTitle = 255;
const maxBatch = 200;
const jsonPatch = 'application/json-patch+json';

/** Escapes a WIQL string literal (single quotes double up). */
export function wiqlString(s: string): string {
  return `'${s.replace(/'/g, "''")}'`;
}

/** The WIQL for an issue listing; every user-supplied value is a quoted literal. */
export function buildWiql(q: HostedIssueQuery): string {
  const where = ['[System.TeamProject] = @project'];
  switch (q.state ?? 'open') {
    case 'open':
      where.push("[System.StateCategory] IN ('Proposed', 'InProgress')");
      break;
    case 'closed':
      where.push("[System.StateCategory] IN ('Resolved', 'Completed', 'Removed')");
      break;
    case 'all':
      break;
  }
  const who = (field: string, value: string): string =>
    value.toLowerCase() === '@me' ? `${field} = @Me` : `${field} = ${wiqlString(value)}`;
  if (q.assignee !== undefined) where.push(who('[System.AssignedTo]', q.assignee));
  if (q.author !== undefined) where.push(who('[System.CreatedBy]', q.author));
  for (const label of q.labels ?? []) where.push(`[System.Tags] CONTAINS ${wiqlString(label)}`);
  if (q.search !== undefined && q.search.trim() !== '') {
    where.push(`[System.Title] CONTAINS ${wiqlString(q.search.trim())}`);
  }
  return `SELECT [System.Id] FROM WorkItems WHERE ${where.join(' AND ')} ORDER BY [System.ChangedDate] DESC`;
}

/** Implements `HostingProviderPort['issues']`. */
export function issueApi(api: AzureApi): HostingProviderPort['issues'] {
  const typeCache = new Map<string, string>();

  const fetchItem = async (
    loc: AzureLocation,
    n: number,
    c: CallOptions,
  ): AsyncResult<JsonObject> => {
    const r = await api.object(
      { method: 'GET', url: `${projectUrl(loc)}/_apis/wit/workitems/${n}` },
      c,
    );
    if (!r.ok) return r;
    // A work item id is collection-wide; one of another project is "not found" here.
    return mapWorkItem(r.value, loc) === undefined ? err(notFound(`work item ${n}`)) : ok(r.value);
  };

  const asIssue = (json: JsonObject, loc: AzureLocation): Result<HostedIssue> => {
    const issue = mapWorkItem(json, loc);
    return issue === undefined ? err(badResponse('work item')) : ok(issue);
  };

  const issueType = async (loc: AzureLocation, c: CallOptions): AsyncResult<string> => {
    const key = `${loc.collectionUrl}/${loc.project}`.toLowerCase();
    const cached = typeCache.get(key);
    if (cached !== undefined) return ok(cached);
    const r = await api.object(
      { method: 'GET', url: `${projectUrl(loc)}/_apis/wit/workitemtypes` },
      c,
    );
    if (!r.ok) return r;
    const names = objects(r.value, 'value').map((t) => str(t, 'name'));
    const chosen = preferredIssueTypes.find((p) => names.includes(p));
    if (chosen === undefined) {
      return err(
        precondition(
          'noIssueType',
          'The project has no work item type that can be used as an issue.',
        ),
      );
    }
    if (typeCache.size > 64) typeCache.clear();
    typeCache.set(key, chosen);
    return ok(chosen);
  };

  /** The state name to use when closing (`Completed`/`Resolved`) or reopening (`Proposed`). */
  const stateFor = async (
    loc: AzureLocation,
    type: string,
    target: 'open' | 'closed',
    c: CallOptions,
  ): AsyncResult<string> => {
    const r = await api.object(
      {
        method: 'GET',
        url: `${projectUrl(loc)}/_apis/wit/workitemtypes/${encodeURIComponent(type)}/states`,
      },
      c,
    );
    if (!r.ok) return r;
    const states = objects(r.value, 'value');
    const order = target === 'closed' ? ['Completed', 'Resolved'] : ['Proposed', 'InProgress'];
    for (const category of order) {
      const hit = states.find((s) => str(s, 'category') === category);
      const name = str(hit, 'name');
      if (name !== undefined) return ok(name);
    }
    return err(
      precondition(
        'noState',
        `The work item type has no ${target === 'closed' ? 'closing' : 'opening'} state.`,
        { type },
      ),
    );
  };

  const assigneeOf = (
    assignees: readonly string[] | undefined,
  ): { ok: true; value: string | undefined } | { ok: false } =>
    assignees === undefined
      ? { ok: true, value: undefined }
      : assignees.length <= 1
        ? { ok: true, value: assignees[0] ?? '' }
        : { ok: false };

  const tooManyAssignees = (): Result<never> =>
    err(invalid('hosting.azure.assignees', 'An Azure DevOps work item has exactly one assignee.'));

  const list = (
    repo: HostedRepoId,
    query: HostedIssueQuery,
    o?: CallOptions,
  ): AsyncResult<HostedPage<HostedIssue>> =>
    api.scope(o, async (c) => {
      const loc = api.loc(repo);
      if (!loc.ok) return loc;
      const skip = decodeSkip(query.cursor);
      if (!skip.ok) return skip;
      const perPage = clampPerPage(query.perPage);
      const q = await api.object(
        {
          method: 'POST',
          url: `${projectUrl(loc.value)}/_apis/wit/wiql`,
          query: { $top: skip.value + perPage + 1 },
          json: { query: buildWiql(query) },
          idempotent: true, // a read, despite the verb
        },
        c,
      );
      if (!q.ok) return q;
      const ids = objects(q.value, 'workItems')
        .map((w) => num(w, 'id'))
        .filter((id): id is number => id !== undefined);
      const pageIds = ids.slice(skip.value, skip.value + perPage);
      const nextCursor =
        ids.length > skip.value + perPage ? encodeSkip(skip.value + perPage) : null;
      const items: HostedIssue[] = [];
      for (let i = 0; i < pageIds.length; i += maxBatch) {
        const chunk = pageIds.slice(i, i + maxBatch);
        const b = await api.object(
          {
            method: 'POST',
            url: `${loc.value.collectionUrl}/_apis/wit/workitemsbatch`,
            json: { ids: chunk },
            idempotent: true,
          },
          c,
        );
        if (!b.ok) return b;
        const byId = new Map<number, HostedIssue>();
        for (const w of objects(b.value, 'value')) {
          const issue = mapWorkItem(w, loc.value);
          if (issue !== undefined) byId.set(issue.number, issue);
        }
        for (const id of chunk) {
          const issue = byId.get(id);
          if (issue !== undefined) items.push(issue);
        }
      }
      return ok({ items, nextCursor });
    });

  const get = (repo: HostedRepoId, number: number, o?: CallOptions): AsyncResult<HostedIssue> =>
    api.scope<HostedIssue>(o, async (c) => {
      const loc = api.loc(repo);
      if (!loc.ok) return loc;
      if (!Number.isInteger(number) || number <= 0)
        return err(
          invalid('hosting.azure.issueNumber', 'An issue number must be a positive integer.'),
        );
      const item = await fetchItem(loc.value, number, c);
      return item.ok ? asIssue(item.value, loc.value) : item;
    });

  const create = (
    repo: HostedRepoId,
    spec: HostedIssueSpec,
    o?: CallOptions,
  ): AsyncResult<HostedIssue> =>
    api.scope<HostedIssue>(o, async (c) => {
      const loc = api.loc(repo);
      if (!loc.ok) return loc;
      const title = spec.title.trim();
      if (title === '') return err(invalid('hosting.azure.title', 'An issue needs a title.'));
      if (title.length > maxTitle)
        return err(
          invalid('hosting.azure.titleLength', 'An issue title is at most 255 characters.', {
            length: title.length,
          }),
        );
      const assignee = assigneeOf(spec.assignees);
      if (!assignee.ok) return tooManyAssignees();
      const type = await issueType(loc.value, c);
      if (!type.ok) return type;
      const ops: { op: 'add'; path: string; value: string }[] = [
        { op: 'add', path: '/fields/System.Title', value: title },
      ];
      if (spec.body !== '')
        ops.push({ op: 'add', path: '/fields/System.Description', value: textToHtml(spec.body) });
      if (spec.labels.length > 0)
        ops.push({ op: 'add', path: '/fields/System.Tags', value: spec.labels.join('; ') });
      if (assignee.value !== undefined && assignee.value !== '')
        ops.push({ op: 'add', path: '/fields/System.AssignedTo', value: assignee.value });
      const r = await api.object(
        {
          method: 'POST',
          url: `${projectUrl(loc.value)}/_apis/wit/workitems/$${encodeURIComponent(type.value)}`,
          json: ops,
          contentType: jsonPatch,
          idempotent: false,
        },
        c,
      );
      return r.ok ? asIssue(r.value, loc.value) : r;
    });

  const update = (
    repo: HostedRepoId,
    number: number,
    patch: HostedIssuePatch,
    o?: CallOptions,
  ): AsyncResult<HostedIssue> =>
    api.scope<HostedIssue>(o, async (c) => {
      const loc = api.loc(repo);
      if (!loc.ok) return loc;
      if (!Number.isInteger(number) || number <= 0)
        return err(
          invalid('hosting.azure.issueNumber', 'An issue number must be a positive integer.'),
        );
      if (
        patch.title !== undefined &&
        (patch.title.trim() === '' || patch.title.trim().length > maxTitle)
      ) {
        return err(invalid('hosting.azure.title', 'An issue title must have 1 to 255 characters.'));
      }
      const assignee = assigneeOf(patch.assignees);
      if (!assignee.ok) return tooManyAssignees();
      const current = await fetchItem(loc.value, number, c);
      if (!current.ok) return current;
      const ops: { op: 'add'; path: string; value: string }[] = [];
      const set = (field: string, value: string): void => {
        ops.push({ op: 'add', path: `/fields/${field}`, value });
      };
      if (patch.title !== undefined) set('System.Title', patch.title.trim());
      if (patch.body !== undefined) set('System.Description', textToHtml(patch.body));
      if (patch.labels !== undefined) set('System.Tags', patch.labels.join('; '));
      if (assignee.value !== undefined) set('System.AssignedTo', assignee.value);
      if (patch.state !== undefined) {
        const existing = mapWorkItem(current.value, loc.value);
        if (existing?.state !== patch.state) {
          const fields = current.value['fields'] as JsonObject | undefined; // Invariant: fetchItem validated `fields`.
          const type = str(fields, 'System.WorkItemType') ?? 'Issue';
          const state = await stateFor(loc.value, type, patch.state, c);
          if (!state.ok) return state;
          set('System.State', state.value);
        }
      }
      if (ops.length === 0) return asIssue(current.value, loc.value);
      const r = await api.object(
        {
          method: 'PATCH',
          url: `${projectUrl(loc.value)}/_apis/wit/workitems/${number}`,
          json: ops,
          contentType: jsonPatch,
          idempotent: true, // `add` of a field value is repeatable
        },
        c,
      );
      return r.ok ? asIssue(r.value, loc.value) : r;
    });

  return { list, get, create, update };
}
