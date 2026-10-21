/**
 * Pins `hosting-types.ts` to its source of truth, M-33's `ports.ts`, until the types move into
 * `@git-averse/ports` (then this file and the copy are deleted). A drift would make the factory
 * built here unassignable to the registry's `ProviderFactory` at integration time.
 */
import { existsSync, readFileSync } from 'node:fs';
import { dirname, join } from 'node:path';
import { fileURLToPath } from 'node:url';

import { describe, expect, it } from 'vitest';

const here = dirname(fileURLToPath(import.meta.url));
const source = join(here, '../../application/src/integrations/ports.ts');

/** The declarations between the records banner and the OAuth helper ports, comments dropped. */
function declarations(text: string): string {
  const start = text.indexOf('// Records');
  const end = text.indexOf('// OAuth helpers');
  const body = text.slice(start, end === -1 ? undefined : end);
  return body
    .replace(/\/\*[\s\S]*?\*\//g, '')
    .replace(/\/\/.*$/gm, '')
    .replace(/\s+/g, ' ')
    .trim();
}

describe('hosting-types.ts', () => {
  it.skipIf(!existsSync(source))('declares exactly the types of integration-core ports.ts', () => {
    const copy = readFileSync(join(here, 'hosting-types.ts'), 'utf8');
    expect(declarations(copy)).toBe(declarations(readFileSync(source, 'utf8')));
  });
});
