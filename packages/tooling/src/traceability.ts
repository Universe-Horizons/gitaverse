/**
 * Feature traceability check: every feature in `docs/documentation/features.md` targeted at a
 * version up to `maxVersion` must have an owner row in section 7 of
 * `docs/management/implementation-plan.md`.
 */

/** A feature row from the catalogue. */
export interface CatalogueFeature {
  readonly id: string;
  readonly target: string;
}

/** A row of the traceability table. */
export interface TraceabilityRow {
  readonly ids: readonly string[];
  readonly owners: string;
}

/** Result of comparing the catalogue with the traceability table. */
export interface TraceabilityReport {
  readonly checked: number;
  readonly missing: readonly CatalogueFeature[];
  readonly unknown: readonly string[];
}

function cells(line: string): string[] {
  const trimmed = line.trim();
  if (!trimmed.startsWith('|')) return [];
  return trimmed
    .replace(/^\|/, '')
    .replace(/\|$/, '')
    .split('|')
    .map((c) => c.trim());
}

function isSeparator(row: readonly string[]): boolean {
  return row.length > 0 && row.every((c) => /^:?-{3,}:?$/.test(c));
}

/** Parses every Markdown table of the feature catalogue that has `ID` and `Target version` columns. */
export function parseFeatureCatalogue(markdown: string): CatalogueFeature[] {
  const features: CatalogueFeature[] = [];
  let idCol = -1;
  let targetCol = -1;
  for (const line of markdown.split(/\r?\n/)) {
    const row = cells(line);
    if (row.length === 0) {
      idCol = -1;
      targetCol = -1;
      continue;
    }
    if (isSeparator(row)) continue;
    if (idCol === -1) {
      idCol = row.findIndex((c) => c.toLowerCase() === 'id');
      targetCol = row.findIndex((c) => c.toLowerCase().startsWith('target'));
      if (idCol === -1 || targetCol === -1) {
        idCol = -2;
      }
      continue;
    }
    if (idCol < 0) continue;
    const id = row[idCol];
    const target = row[targetCol];
    if (id !== undefined && target !== undefined && /^F-\d{3}$/.test(id)) {
      features.push({ id, target });
    }
  }
  return features;
}

function expandIds(cell: string): string[] {
  const ids: string[] = [];
  const range = /F-(\d{3})\s*(?:–|—|-|\.\.)\s*F-(\d{3})|F-(\d{3})/g;
  for (const m of cell.matchAll(range)) {
    const [, from, to, single] = m;
    if (from !== undefined && to !== undefined) {
      for (let n = Number(from); n <= Number(to); n++) ids.push(`F-${String(n).padStart(3, '0')}`);
    } else if (single !== undefined) {
      ids.push(`F-${single}`);
    }
  }
  return ids;
}

/** Parses the table under the `## 7. Traceability` heading of the implementation plan. */
export function parseTraceabilityTable(markdown: string): TraceabilityRow[] {
  const rows: TraceabilityRow[] = [];
  let inSection = false;
  for (const line of markdown.split(/\r?\n/)) {
    if (/^##\s/.test(line)) {
      inSection = /^##\s+\d*\.?\s*Traceability/i.test(line);
      continue;
    }
    if (!inSection) continue;
    const row = cells(line);
    if (row.length < 3 || isSeparator(row)) continue;
    const ids = expandIds(row[0] ?? '');
    if (ids.length === 0) continue;
    rows.push({ ids, owners: row[2] ?? '' });
  }
  return rows;
}

/** Parses `0.1.0`, `0.6`, `1.0.0` into a comparable number; anything else (e.g. `post-1.0`) is undefined. */
export function versionValue(target: string): number | undefined {
  const m = /^(\d+)\.(\d+)(?:\.\d+)?$/.exec(target.trim());
  if (m === null) return undefined;
  return Number(m[1]) * 1000 + Number(m[2]);
}

/** Compares the catalogue with the table; features targeted at `<= maxVersion` need an owner row. */
export function checkTraceability(
  catalogue: readonly CatalogueFeature[],
  table: readonly TraceabilityRow[],
  maxVersion = '0.6',
): TraceabilityReport {
  const limit = versionValue(maxVersion) ?? 0;
  const owned = new Set<string>();
  for (const row of table) {
    const owner = row.owners.replace(/[—–-]/g, '').trim();
    if (owner === '') continue;
    for (const id of row.ids) owned.add(id);
  }
  const inScope = catalogue.filter((f) => {
    const v = versionValue(f.target);
    return v !== undefined && v <= limit;
  });
  const known = new Set(catalogue.map((f) => f.id));
  return {
    checked: inScope.length,
    missing: inScope.filter((f) => !owned.has(f.id)),
    unknown: [...owned].filter((id) => !known.has(id)).sort(),
  };
}
