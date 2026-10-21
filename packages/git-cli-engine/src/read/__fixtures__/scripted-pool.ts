/**
 * A scripted `CatFileBatchPool` for unit tests of the engine's object lookups: answers from a
 * map of object names instead of a `cat-file --batch-command` process.
 */
import { parseOid, unsafeRepoId, unsafeRepoPath } from '@git-averse/domain';
import {
  CatFileBatchPool,
  type GitRunner,
  type ObjectContent,
  type ObjectInfo,
  type ObjectReadOptions,
} from '@git-averse/git-cli-exec';
import {
  AppError,
  abortReason,
  err,
  ok,
  type AsyncResult,
  type CallOptions,
} from '@git-averse/kernel';

import { fakeInstallation } from './helpers.js';

/** One scripted object. */
export interface ScriptedObject {
  readonly oid: string;
  readonly type: 'blob' | 'tree' | 'commit' | 'tag';
  readonly body?: Uint8Array;
}

const noRunner: GitRunner = {
  run: () => Promise.reject(new Error('ScriptedPool never runs git')),
  stream: () => {
    throw new Error('ScriptedPool never runs git');
  },
};

export class ScriptedPool extends CatFileBatchPool {
  /** Object name (`HEAD:path`, an oid, ...) to object; absent names are missing. */
  readonly objects = new Map<string, ScriptedObject>();
  /** Names that git reports as ambiguous. */
  readonly ambiguous = new Set<string>();
  /** Every request, as `info <name>` or `read <name> <maxBytes>`. */
  readonly requests: string[] = [];
  /** Errors returned by the next requests, in order. */
  readonly failures: AppError[] = [];
  disposed = 0;

  constructor() {
    super(
      noRunner,
      {
        id: unsafeRepoId('scripted'),
        worktree: unsafeRepoPath('/repo'),
        gitDir: unsafeRepoPath('/repo/.git'),
        commonDir: unsafeRepoPath('/repo/.git'),
        isBare: false,
        isShallow: false,
        objectFormat: 'sha1',
      },
      {
        max: 1,
        idleMs: 1000,
        inlineMaxBytes: 1024,
        installation: fakeInstallation(),
        clock: { now: () => 0, setTimeout: () => ({ release: () => undefined }) },
      },
    );
  }

  /** Adds an object under one or more names (its oid is always a name too). */
  add(obj: ScriptedObject, ...names: string[]): this {
    this.objects.set(obj.oid, obj);
    for (const n of names) this.objects.set(n, obj);
    return this;
  }

  #lookup(spec: string, o: CallOptions | undefined): ReturnType<CatFileBatchPool['info']> {
    if (o?.signal?.aborted === true) return Promise.resolve(err(abortReason(o.signal)));
    const failure = this.failures.shift();
    if (failure !== undefined) return Promise.resolve(err(failure));
    if (this.ambiguous.has(spec)) {
      return Promise.resolve(
        err(
          AppError.create({
            code: 'UnknownRevision',
            message: { key: 'x', fallback: 'ambiguous' },
          }),
        ),
      );
    }
    const obj = this.objects.get(spec);
    if (obj === undefined) {
      return Promise.resolve(
        err(AppError.create({ code: 'NotFound', message: { key: 'x', fallback: 'missing' } })),
      );
    }
    const oid = parseOid(obj.oid);
    if (!oid.ok) return Promise.resolve(oid);
    return Promise.resolve(ok({ oid: oid.value, type: obj.type, size: obj.body?.length ?? 0 }));
  }

  override info(spec: string, o?: CallOptions): AsyncResult<ObjectInfo> {
    this.requests.push(`info ${spec}`);
    return this.#lookup(spec, o);
  }

  override async read(spec: string, o?: ObjectReadOptions): AsyncResult<ObjectContent> {
    this.requests.push(`read ${spec} ${String(o?.maxBytes)}`);
    const info = await this.#lookup(spec, o);
    if (!info.ok) return info;
    const body = this.objects.get(spec)?.body ?? new Uint8Array();
    // Like the real pool: small objects whole, big ones (> 1024) capped at maxBytes.
    const capped =
      body.length > 1024 && o?.maxBytes !== undefined ? body.slice(0, o.maxBytes) : body;
    return ok({ ...info.value, body: capped, truncated: capped.length < body.length });
  }

  override dispose(): Promise<void> {
    this.disposed++;
    return Promise.resolve();
  }
}
