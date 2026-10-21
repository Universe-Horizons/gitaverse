/**
 * DTO mappers (Mapper pattern) of the rewrite group: application records to the plain JSON of
 * the wire schemas. Texts that can carry user data (warnings, branch and commit labels, error
 * texts) go through `redact`, so credentials in URLs or secret-looking values never reach a
 * client. File contents (conflict regions, stage texts) are the user's own data and travel
 * verbatim: a merge editor must get back exactly the bytes it was shown.
 */
import type {
  CommandResult,
  ConflictSummary,
  ConflictFileView,
  ConflictList,
  ConflictEntry,
  ConflictStages,
  MergeAnalysis,
  MergePreview,
  OperationBanner,
  RebasePlan,
  RewriteOutcome,
  StageContent,
  Warning,
} from '@git-averse/application';
import type { RepositoryOperationState, SideLabel } from '@git-averse/domain';
import { redact } from '@git-averse/kernel';

import type {
  AbortResultDto,
  BannerDto,
  CherryPickResultDto,
  ConflictEntryDto,
  ConflictFileViewDto,
  ConflictStagesDto,
  MergeAnalysisDto,
  OperationStateDto,
  PlanDto,
  PlanEntryDto,
  RewriteOutcomeDto,
  SequenceResultDto,
  StageContentDto,
  WarningDto,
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

function warning(w: Warning): WarningDto {
  return {
    code: w.code,
    message: {
      key: w.message.key,
      fallback: redactedText(w.message.fallback),
      ...(w.message.params === undefined ? {} : { params: { ...w.message.params } }),
    },
    ...(w.details === undefined ? {} : { details: { ...w.details } }),
  };
}

/** A command result with its value mapped by `map`. */
function commandResult<V, W>(r: CommandResult<V>, map: (v: V) => W) {
  return {
    opId: r.opId,
    value: map(r.value),
    warnings: r.warnings.map(warning),
    ...(r.journalEntryId === undefined ? {} : { journalEntryId: r.journalEntryId }),
  };
}

/** The conflicted paths of a stopped command. */
function conflictSummaries(list: readonly ConflictSummary[]) {
  return list.map((c) => ({ path: c.path, kind: c.kind, type: c.type }));
}

function outcome(o: RewriteOutcome): RewriteOutcomeDto {
  return {
    status: o.status,
    ...opt('reason', o.reason),
    ...opt('operation', o.operation),
    conflicts: conflictSummaries(o.conflicts),
    ...opt('autostash', o.autostash),
    pre: { ref: o.pre.ref, oid: o.pre.oid },
    post: { ref: o.post.ref, oid: o.post.oid },
    target: { ref: o.target.ref, before: o.target.before },
    refs: o.refs.map((r) => ({ ref: r.ref, before: r.before, after: r.after })),
    indexBefore: o.indexBefore,
    ...(o.staged === undefined ? {} : { staged: { index: o.staged.index } }),
  };
}

function cherryPickResult(o: RewriteOutcome & { readonly picked: number }): CherryPickResultDto {
  return { ...outcome(o), picked: o.picked };
}

function sequenceResult(r: {
  readonly status: 'completed' | 'upToDate' | 'stopped';
  readonly reason?: SequenceResultDto['reason'] | undefined;
  readonly operation?: SequenceResultDto['operation'] | undefined;
  readonly conflicts: readonly ConflictSummary[];
  readonly head: string | null;
}): SequenceResultDto {
  return {
    status: r.status,
    ...opt('reason', r.reason),
    ...opt('operation', r.operation),
    conflicts: conflictSummaries(r.conflicts),
    head: r.head,
  };
}

function abortResult(r: {
  readonly aborted: AbortResultDto['aborted'];
  readonly head: string | null;
}): AbortResultDto {
  return { aborted: r.aborted, head: r.head };
}

function resolvedResult(r: { readonly paths: readonly string[]; readonly remaining: number }) {
  return { paths: [...r.paths], remaining: r.remaining };
}

function operationState(s: RepositoryOperationState): OperationStateDto {
  switch (s.kind) {
    case 'none':
    case 'bisect':
      return { kind: s.kind };
    case 'merge':
      return { kind: 'merge', heads: [...s.heads] };
    case 'rebase':
      return {
        kind: 'rebase',
        interactive: s.interactive,
        ...opt('onto', s.onto),
        ...(s.headName === undefined ? {} : { headName: redactedText(s.headName) }),
        ...opt('current', s.current),
        ...opt('total', s.total),
      };
    case 'cherryPick':
      return { kind: 'cherryPick', head: s.head };
    case 'revert':
      return { kind: 'revert', head: s.head };
  }
}

function conflictEntry(e: ConflictEntry): ConflictEntryDto {
  const stage = (s: { readonly mode: string; readonly oid: string }) => ({
    mode: s.mode,
    oid: s.oid,
  });
  return {
    path: e.path,
    pathLossy: e.pathLossy,
    kind: e.kind,
    type: e.type,
    ...(e.base === undefined ? {} : { base: stage(e.base) }),
    ...(e.ours === undefined ? {} : { ours: stage(e.ours) }),
    ...(e.theirs === undefined ? {} : { theirs: stage(e.theirs) }),
  };
}

function banner(b: OperationBanner): BannerDto {
  return {
    operation: operationState(b.operation),
    kind: b.kind,
    conflicts: b.conflicts.map(conflictEntry),
    ...opt('stoppedAt', b.stoppedAt),
    ...(b.progress === undefined
      ? {}
      : { progress: { current: b.progress.current, total: b.progress.total } }),
    ...opt('remaining', b.remaining),
    sides: { ours: redactedText(b.sides.ours), theirs: redactedText(b.sides.theirs) },
    actions: { continue: b.actions.continue, skip: b.actions.skip, abort: b.actions.abort },
  };
}

function conflictList(l: ConflictList) {
  return {
    operation: operationState(l.operation),
    entries: l.entries.map(conflictEntry),
    sides: { ours: redactedText(l.sides.ours), theirs: redactedText(l.sides.theirs) },
  };
}

function label(l: SideLabel) {
  return {
    kind: l.kind,
    ...(l.raw === undefined ? {} : { raw: redactedText(l.raw) }),
    ...(l.ref === undefined ? {} : { ref: redactedText(l.ref) }),
    ...opt('commit', l.commit),
    ...(l.subject === undefined ? {} : { subject: redactedText(l.subject) }),
    ...(l.path === undefined ? {} : { path: l.path }),
    ...(l.display === undefined ? {} : { display: redactedText(l.display) }),
  };
}

function conflictFileView(v: ConflictFileView): ConflictFileViewDto {
  return {
    path: v.path,
    style: v.file.style,
    markerSize: v.file.markerSize,
    eol: v.file.eol,
    segments: v.file.segments.map((s) =>
      s.kind === 'context'
        ? { kind: 'context' as const, startLine: s.startLine, text: s.text }
        : {
            kind: 'conflict' as const,
            index: s.index,
            startLine: s.startLine,
            endLine: s.endLine,
            ours: s.ours,
            ...opt('base', s.base),
            theirs: s.theirs,
            labels: { ...s.labels },
          },
    ),
    sides: {
      ours: label(v.labels.ours),
      ...(v.labels.base === undefined ? {} : { base: label(v.labels.base) }),
      theirs: label(v.labels.theirs),
    },
  };
}

/**
 * UTF-8 text of `bytes`, or `null` for binary content (NUL or invalid UTF-8). A `truncated`
 * content may end inside a multi-byte character: it is decoded in stream mode, which drops that
 * incomplete tail instead of taking the whole text for binary.
 */
function textOf(bytes: Uint8Array, truncated: boolean): string | null {
  for (const b of bytes) if (b === 0) return null;
  try {
    return new TextDecoder('utf-8', { fatal: true, ignoreBOM: true }).decode(bytes, {
      stream: truncated,
    });
  } catch {
    // Not UTF-8: an expected input, shown as binary.
    return null;
  }
}

function stageContent(s: StageContent): StageContentDto {
  return {
    mode: s.mode,
    oid: s.oid,
    size: s.size,
    truncated: s.truncated,
    text: s.mode === '160000' ? null : textOf(s.bytes, s.truncated),
  };
}

function conflictStages(s: ConflictStages): ConflictStagesDto {
  return {
    path: s.path,
    kind: s.kind,
    type: s.type,
    ...(s.base === undefined ? {} : { base: stageContent(s.base) }),
    ...(s.ours === undefined ? {} : { ours: stageContent(s.ours) }),
    ...(s.theirs === undefined ? {} : { theirs: stageContent(s.theirs) }),
  };
}

function mergePreview(p: MergePreview) {
  return {
    tree: p.tree,
    clean: p.clean,
    conflicts: p.conflicts.map(conflictEntry),
    messages: p.messages.map((m) => ({
      paths: [...m.paths],
      type: m.type,
      message: redactedText(m.message),
    })),
  };
}

function mergeAnalysis(a: MergeAnalysis): MergeAnalysisDto {
  return {
    ours: a.ours,
    theirs: a.theirs,
    mergeBase: a.mergeBase,
    upToDate: a.upToDate,
    fastForward: a.fastForward,
    ...(a.preview === undefined ? {} : { preview: mergePreview(a.preview) }),
  };
}

/** The wire form of a plan entry (the application's `PlanEntry` is already plain JSON). */
function planEntry(e: RebasePlan['entries'][number]): PlanEntryDto {
  switch (e.action) {
    case 'exec':
      return { action: 'exec', command: e.command };
    case 'break':
      return { action: 'break' };
    case 'label':
    case 'reset':
      return { action: e.action, label: e.label };
    case 'merge':
      return {
        action: 'merge',
        heads: [...e.heads],
        ...opt('original', e.original),
        ...opt('message', e.message),
      };
    case 'update-ref':
      return { action: 'update-ref', ref: e.ref };
    case 'pick':
    case 'reword':
    case 'edit':
    case 'squash':
    case 'fixup':
    case 'drop':
      return {
        action: e.action,
        oid: e.oid,
        ...opt('subject', e.subject),
        ...opt('message', e.message),
        ...opt('fixupMessage', e.fixupMessage),
      };
  }
}

function plan(p: RebasePlan): PlanDto {
  const r = p.range;
  return {
    entries: p.entries.map(planEntry),
    todo: p.toTodo(),
    ...(r === undefined
      ? {}
      : {
          range: {
            ...opt('upstream', r.upstream),
            ...opt('onto', r.onto),
            ...opt('from', r.from),
            ...opt('to', r.to),
            ...opt('root', r.root),
          },
        }),
    plain: p.isPlain,
  };
}

/** Mappers of the rewrite group. */
export const rewriteDto = {
  warning,
  commandResult,
  outcome,
  cherryPickResult,
  sequenceResult,
  abortResult,
  resolvedResult,
  operationState,
  conflictEntry,
  banner,
  conflictList,
  conflictFileView,
  conflictStages,
  mergeAnalysis,
  plan,
  planEntry,
} as const;
