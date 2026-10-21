/**
 * DTO mappers (Mapper pattern) of the productivity group: application records to the plain JSON
 * of the wire schemas. Texts that can carry user data from outside (error texts of partial
 * results, URLs of hosted items) go through `redact`, so credentials in URLs or secret-looking
 * values never reach a client. File contents, blame lines and terminal output are the user's own
 * data and travel verbatim.
 */
import type {
  AuthorGroup,
  BulkProgress,
  BulkResult,
  CommandResult,
  DeliveredNotification,
  KeybindingResolution,
  LaunchpadItem,
  LaunchpadResult,
  Profile,
  ResolvedTheme,
  SearchHit,
  SyncResult,
  TerminalInfo,
  WipReport,
  WipRepo,
  Workspace,
  WorkspaceRepo,
  WorkingFile,
  WrittenFile,
} from '@git-averse/application';
import type { Signature } from '@git-averse/domain';
import { redact, type AppError, type Message } from '@git-averse/kernel';

import type {
  AuthorGroupDto,
  BlameHunkDto,
  BulkResultDto,
  DeliveredNotificationDto,
  ItemErrorDto,
  KeybindingResolutionDto,
  LaunchpadItemDto,
  LaunchpadResultDto,
  ProfileDto,
  SearchHitDto,
  SyncResultDto,
  TerminalInfoDto,
  ThemeDto,
  WipRepoDto,
  WipReportDto,
  WorkingFileDto,
  WorkspaceDto,
  WorkspaceRepoDto,
  WrittenFileDto,
} from './schemas.js';

/** Redacts a string (registered secrets, URL credentials, authorization headers). */
export function redactedText(text: string): string {
  const r = redact(text);
  // `redact` maps a string to a string; anything else would be a kernel defect.
  return typeof r === 'string' ? r : '';
}

const opt = <K extends string, V>(key: K, value: V | undefined): Partial<Record<K, V>> =>
  // An empty object or a one-key object: safe under `exactOptionalPropertyTypes`.
  // The computed key is `K`, so the object has the declared shape.
  (value === undefined ? {} : { [key]: value }) as Partial<Record<K, V>>;

const encoder = new TextEncoder();
const decoder = new TextDecoder('utf-8');

/** UTF-8 bytes of terminal text (lone surrogates become U+FFFD, as the encoder defines). */
export function toBytes(text: string): Uint8Array<ArrayBuffer> {
  return new Uint8Array(encoder.encode(text));
}

/** Text of client input bytes (invalid sequences become U+FFFD). */
export function fromBytes(bytes: Uint8Array): string {
  return decoder.decode(bytes);
}

function message(m: Message): {
  key: string;
  fallback: string;
  params?: Record<string, string | number>;
} {
  let params: Record<string, string | number> | undefined;
  if (m.params !== undefined) {
    params = {};
    for (const [k, v] of Object.entries(m.params)) {
      params[k] = typeof v === 'string' ? redactedText(v) : v;
    }
  }
  return {
    key: m.key,
    fallback: redactedText(m.fallback),
    ...(params === undefined ? {} : { params }),
  };
}

function itemError(e: AppError): ItemErrorDto {
  return { code: e.code, message: message(e.message) };
}

function signature(s: Signature): BlameHunkDto['author'] {
  return { name: s.name, email: s.email, time: s.time, offsetMinutes: s.offsetMinutes };
}

/** The structural shape of a blame hunk the group maps (the engine's `BlameHunk`). */
export interface BlameHunkLike {
  readonly oid: string;
  readonly finalStart: number;
  readonly lineCount: number;
  readonly origStart: number;
  readonly path: string;
  readonly author: Signature;
  readonly committer: Signature;
  readonly summary: string;
  readonly previous?: { readonly oid: string; readonly path: string } | undefined;
  readonly boundary: boolean;
  readonly lines: readonly string[];
}

function repo(r: WorkspaceRepo): WorkspaceRepoDto {
  return {
    id: r.id,
    path: r.path,
    ...opt('alias', r.alias),
    name: r.name,
    favourite: r.favourite,
    ...opt('missing', r.missing),
  };
}

function workspace(w: Workspace): WorkspaceDto {
  return {
    id: w.id,
    name: w.name,
    kind: w.kind,
    ...opt('source', w.source),
    ...opt('color', w.color),
    hidden: w.hidden,
    favourite: w.favourite,
    order: w.order,
    repos: w.repos.map(repo),
    excluded: [...w.excluded],
    createdAt: w.createdAt,
    ...opt('syncedAt', w.syncedAt),
  };
}

function wipRepo(w: WipRepo): WipRepoDto {
  return {
    repoId: w.repoId,
    path: w.path,
    name: w.name,
    head: w.head,
    branch: w.branch,
    ...(w.upstream === undefined
      ? {}
      : { upstream: { ahead: w.upstream.ahead, behind: w.upstream.behind } }),
    staged: w.staged,
    unstaged: w.unstaged,
    untracked: w.untracked,
    conflicted: w.conflicted,
    changed: w.changed,
    truncated: w.truncated,
    stashCount: w.stashCount,
    operation: w.operation,
    dirty: w.dirty,
  };
}

function launchpadItem(i: LaunchpadItem): LaunchpadItemDto {
  const base = {
    id: i.id,
    repoId: i.repoId,
    repoPath: i.repoPath,
    repoName: i.repoName,
    title: i.title,
    updatedAt: i.updatedAt,
    webUrl: i.webUrl === null ? null : redactedText(i.webUrl),
  };
  switch (i.kind) {
    case 'pr':
      return {
        ...base,
        kind: 'pr',
        number: i.number,
        state: i.state,
        draft: i.draft,
        author: i.author,
        headBranch: i.headBranch,
        baseBranch: i.baseBranch,
        reviewState: i.reviewState,
        mergeable: i.mergeable,
        labels: [...i.labels],
      };
    case 'issue':
      return {
        ...base,
        kind: 'issue',
        number: i.number,
        key: i.key,
        state: i.state,
        author: i.author,
        labels: [...i.labels],
        assignees: [...i.assignees],
      };
    case 'wip':
      return { ...base, kind: 'wip', wip: wipRepo(i.wip) };
  }
}

function terminalInfo(i: TerminalInfo): TerminalInfoDto {
  return {
    id: i.id,
    repoId: i.repoId,
    worktree: i.worktree,
    cwd: i.cwd,
    state: i.state,
    ...(i.exit === undefined
      ? {}
      : {
          exit: {
            exitCode: i.exit.exitCode,
            ...opt('signal', i.exit.signal),
          },
        }),
    cols: i.cols,
    rows: i.rows,
    pid: i.pid,
    bufferedChars: i.bufferedChars,
  };
}

/** The group's DTO mappers. */
export const productivityDto = {
  itemError,

  blameHunk(h: BlameHunkLike, withLines: boolean): BlameHunkDto {
    return {
      oid: h.oid,
      finalStart: h.finalStart,
      lineCount: h.lineCount,
      origStart: h.origStart,
      path: h.path,
      author: signature(h.author),
      committer: signature(h.committer),
      summary: h.summary,
      ...(h.previous === undefined
        ? {}
        : { previous: { oid: h.previous.oid, path: h.previous.path } }),
      boundary: h.boundary,
      ...(withLines ? { lines: [...h.lines] } : {}),
    };
  },

  searchHit(h: SearchHit): SearchHitDto {
    return {
      kind: h.kind,
      id: h.id,
      label: h.label,
      ...opt('detail', h.detail),
      ...opt('repoId', h.repo),
      score: h.score,
      ranges: h.ranges.map((r): [number, number] => [r[0], r[1]]),
    };
  },

  authorGroup(g: AuthorGroup): AuthorGroupDto {
    return {
      key: g.key,
      name: g.name,
      emails: [...g.emails],
      identities: g.identities.map((i) => ({ name: i.name, email: i.email })),
      commits: g.commits,
      lastTime: g.lastTime,
      filter: [...g.filter],
    };
  },

  keybindings(r: KeybindingResolution): KeybindingResolutionDto {
    const binding = (b: KeybindingResolution['bindings'][number]) => ({
      chord: b.chord,
      command: b.command,
      ...opt('when', b.when),
      ...(b.args === undefined ? {} : { args: b.args }),
      source: b.source,
    });
    return {
      bindings: r.bindings.map(binding),
      overridden: r.overridden.map(binding),
      conflicts: r.conflicts.map((c) => {
        // eslint-disable-next-line no-restricted-properties -- a field of the conflict record, not Array.prototype.with
        const longer = c.with;
        return {
          chord: c.chord,
          ...opt('when', c.when),
          kind: c.kind,
          commands: [...c.commands],
          ...opt('with', longer),
        };
      }),
      issues: r.issues.map((i) => ({ index: i.index, reason: i.reason })),
    };
  },

  theme(t: ResolvedTheme): ThemeDto {
    return { id: t.id, name: t.name, base: t.base, builtin: t.builtin, colors: { ...t.colors } };
  },

  profile(p: Profile): ProfileDto {
    return {
      id: p.id,
      name: p.name,
      identity: {
        ...opt('name', p.identity.name),
        ...opt('email', p.identity.email),
        ...opt('signingKey', p.identity.signingKey),
      },
      avatar: { ...p.avatar },
      integrations: p.integrations.map((i) => ({ provider: i.provider, accountId: i.accountId })),
      preferences: { ...p.preferences },
      tabCount: p.tabs.length,
      gitconfigSync: p.gitconfigSync,
      createdAt: p.createdAt,
      updatedAt: p.updatedAt,
    };
  },

  workspaceRepo: repo,
  workspace,

  syncResult(r: SyncResult): SyncResultDto {
    return {
      workspace: workspace(r.workspace),
      created: r.created,
      added: r.added,
      removed: r.removed,
      skipped: r.skipped.map((s) => ({ path: s.path, reason: s.reason })),
      truncated: r.truncated,
    };
  },

  bulkResult(r: BulkResult): BulkResultDto {
    return {
      action: r.action,
      workspaceId: r.workspaceId,
      items: r.items.map((i) => ({
        repoId: i.repoId,
        path: i.path,
        status: i.status,
        ...opt('reason', i.reason),
        ...(i.error === undefined ? {} : { error: itemError(i.error) }),
        ...opt('outcome', i.outcome),
        ...opt('updates', i.updates),
        ...opt('sessionId', i.sessionId),
        durationMs: i.durationMs,
      })),
      summary: { ...r.summary },
      cancelled: r.cancelled,
    };
  },

  bulkProgress(p: BulkProgress) {
    return {
      action: p.action,
      workspaceId: p.workspaceId,
      repoId: p.repoId,
      path: p.path,
      state: p.state,
      ...opt('status', p.status),
      done: p.done,
      total: p.total,
    };
  },

  launchpad(r: LaunchpadResult): LaunchpadResultDto {
    return {
      items: r.items.map(launchpadItem),
      skipped: r.skipped.map((s) => ({
        repoId: s.repoId,
        path: s.path,
        source: s.source,
        reason: s.reason,
      })),
      failures: r.failures.map((f) => ({
        repoId: f.repoId,
        path: f.path,
        source: f.source,
        error: itemError(f.error),
      })),
      counts: { ...r.counts },
      truncated: r.truncated,
    };
  },

  wipReport(r: WipReport): WipReportDto {
    return {
      repos: r.repos.map(wipRepo),
      skipped: r.skipped.map((s) => ({ repoId: s.repoId, path: s.path, reason: s.reason })),
      failures: r.failures.map((f) => ({
        repoId: f.repoId,
        path: f.path,
        error: itemError(f.error),
      })),
      examined: r.examined,
    };
  },

  workingFile(f: WorkingFile): WorkingFileDto {
    return {
      path: f.path,
      binary: f.binary,
      content: f.content,
      encoding: f.encoding,
      bom: f.bom,
      eol: f.eol,
      lossy: f.lossy,
      symlink: f.symlink,
      version: { mtimeMs: f.version.mtimeMs, size: f.version.size },
    };
  },

  /** A save: the fingerprints and the index tree of `WrittenFile` are internal to undo. */
  written(r: CommandResult<WrittenFile>): WrittenFileDto {
    const v = r.value;
    return {
      opId: r.opId,
      value: {
        path: v.path,
        created: v.created,
        changed: v.changed,
        bytes: v.bytes,
        staged: v.staged,
        createdDirs: [...v.createdDirs],
        version: { mtimeMs: v.version.mtimeMs, size: v.version.size },
      },
      warnings: r.warnings.map((w) => ({
        code: w.code,
        message: message(w.message),
        ...(w.details === undefined ? {} : { details: { ...w.details } }),
      })),
      ...opt('journalEntryId', r.journalEntryId),
    };
  },

  terminalInfo,

  delivered(n: DeliveredNotification): DeliveredNotificationDto {
    const x = n.notification;
    return {
      id: n.id,
      severity: x.severity,
      source: x.source,
      ...(x.title === undefined ? {} : { title: message(x.title) }),
      message: message(x.message),
      route: n.route,
      position: n.position,
      at: n.at,
      suppressedRepeats: n.suppressedRepeats,
      ...(x.data === undefined ? {} : { data: { ...x.data } }),
    };
  },
} as const;
