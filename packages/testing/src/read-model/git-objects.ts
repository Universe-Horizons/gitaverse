/**
 * Git object ids computed exactly as git computes them (blob, tree and commit objects), so data
 * built by the fakes matches what real git would report for the same content.
 */
import { createHash } from 'node:crypto';

import { unsafeOid, type ObjectFormat, type Oid, type Signature } from '@git-averse/domain';

import { concatBytes, fromHex, utf8 } from '../internal/bytes.js';

/** Id of a git object of `type` with `body`. */
export function objectId(format: ObjectFormat, type: string, body: Uint8Array): Oid {
  const h = createHash(format);
  h.update(utf8(`${type} ${String(body.length)}\0`));
  h.update(body);
  return unsafeOid(h.digest('hex'));
}

/** Id of a blob with `content`. */
export function blobId(format: ObjectFormat, content: Uint8Array): Oid {
  return objectId(format, 'blob', content);
}

/** A tree entry as git stores it. `mode` is `100644`, `100755`, `120000`, `160000` or `40000`. */
export interface RawTreeEntry {
  readonly name: string;
  readonly mode: string;
  readonly oid: Oid;
}

/** Git's tree order: byte order of names, where a directory name compares as `name/`. */
export function compareTreeEntries(a: RawTreeEntry, b: RawTreeEntry): number {
  const ka = utf8(a.mode === '40000' ? `${a.name}/` : a.name);
  const kb = utf8(b.mode === '40000' ? `${b.name}/` : b.name);
  const n = Math.min(ka.length, kb.length);
  for (let i = 0; i < n; i++) {
    const d = (ka[i] ?? 0) - (kb[i] ?? 0);
    if (d !== 0) return d;
  }
  return ka.length - kb.length;
}

/** Id of a tree with `entries` (sorted here). */
export function treeId(format: ObjectFormat, entries: readonly RawTreeEntry[]): Oid {
  const parts: Uint8Array[] = [];
  for (const e of entries.slice().sort(compareTreeEntries)) {
    parts.push(utf8(`${e.mode} ${e.name}\0`), fromHex(e.oid));
  }
  return objectId(format, 'tree', concatBytes(parts));
}

/** A file of a flat tree description. */
export interface TreeFile {
  readonly content: Uint8Array;
  /** Default `100644`. */
  readonly mode?: string;
}

/** Ids of every tree of a flat path → file map: `''` is the root, `a/b` a subtree. */
export function buildTrees(
  format: ObjectFormat,
  files: ReadonlyMap<string, TreeFile>,
): ReadonlyMap<string, { readonly oid: Oid; readonly entries: readonly RawTreeEntry[] }> {
  const dirs = new Map<string, Map<string, RawTreeEntry>>();
  const dirOf = (path: string): Map<string, RawTreeEntry> => {
    let d = dirs.get(path);
    if (d === undefined) {
      d = new Map();
      dirs.set(path, d);
    }
    return d;
  };
  dirOf('');
  for (const [path, file] of files) {
    const segs = path.split('/');
    for (let i = 1; i < segs.length; i++) dirOf(segs.slice(0, i).join('/'));
    const name = segs[segs.length - 1] ?? path;
    dirOf(segs.slice(0, -1).join('/')).set(name, {
      name,
      mode: file.mode ?? '100644',
      oid: blobId(format, file.content),
    });
  }
  const result = new Map<
    string,
    { readonly oid: Oid; readonly entries: readonly RawTreeEntry[] }
  >();
  // Deepest directories first, so every subtree id exists before its parent is hashed.
  const order = [...dirs.keys()].sort((a, b) => depth(b) - depth(a));
  for (const dir of order) {
    const entries = dirOf(dir);
    for (const [sub, info] of result) {
      if (sub !== '' && parentDir(sub) === dir) {
        const name = sub.slice(sub.lastIndexOf('/') + 1);
        entries.set(name, { name, mode: '40000', oid: info.oid });
      }
    }
    const list = [...entries.values()].sort(compareTreeEntries);
    result.set(dir, { oid: treeId(format, list), entries: list });
  }
  return result;
}

function depth(dir: string): number {
  return dir === '' ? 0 : dir.split('/').length;
}

function parentDir(dir: string): string {
  const i = dir.lastIndexOf('/');
  return i < 0 ? '' : dir.slice(0, i);
}

/** `+HHMM` / `-HHMM` of an offset in minutes. */
export function formatOffset(offsetMinutes: number): string {
  const sign = offsetMinutes < 0 ? '-' : '+';
  const abs = Math.abs(offsetMinutes);
  const hh = String(Math.floor(abs / 60)).padStart(2, '0');
  const mm = String(abs % 60).padStart(2, '0');
  return `${sign}${hh}${mm}`;
}

/** The raw message git stores for `subject` and `body` (`subject\n` or `subject\n\nbody\n`). */
export function commitMessage(subject: string, body: string): string {
  return body === '' ? `${subject}\n` : `${subject}\n\n${body}\n`;
}

/** Splits a raw commit message into git's `%s` (first paragraph, unfolded) and `%b`, both trimmed of trailing newlines. */
export function splitMessage(message: string): { readonly subject: string; readonly body: string } {
  const text = message.replace(/\r\n/g, '\n').replace(/^\n+/, '');
  const blank = text.search(/\n[ \t]*\n/);
  const first = blank < 0 ? text : text.slice(0, blank);
  const rest = blank < 0 ? '' : text.slice(blank).replace(/^(\n[ \t]*)+\n/, '');
  return {
    subject: first.replace(/\n+$/, '').split('\n').join(' '),
    body: rest.replace(/\n+$/, ''),
  };
}

function signatureLine(kind: string, s: Signature): string {
  return `${kind} ${s.name} <${s.email}> ${String(s.time)} ${formatOffset(s.offsetMinutes)}\n`;
}

/** Id of a commit object. */
export function commitId(
  format: ObjectFormat,
  c: {
    readonly tree: Oid;
    readonly parents: readonly Oid[];
    readonly author: Signature;
    readonly committer: Signature;
    readonly message: string;
  },
): Oid {
  let text = `tree ${c.tree}\n`;
  for (const p of c.parents) text += `parent ${p}\n`;
  text += signatureLine('author', c.author);
  text += signatureLine('committer', c.committer);
  text += `\n${c.message}`;
  return objectId(format, 'commit', utf8(text));
}
