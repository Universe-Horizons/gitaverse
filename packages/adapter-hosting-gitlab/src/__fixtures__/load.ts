/** Loads the recorded-shape GitLab payloads next to this file. */
import { readFileSync } from 'node:fs';
import { dirname, join } from 'node:path';
import { fileURLToPath } from 'node:url';

const dir = join(dirname(fileURLToPath(import.meta.url)), 'payloads');

/** Parsed `payloads/<name>.json`. */
export function payload(name: string): unknown {
  // Fixture files are JSON written for these tests.
  return JSON.parse(readFileSync(join(dir, `${name}.json`), 'utf8')) as unknown;
}

/** Parsed payload as an object (a copy; tests may edit it). */
export function obj(name: string): Record<string, unknown> {
  // A fresh parse per call, an object by construction of the fixture files.
  return payload(name) as Record<string, unknown>;
}

/** The raw text of `payloads/<name>.json`. */
export function payloadText(name: string): string {
  return readFileSync(join(dir, `${name}.json`), 'utf8');
}
