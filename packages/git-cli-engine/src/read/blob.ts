/**
 * `BlobCli`: `BlobPort` over the `cat-file --batch-command` pool (small objects), a streaming
 * `cat-file <type> <oid>` for big ones (inside the pool), and `git ls-tree`.
 */
import {
  parseOid,
  sniffBinary,
  sniffMime,
  type Blob,
  type BlobInfo,
  type RepoRelativePath,
  type RepositoryInfo,
  type Revspec,
  type TreeEntry,
} from '@git-averse/domain';
import type { ObjectInfo } from '@git-averse/git-cli-exec';
import { LsTreeParser } from '@git-averse/git-cli-parsers';
import { err, ok, type AppError, type AsyncResult, type CallOptions } from '@git-averse/kernel';
import type { BlobPort, BlobReadOptions } from '@git-averse/ports';

import { hasControlChar, validCount } from './internal/args.js';
import {
  abortedResult,
  decodeText,
  engineErr,
  isAbort,
  readCommand,
  runGit,
  type ReadContext,
} from './internal/context.js';

/** Bytes read for `info` (the binary and MIME sniffers look at the first 8000 bytes). */
export const sniffBytes = 8192;

/**
 * File contents and trees at revisions.
 *
 * Objects are addressed as `<rev>:<path>` through the repository's `CatFileBatchPool`, which
 * reads objects up to its `inlineMaxBytes` in its long-lived processes and streams bigger ones
 * with a separate `cat-file` capped at `maxBytes` (`Blob.truncated`). A missing object is
 * `NotFound` when `rev` itself resolves and `UnknownRevision` otherwise; a path naming a tree
 * or a submodule is `NotFound` for `read`/`info`. Paths with a line break cannot travel on the
 * pool's line protocol and are resolved first with `rev-parse` (argv).
 */
export class BlobCli implements BlobPort {
  readonly #ctx: ReadContext;

  constructor(ctx: ReadContext) {
    this.#ctx = ctx;
  }

  async read(
    repo: RepositoryInfo,
    rev: Revspec,
    path: RepoRelativePath,
    opts: BlobReadOptions,
    o?: CallOptions,
  ): AsyncResult<Blob> {
    const bad = abortedResult(o) ?? validCount('maxBytes', opts.maxBytes);
    if (bad !== undefined) return bad;
    const spec = await this.#spec(repo, rev, path, o);
    if (!spec.ok) return spec;
    const content = await this.#ctx.pool(repo).read(spec.value, {
      ...o,
      ...(opts.maxBytes === undefined ? {} : { maxBytes: opts.maxBytes }),
    });
    if (!content.ok) return this.#missing(repo, rev, path, content.error, o);
    const blob = notBlob(content.value, path);
    if (blob !== undefined) return blob;
    const { body, size } = content.value;
    const cap = opts.maxBytes ?? Number.POSITIVE_INFINITY;
    const bytes = body.length > cap ? body.slice(0, cap) : body;
    return ok({
      oid: content.value.oid,
      size,
      bytes,
      truncated: bytes.length < size,
      info: blobInfo(bytes, size, path),
    });
  }

  async info(
    repo: RepositoryInfo,
    rev: Revspec,
    path: RepoRelativePath,
    o?: CallOptions,
  ): AsyncResult<BlobInfo> {
    const r = await this.read(repo, rev, path, { maxBytes: sniffBytes }, o);
    return r.ok ? ok(r.value.info) : r;
  }

  async lsTree(
    repo: RepositoryInfo,
    rev: Revspec,
    path?: RepoRelativePath,
    o?: CallOptions,
  ): AsyncResult<readonly TreeEntry[]> {
    const aborted = abortedResult(o);
    if (aborted !== undefined) return aborted;
    const spec = path === undefined ? ok(`${rev}^{tree}`) : await this.#spec(repo, rev, path, o);
    if (!spec.ok) return spec;
    const info = await this.#ctx.pool(repo).info(spec.value, o);
    if (!info.ok) {
      return path === undefined
        ? this.#unknownRevision(rev, info.error)
        : this.#missing(repo, rev, path, info.error, o);
    }
    if (info.value.type !== 'tree') {
      return engineErr('NotFound', 'lsTree.notTree', 'The path {path} is not a directory.', {
        path: path ?? '',
      });
    }
    const b = readCommand(this.#ctx, repo)
      .sub('ls-tree')
      .flag('-z')
      .flag('--long')
      // An object id satisfies the Revspec invariant.
      .rev(info.value.oid as unknown as Revspec);
    const run = await runGit(this.#ctx, b, o);
    if (!run.ok) return run;
    const parsed = new LsTreeParser().parseAll(run.value.stdout);
    if (!parsed.ok) return parsed;
    if (path === undefined) return ok(parsed.value);
    const prefix = `${path}/`;
    // ls-tree of a subtree reports names relative to it; the port reports repository paths.
    return ok(parsed.value.map((e) => ({ ...e, path: `${prefix}${e.path}` as RepoRelativePath })));
  }

  /**
   * The object name of `path` at `rev`: `<rev>:<path>` for the pool, or (a path with a line
   * break, which the pool's line protocol cannot carry) the object id from `rev-parse`.
   */
  async #spec(
    repo: RepositoryInfo,
    rev: Revspec,
    path: RepoRelativePath,
    o: CallOptions | undefined,
  ): AsyncResult<string> {
    if (typeof rev !== 'string' || rev === '' || rev.startsWith('-') || hasControlChar(rev)) {
      return engineErr('InvalidArgument', 'blob.rev', 'Invalid revision.');
    }
    if (typeof path !== 'string' || path === '' || path.includes('\0')) {
      return engineErr('InvalidArgument', 'blob.path', 'Invalid path.');
    }
    if (!/[\r\n]/.test(path)) return ok(`${rev}:${path}`);
    const b = readCommand(this.#ctx, repo)
      .sub('rev-parse')
      .flag('--verify')
      .flag('-q')
      .arg(`${rev}:${path}`)
      .expectExit(0, 1);
    const run = await runGit(this.#ctx, b, o);
    if (!run.ok) return run;
    const oid = parseOid(decodeText(run.value.stdout).trim());
    if (run.value.exitCode !== 0 || !oid.ok) {
      const revInfo = await this.#ctx.pool(repo).info(rev, o);
      if (!revInfo.ok) return this.#unknownRevision(rev, revInfo.error);
      return pathMissing(path);
    }
    return ok(oid.value);
  }

  /** Maps a failed lookup of `<rev>:<path>`: `UnknownRevision` when `rev` itself is missing. */
  async #missing(
    repo: RepositoryInfo,
    rev: Revspec,
    path: RepoRelativePath,
    e: AppError,
    o: CallOptions | undefined,
  ): AsyncResult<never> {
    if (e.code !== 'NotFound') return err(e);
    const revInfo = await this.#ctx.pool(repo).info(rev, o);
    if (!revInfo.ok) {
      return isAbort(revInfo.error)
        ? err(revInfo.error)
        : this.#unknownRevision(rev, revInfo.error);
    }
    return pathMissing(path);
  }

  #unknownRevision(rev: string, e: AppError): AsyncResult<never> {
    if (e.code !== 'NotFound' && e.code !== 'UnknownRevision') return Promise.resolve(err(e));
    return Promise.resolve(
      engineErr('UnknownRevision', 'blob.unknownRevision', 'Unknown revision {rev}.', { rev }),
    );
  }
}

function pathMissing(path: string): AsyncResult<never> {
  return Promise.resolve(
    engineErr('NotFound', 'blob.missing', 'The path {path} does not exist at this revision.', {
      path,
    }),
  );
}

function notBlob(info: ObjectInfo, path: string): AsyncResult<never> | undefined {
  if (info.type === 'blob') return undefined;
  return Promise.resolve(
    engineErr(
      'NotFound',
      'blob.notFile',
      'The path {path} is not a file.',
      { path },
      {
        objectType: info.type,
      },
    ),
  );
}

function blobInfo(sample: Uint8Array, size: number, path: string): BlobInfo {
  const mime = sniffMime(sample, path);
  return { isBinary: sniffBinary(sample), size, ...(mime === undefined ? {} : { mime }) };
}
