/**
 * CI check: every feature targeted at <= 0.6 in docs/documentation/features.md has an owner row
 * in the traceability table (section 7) of docs/management/implementation-plan.md.
 *
 * Usage: npm run check:traceability [-- --strict] [--max-version 0.6]
 * Lenient by default (prints the gaps, exits 0); `--strict` exits 1 on gaps.
 */
import { readFileSync } from 'node:fs';
import { dirname, join } from 'node:path';
import { fileURLToPath } from 'node:url';

import { checkTraceability, parseFeatureCatalogue, parseTraceabilityTable } from '../src/index.js';

const repoRoot = join(dirname(fileURLToPath(import.meta.url)), '../../..');
const args = process.argv.slice(2);
const strict = args.includes('--strict');
const maxIdx = args.indexOf('--max-version');
const maxVersion = maxIdx >= 0 ? (args[maxIdx + 1] ?? '0.6') : '0.6';

const catalogue = parseFeatureCatalogue(
  readFileSync(join(repoRoot, 'docs/documentation/features.md'), 'utf8'),
);
const table = parseTraceabilityTable(
  readFileSync(join(repoRoot, 'docs/management/implementation-plan.md'), 'utf8'),
);
const report = checkTraceability(catalogue, table, maxVersion);

console.log(
  `traceability: ${String(report.checked)} features targeted at <= ${maxVersion}, ${String(report.missing.length)} without an owner row`,
);
for (const f of report.missing) console.log(`  missing owner: ${f.id} (target ${f.target})`);
if (report.unknown.length > 0) {
  console.log(`  note: owner rows for ids not in the catalogue: ${report.unknown.join(', ')}`);
}
if (report.missing.length > 0 && strict) process.exitCode = 1;
