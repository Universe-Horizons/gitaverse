/**
 * Commit message templates: named templates stored in the settings (`commit.templates`, also
 * per repository) with `{branch}`, `{ticket}` and `{date}` placeholders.
 */
import { err, ok, type AsyncResult, type CallOptions, type Result } from '@git-averse/kernel';

import { invalid } from './internal/errors.js';
import type { CommitTemplate } from './settings-model.js';
import type { SettingsService } from './settings-service.js';

/** Values available to a template. */
export interface CommitTemplateContext {
  /** Short branch name, e.g. `feature/PROJ-123-login`. */
  readonly branch?: string;
  /** Overrides the ticket derived from the branch. */
  readonly ticket?: string;
  /** Already formatted date text. */
  readonly date?: string;
}

/**
 * The first issue key (`ABC-123`) of a branch name, or `undefined`.
 */
export function ticketFromBranch(branch: string): string | undefined {
  return /(?:^|[^A-Za-z0-9])([A-Z][A-Z0-9]{1,9}-\d{1,9})(?![A-Za-z0-9])/.exec(branch)?.[1];
}

/**
 * Normalises template text for git: CRLF and CR become LF, NUL is removed and trailing blank
 * lines are dropped, with exactly one final newline kept when the text was not empty.
 */
export function normaliseTemplateBody(body: string): string {
  const lf = body.replace(/\r\n?/g, '\n').split('\u0000').join('');
  const trimmed = lf.replace(/\n+$/, '');
  return trimmed === '' ? '' : `${trimmed}\n`;
}

/**
 * Expands `{branch}`, `{ticket}` and `{date}`. A placeholder without a value expands to the empty
 * string; unknown `{...}` text is left as it is. Values are inserted literally (a value
 * containing `{branch}` is not expanded again).
 */
export function renderCommitTemplate(body: string, ctx: CommitTemplateContext): string {
  const ticket =
    ctx.ticket ?? (ctx.branch === undefined ? undefined : ticketFromBranch(ctx.branch));
  const values: Readonly<Record<string, string>> = {
    branch: ctx.branch ?? '',
    ticket: ticket ?? '',
    date: ctx.date ?? '',
  };
  return normaliseTemplateBody(
    body.replace(/\{(branch|ticket|date)\}/g, (_m, name: string) => values[name] ?? ''),
  );
}

const idOf = (name: string): string =>
  name
    .toLowerCase()
    .normalize('NFKD')
    .replace(/[^a-z0-9]+/g, '-')
    .replace(/^-+|-+$/g, '')
    .slice(0, 40) || 'template';

/**
 * CRUD over `commit.templates`. Repository templates are layered on top of the app templates:
 * `list(repo)` is the app list plus the repository's own templates, which replace app templates
 * with the same id. Writes with `{ repo }` only touch the repository's own list.
 */
export class CommitTemplates {
  readonly #settings: SettingsService;

  constructor(settings: SettingsService) {
    this.#settings = settings;
  }

  /** The templates in effect for `repo` (or the app templates). */
  list(repo?: string): readonly CommitTemplate[] {
    const app = this.#settings.get('commit.templates');
    if (repo === undefined) return app;
    const own = this.#own(repo);
    if (own.length === 0) return app;
    const ids = new Set(own.map((t) => t.id));
    return [...app.filter((t) => !ids.has(t.id)), ...own];
  }

  /** The default template for `repo`, if one is set and still exists. */
  defaultFor(repo?: string): CommitTemplate | undefined {
    const id = this.#settings.get(
      'commit.defaultTemplateId',
      repo === undefined ? undefined : { repo },
    );
    return id === null ? undefined : this.list(repo).find((t) => t.id === id);
  }

  /**
   * Adds or replaces (by name) a template in the app list, or in the repository's own list when
   * `scope.repo` is given, and returns it. The id is derived from the name; a repository
   * template with the name of an app template reuses its id and so overrides it.
   *
   * @returns Err `InvalidArgument` for an empty name, an oversized body or more than 100 templates.
   */
  async save(
    input: { readonly name: string; readonly body: string },
    scope?: { readonly repo?: string } & CallOptions,
  ): AsyncResult<CommitTemplate> {
    const name = input.name.trim();
    if (name === '') return err(invalid('template-name', 'A template needs a name.'));
    const own = this.#own(scope?.repo);
    const visible = this.list(scope?.repo);
    const same =
      own.find((t) => t.name.toLowerCase() === name.toLowerCase()) ??
      visible.find((t) => t.name.toLowerCase() === name.toLowerCase());
    const template: CommitTemplate = {
      id: same?.id ?? this.#uniqueId(idOf(name), visible),
      name,
      body: input.body.replace(/\r\n?/g, '\n'),
    };
    const next = own.some((t) => t.id === template.id)
      ? own.map((t) => (t.id === template.id ? template : t))
      : [...own, template];
    const r = await this.#settings.set('commit.templates', next, scope);
    return r.ok ? ok(template) : r;
  }

  /**
   * Removes a template from the app list, or from the repository's own list (templates of the
   * app list cannot be removed per repository). Clears the default when it was that one.
   */
  async remove(id: string, scope?: { readonly repo?: string } & CallOptions): AsyncResult<void> {
    const own = this.#own(scope?.repo);
    if (!own.some((t) => t.id === id)) return ok(undefined);
    const r = await this.#settings.set(
      'commit.templates',
      own.filter((t) => t.id !== id),
      scope,
    );
    if (!r.ok) return r;
    const readOpts = scope?.repo === undefined ? undefined : { repo: scope.repo };
    if (
      this.#settings.getResolved('commit.defaultTemplateId', readOpts).value === id &&
      this.defaultFor(scope?.repo) === undefined
    ) {
      return this.#settings.set('commit.defaultTemplateId', null, scope);
    }
    return ok(undefined);
  }

  /** Makes `id` (or `null`: none) the default template. */
  async setDefault(
    id: string | null,
    scope?: { readonly repo?: string } & CallOptions,
  ): AsyncResult<void> {
    if (id !== null && !this.list(scope?.repo).some((t) => t.id === id)) {
      return err(
        invalid('template-unknown', 'There is no commit template "{id}".', { id: id.slice(0, 63) }),
      );
    }
    return this.#settings.set('commit.defaultTemplateId', id, scope);
  }

  /**
   * The rendered text of template `id` (or the default one when `id` is omitted) for the
   * context.
   *
   * @returns `''` when there is no default template; Err `InvalidArgument` for an unknown id.
   */
  render(id: string | undefined, ctx: CommitTemplateContext, repo?: string): Result<string> {
    const t = id === undefined ? this.defaultFor(repo) : this.list(repo).find((x) => x.id === id);
    if (t === undefined) {
      return id === undefined
        ? ok('')
        : err(
            invalid('template-unknown', 'There is no commit template "{id}".', {
              id: id.slice(0, 63),
            }),
          );
    }
    return ok(renderCommitTemplate(t.body, ctx));
  }

  /** The templates stored in the scope itself (the repository's, or the app's). */
  #own(repo: string | undefined): readonly CommitTemplate[] {
    if (repo === undefined) return this.#settings.get('commit.templates');
    const r = this.#settings.getResolved('commit.templates', { repo });
    return r.origin === 'repo' ? r.value : [];
  }

  #uniqueId(base: string, existing: readonly CommitTemplate[]): string {
    const taken = new Set(existing.map((t) => t.id));
    let id = base;
    for (let n = 2; taken.has(id); n++) id = `${base}-${String(n)}`;
    return id;
  }
}
