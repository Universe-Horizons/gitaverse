import type { CSSProperties } from 'react';

/** A Material Symbols Rounded glyph (bundled font, no network). */
export function Icon({
  name,
  size = 16,
  color,
  fill = false,
  style,
  className,
}: {
  name: string;
  size?: number;
  color?: string;
  fill?: boolean;
  style?: CSSProperties;
  className?: string;
}) {
  return (
    <span
      aria-hidden="true"
      className={className ? `ms ${className}` : 'ms'}
      style={{
        fontSize: size,
        ...(color !== undefined ? { color } : {}),
        ...(fill ? { fontVariationSettings: "'FILL' 1" } : {}),
        ...style,
      }}
    >
      {name}
    </span>
  );
}

/** Small round avatar with initials. */
export function Avatar({
  initials,
  color,
  size = 22,
  fontSize = 8,
  title,
  ring = false,
}: {
  initials: string;
  color: string;
  size?: number;
  fontSize?: number;
  title?: string;
  ring?: boolean;
}) {
  return (
    <span
      className="avatar"
      title={title}
      style={{
        width: size,
        height: size,
        background: color,
        fontSize,
        ...(ring ? { border: '2px solid var(--panel)' } : {}),
      }}
    >
      {initials}
    </span>
  );
}

const BADGES: Readonly<Record<string, readonly [string, string]>> = {
  A: ['var(--addBg)', 'var(--add)'],
  M: ['var(--warnBg)', 'var(--warn)'],
  D: ['var(--delBg)', 'var(--del)'],
  R: ['var(--accentSoft)', 'var(--accent)'],
  C: ['var(--delBg)', 'var(--del)'],
  '!': ['var(--delBg)', 'var(--del)'],
};

const STATUS_NAMES: Readonly<Record<string, string>> = {
  A: 'Added',
  M: 'Modified',
  D: 'Deleted',
  R: 'Renamed',
  C: 'Conflicted',
  '!': 'Conflicted',
};

/** File status badge: A, M, D, R, C or ! (conflict). */
export function StatusBadge({ status }: { status: string }) {
  const [bg, fg] = BADGES[status] ?? ['var(--surface)', 'var(--muted)'];
  return (
    <span className="badge" style={{ background: bg, color: fg }} title={STATUS_NAMES[status]}>
      {status}
    </span>
  );
}

/** "dir/" in faint text followed by the file name. */
export function PathLabel({ path }: { path: string }) {
  const parts = path.split('/');
  const name = parts.pop() ?? path;
  return (
    <>
      <span className="faint">{parts.length ? `${parts.join('/')}/` : ''}</span>
      {name}
    </>
  );
}
