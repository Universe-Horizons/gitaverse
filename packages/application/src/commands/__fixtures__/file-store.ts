/**
 * A file-backed `DocumentStorePort` for integration tests (application tests may not import
 * `adapter-node`): documents as `{ version, doc }` JSON files, line logs appended and fsynced.
 * A new instance over the same directory is how the tests simulate a process restart.
 */
import { mkdir, open, readFile, rename, writeFile } from 'node:fs/promises';
import { dirname, join } from 'node:path';

import { AppError, err, ok, type AsyncResult } from '@git-averse/kernel';
import type { DocumentStorePort, VersionedDocument } from '@git-averse/ports';

function io(e: unknown): AppError {
  return AppError.create({
    code: 'Io',
    message: { key: 'test.store', fallback: 'store failure' },
    cause: e,
  });
}

function isMissing(e: unknown): boolean {
  return typeof e === 'object' && e !== null && 'code' in e && e.code === 'ENOENT';
}

export class FileDocumentStore implements DocumentStorePort {
  readonly #dir: string;

  constructor(dir: string) {
    this.#dir = dir;
  }

  #path(name: string): string {
    return join(this.#dir, ...name.split('/'));
  }

  async read(name: string): AsyncResult<VersionedDocument | null> {
    try {
      const parsed = JSON.parse(await readFile(this.#path(name), 'utf8')) as VersionedDocument;
      return ok(parsed);
    } catch (e: unknown) {
      return isMissing(e) ? ok(null) : err(io(e));
    }
  }

  async write(name: string, doc: unknown, expectedVersion: number | null): AsyncResult<number> {
    const current = await this.read(name);
    if (!current.ok) return current;
    const version = current.value?.version ?? null;
    if (version !== expectedVersion) {
      return err(
        AppError.create({ code: 'Stale', message: { key: 'test.store.stale', fallback: 'stale' } }),
      );
    }
    const next = (version ?? 0) + 1;
    const path = this.#path(name);
    try {
      await mkdir(dirname(path), { recursive: true });
      await writeFile(`${path}.tmp`, JSON.stringify({ version: next, doc }));
      await rename(`${path}.tmp`, path);
      return ok(next);
    } catch (e: unknown) {
      return err(io(e));
    }
  }

  watch(): { release(): void } {
    return { release: () => undefined };
  }

  async appendLine(name: string, line: string): AsyncResult<void> {
    const path = this.#path(name);
    try {
      await mkdir(dirname(path), { recursive: true });
      const fh = await open(path, 'a');
      try {
        await fh.write(`${line}\n`);
        await fh.sync();
      } finally {
        await fh.close();
      }
      return ok(undefined);
    } catch (e: unknown) {
      return err(io(e));
    }
  }

  async readLines(name: string): AsyncResult<readonly string[]> {
    try {
      const text = await readFile(this.#path(name), 'utf8');
      const lines = text.split('\n');
      // The last element is '' after a complete line; anything else is a torn line.
      lines.pop();
      return ok(lines);
    } catch (e: unknown) {
      return isMissing(e) ? ok([]) : err(io(e));
    }
  }
}
