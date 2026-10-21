/**
 * `BranchFromIssue` (F-124): names a branch after an issue through a naming template and
 * creates it, recording the branch → issue link for the tracker icon on the branch label.
 *
 * Template tokens: `{number}`, `{key}`, `{title}`, `{type}`, `{login}`, `{owner}`, `{repo}`,
 * `{provider}`. Every rendered name is a valid `git check-ref-format` branch name; titles in any
 * script are kept (accents are folded), anything git forbids becomes the separator.
 */
import { parseRefName } from '@git-averse/domain';
import { ok, type AsyncResult, type CallOptions, type Result } from '@git-averse/kernel';

import type { CommandResult, RunOptions } from '../commands/index.js';
import type { BranchCreateResult, CheckoutPolicy, CheckoutResult } from '../local/index.js';
import type { RepositorySession } from '../session/index.js';

import { hasControlChar, integrationFail } from './internal/support.js';
import type { HostedIssue, HostedRepoId } from './ports.js';
import type { DefaultTrackerService, IssueLink } from './trackers.js';

/** The default template: `feature/42-add-dark-mode`. */
export const defaultBranchTemplate = '{type}/{number}-{title}';

const tokenNames = [
  'number',
  'key',
  'title',
  'type',
  'login',
  'owner',
  'repo',
  'provider',
] as const;
type TokenName = (typeof tokenNames)[number];

function isTokenName(s: string): s is TokenName {
  return tokenNames.some((t) => t === s);
}

/** Options of {@link renderBranchName}. */
export interface BranchNameOptions {
  readonly template?: string;
  /** Longest name in UTF-16 code units (default 60, at least 8). */
  readonly maxLength?: number;
  /** Lower-case the result (default true). */
  readonly lowercase?: boolean;
  /** Word separator (default `-`). */
  readonly separator?: '-' | '_' | '.';
}

/** Context values of the template. */
export interface BranchNameContext {
  readonly login?: string;
  readonly repo?: HostedRepoId;
  readonly providerId?: string;
}

const typeByLabel: readonly (readonly [RegExp, string])[] = [
  [/^(bug|defect|regression|fix|type:\s*bug|kind\/bug)$/i, 'fix'],
  [/^(enhancement|feature|feature request|type:\s*feature|kind\/feature)$/i, 'feature'],
  [/^(docs?|documentation|type:\s*docs?)$/i, 'docs'],
  [/^(chore|maintenance|tech[- ]debt|refactor(ing)?)$/i, 'chore'],
];

/** The branch type from an issue's labels: `fix`, `feature`, `docs`, `chore`, else `issue`. */
export function issueBranchType(labels: readonly string[]): string {
  for (const [re, type] of typeByLabel) if (labels.some((l) => re.test(l.trim()))) return type;
  return 'issue';
}

/** Characters git refuses in ref names, plus shell-unfriendly ones; controls are separate. */
const forbidden = /[\s~^:?*[\\\]@{}"'`<>|!#$%&()+,;=]/gu;

function replaceControls(s: string, sep: string): string {
  let out = '';
  for (const ch of s) out += hasControlChar(ch) ? sep : ch;
  return out;
}

/** Folds accents and replaces everything that is not a letter or digit by `sep`. */
function slug(text: string, sep: string, lowercase: boolean): string {
  const folded = text
    .normalize('NFKD')
    .replace(/\p{M}+/gu, '')
    .normalize('NFC');
  const s = folded.replace(/[^\p{L}\p{N}]+/gu, sep);
  const trimmed = trimSeparators(s, sep);
  return lowercase ? trimmed.toLowerCase() : trimmed;
}

function escapeRe(s: string): string {
  return s.replace(/[.*+?^${}()|[\]\\]/g, '\\$&');
}

function trimSeparators(s: string, sep: string): string {
  const e = escapeRe(sep);
  return s
    .replace(new RegExp(`(?:${e}){2,}`, 'g'), sep)
    .replace(new RegExp(`^(?:${e})+|(?:${e})+$`, 'g'), '');
}

/** Makes one path component valid for git. */
function cleanComponent(c: string, sep: string): string {
  let s = replaceControls(c, sep)
    .replace(forbidden, sep)
    .replace(/\.{2,}/g, '.');
  s = trimSeparators(s, sep).replace(/^[.\-_]+/, '');
  while (s.endsWith('.') || s.toLowerCase().endsWith('.lock')) {
    s = s.toLowerCase().endsWith('.lock') ? s.slice(0, -5) : s.slice(0, -1);
    s = trimSeparators(s, sep);
  }
  return s;
}

/** Truncates at a separator or `/` boundary without splitting a surrogate pair. */
function truncate(name: string, max: number, sep: string): string {
  if (name.length <= max) return name;
  let cut = name.slice(0, max);
  const last = cut.charCodeAt(cut.length - 1);
  if (last >= 0xd800 && last <= 0xdbff) cut = cut.slice(0, -1);
  const boundary = Math.max(cut.lastIndexOf(sep), cut.lastIndexOf('/'));
  if (boundary >= Math.floor(max / 2)) cut = cut.slice(0, boundary);
  return cut;
}

/**
 * Renders a branch name for `issue` (F-124).
 *
 * @returns the short branch name (no `refs/heads/`); Err with `InvalidArgument` for an unknown
 * `{token}`, an unbalanced brace or a template that renders nothing usable.
 */
export function renderBranchName(
  issue: Pick<HostedIssue, 'number' | 'key' | 'title' | 'labels'>,
  ctx: BranchNameContext = {},
  opts: BranchNameOptions = {},
): Result<string> {
  const template = opts.template ?? defaultBranchTemplate;
  const sep = opts.separator ?? '-';
  const lower = opts.lowercase ?? true;
  const max = Math.max(8, Math.floor(opts.maxLength ?? 60));
  if (template.length === 0 || template.length > 512) return badTemplate(template, 'length');
  const values: Readonly<Record<TokenName, string>> = {
    number: String(issue.number),
    key: slug(issue.key.replace(/^#/, ''), sep, false),
    title: slug(issue.title, sep, lower),
    type: issueBranchType(issue.labels),
    login: slug(ctx.login ?? '', sep, lower),
    owner: slug(ctx.repo?.owner ?? '', sep, lower),
    repo: slug(ctx.repo?.name ?? '', sep, lower),
    provider: slug(ctx.providerId ?? '', sep, lower),
  };
  let out = '';
  for (let i = 0; i < template.length; i++) {
    const ch = template.charAt(i);
    if (ch === '}') return badTemplate(template, 'brace');
    if (ch !== '{') {
      out += ch;
      continue;
    }
    const close = template.indexOf('}', i);
    if (close < 0) return badTemplate(template, 'brace');
    const token = template.slice(i + 1, close);
    if (!isTokenName(token)) return badTemplate(template, token);
    out += values[token];
    i = close;
  }
  if (lower) out = out.toLowerCase();
  const components = out
    .split('/')
    .map((c) => cleanComponent(c, sep))
    .filter((c) => c.length > 0);
  let name = truncate(components.join('/'), max, sep);
  name = name
    .split('/')
    .map((c) => cleanComponent(c, sep))
    .filter((c) => c.length > 0)
    .join('/');
  if (name.length === 0 || name === 'HEAD' || !parseRefName(`refs/heads/${name}`).ok) {
    const fallback = `issue${sep}${String(issue.number)}`;
    return ok(fallback);
  }
  return ok(name);
}

function badTemplate(template: string, problem: string): Result<never> {
  return integrationFail(
    'InvalidArgument',
    'branchTemplate.invalid',
    'The branch name template is invalid ({problem}).',
    { template, problem },
  );
}

/** Input of {@link BranchFromIssue.create}. */
export interface BranchFromIssueRequest extends BranchNameOptions {
  readonly issue: HostedIssue;
  /** Where the issue lives (for the link and the `{owner}`/`{repo}` tokens). */
  readonly repo: HostedRepoId;
  readonly providerId: string;
  readonly login?: string;
  /** Exact name instead of the template. */
  readonly name?: string;
  /** Default HEAD. */
  readonly startPoint?: string;
  /** Switch to the new branch (with this policy for local changes). */
  readonly checkout?: CheckoutPolicy;
}

/** Outcome of {@link BranchFromIssue.create}. */
export interface BranchFromIssueResult {
  readonly branch: string;
  readonly created: CommandResult<BranchCreateResult> | CommandResult<CheckoutResult>;
  /** False when the link could not be recorded (the branch exists anyway). */
  readonly linked: boolean;
}

/** Dependencies of {@link BranchFromIssue}. */
export interface BranchFromIssueDeps {
  readonly branches: {
    create(
      session: RepositorySession,
      name: string,
      opts?: { readonly startPoint?: string },
      o?: RunOptions,
    ): AsyncResult<CommandResult<BranchCreateResult>>;
    checkout(
      session: RepositorySession,
      target: string,
      opts: { readonly policy: CheckoutPolicy; readonly createBranch?: string },
      o?: RunOptions,
    ): AsyncResult<CommandResult<CheckoutResult>>;
  };
  readonly trackers: Pick<DefaultTrackerService, 'link'>;
}

/** Creates branches from issues (F-124). */
export class BranchFromIssue {
  readonly #deps: BranchFromIssueDeps;

  constructor(deps: BranchFromIssueDeps) {
    this.#deps = deps;
  }

  /** The name the template gives (see {@link renderBranchName}). */
  name(req: Omit<BranchFromIssueRequest, 'startPoint' | 'checkout' | 'name'>): Result<string> {
    return renderBranchName(
      req.issue,
      {
        repo: req.repo,
        providerId: req.providerId,
        ...(req.login === undefined ? {} : { login: req.login }),
      },
      req,
    );
  }

  /**
   * Creates the branch (undoable through the journal), optionally switches to it, and links
   * it to the issue.
   *
   * @returns Err with `InvalidArgument` (template or name), and the branch command's errors
   * (`PreconditionFailed` when it exists, `UnstagedChanges` for `checkout: 'refuse'`, ...).
   */
  async create(
    session: RepositorySession,
    req: BranchFromIssueRequest,
    o?: RunOptions,
  ): AsyncResult<BranchFromIssueResult> {
    let name: string;
    if (req.name === undefined) {
      const rendered = this.name(req);
      if (!rendered.ok) return rendered;
      name = rendered.value;
    } else {
      if (!parseRefName(`refs/heads/${req.name}`).ok || req.name.startsWith('-')) {
        return integrationFail('InvalidArgument', 'branch.invalidName', 'Invalid branch name.', {
          name: req.name,
        });
      }
      name = req.name;
    }
    const created =
      req.checkout === undefined
        ? await this.#deps.branches.create(
            session,
            name,
            req.startPoint === undefined ? {} : { startPoint: req.startPoint },
            o,
          )
        : await this.#deps.branches.checkout(
            session,
            req.startPoint ?? 'HEAD',
            { policy: req.checkout, createBranch: name },
            o,
          );
    if (!created.ok) return created;
    const link: IssueLink = {
      providerId: req.providerId,
      host: req.repo.host,
      owner: req.repo.owner,
      name: req.repo.name,
      number: req.issue.number,
      key: req.issue.key,
      title: req.issue.title,
      webUrl: req.issue.webUrl,
    };
    const linked = await this.#deps.trackers.link(session.id, name, link, linkOptions(o));
    return ok({ branch: name, created: created.value, linked: linked.ok });
  }
}

function linkOptions(o: RunOptions | undefined): CallOptions | undefined {
  return o?.signal === undefined ? undefined : { signal: o.signal };
}
