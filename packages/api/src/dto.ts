/**
 * DTO mappers (DTO / Mapper pattern): domain and application values to their wire form.
 *
 * Mappers copy only the fields of the wire schema, so internal properties never leak; brands
 * fall away (DTO fields are plain strings); maps become arrays; errors are redacted again and
 * lose their `cause`. Graph rows become columnar typed arrays.
 */
import type {
  AvatarRef,
  BlobView,
  CommitDetailsView,
  FileDiffView,
  GraphHandle,
  GraphRowsView,
  RefsView,
  RepoSummary,
} from '@git-averse/application';
import {
  UNLOADED_ROW,
  type Blob,
  type BlobInfo,
  type Commit,
  type CommitSummary,
  type ConfigEntry,
  type Diff,
  type FileDiff,
  type FileDiffSummary,
  type FileHistoryEntry,
  type HeadState,
  type Hunk,
  type Ref,
  type RepositoryInfo,
  type RowLabel,
  type Signature,
  type SignatureStatus,
  type StashRef,
  type StatusEntry,
  type SyntheticRow,
  type TagAnnotation,
  type WorkingTreeStatus,
} from '@git-averse/domain';
import type { AppError, LogRecord } from '@git-averse/kernel';

import { errorDtoOf, toJsonObject } from './internal/json-safe.js';
import {
  GRAPH_EDGE_WORDS,
  type AvatarRefDto,
  type BlobDto,
  type BlobInfoDto,
  type CommitDetailsDto,
  type CommitDto,
  type CommitSummaryDto,
  type DiffDto,
  type ErrorDto,
  type FileDiffDto,
  type GraphHandleDto,
  type GraphRowsDto,
  type LogRecordDto,
  type RefDto,
  type RefsViewDto,
  type RepoSummaryDto,
  type RepositoryInfoDto,
  type RowLabelDto,
  type StashDto,
  type StatusDto,
  type SyntheticRowDto,
} from './schemas/common.js';

type SignatureDto = CommitDto['author'];

function signature(s: Signature): SignatureDto {
  return { name: s.name, email: s.email, time: s.time, offsetMinutes: s.offsetMinutes };
}

function signatureStatus(s: SignatureStatus): NonNullable<CommitDto['signature']> {
  return { state: s.state, signer: s.signer, key: s.key };
}

function commit(c: Commit): CommitDto {
  return {
    oid: c.oid,
    tree: c.tree,
    parents: c.parents.slice(),
    author: signature(c.author),
    committer: signature(c.committer),
    subject: c.subject,
    body: c.body,
    signature: c.signature === undefined ? undefined : signatureStatus(c.signature),
    trailers: c.trailers?.map((t) => ({ token: t.token, value: t.value })),
  };
}

function commitSummary(c: CommitSummary): CommitSummaryDto {
  return {
    oid: c.oid,
    parents: c.parents.slice(),
    author: signature(c.author),
    subject: c.subject,
  };
}

function annotation(a: TagAnnotation): NonNullable<RefDto['annotation']> {
  return {
    tagger: a.tagger === undefined ? undefined : signature(a.tagger),
    subject: a.subject,
    body: a.body,
    signature: a.signature === undefined ? undefined : signatureStatus(a.signature),
  };
}

function ref(r: Ref): RefDto {
  return {
    name: r.name,
    oid: r.oid,
    objectType: r.objectType,
    peeled: r.peeled,
    isHead: r.isHead,
    upstream: r.upstream,
    upstreamRemote: r.upstreamRemote,
    track:
      r.track === undefined
        ? undefined
        : { ahead: r.track.ahead, behind: r.track.behind, gone: r.track.gone },
    worktreePath: r.worktreePath,
    annotation: r.annotation === undefined ? undefined : annotation(r.annotation),
    aheadBehindHead:
      r.aheadBehindHead === undefined
        ? undefined
        : { ahead: r.aheadBehindHead.ahead, behind: r.aheadBehindHead.behind },
  };
}

function stash(s: StashRef): StashDto {
  return {
    index: s.index,
    oid: s.oid,
    baseOid: s.baseOid,
    indexOid: s.indexOid,
    untrackedOid: s.untrackedOid,
    message: s.message,
    time: s.time,
  };
}

function head(h: HeadState): StatusDto['head'] {
  return { kind: h.kind, ref: h.ref, oid: h.oid };
}

function refsView(v: RefsView): RefsViewDto {
  return {
    head: head(v.head),
    local: v.local.map(ref),
    remotes: v.remotes.map((g) => ({ remote: g.remote, refs: g.refs.map(ref) })),
    tags: v.tags.map(ref),
    stashes: v.stashes.map(stash),
    counts: { ...v.counts },
    generations: { refs: v.generations.refs, head: v.generations.head, stash: v.generations.stash },
  };
}

function statusEntry(e: StatusEntry): StatusDto['entries'][number] {
  return {
    path: e.path,
    origPath: e.origPath,
    index: e.index,
    worktree: e.worktree,
    submodule: e.submodule === undefined ? undefined : { ...e.submodule },
    modes: { head: e.modes.head, index: e.modes.index, worktree: e.modes.worktree },
    conflict: e.conflict,
    pathLossy: e.pathLossy,
  };
}

function operation(op: WorkingTreeStatus['operation']): StatusDto['operation'] {
  switch (op.kind) {
    case 'none':
    case 'bisect':
      return { kind: op.kind };
    case 'merge':
      return { kind: 'merge', heads: op.heads.slice() };
    case 'rebase':
      return {
        kind: 'rebase',
        interactive: op.interactive,
        onto: op.onto,
        headName: op.headName,
        current: op.current,
        total: op.total,
      };
    case 'cherryPick':
    case 'revert':
      return { kind: op.kind, head: op.head };
  }
}

function status(s: WorkingTreeStatus): StatusDto {
  return {
    head: head(s.head),
    upstream:
      s.upstream === undefined
        ? undefined
        : { ref: s.upstream.ref, ahead: s.upstream.ahead, behind: s.upstream.behind },
    entries: s.entries.map(statusEntry),
    stashCount: s.stashCount,
    operation: operation(s.operation),
    untrackedMode: s.untrackedMode,
    truncated: s.truncated,
  };
}

function fileSummary(f: FileDiffSummary): DiffDto['files'][number] {
  return {
    path: f.path,
    origPath: f.origPath,
    status: f.status,
    similarity: f.similarity,
    additions: f.additions,
    deletions: f.deletions,
    binary: f.binary,
    modeOld: f.modeOld,
    modeNew: f.modeNew,
    submodule: f.submodule,
  };
}

function diff(d: Diff): DiffDto {
  return { files: d.files.map(fileSummary), truncated: d.truncated };
}

function hunk(h: Hunk): FileDiffDto['hunks'][number] {
  return {
    header: { ...h.header },
    lines: h.lines.map((l) => ({
      kind: l.kind,
      text: l.text,
      oldNo: l.oldNo,
      newNo: l.newNo,
      noNewline: l.noNewline,
    })),
  };
}

function fileDiff(f: FileDiff | FileDiffView): FileDiffDto {
  const words = 'words' in f ? f.words : undefined;
  return {
    ...fileSummary(f),
    hunks: f.hunks.map(hunk),
    eol: f.eol,
    truncated: f.truncated,
    noNewlineAtEof: { old: f.noNewlineAtEof.old, new: f.noNewlineAtEof.new },
    words: words?.map((p) => ({
      delIndex: p.delIndex,
      addIndex: p.addIndex,
      segments: p.segments.map((s) => ({ kind: s.kind, text: s.text })),
      similarity: p.similarity,
    })),
  };
}

function blobInfo(i: BlobInfo): BlobInfoDto {
  return { isBinary: i.isBinary, mime: i.mime, size: i.size };
}

function blob(b: Blob | BlobView): BlobDto {
  const text = 'text' in b ? b.text : undefined;
  return {
    oid: b.oid,
    size: b.size,
    // A copy into a plain Uint8Array: the engine's buffer may be a view into a larger, pooled
    // one, and for a Node Buffer (a Uint8Array subclass) `.slice()` would be another view.
    bytes: new Uint8Array(b.bytes),
    truncated: b.truncated,
    info: blobInfo(b.info),
    text:
      text === undefined
        ? undefined
        : {
            encoding: text.encoding,
            eol: text.eol,
            content: text.content,
            lossy: text.lossy,
            bom: text.bom,
          },
  };
}

function rowLabel(l: RowLabel): RowLabelDto {
  return {
    kind: l.kind,
    ref: l.ref,
    name: l.name,
    isHead: l.isHead,
    grouped: l.grouped.slice(),
    decorations: l.decorations.map((d) => ({
      kind: d.kind,
      text: d.text,
      data: d.data === undefined ? undefined : { ...d.data },
    })),
  };
}

function syntheticRow(s: SyntheticRow): SyntheticRowDto {
  if (s.kind === 'stash') {
    return {
      kind: 'stash',
      id: s.id,
      index: s.index,
      oid: s.oid,
      parent: s.parent,
      message: s.message,
      time: s.time,
    };
  }
  return {
    kind: 'wip',
    id: s.id,
    worktreePath: s.worktreePath,
    isMain: s.isMain,
    parent: s.parent,
    branch: s.branch,
    counts: s.counts === undefined ? undefined : { ...s.counts },
    operation: s.operation,
  };
}

const edgeKindCode = { parent: 0, merge: 1 } as const;

/** Columnar, typed-array form of a rows window (see {@link GraphRowsDto}). */
function graphRows(v: GraphRowsView): GraphRowsDto {
  const n = v.rows.length;
  let edgeCount = 0;
  for (const r of v.rows) edgeCount += r.edges.length;
  const lanes = new Uint32Array(n);
  const colors = new Uint32Array(n);
  const authorIds = new Int32Array(n);
  const times = new Float64Array(n);
  const flags = new Uint8Array(n);
  const edgeOffsets = new Uint32Array(n + 1);
  const edges = new Uint32Array(edgeCount * GRAPH_EDGE_WORDS);
  const oids: string[] = [];
  const subjects: string[] = [];
  const labels: GraphRowsDto['labels'] = [];
  const synthetic: GraphRowsDto['synthetic'] = [];
  let e = 0;
  v.rows.forEach((r, i) => {
    oids.push(r.oid);
    subjects.push(r.subject);
    lanes[i] = r.lane;
    colors[i] = r.color;
    authorIds[i] = r.authorId;
    times[i] = r.time;
    flags[i] = r.isMerge ? 1 : 0;
    edgeOffsets[i] = e;
    for (const edge of r.edges) {
      const w = e * GRAPH_EDGE_WORDS;
      edges[w] = edge.fromLane;
      edges[w + 1] = edge.toLane;
      edges[w + 2] = edge.toRow;
      edges[w + 3] = edgeKindCode[edge.kind];
      e++;
    }
    if (r.labels.length > 0) labels.push({ row: i, labels: r.labels.map(rowLabel) });
    if (r.synthetic !== undefined) synthetic.push({ row: i, value: syntheticRow(r.synthetic) });
  });
  edgeOffsets[n] = e;
  const authors = [...v.authors].map(([id, who]) => ({ id, name: who.name, email: who.email }));
  return {
    from: v.from,
    count: n,
    oids,
    lanes,
    colors,
    authorIds,
    times,
    flags,
    subjects,
    edgeOffsets,
    edges,
    labels,
    synthetic,
    authors,
  };
}

function graphHandle(h: GraphHandle, repoId: string): GraphHandleDto {
  return {
    id: h.id,
    repoId,
    refsGeneration: h.refsGeneration,
    total: h.total,
    complete: h.complete,
    order: h.order,
    commitGraph: h.commitGraph,
  };
}

function commitDetails(v: CommitDetailsView): CommitDetailsDto {
  return {
    commit: commit(v.commit),
    parents: v.parents.map(commitSummary),
    refs: v.refs.map(ref),
    signature: v.signature === undefined ? undefined : signatureStatus(v.signature),
    files: diff(v.files),
    trailers: v.trailers.map((t) => ({ token: t.token, value: t.value })),
    coAuthors: v.coAuthors.map((i) => ({ name: i.name, email: i.email })),
  };
}

function fileHistoryEntry(h: FileHistoryEntry) {
  return {
    commit: commitSummary(h.commit),
    path: h.path,
    previousPath: h.previousPath,
    status: h.status,
  };
}

function configEntry(c: ConfigEntry) {
  return { key: c.key, value: c.value, scope: c.scope, origin: c.origin };
}

function repository(info: RepositoryInfo, id: string = info.id): RepositoryInfoDto {
  return {
    id,
    worktree: info.worktree,
    gitDir: info.gitDir,
    commonDir: info.commonDir,
    isBare: info.isBare,
    isShallow: info.isShallow,
    objectFormat: info.objectFormat,
  };
}

function repoSummary(s: RepoSummary): RepoSummaryDto {
  return {
    id: s.id,
    path: s.path,
    gitDir: s.gitDir,
    commonDir: s.commonDir,
    worktreeGroup: s.worktreeGroup,
    isBare: s.isBare,
    isLinkedWorktree: s.isLinkedWorktree,
    visibility: s.visibility,
    watching: s.watching,
  };
}

function avatar(a: AvatarRef): AvatarRefDto {
  return a.kind === 'initials'
    ? { kind: 'initials', initials: a.initials, color: a.color }
    : { kind: 'image', url: a.url, provider: a.provider, initials: a.initials, color: a.color };
}

function logRecord(r: LogRecord): LogRecordDto {
  return { level: r.level, msg: r.msg, time: r.time, fields: toJsonObject(r.fields) };
}

/**
 * The DTO mappers. `error` is the only way an `AppError` crosses the boundary: it re-applies
 * redaction (secrets registered after the error was created are masked too), drops `cause`,
 * keeps only the 4 KB tail of process output and bounds every other string, the depth and the
 * entry counts of `details`.
 */
export const dto = {
  commit,
  commitSummary,
  ref,
  stash,
  refsView,
  status,
  diff,
  fileDiff,
  blob,
  blobInfo,
  graphRows,
  graphHandle,
  commitDetails,
  fileHistoryEntry,
  configEntry,
  repository,
  repoSummary,
  avatar,
  logRecord,
  error: (e: AppError): ErrorDto => errorDtoOf(e),
} as const;

/** A decoded graph edge; `toRow` is `null` while the target commit is not loaded. */
export interface GraphEdgeDto {
  readonly fromLane: number;
  readonly toLane: number;
  readonly toRow: number | null;
  readonly kind: 'parent' | 'merge';
}

/** One row of a {@link GraphRowsDto}, decoded (for hosts printing rows and for tests). */
export interface GraphRowDto {
  readonly row: number;
  readonly oid: string;
  readonly lane: number;
  readonly color: number;
  readonly authorId: number;
  readonly author?: { readonly name: string; readonly email: string };
  readonly time: number;
  readonly subject: string;
  readonly isMerge: boolean;
  readonly edges: readonly GraphEdgeDto[];
  readonly labels: readonly RowLabelDto[];
  readonly synthetic?: SyntheticRowDto;
}

/** Decodes the columnar rows window into one object per row (additive helper). */
export function graphRowsFromDto(d: GraphRowsDto): GraphRowDto[] {
  const labels = new Map(d.labels.map((l) => [l.row, l.labels]));
  const synthetic = new Map(d.synthetic.map((s) => [s.row, s.value]));
  const authors = new Map(d.authors.map((a) => [a.id, { name: a.name, email: a.email }]));
  const rows: GraphRowDto[] = [];
  for (let i = 0; i < d.count; i++) {
    const edges: GraphEdgeDto[] = [];
    for (let e = d.edgeOffsets[i] ?? 0; e < (d.edgeOffsets[i + 1] ?? 0); e++) {
      const w = e * GRAPH_EDGE_WORDS;
      const toRow = d.edges[w + 2] ?? 0;
      edges.push({
        fromLane: d.edges[w] ?? 0,
        toLane: d.edges[w + 1] ?? 0,
        toRow: toRow === UNLOADED_ROW ? null : toRow,
        kind: d.edges[w + 3] === 1 ? 'merge' : 'parent',
      });
    }
    const authorId = d.authorIds[i] ?? -1;
    const author = authors.get(authorId);
    const s = synthetic.get(i);
    rows.push({
      row: d.from + i,
      oid: d.oids[i] ?? '',
      lane: d.lanes[i] ?? 0,
      color: d.colors[i] ?? 0,
      authorId,
      ...(author === undefined ? {} : { author }),
      time: d.times[i] ?? 0,
      subject: d.subjects[i] ?? '',
      isMerge: ((d.flags[i] ?? 0) & 1) === 1,
      edges,
      labels: labels.get(i) ?? [],
      ...(s === undefined ? {} : { synthetic: s }),
    });
  }
  return rows;
}
