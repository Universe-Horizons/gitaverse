/**
 * Pure path helpers for native absolute paths of both flavours (POSIX and Windows drive/UNC),
 * independent of the platform the code runs on: workspaces store paths as the user typed them.
 */

/** True for `C:\...`, `C:/...` and `\\server\share` paths. */
export function isWindowsPath(path: string): boolean {
  return /^[A-Za-z]:[\\/]/.test(path) || path.startsWith('\\\\');
}

/** True for an absolute POSIX or Windows path. */
export function isAbsolutePath(path: string): boolean {
  return path.startsWith('/') || isWindowsPath(path);
}

interface Parsed {
  /** `/`, `C:`, or `\\server\share` (no trailing separator). */
  readonly root: string;
  readonly segments: readonly string[];
  readonly sep: '/' | '\\';
}

function parse(path: string): Parsed | undefined {
  if (path.startsWith('\\\\')) {
    const parts = path
      .slice(2)
      .split(/[\\/]+/)
      .filter((s) => s !== '');
    const server = parts[0];
    const share = parts[1];
    if (server === undefined || share === undefined) return undefined;
    return { root: `\\\\${server}\\${share}`, segments: parts.slice(2), sep: '\\' };
  }
  if (/^[A-Za-z]:[\\/]/.test(path)) {
    return {
      root: path.slice(0, 2),
      segments: path
        .slice(3)
        .split(/[\\/]+/)
        .filter((s) => s !== ''),
      sep: path.includes('\\') ? '\\' : '/',
    };
  }
  if (path.startsWith('/')) {
    return {
      root: '',
      segments: path.split('/').filter((s) => s !== ''),
      sep: '/',
    };
  }
  return undefined;
}

function resolveSegments(segments: readonly string[]): string[] {
  const out: string[] = [];
  for (const s of segments) {
    if (s === '.') continue;
    if (s === '..') {
      out.pop();
      continue;
    }
    out.push(s);
  }
  return out;
}

/**
 * Collapses `.`, `..` and repeated separators and drops trailing separators; the separator
 * style of the input is kept. `..` never climbs above the root.
 *
 * @returns `undefined` for a relative path (callers decide how to report it).
 */
export function normalizeAbsolute(path: string): string | undefined {
  const p = parse(path);
  if (p === undefined) return undefined;
  const segs = resolveSegments(p.segments);
  if (p.root === '') return `/${segs.join('/')}`;
  if (segs.length === 0)
    return p.sep === '\\' || p.root.startsWith('\\\\') ? `${p.root}\\` : `${p.root}/`;
  return `${p.root}${p.sep}${segs.join(p.sep)}`;
}

/** Joins `child` (relative, or absolute: then it wins) to the absolute `base` and normalises. */
export function resolveAgainst(base: string, child: string): string | undefined {
  if (isAbsolutePath(child)) return normalizeAbsolute(child);
  const b = parse(base);
  if (b === undefined) return undefined;
  const joined = `${base.replace(/[\\/]+$/, '')}${b.sep}${child}`;
  return normalizeAbsolute(joined);
}

/** Appends one child name to an absolute path (no normalisation of `name`). */
export function joinName(base: string, name: string): string {
  const sep = base.includes('\\') && !base.includes('/') ? '\\' : '/';
  return base.endsWith('/') || base.endsWith('\\') ? `${base}${name}` : `${base}${sep}${name}`;
}

/** Parent directory of a normalised absolute path; `undefined` at the root. */
export function parentOf(path: string): string | undefined {
  const p = parse(path);
  if (p === undefined || p.segments.length === 0) return undefined;
  const segs = p.segments.slice(0, -1);
  if (p.root === '') return `/${segs.join('/')}`;
  if (segs.length === 0) return `${p.root}${p.sep}`;
  return `${p.root}${p.sep}${segs.join(p.sep)}`;
}

/** Last segment of an absolute path (`''` for a root). */
export function baseName(path: string): string {
  const p = parse(path);
  return p?.segments[p.segments.length - 1] ?? '';
}

/**
 * Comparison key: normalised; Windows paths (drive or UNC) compare case-insensitively with `/`
 * for `\`. Relative or unparsable input is returned trimmed of trailing separators.
 */
export function pathKeyOf(path: string): string {
  const n = normalizeAbsolute(path) ?? path.replace(/[\\/]+$/, '');
  return isWindowsPath(n) ? n.replace(/\\/g, '/').toLowerCase() : n;
}

/** True when `inner` equals `outer` or lies below it (by {@link pathKeyOf}). */
export function isWithin(outer: string, inner: string): boolean {
  const o = pathKeyOf(outer).replace(/\/+$/, '');
  const i = pathKeyOf(inner).replace(/\/+$/, '');
  return i === o || i.startsWith(`${o}/`);
}
