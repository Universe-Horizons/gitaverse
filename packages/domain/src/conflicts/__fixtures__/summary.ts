/** A readable, JSON-stable view of a parsed file for golden expectations (test code only). */
import type { ConflictFile } from '../types.js';

export function summarize(f: ConflictFile): Readonly<Record<string, unknown>> {
  return {
    style: f.style,
    markerSize: f.markerSize,
    eol: f.eol,
    segments: f.segments.map((s) =>
      s.kind === 'context'
        ? { kind: s.kind, startLine: s.startLine, text: s.text }
        : {
            kind: s.kind,
            index: s.index,
            startLine: s.startLine,
            endLine: s.endLine,
            labels: s.labels,
            markers: s.markers,
            ours: s.ours,
            ...(s.base === undefined ? {} : { base: s.base }),
            theirs: s.theirs,
          },
    ),
  };
}
