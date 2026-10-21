/** In-memory {@link FileSystemPort} with injectable failures. */
import {
  ok,
  type AppError,
  type AsyncResult,
  type CallOptions,
  type Result,
  type TimerSource,
} from '@git-averse/kernel';
import type { DirEntry, FileKind, FileStat, FileSystemPort } from '@git-averse/ports';

import { decodeLossy, toBytes } from '../internal/bytes.js';
import { abortedErr, fakeErr, toAppError, type ErrorLike } from '../internal/errors.js';

/** The methods of {@link FileSystemPort}; `failNext` targets one of them. */
export type FileSystemOp = keyof FileSystemPort;

/** Options of {@link InMemoryFileSystem}. */
export interface InMemoryFileSystemOptions {
  /**
   * Windows semantics: `\` and `/` both separate, absolute paths start with a drive (`C:\`) or
   * a UNC share (`\\server\share`), names compare case-insensitively.
   */
  readonly windows?: boolean;
  /** Stamps `mtimeMs`; a counter starting at 0 when absent. */
  readonly clock?: Pick<TimerSource, 'now'>;
}

interface Location {
  /** `''` on POSIX, `C:` or `//server/share` on Windows. */
  readonly root: string;
  readonly segs: readonly string[];
}

type Content =
  | { readonly kind: 'file'; data: Uint8Array; mode: number }
  | { readonly kind: 'directory' }
  | { readonly kind: 'symlink'; readonly target: string };

interface Entry {
  readonly loc: Location;
  content: Content;
  mtimeMs: number;
}

interface Resolved {
  readonly loc: Location;
  readonly key: string;
  /** Undefined when the final component does not exist. */
  readonly entry: Entry | undefined;
}

const maxLinkDepth = 40;

/**
 * A file system held in a map. Paths must be absolute (`/a/b`; `C:\a` or `\\srv\share\a` with
 * `windows`) and are normalised (`.`/`..` resolved, duplicate separators removed). Roots always
 * exist. Symbolic links are followed by `readFile`, `readText`, `stat`, `realpath`, `exists`,
 * `writeFileAtomic` and in intermediate path components; `remove` and `rename` act on the link.
 *
 * `writeFileAtomic` is all-or-nothing: on any failure (missing parent, target is a directory,
 * an injected failure) the previous content is untouched and no temporary file remains.
 */
export class InMemoryFileSystem implements FileSystemPort {
  readonly #entries = new Map<string, Entry>();
  readonly #windows: boolean;
  readonly #clock: Pick<TimerSource, 'now'> | undefined;
  #tick = 0;
  readonly #writes: string[] = [];
  readonly #failures = new Map<FileSystemOp, AppError[]>();

  constructor(opts: InMemoryFileSystemOptions = {}) {
    this.#windows = opts.windows === true;
    this.#clock = opts.clock;
  }

  /** Native paths written by `writeFileAtomic`, in order; seeding is not recorded. */
  get writes(): readonly string[] {
    return this.#writes;
  }

  /** Creates files (and their parent directories); a string is stored as UTF-8. */
  seed(files: Readonly<Record<string, string | Uint8Array>>): void {
    for (const [path, content] of Object.entries(files)) {
      const loc = this.#parseOrThrow(path, 'seed');
      this.#ensureDirs({ root: loc.root, segs: loc.segs.slice(0, -1) });
      this.#put(loc, { kind: 'file', data: toBytes(content), mode: 0o644 });
    }
  }

  /** Creates a directory and its parents synchronously, for test setup. */
  seedDir(path: string): void {
    this.#ensureDirs(this.#parseOrThrow(path, 'seedDir'));
  }

  /** Creates a symbolic link at `path` to `target` (absolute, or relative to the link's dir). */
  symlink(path: string, target: string): void {
    const loc = this.#parseOrThrow(path, 'symlink');
    this.#ensureDirs({ root: loc.root, segs: loc.segs.slice(0, -1) });
    this.#put(loc, { kind: 'symlink', target });
  }

  /** Sets the permission bits of an existing file. */
  chmod(path: string, mode: number): void {
    const r = this.#resolve(path, true);
    const content = r.ok ? r.value.entry?.content : undefined;
    if (content?.kind !== 'file') throw new RangeError(`chmod: not a file: ${path}`);
    content.mode = mode;
  }

  /** Makes the next call of `op` fail with `error` (queued: several calls fail in order). */
  failNext(op: FileSystemOp, error: ErrorLike): void {
    const list = this.#failures.get(op) ?? [];
    list.push(toAppError(error, `fs.${op}`));
    this.#failures.set(op, list);
  }

  /** Content of a file (following links), or `undefined`; for assertions. */
  peek(path: string): Uint8Array | undefined {
    const r = this.#resolve(path, true);
    const content = r.ok ? r.value.entry?.content : undefined;
    return content?.kind === 'file' ? content.data.slice() : undefined;
  }

  /** UTF-8 content of a file, or `undefined`; for assertions. */
  peekText(path: string): string | undefined {
    const b = this.peek(path);
    return b === undefined ? undefined : decodeLossy(b);
  }

  /** Every entry (native path and kind), sorted by path; for assertions. */
  list(): readonly { readonly path: string; readonly kind: FileKind }[] {
    return [...this.#entries.values()]
      .map((e) => ({ path: this.#format(e.loc), kind: e.content.kind }))
      .sort((a, b) => (a.path < b.path ? -1 : a.path > b.path ? 1 : 0));
  }

  async readFile(path: string, o?: CallOptions): AsyncResult<Uint8Array> {
    const r = this.#fileContent('readFile', path, o);
    return r.ok ? ok(r.value.slice()) : r;
  }

  async readText(path: string, o?: CallOptions): AsyncResult<string> {
    const r = this.#fileContent('readText', path, o);
    if (!r.ok) return r;
    const text = decodeLossy(r.value);
    return ok(text.startsWith('\uFEFF') ? text.slice(1) : text);
  }

  async writeFileAtomic(
    path: string,
    data: Uint8Array | string,
    o?: CallOptions,
  ): AsyncResult<void> {
    const pre = this.#begin('writeFileAtomic', o);
    if (pre !== undefined) return pre;
    const r = this.#resolve(path, true);
    if (!r.ok) return r;
    const { loc, entry } = r.value;
    const parent = this.#dirCheck({ root: loc.root, segs: loc.segs.slice(0, -1) }, path);
    if (!parent.ok) return parent;
    if (loc.segs.length === 0 || entry?.content.kind === 'directory') {
      return io(path, 'EISDIR', 'Is a directory.');
    }
    const mode = entry?.content.kind === 'file' ? entry.content.mode : 0o644;
    this.#put(loc, { kind: 'file', data: toBytes(data), mode });
    this.#writes.push(this.#format(loc));
    return ok(undefined);
  }

  async stat(path: string, o?: CallOptions): AsyncResult<FileStat | null> {
    const pre = this.#begin('stat', o);
    if (pre !== undefined) return pre;
    const r = this.#resolve(path, true);
    if (!r.ok) return r.error.code === 'NotFound' ? ok(null) : r;
    const { loc, entry } = r.value;
    if (loc.segs.length === 0) return ok({ kind: 'directory', size: 0, mtimeMs: 0, mode: 0o755 });
    if (entry === undefined) return ok(null);
    const c = entry.content;
    if (c.kind === 'file') {
      return ok({ kind: 'file', size: c.data.length, mtimeMs: entry.mtimeMs, mode: c.mode });
    }
    return ok({ kind: 'directory', size: 0, mtimeMs: entry.mtimeMs, mode: 0o755 });
  }

  async readDir(path: string, o?: CallOptions): AsyncResult<readonly DirEntry[]> {
    const pre = this.#begin('readDir', o);
    if (pre !== undefined) return pre;
    const r = this.#resolve(path, true);
    if (!r.ok) return r;
    const dir = this.#dirCheck(r.value.loc, path);
    if (!dir.ok) return dir;
    const prefix = this.#childPrefix(r.value.loc);
    const depth = r.value.loc.segs.length + 1;
    const entries: DirEntry[] = [];
    for (const [key, e] of this.#entries) {
      if (key.startsWith(prefix) && e.loc.segs.length === depth) {
        entries.push({ name: e.loc.segs[depth - 1] ?? '', kind: e.content.kind });
      }
    }
    return ok(entries);
  }

  async mkdirp(path: string, o?: CallOptions): AsyncResult<void> {
    const pre = this.#begin('mkdirp', o);
    if (pre !== undefined) return pre;
    const loc = this.#parse(path);
    if (loc === undefined) return invalidPath(path);
    for (let i = 1; i <= loc.segs.length; i++) {
      const prefix = this.#format({ root: loc.root, segs: loc.segs.slice(0, i) });
      const r = this.#resolve(prefix, true);
      if (!r.ok) return r;
      if (r.value.entry === undefined) this.#put(r.value.loc, { kind: 'directory' });
      else if (r.value.entry.content.kind !== 'directory') {
        return io(path, 'EEXIST', 'A file is in the way.');
      }
    }
    return ok(undefined);
  }

  async remove(
    path: string,
    opts: { readonly recursive: boolean },
    o?: CallOptions,
  ): AsyncResult<void> {
    const pre = this.#begin('remove', o);
    if (pre !== undefined) return pre;
    const r = this.#resolve(path, false);
    if (!r.ok) return r.error.code === 'NotFound' ? ok(undefined) : r;
    const { loc, key, entry } = r.value;
    if (loc.segs.length === 0) return io(path, 'EPERM', 'Cannot remove a root.');
    if (entry === undefined) return ok(undefined);
    const children = [...this.#entries.keys()].filter((k) => k.startsWith(this.#childPrefix(loc)));
    if (children.length > 0 && !opts.recursive) {
      return io(path, 'ENOTEMPTY', 'Directory not empty.');
    }
    for (const k of children) this.#entries.delete(k);
    this.#entries.delete(key);
    return ok(undefined);
  }

  async realpath(path: string, o?: CallOptions): AsyncResult<string> {
    const pre = this.#begin('realpath', o);
    if (pre !== undefined) return pre;
    const r = this.#resolve(path, true);
    if (!r.ok) return r;
    const { loc, entry } = r.value;
    if (entry === undefined && loc.segs.length > 0) return notFound(path);
    return ok(this.#format(entry?.loc ?? loc));
  }

  async rename(from: string, to: string, o?: CallOptions): AsyncResult<void> {
    const pre = this.#begin('rename', o);
    if (pre !== undefined) return pre;
    const src = this.#resolve(from, false);
    if (!src.ok) return src;
    if (src.value.entry === undefined) return notFound(from);
    const dst = this.#resolve(to, false);
    if (!dst.ok) return dst;
    const parent = this.#dirCheck(
      { root: dst.value.loc.root, segs: dst.value.loc.segs.slice(0, -1) },
      to,
    );
    if (!parent.ok) return parent;
    const dstEntry = dst.value.entry;
    if (dstEntry?.content.kind === 'directory' && dst.value.key !== src.value.key) {
      return io(to, 'EISDIR', 'Target is a directory.');
    }
    if (dst.value.key === src.value.key) return ok(undefined);
    if (dst.value.key.startsWith(this.#childPrefix(src.value.loc))) {
      return io(to, 'EINVAL', 'Cannot move a directory into itself.');
    }
    const fromLen = src.value.loc.segs.length;
    const moving = [...this.#entries.entries()].filter(
      ([k]) => k === src.value.key || k.startsWith(this.#childPrefix(src.value.loc)),
    );
    for (const [k] of moving) this.#entries.delete(k);
    for (const [, e] of moving) {
      const loc = {
        root: dst.value.loc.root,
        segs: [...dst.value.loc.segs, ...e.loc.segs.slice(fromLen)],
      };
      this.#entries.set(this.#keyOf(loc), { loc, content: e.content, mtimeMs: e.mtimeMs });
    }
    return ok(undefined);
  }

  async exists(path: string, o?: CallOptions): Promise<boolean> {
    if (this.#begin('exists', o) !== undefined) return false;
    const r = this.#resolve(path, true);
    return r.ok && (r.value.entry !== undefined || r.value.loc.segs.length === 0);
  }

  // ------------------------------------------------------------------------------------------

  #begin(op: FileSystemOp, o: CallOptions | undefined): Result<never> | undefined {
    const aborted = abortedErr(o?.signal);
    if (aborted !== undefined) return aborted;
    const injected = this.#failures.get(op)?.shift();
    return injected === undefined ? undefined : { ok: false, error: injected };
  }

  #fileContent(op: FileSystemOp, path: string, o: CallOptions | undefined): Result<Uint8Array> {
    const pre = this.#begin(op, o);
    if (pre !== undefined) return pre;
    const r = this.#resolve(path, true);
    if (!r.ok) return r;
    const { loc, entry } = r.value;
    if (entry === undefined && loc.segs.length > 0) return notFound(path);
    const c = entry?.content;
    if (c?.kind !== 'file') return io(path, 'EISDIR', 'Is a directory.');
    return ok(c.data);
  }

  #now(): number {
    return this.#clock?.now() ?? this.#tick++;
  }

  #parse(path: string): Location | undefined {
    if (path.includes('\0')) return undefined;
    let s = this.#windows ? path.replaceAll('\\', '/') : path;
    let root = '';
    if (this.#windows) {
      const drive = /^([A-Za-z]:)\//.exec(s);
      const unc = /^\/\/([^/]+)\/([^/]+)/.exec(s);
      if (drive?.[1] !== undefined) {
        root = drive[1].toUpperCase();
        s = s.slice(2);
      } else if (unc !== null) {
        root = unc[0];
        s = s.slice(unc[0].length) || '/';
      } else {
        return undefined;
      }
    }
    if (!s.startsWith('/')) return undefined;
    const segs: string[] = [];
    for (const part of s.split('/')) {
      if (part === '' || part === '.') continue;
      if (part === '..') segs.pop();
      else segs.push(part);
    }
    return { root, segs };
  }

  #parseOrThrow(path: string, what: string): Location {
    const loc = this.#parse(path);
    if (loc === undefined) throw new RangeError(`${what}: path must be absolute: ${path}`);
    return loc;
  }

  #format(loc: Location): string {
    if (!this.#windows) return `/${loc.segs.join('/')}`;
    return `${loc.root.replaceAll('/', '\\')}\\${loc.segs.join('\\')}`;
  }

  #keyOf(loc: Location): string {
    const k = `${loc.root}/${loc.segs.join('/')}`;
    return this.#windows ? k.toLowerCase() : k;
  }

  /** Prefix shared by the keys of every descendant of `loc`. */
  #childPrefix(loc: Location): string {
    const k = this.#keyOf(loc);
    return k.endsWith('/') ? k : `${k}/`;
  }

  #put(loc: Location, content: Content): void {
    const key = this.#keyOf(loc);
    const existing = this.#entries.get(key);
    // Keep the first spelling of a case-insensitive name, as NTFS does.
    this.#entries.set(key, { loc: existing?.loc ?? loc, content, mtimeMs: this.#now() });
  }

  #ensureDirs(loc: Location): void {
    for (let i = 1; i <= loc.segs.length; i++) {
      const prefix: Location = { root: loc.root, segs: loc.segs.slice(0, i) };
      const e = this.#entries.get(this.#keyOf(prefix));
      if (e === undefined) this.#put(prefix, { kind: 'directory' });
      else if (e.content.kind !== 'directory') {
        throw new RangeError(`not a directory: ${this.#format(prefix)}`);
      }
    }
  }

  /** Ok when `loc` is an existing directory (roots always are). */
  #dirCheck(loc: Location, path: string): Result<undefined> {
    if (loc.segs.length === 0) return ok(undefined);
    const r = this.#resolve(this.#format(loc), true);
    if (!r.ok) return r;
    if (r.value.entry === undefined) return notFound(this.#format(loc));
    if (r.value.entry.content.kind !== 'directory') {
      return io(path, 'ENOTDIR', 'Not a directory.');
    }
    return ok(undefined);
  }

  /**
   * Resolves `path`, following links in intermediate components and, when `followLast`, in the
   * final one. A missing final component yields `entry: undefined`; a missing intermediate one
   * is `NotFound`; a file used as a directory is `Io` (`ENOTDIR`).
   */
  #resolve(path: string, followLast: boolean, depth = 0): Result<Resolved> {
    if (depth > maxLinkDepth) return io(path, 'ELOOP', 'Too many levels of symbolic links.');
    const loc = this.#parse(path);
    if (loc === undefined) return invalidPath(path);
    for (let i = 0; i < loc.segs.length; i++) {
      const prefix: Location = { root: loc.root, segs: loc.segs.slice(0, i + 1) };
      const key = this.#keyOf(prefix);
      const e = this.#entries.get(key);
      const last = i === loc.segs.length - 1;
      if (e === undefined) {
        return last ? ok({ loc, key, entry: undefined }) : notFound(path);
      }
      if (e.content.kind === 'symlink' && (!last || followLast)) {
        const dir: Location = { root: loc.root, segs: loc.segs.slice(0, i) };
        const target =
          this.#parse(e.content.target) === undefined
            ? `${this.#format(dir).replace(/[\\/]$/, '')}/${e.content.target}`
            : e.content.target;
        const rest = loc.segs.slice(i + 1).join('/');
        return this.#resolve(rest === '' ? target : `${target}/${rest}`, followLast, depth + 1);
      }
      if (!last && e.content.kind !== 'directory') return io(path, 'ENOTDIR', 'Not a directory.');
      if (last) return ok({ loc: e.loc, key, entry: e });
    }
    return ok({ loc, key: this.#keyOf(loc), entry: undefined });
  }
}

function notFound(path: string): Result<never> {
  return fakeErr('NotFound', 'fs.notFound', 'No such file or directory.', { path });
}

function io(path: string, osCode: string, fallback: string): Result<never> {
  return fakeErr('Io', `fs.${osCode.toLowerCase()}`, fallback, { path, osCode });
}

function invalidPath(path: string): Result<never> {
  return fakeErr('InvalidArgument', 'fs.notAbsolute', 'Paths must be absolute.', { path });
}
