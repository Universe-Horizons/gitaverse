/** Readable projections of parser output for assertions and golden files (test code only). */
import type { ColumnarBatch } from '@git-averse/domain';

export interface GraphRow {
  readonly oid: string;
  readonly parents: readonly string[];
  readonly time: number;
  readonly name: string;
  readonly email: string;
  readonly subject: string;
  readonly isMerge: boolean;
}

export function hexOf(bytes: Uint8Array, from = 0, to = bytes.length): string {
  let s = '';
  for (let i = from; i < to; i++) s += (bytes[i] ?? 0).toString(16).padStart(2, '0');
  return s;
}

/** One row per commit of the batches, in order. */
export function batchRows(batches: readonly ColumnarBatch[]): GraphRow[] {
  const rows: GraphRow[] = [];
  for (const b of batches) {
    const len = b.oidLen;
    for (let i = 0; i < b.count; i++) {
      const parents: string[] = [];
      const from = b.parentOffsets[i] ?? 0;
      const to = b.parentOffsets[i + 1] ?? 0;
      for (let p = from; p < to; p++) parents.push(hexOf(b.parentOids, p * len, (p + 1) * len));
      rows.push({
        oid: hexOf(b.oids, i * len, (i + 1) * len),
        parents,
        time: b.authorTimes[i] ?? Number.NaN,
        name: b.authorNames[i] ?? '',
        email: b.authorEmails[i] ?? '',
        subject: b.subjects[i] ?? '',
        isMerge: b.isMerge[i] === 1,
      });
    }
  }
  return rows;
}
