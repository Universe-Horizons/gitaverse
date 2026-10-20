import { describe, expect, it } from 'vitest';

import {
  checkTraceability,
  parseFeatureCatalogue,
  parseTraceabilityTable,
  versionValue,
} from './traceability.js';

const catalogue = `
# Feature Catalogue

| ID | Feature | Description | Commercial tier | Prio | Target version | Status |
|---|---|---|---|---|---|---|
| F-001 | Graph | lanes | Free | P0 | 0.1.0 | Planned |
| F-002 | WIP | node | Free | P0 | 0.6.0 | Planned |
| F-003 | Minimap | strip | Free | P2 | 1.0.0 | Planned |
| F-004 | MCP | later | Free | P3 | post-1.0 | Planned |

Other table without the right columns:

| Name | Value |
|---|---|
| F-999 | x |
`;

const plan = `
## 6. Later

| Feature | Version | Owner module(s) |
|---|---|---|
| F-002 | 0.6 | M-01 |

## 7. Traceability (feature → owner)

| Feature | Version | Owner module(s) | Test layers | Note |
|---|---|---|---|---|
| F-001 | 0.1 | M-05, M-06 | G | |
| F-010–F-012 | 0.3 | M-25 | C | |
| F-020..F-021 | 0.3 | M-25 | C | |

## 8. Next
| F-002 | 0.6 | M-01 | | |
`;

describe('parseFeatureCatalogue', () => {
  it('reads ID and target version columns and ignores unrelated tables', () => {
    expect(parseFeatureCatalogue(catalogue)).toEqual([
      { id: 'F-001', target: '0.1.0' },
      { id: 'F-002', target: '0.6.0' },
      { id: 'F-003', target: '1.0.0' },
      { id: 'F-004', target: 'post-1.0' },
    ]);
  });
});

describe('parseTraceabilityTable', () => {
  it('only reads section 7 and expands ranges', () => {
    const rows = parseTraceabilityTable(plan);
    expect(rows.flatMap((r) => r.ids)).toEqual([
      'F-001',
      'F-010',
      'F-011',
      'F-012',
      'F-020',
      'F-021',
    ]);
  });
});

describe('versionValue', () => {
  it('orders versions and rejects non-numeric targets', () => {
    expect(versionValue('0.6.0')).toBeLessThan(versionValue('1.0.0') ?? 0);
    expect(versionValue('0.6')).toBe(versionValue('0.6.0'));
    expect(versionValue('post-1.0')).toBeUndefined();
  });
});

describe('checkTraceability', () => {
  it('reports in-scope features without an owner row', () => {
    const report = checkTraceability(
      parseFeatureCatalogue(catalogue),
      parseTraceabilityTable(plan),
    );
    expect(report.checked).toBe(2);
    expect(report.missing).toEqual([{ id: 'F-002', target: '0.6.0' }]);
    expect(report.unknown).toContain('F-010');
  });

  it('treats an empty owner cell as no owner', () => {
    const report = checkTraceability(
      [{ id: 'F-001', target: '0.1.0' }],
      [{ ids: ['F-001'], owners: '—' }],
    );
    expect(report.missing).toHaveLength(1);
  });
});
