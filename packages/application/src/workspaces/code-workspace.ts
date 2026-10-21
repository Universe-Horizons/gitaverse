/**
 * Parser of VS Code `.code-workspace` files (F-030): JSON with comments and trailing commas, a
 * `folders` array of `{ path, name? }` (relative to the file) or `{ uri, name? }` entries.
 */
import { z } from 'zod';

import { err, ok, type AppError, type Result } from '@git-averse/kernel';

import { fail } from './internal/errors.js';
import { baseName, isAbsolutePath, parentOf, pathKeyOf, resolveAgainst } from './internal/paths.js';

/** Largest accepted file (UTF-16 code units). */
export const MAX_CODE_WORKSPACE_LENGTH = 1_048_576;
/** Most folders read from one file. */
export const MAX_CODE_WORKSPACE_FOLDERS = 5000;

/** A folder entry resolved to an absolute path. */
export interface CodeWorkspaceFolder {
  /** Absolute, normalised. */
  readonly path: string;
  /** The entry's `name` (shown instead of the folder name). */
  readonly name?: string;
}

/** An entry that cannot be a local folder. */
export interface SkippedFolder {
  /** The raw `path` or `uri`. */
  readonly entry: string;
  readonly reason: 'remote' | 'invalid' | 'duplicate';
}

/** A parsed file. */
export interface ParsedCodeWorkspace {
  readonly folders: readonly CodeWorkspaceFolder[];
  readonly skipped: readonly SkippedFolder[];
}

function parseError(reason: string): AppError {
  return fail('ParseError', 'codeWorkspace.invalid', 'The workspace file is not valid: {reason}', {
    reason,
  });
}

/**
 * Removes comments and trailing commas (string contents are kept verbatim).
 *
 * @returns Err `ParseError` for an unterminated string or block comment.
 */
export function stripJsonComments(text: string): Result<string> {
  const out: string[] = [];
  /** Index in `out` of a comma not yet followed by a significant character. */
  let pendingComma = -1;
  let i = text.charCodeAt(0) === 0xfeff ? 1 : 0;
  const n = text.length;
  while (i < n) {
    const ch = text.charAt(i);
    const next = text.charAt(i + 1);
    if (ch === '"') {
      let j = i + 1;
      let closed = false;
      while (j < n) {
        const c = text.charAt(j);
        if (c === '\\') {
          j += 2;
          continue;
        }
        if (c === '"') {
          closed = true;
          break;
        }
        j++;
      }
      if (!closed) return err(parseError('unterminated string'));
      pendingComma = -1;
      out.push(text.slice(i, j + 1));
      i = j + 1;
    } else if (ch === '/' && next === '/') {
      while (i < n && text.charAt(i) !== '\n' && text.charAt(i) !== '\r') i++;
    } else if (ch === '/' && next === '*') {
      const end = text.indexOf('*/', i + 2);
      if (end < 0) return err(parseError('unterminated comment'));
      i = end + 2;
    } else if (ch === ',') {
      pendingComma = out.length;
      out.push(',');
      i++;
    } else if (ch === ']' || ch === '}') {
      if (pendingComma >= 0) out[pendingComma] = '';
      pendingComma = -1;
      out.push(ch);
      i++;
    } else {
      if (!/\s/.test(ch)) pendingComma = -1;
      out.push(ch);
      i++;
    }
  }
  return ok(out.join(''));
}

const folderSchema = z.object({
  path: z.string().optional(),
  uri: z.string().optional(),
  name: z.string().optional(),
});

/** `file:///home/me/x` / `file:///c%3A/Users/x` to a native path; `undefined` for other schemes. */
export function fileUriToPath(uri: string): string | undefined {
  if (!/^file:\/\//i.test(uri)) return undefined;
  let rest = uri.slice('file://'.length);
  // `file://host/share` (UNC) keeps its host; `file:///path` has an empty host.
  let host = '';
  if (!rest.startsWith('/')) {
    const slash = rest.indexOf('/');
    host = slash < 0 ? rest : rest.slice(0, slash);
    rest = slash < 0 ? '' : rest.slice(slash);
  }
  let decoded: string;
  try {
    decoded = decodeURIComponent(rest);
  } catch {
    return undefined;
  }
  if (decoded.includes('\0')) return undefined;
  if (host !== '' && host.toLowerCase() !== 'localhost')
    return `\\\\${host}${decoded.replace(/\//g, '\\')}`;
  const drive = /^\/([A-Za-z]):(\/.*)?$/.exec(decoded);
  if (drive !== null) return `${drive[1] ?? ''}:${drive[2] ?? '/'}`;
  return decoded;
}

/**
 * Reads the folders of a `.code-workspace` file.
 *
 * - Relative `path`s resolve against the file's directory; `uri` entries with `file:` are local,
 *   other schemes (`vscode-remote:`, `vscode-vfs:`) are skipped as `remote`.
 * - Entries that are empty, contain NUL, are not strings or repeat an earlier folder are skipped.
 *
 * @param filePath absolute path of the file (only its directory is used).
 * @returns Err `ParseError` for invalid JSON or a malformed `folders` value,
 *   `InvalidArgument` for a relative `filePath`, an oversize input or too many folders.
 */
export function parseCodeWorkspace(text: string, filePath: string): Result<ParsedCodeWorkspace> {
  if (!isAbsolutePath(filePath)) {
    return err(
      fail('InvalidArgument', 'path.notAbsolute', 'The path {path} is not absolute.', {
        path: filePath,
      }),
    );
  }
  if (text.length > MAX_CODE_WORKSPACE_LENGTH) {
    return err(
      fail('InvalidArgument', 'codeWorkspace.tooLarge', 'The workspace file is too large.'),
    );
  }
  const stripped = stripJsonComments(text);
  if (!stripped.ok) return stripped;
  let json: unknown;
  try {
    json = JSON.parse(stripped.value);
  } catch (e: unknown) {
    return err(parseError(e instanceof Error ? e.message : 'invalid JSON'));
  }
  if (typeof json !== 'object' || json === null || Array.isArray(json)) {
    return err(parseError('the top level must be an object'));
  }
  const folders: unknown = Reflect.get(json, 'folders');
  if (folders === undefined) return ok({ folders: [], skipped: [] });
  if (!Array.isArray(folders)) return err(parseError('"folders" must be an array'));
  if (folders.length > MAX_CODE_WORKSPACE_FOLDERS) {
    return err(
      fail(
        'InvalidArgument',
        'codeWorkspace.tooManyFolders',
        'The workspace lists too many folders.',
      ),
    );
  }
  const dir = parentOf(filePath) ?? filePath;
  const out: CodeWorkspaceFolder[] = [];
  const skipped: SkippedFolder[] = [];
  const seen = new Set<string>();
  // `Array.isArray` narrowed `folders` to `any[]`; every element is validated below.
  for (const raw of folders as readonly unknown[]) {
    const e = folderSchema.safeParse(raw);
    const entry = e.success ? (e.data.path ?? e.data.uri) : undefined;
    if (!e.success || entry === undefined || entry.trim() === '' || entry.includes('\0')) {
      skipped.push({ entry: typeof raw === 'string' ? raw : '', reason: 'invalid' });
      continue;
    }
    let abs: string | undefined;
    if (e.data.path !== undefined) abs = resolveAgainst(dir, e.data.path.trim());
    else {
      const local = fileUriToPath(entry);
      if (local === undefined) {
        skipped.push({
          entry,
          reason: /^[a-z][a-z0-9+.-]*:\/\//i.test(entry) ? 'remote' : 'invalid',
        });
        continue;
      }
      abs = resolveAgainst(dir, local);
    }
    if (abs === undefined) {
      skipped.push({ entry, reason: 'invalid' });
      continue;
    }
    const key = pathKeyOf(abs);
    if (seen.has(key)) {
      skipped.push({ entry, reason: 'duplicate' });
      continue;
    }
    seen.add(key);
    const name = e.data.name?.trim();
    out.push({ path: abs, ...(name === undefined || name === '' ? {} : { name }) });
  }
  return ok({ folders: out, skipped });
}

/** The workspace name for a file: its base name without `.code-workspace`. */
export function codeWorkspaceName(filePath: string): string {
  const base = baseName(filePath);
  const name = base.replace(/\.code-workspace$/i, '');
  return name === '' ? base : name;
}
