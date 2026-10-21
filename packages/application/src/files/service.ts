/** `WorkingFileService`: the facade of the built-in editor's file backend (Facade). */
import { parseRepoRelativePath, type RepositoryInfo } from '@git-averse/domain';
import { err, ok, type AsyncResult, type CallOptions, type Result } from '@git-averse/kernel';
import type { FileSystemPort } from '@git-averse/ports';

import type { CommandExecutor, CommandResult, CommandSpec, RunOptions } from '../commands/index.js';
import type { RepositorySession } from '../session/index.js';

import { decodeFile, encodeContent } from './codec.js';
import type { FileWriteParams } from './handler.js';
import { locate, resolveWorktreePath, type WorktreePath } from './paths.js';
import { filesFail } from './support.js';
import {
  defaultMaxFileBytes,
  fileWriteKind,
  writableEncodings,
  writeEols,
  type ExternalChange,
  type FileVersion,
  type ReadFileOptions,
  type WorkingFile,
  type WriteFileOptions,
  type WrittenFile,
} from './types.js';

/** Dependencies of {@link WorkingFileService}. */
export interface WorkingFileServiceDeps {
  /** The executor the `file.write` handler is registered with (see `registerWorkingFileHandlers`). */
  readonly executor: CommandExecutor;
  readonly fs: FileSystemPort;
  /** Largest file read or written, in bytes (default 16 MiB). */
  readonly maxFileBytes?: number;
}

/** The `CallOptions` part of read options (exact optional properties). */
function callOptions(o: ReadFileOptions = {}): CallOptions {
  const call = o.signal === undefined ? {} : { signal: o.signal };
  return o.timeoutMs === undefined ? call : { ...call, timeoutMs: o.timeoutMs };
}

/** Attempts to get a consistent (stat, read, stat) triple while a file is being rewritten. */
const readAttempts = 3;

/**
 * Reads and saves worktree files for an editor: encoding and line endings are detected on read
 * and chosen on save, paths cannot leave the worktree (`..`, absolute paths elsewhere, links
 * resolving outside, anything inside `.git`), saving is atomic, can stage the file in the same
 * undo step and can refuse to overwrite a file that changed since it was loaded.
 */
export class WorkingFileService {
  readonly #executor: CommandExecutor;
  readonly #fs: FileSystemPort;
  readonly #maxBytes: number;

  constructor(deps: WorkingFileServiceDeps) {
    this.#executor = deps.executor;
    this.#fs = deps.fs;
    this.#maxBytes = deps.maxFileBytes ?? defaultMaxFileBytes;
  }

  /**
   * Reads a file for editing.
   *
   * @returns Err with `InvalidArgument` for a path outside the worktree, inside `.git`, a
   * directory or a special file; `NotFound`; `PreconditionFailed` (`files.tooLarge`) over the
   * size cap; `Cancelled`/`Io` from the file system.
   */
  async read(
    session: RepositorySession,
    path: string,
    o: ReadFileOptions = {},
  ): AsyncResult<WorkingFile> {
    const wp = this.#resolve(session.info, path);
    if (!wp.ok) return wp;
    const limit = o.maxBytes ?? this.#maxBytes;
    const callOpts = callOptions(o);
    const found = await locate(this.#fs, wp.value, callOpts);
    if (!found.ok) return found;
    if (!found.value.exists) {
      return filesFail('NotFound', 'notFound', 'The file does not exist.', { path: wp.value.rel });
    }
    for (let attempt = 1; ; attempt++) {
      const before = await this.#fs.stat(wp.value.abs, callOpts);
      if (!before.ok) return before;
      if (before.value === null) {
        return filesFail('NotFound', 'notFound', 'The file does not exist.', {
          path: wp.value.rel,
        });
      }
      if (before.value.kind !== 'file') {
        return filesFail('InvalidArgument', 'notAFile', 'The path is not a regular file.', {
          path: wp.value.rel,
        });
      }
      if (before.value.size > limit) {
        return filesFail('PreconditionFailed', 'tooLarge', 'The file is too large to be edited.', {
          path: wp.value.rel,
          size: before.value.size,
          max: limit,
        });
      }
      const bytes = await this.#fs.readFile(wp.value.abs, callOpts);
      if (!bytes.ok) return bytes;
      const after = await this.#fs.stat(wp.value.abs, callOpts);
      if (!after.ok) return after;
      const version: FileVersion = { mtimeMs: before.value.mtimeMs, size: before.value.size };
      const stable =
        after.value !== null &&
        after.value.mtimeMs === before.value.mtimeMs &&
        after.value.size === before.value.size &&
        bytes.value.length === before.value.size;
      if (stable || attempt >= readAttempts) {
        // An unstable last attempt keeps the older version: a later save then reports `Stale`
        // instead of silently overwriting what was written meanwhile.
        const d = decodeFile(bytes.value, o.encoding);
        return ok({
          path: wp.value.rel,
          binary: d.binary,
          content: d.content,
          encoding: d.encoding,
          bom: d.bom,
          eol: d.eol,
          lossy: d.lossy,
          symlink: found.value.symlink,
          version,
        });
      }
    }
  }

  /**
   * Saves `content` as one undoable command (`file.write`), optionally staging the file.
   *
   * @returns the written file's description (its new `version` feeds the next `expected`); Err
   * with `InvalidArgument` (path outside the worktree or in `.git`, a symbolic link, a
   * directory, characters the encoding cannot hold, bad options), `Stale` when the file changed
   * since `expected`, `PreconditionFailed` for a bare repository, and the executor's errors.
   * When staging fails the file is restored and the staging error returned.
   */
  async write(
    session: RepositorySession,
    path: string,
    content: string,
    options: WriteFileOptions,
    o?: RunOptions,
  ): AsyncResult<CommandResult<WrittenFile>> {
    if (!writableEncodings.includes(options.encoding) || !writeEols.includes(options.eol)) {
      return filesFail('InvalidArgument', 'options', 'Unknown encoding or line-ending choice.');
    }
    const wp = this.#resolve(session.info, path);
    if (!wp.ok) return wp;
    const rel = parseRepoRelativePath(wp.value.rel);
    if (!rel.ok) return rel;
    const bom = options.bom ?? false;
    const enc = encodeContent(content, { encoding: options.encoding, eol: options.eol, bom });
    if (!enc.ok) return enc;
    if (enc.value.length > this.#maxBytes) {
      return filesFail('InvalidArgument', 'tooLarge', 'The content is too large to be saved.', {
        path: wp.value.rel,
        size: enc.value.length,
        max: this.#maxBytes,
      });
    }
    const params: FileWriteParams = {
      path: wp.value.rel,
      content,
      encoding: options.encoding,
      eol: options.eol,
      bom,
      stage: options.stage ?? false,
      ...(options.expected === undefined ? {} : { expected: options.expected }),
    };
    // `file.write` is outside the pipeline's closed `CommandKind` union (see index.ts).
    const spec = { type: fileWriteKind, params } as unknown as CommandSpec; // see index.ts, deviation 3
    const r = await this.#executor.run(session, spec, o);
    // The value was produced by the `file.write` handler, whose `execute` returns a `WrittenFile`.
    return r as Result<CommandResult<WrittenFile>>;
  }

  /** The current version of a file, or `null` when it does not exist. */
  async version(
    session: RepositorySession,
    path: string,
    o?: ReadFileOptions,
  ): AsyncResult<FileVersion | null> {
    const wp = this.#resolve(session.info, path);
    if (!wp.ok) return wp;
    const callOpts = callOptions(o);
    const found = await locate(this.#fs, wp.value, callOpts);
    if (!found.ok) return found;
    if (!found.value.exists) return ok(null);
    const st = await this.#fs.stat(wp.value.abs, callOpts);
    if (!st.ok) return st;
    if (st.value === null) return ok(null);
    if (st.value.kind !== 'file') {
      return filesFail('InvalidArgument', 'notAFile', 'The path is not a regular file.', {
        path: wp.value.rel,
      });
    }
    return ok({ mtimeMs: st.value.mtimeMs, size: st.value.size });
  }

  /**
   * Compares the file with a version seen earlier (`null`: it did not exist), for the editor's
   * "changed on disk" prompt.
   */
  async changedSince(
    session: RepositorySession,
    path: string,
    seen: FileVersion | null,
    o?: ReadFileOptions,
  ): AsyncResult<ExternalChange> {
    const now = await this.version(session, path, o);
    if (!now.ok) return err(now.error);
    if (seen === null) return ok(now.value === null ? 'unchanged' : 'created');
    if (now.value === null) return ok('deleted');
    return ok(
      now.value.mtimeMs === seen.mtimeMs && now.value.size === seen.size ? 'unchanged' : 'modified',
    );
  }

  #resolve(info: RepositoryInfo, path: string): Result<WorktreePath> {
    return resolveWorktreePath(info.worktree, path);
  }
}
