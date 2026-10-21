/** Loads recorded Azure DevOps responses and compares results with golden files. */
import { existsSync, mkdirSync, readFileSync, writeFileSync } from 'node:fs';
import { dirname, join } from 'node:path';
import { fileURLToPath } from 'node:url';

import { expect } from 'vitest';

const here = dirname(fileURLToPath(import.meta.url));

/** A recorded response body (`__fixtures__/recorded/<name>.json`). */
export function recorded(name: string): Record<string, unknown> {
  return JSON.parse(readFileSync(join(here, 'recorded', `${name}.json`), 'utf8')) as Record<
    string,
    unknown
  >;
}

/**
 * Compares `actual` (JSON-serialisable) with `__golden__/<name>.expected.json`; with
 * `GOLDEN_RECORD=1` the file is rewritten instead.
 */
export function expectGolden(name: string, actual: unknown): void {
  const file = join(here, '..', '__golden__', `${name}.expected.json`);
  const text = `${JSON.stringify(actual, null, 2)}\n`;
  if (process.env['GOLDEN_RECORD'] === '1') {
    mkdirSync(dirname(file), { recursive: true });
    writeFileSync(file, text);
    return;
  }
  expect(existsSync(file), `missing golden ${file}; run with GOLDEN_RECORD=1`).toBe(true);
  expect(JSON.parse(text)).toEqual(JSON.parse(readFileSync(file, 'utf8')));
}
