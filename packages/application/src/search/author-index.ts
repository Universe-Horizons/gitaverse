/**
 * `AuthorIndex`: the authors of a repository grouped for the graph's author/team filter (F-013).
 */
import type { Identity, RepoId } from '@git-averse/domain';
import {
  abortReason,
  err,
  ok,
  type AsyncResult,
  type CallOptions,
  type Logger,
  type Release,
} from '@git-averse/kernel';

import type { QuerySession } from '../queries/index.js';

/** One person as the filter shows them: every name and e-mail spelling merged. */
export interface AuthorGroup {
  /** Stable id of the group: the smallest lower-cased e-mail address it contains. */
  readonly key: string;
  /** Display name: the spelling used by most commits (ties: most recent, then smallest). */
  readonly name: string;
  /** Distinct e-mail addresses, lower-cased, sorted. */
  readonly emails: readonly string[];
  /** Every distinct `(name, email)` spelling seen, sorted by e-mail then name. */
  readonly identities: readonly Identity[];
  readonly commits: number;
  /** Author time (Unix seconds) of the group's newest commit. */
  readonly lastTime: number;
  /**
   * Patterns for `GraphFilters.authors` / `CommitQuery.authors` (git `--author`; valid as basic
   * and as extended regular expressions) that select exactly this group's e-mail addresses as
   * written in the commits.
   */
  readonly filter: readonly string[];
}

/** A user-defined team: a name and the people in it. */
export interface AuthorTeam {
  readonly id: string;
  readonly name: string;
  /** E-mail addresses or names of members; compared case-insensitively. */
  readonly members: readonly string[];
}

/** A team resolved against the repository's authors. */
export interface AuthorTeamGroup {
  readonly team: AuthorTeam;
  /** The author groups with a member (by e-mail or name), in {@link AuthorIndex.groups} order. */
  readonly authors: readonly AuthorGroup[];
  readonly commits: number;
  /** The union of the authors' filter patterns. */
  readonly filter: readonly string[];
}

/** One observed author spelling with the commits it wrote. */
export interface AuthorSample {
  readonly identity: Identity;
  readonly commits: number;
  readonly lastTime: number;
}

function aborted(o: CallOptions | undefined): boolean {
  return o?.signal?.aborted === true;
}

/** Normal form of an e-mail address for grouping: trimmed and lower-cased. */
export function emailKey(email: string): string {
  return foldCase(email.trim());
}

function foldCase(s: string): string {
  return s.normalize('NFC').toLowerCase();
}

/** Normal form of a name for grouping: NFC, collapsed white space, lower-cased. */
export function nameKey(name: string): string {
  return foldCase(name.trim().replace(/\s+/g, ' '));
}

/**
 * Escapes `s` so the pattern matches it literally as both a POSIX basic and extended regular
 * expression (git's `--author` uses either, depending on the caller): special characters become
 * one-character bracket expressions (`.` -> `[.]`), which both dialects read the same way; `^`
 * becomes `\^` (inside brackets it would need a leading character that also matches).
 */
export function escapeRegex(s: string): string {
  return s.replace(/[\\^$.|?*+()[\]{}]/g, (c) =>
    c === '^' ? '\\^' : c === '\\' ? '[\\]' : `[${c}]`,
  );
}

class DisjointSet {
  readonly #parent: number[] = [];
  add(): number {
    this.#parent.push(this.#parent.length);
    return this.#parent.length - 1;
  }
  find(x: number): number {
    let r = x;
    for (let p = this.#parent[r]; p !== undefined && p !== r; p = this.#parent[r]) r = p;
    let c = x;
    while (this.#parent[c] !== r) {
      const next = this.#parent[c] ?? r;
      this.#parent[c] = r;
      c = next;
    }
    return r;
  }
  union(a: number, b: number): void {
    const ra = this.find(a);
    const rb = this.find(b);
    // The smaller index stays the root: results do not depend on union order.
    if (ra < rb) this.#parent[rb] = ra;
    else if (rb < ra) this.#parent[ra] = rb;
  }
}

/**
 * Groups author spellings into people (pure and order independent). Two spellings belong to
 * the same group when their e-mail addresses are equal ignoring case, or their names are equal
 * ignoring case and white space (a person committing from several addresses). Spellings with
 * an empty name are grouped by e-mail only; with an empty e-mail, by name only.
 *
 * @returns groups sorted by commit count (descending), then display name, then key.
 */
export function groupAuthors(samples: readonly AuthorSample[]): AuthorGroup[] {
  const sets = new DisjointSet();
  const byEmail = new Map<string, number>();
  const byName = new Map<string, number>();
  // Merge identical spellings first so counts add up.
  const merged = new Map<string, AuthorSample>();
  for (const s of samples) {
    const k = `${s.identity.name.length}:${s.identity.name}${s.identity.email}`;
    const prior = merged.get(k);
    merged.set(
      k,
      prior === undefined
        ? s
        : {
            identity: prior.identity,
            commits: prior.commits + s.commits,
            lastTime: Math.max(prior.lastTime, s.lastTime),
          },
    );
  }
  const list = [...merged.values()].sort(
    (a, b) =>
      compare(emailKey(a.identity.email), emailKey(b.identity.email)) ||
      compare(a.identity.name, b.identity.name) ||
      compare(a.identity.email, b.identity.email),
  );
  list.forEach((s) => {
    const id = sets.add();
    const e = emailKey(s.identity.email);
    const n = nameKey(s.identity.name);
    if (e !== '') {
      const seen = byEmail.get(e);
      if (seen === undefined) byEmail.set(e, id);
      else sets.union(seen, id);
    }
    if (n !== '') {
      const seen = byName.get(n);
      if (seen === undefined) byName.set(n, id);
      else sets.union(seen, id);
    }
  });
  const members = new Map<number, AuthorSample[]>();
  list.forEach((s, i) => {
    const root = sets.find(i);
    const arr = members.get(root);
    if (arr === undefined) members.set(root, [s]);
    else arr.push(s);
  });
  const groups: AuthorGroup[] = [];
  for (const arr of members.values()) groups.push(buildGroup(arr));
  return groups.sort(
    (a, b) =>
      b.commits - a.commits || compare(nameKey(a.name), nameKey(b.name)) || compare(a.key, b.key),
  );
}

function compare(a: string, b: string): number {
  return a < b ? -1 : a > b ? 1 : 0;
}

function buildGroup(arr: readonly AuthorSample[]): AuthorGroup {
  const emails = [
    ...new Set(arr.map((s) => emailKey(s.identity.email)).filter((e) => e !== '')),
  ].sort(compare);
  const nameVotes = new Map<string, { name: string; commits: number; last: number }>();
  for (const s of arr) {
    const k = s.identity.name.trim();
    if (k === '') continue;
    const v = nameVotes.get(k) ?? { name: k, commits: 0, last: 0 };
    v.commits += s.commits;
    v.last = Math.max(v.last, s.lastTime);
    nameVotes.set(k, v);
  }
  const names = [...nameVotes.values()].sort(
    (a, b) => b.commits - a.commits || b.last - a.last || compare(a.name, b.name),
  );
  const rawEmails = [
    ...new Set(arr.map((s) => s.identity.email.trim()).filter((e) => e !== '')),
  ].sort(compare);
  const key = emails[0] ?? `name:${nameKey(arr[0]?.identity.name ?? '')}`;
  const filter =
    rawEmails.length > 0
      ? rawEmails.map((e) => `<${escapeRegex(e)}>`)
      : [`^${escapeRegex(names[0]?.name ?? '')} [<]`];
  return {
    key,
    name: names[0]?.name ?? emails[0] ?? '',
    emails,
    identities: arr.map((s) => s.identity),
    commits: arr.reduce((n, s) => n + s.commits, 0),
    lastTime: arr.reduce((t, s) => Math.max(t, s.lastTime), 0),
    filter,
  };
}

/** Resolves a team against author groups (pure). */
export function resolveTeam(team: AuthorTeam, groups: readonly AuthorGroup[]): AuthorTeamGroup {
  const wanted = new Set(team.members.flatMap((m) => [foldCase(m.trim()), nameKey(m)]));
  const authors = groups.filter(
    (g) =>
      g.emails.some((e) => wanted.has(e)) ||
      g.identities.some((i) => wanted.has(nameKey(i.name)) || wanted.has(foldCase(i.email.trim()))),
  );
  return {
    team,
    authors,
    commits: authors.reduce((n, g) => n + g.commits, 0),
    filter: [...new Set(authors.flatMap((g) => g.filter))],
  };
}

/** Options of {@link AuthorIndex}. */
export interface AuthorIndexOptions {
  /** Most commits read per repository (default 200 000), newest first. */
  readonly maxCommits?: number;
  /** The user's teams (read on every `teams` call). */
  readonly teams?: () => readonly AuthorTeam[];
  readonly logger?: Logger;
}

/** Default of {@link AuthorIndexOptions.maxCommits}. */
export const defaultMaxAuthorCommits = 200_000;

interface State {
  groups: readonly AuthorGroup[];
  truncated: boolean;
  attached: Release | undefined;
  seq: number;
}

/**
 * The authors of each repository, grouped case-insensitively by e-mail and by name, for the
 * graph's author and team filter.
 *
 * `groups(session)` is synchronous and returns what was last loaded (empty before the first
 * `refresh`); `refresh` reads the commit history of all refs from the engine. After
 * `attach(session)` the groups reload when refs change. {@link ingest} lets a caller that
 * already holds author data (a loaded graph) feed it without reading git again.
 */
export class AuthorIndex {
  readonly #maxCommits: number;
  readonly #teams: (() => readonly AuthorTeam[]) | undefined;
  readonly #logger: Logger | undefined;
  readonly #states = new Map<RepoId, State>();

  constructor(opts: AuthorIndexOptions = {}) {
    this.#maxCommits = Math.max(1, opts.maxCommits ?? defaultMaxAuthorCommits);
    this.#teams = opts.teams;
    this.#logger = opts.logger;
  }

  /** The grouped authors of `session` as last loaded. */
  groups(session: Pick<QuerySession, 'id'>): readonly AuthorGroup[] {
    return this.#states.get(session.id)?.groups ?? [];
  }

  /** True when the last load stopped at `maxCommits` (older authors may be missing). */
  truncated(session: Pick<QuerySession, 'id'>): boolean {
    return this.#states.get(session.id)?.truncated ?? false;
  }

  /** The configured teams resolved against `session`'s authors. */
  teams(session: Pick<QuerySession, 'id'>): readonly AuthorTeamGroup[] {
    const groups = this.groups(session);
    return (this.#teams?.() ?? []).map((t) => resolveTeam(t, groups));
  }

  /** Replaces `session`'s groups with those of `samples` (for example from graph rows). */
  ingest(
    session: Pick<QuerySession, 'id'>,
    samples: readonly AuthorSample[],
  ): readonly AuthorGroup[] {
    const state = this.#state(session.id);
    // A refresh that started earlier must not overwrite this newer data.
    state.seq++;
    state.groups = groupAuthors(samples);
    state.truncated = false;
    return state.groups;
  }

  /**
   * Reads the authors of every ref's history (at most `maxCommits` newest commits) and groups
   * them.
   *
   * @returns Err from the engine or `Cancelled`/`Timeout`; the previous groups stay on failure.
   */
  async refresh(session: QuerySession, o?: CallOptions): AsyncResult<readonly AuthorGroup[]> {
    if (o?.signal?.aborted === true) return err(abortReason(o.signal));
    const state = this.#state(session.id);
    const ticket = ++state.seq;
    const stream = session.engine.log.search(
      session.info,
      { refs: 'all', limit: this.#maxCommits + 1 },
      { ...o, priority: o?.priority ?? 'background' },
    );
    const counts = new Map<string, AuthorSample>();
    let n = 0;
    let truncated = false;
    for await (const c of stream) {
      if (n >= this.#maxCommits) {
        truncated = true;
        stream.cancel();
        break;
      }
      n++;
      const { name, email, time } = c.author;
      const k = `${name.length}:${name}${email}`;
      const prior = counts.get(k);
      counts.set(k, {
        identity: prior?.identity ?? { name, email },
        commits: (prior?.commits ?? 0) + 1,
        lastTime: Math.max(prior?.lastTime ?? 0, time),
      });
      if (o?.signal !== undefined && aborted(o)) {
        stream.cancel();
        return err(abortReason(o.signal));
      }
    }
    if (!truncated) {
      const done = await stream.completion;
      if (!done.ok) return done;
    }
    if (o?.signal !== undefined && aborted(o)) return err(abortReason(o.signal));
    const groups = groupAuthors([...counts.values()]);
    // A newer refresh or ingest started meanwhile owns the state.
    if (ticket === state.seq) {
      state.groups = groups;
      state.truncated = truncated;
    }
    return ok(groups);
  }

  /**
   * Reloads `session`'s groups (in the background) whenever its refs change. Reloads never
   * overlap: changes that arrive during one cause exactly one more after it. The `Release`
   * stops following and cancels a running reload; the loaded groups stay until {@link forget}.
   */
  attach(session: QuerySession): Release {
    const state = this.#state(session.id);
    state.attached?.release();
    const life = new AbortController();
    // `changes` counts ref changes; a reload runs again when it moved during the reload.
    const flags = { running: false, changes: 0 };
    const reload = async (): Promise<void> => {
      flags.running = true;
      try {
        let seen: number;
        do {
          seen = flags.changes;
          const r = await this.refresh(session, { signal: life.signal, priority: 'background' });
          if (!r.ok && r.error.code !== 'Cancelled') {
            this.#logger?.warn('author refresh failed', { code: r.error.code });
          }
        } while (seen !== flags.changes && !life.signal.aborted);
      } catch (e: unknown) {
        this.#logger?.error('author refresh rejected', { error: e });
      } finally {
        flags.running = false;
      }
    };
    const sub = session.events.on('repo.changed', (e) => {
      if (!e.areas.includes('refs') || life.signal.aborted) return;
      flags.changes++;
      if (!flags.running) void reload();
    });
    const release: Release = {
      release: () => {
        sub.release();
        life.abort();
        if (state.attached === release) state.attached = undefined;
      },
    };
    state.attached = release;
    return release;
  }

  /** Drops what is known about a repository (call when its session closes). */
  forget(id: RepoId): void {
    this.#states.get(id)?.attached?.release();
    this.#states.delete(id);
  }

  #state(id: RepoId): State {
    let s = this.#states.get(id);
    if (s === undefined) {
      s = { groups: [], truncated: false, attached: undefined, seq: 0 };
      this.#states.set(id, s);
    }
    return s;
  }
}
