/**
 * Output of the developer CLI: redacted error text and the plain-text renderings of each view
 * (the `--json` output is the API's own DTO and needs no formatting).
 */
import type {
  CommitDetailsDto,
  DiffDto,
  DoctorCheck,
  GraphRowDto,
  RefsViewDto,
  StatusDto,
} from '@git-averse/api';
import { redact } from '@git-averse/kernel';

/** The part of `AppError` / `ErrorDto` the CLI prints. */
export interface PrintableError {
  readonly code: string;
  readonly message: {
    readonly key: string;
    readonly fallback: string;
    readonly params?: Readonly<Record<string, string | number>> | undefined;
  };
  readonly details?: Readonly<Record<string, unknown>> | undefined;
}

/** `fallback` with its `{name}` placeholders filled from `params` (unknown names stay). */
export function renderMessage(message: PrintableError['message']): string {
  const params = message.params;
  if (params === undefined) return message.fallback;
  return message.fallback.replace(/\{(\w+)\}/g, (whole, name: string) => {
    const v = params[name];
    return v === undefined ? whole : String(v);
  });
}

function oneLine(text: string): string {
  return text.replace(/\r?\n/g, ' ').trim();
}

/**
 * One line `error: <Code>: <message>` (plus the stderr tail of a failed git command, indented),
 * redacted: credentials in URLs and registered secrets never reach the terminal.
 */
export function formatError(error: PrintableError): string {
  const lines = [`error: ${error.code}: ${oneLine(renderMessage(error.message))}`];
  const tail = error.details?.['stderrTail'];
  if (typeof tail === 'string' && tail.trim() !== '') {
    for (const l of tail.trimEnd().split(/\r?\n/).slice(-5)) lines.push(`  ${l}`);
  }
  return String(redact(lines.join('\n')));
}

/** `error` as a JSON line (`--json` mode keeps stderr machine-readable too). */
export function formatErrorJson(error: PrintableError): string {
  const copy = {
    code: error.code,
    message: { ...error.message },
    details: error.details ?? {},
  };
  // redact() of a plain object returns a plain object with the same keys.
  return JSON.stringify({ error: redact(copy) });
}

const shortOid = (oid: string | undefined): string => (oid === undefined ? '' : oid.slice(0, 8));

/** `doctor` as text: one line per check, `ok` or `FAIL`. */
export function renderDoctor(r: {
  readonly version: string;
  readonly protocol: number;
  readonly checks: readonly DoctorCheck[];
}): string {
  const lines = [`git-averse-core ${r.version} (protocol ${String(r.protocol)})`];
  for (const c of r.checks) {
    lines.push(`${c.ok ? 'ok  ' : 'FAIL'} ${c.id.padEnd(10)} ${oneLine(renderMessage(c.message))}`);
  }
  return `${lines.join('\n')}\n`;
}

/** The graph rows: `<oid8> <lane> <subject> (labels)`. */
export function renderGraph(rows: readonly GraphRowDto[]): string {
  return rows
    .map((r) => {
      const labels = r.labels.map((l) => l.name).join(', ');
      const subject = r.synthetic === undefined ? r.subject : `[${r.synthetic.kind}] ${r.subject}`;
      return `${shortOid(r.oid)} ${String(r.lane).padStart(2)} ${oneLine(subject)}${labels === '' ? '' : ` (${labels})`}`;
    })
    .join('\n')
    .concat(rows.length === 0 ? '' : '\n');
}

/** Branches, remotes, tags and stashes, one per line. */
export function renderRefs(v: RefsViewDto): string {
  const lines: string[] = [];
  const head = v.head.kind === 'branch' ? `on ${v.head.ref ?? '?'}` : v.head.kind;
  lines.push(`HEAD ${head} ${shortOid(v.head.oid)}`.trimEnd());
  for (const r of v.local) lines.push(`${r.isHead ? '*' : ' '} ${r.name} ${shortOid(r.oid)}`);
  for (const g of v.remotes) for (const r of g.refs) lines.push(`  ${r.name} ${shortOid(r.oid)}`);
  for (const t of v.tags) lines.push(`  tag ${t.name} ${shortOid(t.oid)}`);
  for (const s of v.stashes) lines.push(`  stash@{${String(s.index)}} ${oneLine(s.message)}`);
  return `${lines.join('\n')}\n`;
}

/** Porcelain-like status. */
export function renderStatus(s: StatusDto): string {
  const head =
    s.head.kind === 'branch'
      ? `## ${s.head.ref ?? '?'}`
      : s.head.kind === 'detached'
        ? `## HEAD (detached at ${shortOid(s.head.oid)})`
        : '## (no commits yet)';
  const lines = [head];
  const code = (c: string): string => (c === '.' ? ' ' : c);
  for (const e of s.entries) {
    const from = e.origPath === undefined ? '' : `${e.origPath} -> `;
    lines.push(`${code(e.index)}${code(e.worktree)} ${from}${e.path}`);
  }
  if (s.truncated) lines.push('(list truncated)');
  return `${lines.join('\n')}\n`;
}

/** A diff summary: `<status> <path> +a -d`. */
export function renderDiff(d: DiffDto): string {
  const lines = d.files.map((f) => {
    const from = f.origPath === undefined ? '' : `${f.origPath} -> `;
    const stat = f.binary ? 'binary' : `+${String(f.additions ?? 0)} -${String(f.deletions ?? 0)}`;
    return `${f.status} ${from}${f.path} ${stat}`;
  });
  if (d.truncated) lines.push('(list truncated)');
  return lines.length === 0 ? '(no changes)\n' : `${lines.join('\n')}\n`;
}

/** File history entries: `<oid8> <status> <path> <subject>`. */
export function renderHistory(
  items: readonly {
    readonly commit: { readonly oid: string; readonly subject: string };
    readonly status: string;
    readonly path: string;
  }[],
): string {
  return items.length === 0
    ? '(no history)\n'
    : `${items.map((h) => `${shortOid(h.commit.oid)} ${h.status} ${h.path} ${oneLine(h.commit.subject)}`).join('\n')}\n`;
}

/** Commit details: header, message and changed files. */
export function renderDetails(d: CommitDetailsDto): string {
  const c = d.commit;
  const lines = [
    `commit ${c.oid}`,
    `Author: ${c.author.name} <${c.author.email}>`,
    ...(d.parents.length > 0
      ? [`Parents: ${d.parents.map((p) => shortOid(p.oid)).join(' ')}`]
      : []),
    ...(d.refs.length > 0 ? [`Refs: ${d.refs.map((r) => r.name).join(', ')}`] : []),
    '',
    `    ${c.subject}`,
    ...(c.body.trim() === ''
      ? []
      : [
          '',
          ...c.body
            .trimEnd()
            .split(/\r?\n/)
            .map((l) => `    ${l}`),
        ]),
    '',
    renderDiff(d.files).trimEnd(),
  ];
  return `${lines.join('\n')}\n`;
}
