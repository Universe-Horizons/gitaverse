// Sample repository "git-averse-demo" from the Claude Design prototype (gitdata.js), typed.
// Everything here is deterministic so screenshots and tests are stable.
import type {
  Author,
  Churn,
  Commit,
  DiffLine,
  FileChange,
  FileStatus,
  Hunk,
  Lane,
  MergeBlock,
  PullRequest,
  Segment,
  Stash,
  WipFile,
} from '../model/types';

export const AUTHORS: Readonly<Record<string, Author>> = {
  AR: { name: 'Ana Ruiz', color: '#B9A6FF' },
  KM: { name: 'Kenji Mori', color: '#6FD3C1' },
  LF: { name: 'Lena Fischer', color: '#F6B48C' },
  OH: { name: 'Omar Haddad', color: '#8FB8FF' },
  PN: { name: 'Priya Nair', color: '#F29CB5' },
};

const UNKNOWN_AUTHOR: Author = { name: 'Unknown', color: '#939CAD' };

/** Authors of real repositories, keyed by lower-cased e-mail (filled from snapshots). */
const registry = new Map<string, Author>();

export function registerAuthors(authors: Readonly<Record<string, Author>>): void {
  for (const [k, v] of Object.entries(authors)) registry.set(k, v);
}

export function author(id: string): Author {
  return registry.get(id) ?? AUTHORS[id] ?? { ...UNKNOWN_AUTHOR, name: id || UNKNOWN_AUTHOR.name };
}

/** Two letters for an author's avatar. */
export function initials(id: string): string {
  return author(id).initials ?? id.slice(0, 2).toUpperCase();
}

/** Real commits are identified by their object id; demo commits by short names (c0, c1, …). */
export function isObjectId(id: string): boolean {
  return /^[0-9a-f]{40}([0-9a-f]{24})?$/.test(id);
}

export const MONTHS = [
  'Jan',
  'Feb',
  'Mar',
  'Apr',
  'May',
  'Jun',
  'Jul',
  'Aug',
  'Sep',
  'Oct',
  'Nov',
  'Dec',
] as const;

/** "Now" for relative dates in the demo: 22 Oct 2026, noon. */
export const DEMO_NOW = new Date(2026, 9, 22, 12).getTime();

/** FNV-1a 32-bit hash. */
export function hash(s: string): number {
  let h = 2166136261;
  for (let i = 0; i < s.length; i++) {
    h ^= s.charCodeAt(i);
    h = Math.imul(h, 16777619);
  }
  return h >>> 0;
}

/** The SHA of a real commit, or a deterministic fake one for a demo commit. */
export function sha(id: string, n = 7): string {
  if (isObjectId(id)) return id.slice(0, n);
  let o = '';
  let x = hash(id + '#');
  while (o.length < 40) {
    o += x.toString(16).padStart(8, '0');
    x = hash(o);
  }
  return o.slice(0, n);
}

const pad2 = (n: number): string => String(n).padStart(2, '0');

export function formatDate(ts: number): string {
  const d = new Date(ts);
  return `${MONTHS[d.getMonth()] ?? ''} ${d.getDate()}, ${d.getFullYear()} · ${pad2(d.getHours())}:${pad2(d.getMinutes())}`;
}

export function relativeDate(ts: number, now = DEMO_NOW): string {
  const d = Math.round((now - ts) / 864e5);
  if (d < 1) return 'just now';
  if (d < 2) return 'yesterday';
  if (d < 30) return `${d} days ago`;
  const m = Math.round(d / 30);
  return `${m}${m > 1 ? ' months ago' : ' month ago'}`;
}

export const LANES: readonly Lane[] = [
  {
    name: 'release/0.3',
    color: '#E69F00',
    up: 'origin/release/0.3',
    remote: 'c18',
    ahead: 0,
    behind: 0,
  },
  {
    name: 'main',
    color: '#56B4E9',
    up: 'origin/main',
    remote: 'c24',
    upstream: 'c19',
    ahead: 0,
    behind: 0,
  },
  { name: 'develop', color: '#2BB589', up: 'origin/develop', remote: 'c17', ahead: 1, behind: 1 },
  {
    name: 'feature/graph-minimap',
    color: '#CC79A7',
    up: 'origin/feature/graph-minimap',
    remote: 'c23',
    ahead: 0,
    behind: 0,
    pr: 44,
  },
  {
    name: 'feature/oauth-login',
    color: '#E8743B',
    up: 'origin/feature/oauth-login',
    remote: 'c25',
    ahead: 0,
    behind: 0,
    pr: 42,
  },
  {
    name: 'fix/crlf-diff',
    color: '#7FA7FF',
    up: null,
    remote: null,
    ahead: 3,
    behind: 0,
    conflict: 'main',
  },
];

/** Lane indexes the scripted scenarios refer to. */
export const LANE = { release: 0, main: 1, develop: 2, minimap: 3, oauth: 4, crlf: 5 } as const;

type RawCommit = readonly [
  id: string,
  lane: number,
  parents: readonly string[],
  msg: string,
  author: string,
];

const RAW: readonly RawCommit[] = [
  ['c0', 1, [], 'Initial commit', 'AR'],
  ['c1', 1, ['c0'], 'Add Electron shell and window chrome', 'AR'],
  ['c2', 1, ['c1'], 'Graph renderer skeleton', 'KM'],
  ['c3', 2, ['c2'], 'Set up develop branch CI', 'LF'],
  ['c4', 2, ['c3'], 'Virtualise commit list rows', 'KM'],
  ['c5', 1, ['c2'], 'Hotfix: crash on empty repository', 'OH'],
  ['c6', 2, ['c4', 'c5'], 'Merge main into develop', 'LF'],
  ['c7', 3, ['c6'], 'Minimap: canvas activity strip', 'PN'],
  ['c8', 2, ['c6'], 'Diff viewer: split mode', 'OH'],
  ['c9', 4, ['c8'], 'OAuth: device flow scaffold', 'AR'],
  ['c10', 3, ['c7'], 'Minimap: click to jump', 'PN'],
  ['c11', 2, ['c8'], 'Word-level diff highlighting', 'OH'],
  ['c12', 1, ['c5', 'c11'], 'Merge develop for v0.2.0', 'LF'],
  ['c13', 0, ['c12'], 'Bump version to 0.3.0-rc.1', 'LF'],
  ['c14', 4, ['c9'], 'OAuth: token storage via system keychain', 'AR'],
  ['c15', 5, ['c12'], 'Normalize line endings before diff', 'KM'],
  ['c16', 3, ['c10'], 'Minimap: heat colouring by commit density', 'PN'],
  ['c17', 2, ['c11'], 'Staging: hunk and line selection', 'OH'],
  ['c18', 0, ['c13'], 'Changelog for 0.3', 'LF'],
  ['c19', 1, ['c12'], 'Fix tab drag on Linux title bars', 'OH'],
  ['c20', 4, ['c14'], 'OAuth: GitLab provider', 'AR'],
  ['c21', 5, ['c15'], 'Detect core.autocrlf setting', 'KM'],
  ['c22', 2, ['c17'], 'Command palette fuzzy ranking', 'KM'],
  ['c23', 3, ['c16'], 'Minimap: viewport indicator', 'PN'],
  ['c24', 1, ['c19'], 'Update Electron to 38', 'LF'],
  ['c25', 4, ['c20'], 'OAuth: account switcher UI', 'AR'],
  ['c26', 5, ['c21'], 'Handle mixed line endings in one file', 'KM'],
];

const BODIES: Readonly<Record<string, string>> = {
  c12: 'Release 0.2.0 — split diff, word-level highlighting and the empty-repo hotfix.',
  c22: 'Rank by consecutive matches and word starts; recently used commands get a small boost.\n\nCo-authored-by: Priya Nair <priya@example.dev>',
  c26: 'Files that mix CRLF and LF no longer show every line as changed.',
  c25: 'Co-authored-by: Kenji Mori <kenji@example.dev>',
  c14: 'Tokens never touch disk in plain text; uses Keychain, Credential Manager or libsecret.',
};
const CO_AUTHORS: Readonly<Record<string, readonly string[]>> = { c22: ['PN'], c25: ['KM'] };
const TAGS: Readonly<Record<string, readonly string[]>> = {
  c2: ['v0.1.0'],
  c12: ['v0.2.0'],
  c18: ['v0.3.0-rc.1'],
};

export function makeCommits(): Commit[] {
  const t0 = new Date(2026, 3, 6, 10).getTime();
  return RAW.map(([id, lane, parents, msg, au], i) => ({
    id,
    lane,
    parents,
    msg,
    author: au,
    col: i,
    ts: t0 + i * 6.6 * 864e5 + (hash(id) % 9) * 36e5,
    tags: TAGS[id] ?? [],
    body: BODIES[id] ?? '',
    co: CO_AUTHORS[id] ?? [],
  }));
}

const FILE_POOL: readonly (readonly string[])[] = [
  ['package.json', 'CHANGELOG.md', 'src/version.ts'],
  ['src/main/window.ts', 'src/main/menu.ts', 'electron-builder.yml', 'src/graph/render.ts'],
  ['src/diff/split.ts', 'src/staging/hunks.ts', 'src/palette/rank.ts', 'src/list/virtual.ts'],
  ['src/graph/minimap.ts', 'src/graph/heat.ts', 'src/graph/viewport.ts'],
  [
    'src/auth/oauth.ts',
    'src/auth/keychain.ts',
    'src/auth/providers/gitlab.ts',
    'src/ui/AccountSwitcher.tsx',
  ],
  ['src/diff/eol.ts', 'src/diff/eol.test.ts', 'src/git/config.ts'],
];

/** Files changed by a commit (explicit list, or a deterministic pick from the lane's pool). */
export function filesFor(c: Commit): readonly FileChange[] {
  if (c.files) return c.files;
  // Real commits get their files when selected (commit details).
  if (isObjectId(c.id)) return [];
  const pool = FILE_POOL[c.lane] ?? FILE_POOL[2] ?? [];
  const n = 1 + (hash(c.id) % 3);
  const st = hash(c.id + 's');
  const out: FileChange[] = [];
  for (let k = 0; k < Math.min(n, pool.length); k++) {
    const p = pool[(st + k) % pool.length] ?? '';
    let s: FileStatus = 'M';
    if (k === 0 && st % 5 === 0) s = 'A';
    if (k === 1 && st % 7 === 0) s = 'R';
    if (k === 2 && st % 4 === 0) s = 'D';
    out.push({ p, s });
  }
  return out;
}

function camel(b: string): string {
  return b
    .replace(/[-_.](\w)/g, (_m, ch: string) => ch.toUpperCase())
    .replace(/^\w/, (ch) => ch.toLowerCase());
}

/** Sample diff hunks for a file (shape depends only on the path and status). */
export function diffFor(path: string, status: FileStatus): readonly Hunk[] {
  const base = (path.split('/').pop() ?? '').replace(/\.\w+$/, '');
  const fn = camel(base) || 'run';
  if (status === 'A') {
    return [
      {
        h: '@@ -0,0 +1,7 @@',
        lines: [
          ['+', null, 1, "import { describe, it, expect } from 'vitest';"],
          ['+', null, 2, "import { rank } from './rank';"],
          ['+', null, 3, ''],
          ['+', null, 4, "describe('rank', () => {"],
          ['+', null, 5, "  it('prefers word starts', () => {"],
          [
            '+',
            null,
            6,
            "    expect(rank(['git push', 'stash pop'], 'gp')[0].item).toBe('git push');",
          ],
          ['+', null, 7, '  });'],
        ],
      },
    ];
  }
  if (status === 'D') {
    return [
      {
        h: '@@ -1,6 +0,0 @@',
        lines: [
          ['-', 1, null, '// Deprecated: replaced by src/palette/Palette.tsx'],
          ['-', 2, null, 'export function openOldPalette(el: HTMLElement) {'],
          ['-', 3, null, "  el.classList.add('palette--open');"],
          ['-', 4, null, "  return () => el.classList.remove('palette--open');"],
          ['-', 5, null, '}'],
          ['-', 6, null, ''],
        ],
      },
    ];
  }
  const lines1: DiffLine[] = [
    [' ', 12, 12, "import { score } from './score';"],
    [' ', 13, 13, ''],
    ['-', 14, null, `export function ${fn}(items: Item[], query: string) {`],
    ['+', null, 14, `export function ${fn}(items: Item[], query: string, limit = 50) {`],
    [' ', 15, 15, '  const q = query.trim().toLowerCase();'],
    ['-', 16, null, '  return items.filter(i => i.label.includes(q));'],
    ['+', null, 16, '  return items'],
    ['+', null, 17, '    .map(i => ({ item: i, s: score(i.label, q) }))'],
    ['+', null, 18, '    .filter(r => r.s > 0).slice(0, limit);'],
    [' ', 17, 19, '}'],
  ];
  const lines2: DiffLine[] = [
    [' ', 41, 43, 'export const DEFAULTS = {'],
    ['-', 42, null, '  threshold: 0.2,'],
    ['+', null, 44, '  threshold: 0.35,'],
    ['+', null, 45, '  boostRecent: true,'],
    [' ', 43, 46, '};'],
  ];
  return [
    { h: `@@ -12,7 +12,9 @@ export function ${fn}`, lines: lines1 },
    { h: '@@ -41,5 +43,6 @@ export const DEFAULTS', lines: lines2 },
  ];
}

const KEYWORDS = 'import|export|const|function|return|from|type|if|let|describe|it|expect|default';
const KW_SPLIT = new RegExp(`(\\b(?:${KEYWORDS})\\b|'[^']*'|\\/\\/.*$)`);
const KW_EXACT = new RegExp(`^(?:${KEYWORDS})$`);

/** Minimal syntax colouring: keywords, single-quoted strings and line comments. */
export function tokens(text: string, base: string): Segment[] {
  return text
    .split(KW_SPLIT)
    .filter((x) => x !== '')
    .map((t) => ({
      t,
      c: t.startsWith("'")
        ? 'var(--str)'
        : t.startsWith('//')
          ? 'var(--faint)'
          : KW_EXACT.test(t)
            ? 'var(--kw)'
            : base,
      bg: 'transparent',
    }));
}

/** Coloured segments for a line, with an optional highlighted range (word-level diff). */
export function segments(
  text: string,
  hlStart: number | null,
  hlEnd: number | null,
  hlBg: string,
): Segment[] {
  if (hlStart === null || hlEnd === null) return tokens(text, 'var(--text)');
  const a = text.slice(0, hlStart);
  const b = text.slice(hlStart, hlEnd);
  const c = text.slice(hlEnd);
  return [
    ...tokens(a, 'var(--text)'),
    { t: b, c: 'var(--text)', bg: hlBg },
    ...tokens(c, 'var(--text)'),
  ].filter((x) => x.t !== '');
}

/** Changed range of two lines: common prefix and suffix trimmed. Returns [[a0,a1],[b0,b1]]. */
export function wordDiff(
  a: string,
  b: string,
): readonly [readonly [number, number], readonly [number, number]] {
  let p = 0;
  while (p < a.length && p < b.length && a[p] === b[p]) p++;
  let s = 0;
  while (s < a.length - p && s < b.length - p && a[a.length - 1 - s] === b[b.length - 1 - s]) s++;
  return [
    [p, a.length - s],
    [p, b.length - s],
  ];
}

/** The conflicted file of the scripted rebase: src/diff/eol.ts. */
export const MERGE: readonly MergeBlock[] = [
  { ctx: ["import { readConfig } from '../git/config';", ''] },
  {
    id: 'h1',
    base: [
      'export function normalizeEol(text: string) {',
      "  return text.replace(/\\r\\n/g, '\\n');",
      '}',
    ],
    cur: [
      'export function normalizeEol(text: string): string {',
      "  return text.replace(/\\r\\n/g, '\\n');",
      '}',
    ],
    inc: [
      "export function normalizeEol(text: string, mode: EolMode = 'lf'): string {",
      "  if (mode === 'preserve') return text;",
      "  return text.replace(/\\r\\n?/g, '\\n');",
      '}',
    ],
  },
  { ctx: [''] },
  {
    id: 'h2',
    base: ['const DEFAULT_TAB = 4;'],
    cur: ['const DEFAULT_TAB = 4;', 'const MAX_LINE = 20_000;'],
    inc: ['const DEFAULT_TAB = 2;', "export type EolMode = 'lf' | 'crlf' | 'preserve';"],
  },
  {
    ctx: [
      '',
      'export function splitLines(text: string) {',
      "  return normalizeEol(text).split('\\n');",
      '}',
    ],
  },
];

export const WIP0: readonly WipFile[] = [
  { p: 'src/palette/rank.ts', s: 'M', st: 'partial' },
  { p: 'src/palette/Palette.tsx', s: 'M', st: 'u' },
  { p: 'src/graph/lanes.ts', s: 'M', st: 'u' },
  { p: 'package.json', s: 'M', st: 's' },
  { p: 'src/palette/fuzzy.test.ts', s: 'A', st: 'u' },
  { p: 'src/legacy/oldPalette.ts', s: 'D', st: 'u' },
];

export const STASH0: readonly Stash[] = [
  {
    base: 'c22',
    msg: 'WIP on develop: palette experiments',
    files: [{ p: 'src/palette/theme.ts', s: 'M', st: 'u' }],
  },
  { base: 'c17', msg: 'temp: debug logging', files: [{ p: 'src/main/log.ts', s: 'M', st: 'u' }] },
  {
    base: 'c14',
    msg: 'On oauth-login: scopes draft',
    files: [{ p: 'src/auth/scopes.ts', s: 'A', st: 'u' }],
  },
];

export const PR42: PullRequest = {
  n: 42,
  title: 'Add OAuth login for GitHub and GitLab',
  lane: 4,
  target: 'develop',
  author: 'AR',
  state: 'Open',
  reviewers: [
    { a: 'KM', s: 'Approved', c: 'var(--add)' },
    { a: 'LF', s: 'Changes requested', c: 'var(--warn)' },
  ],
  checks: [
    { n: 'build · ubuntu / macos / windows', ok: true, d: '2m 41s' },
    { n: 'test · unit', ok: false, d: '3 failed in auth/keychain.spec.ts' },
    { n: 'lint', ok: true, d: '18s' },
  ],
  comments: [
    {
      a: 'LF',
      t: '2 days ago',
      b: 'Can we fall back to a token prompt when the browser flow is blocked by a proxy?',
    },
    {
      a: 'AR',
      t: '2 days ago',
      b: 'Yes — added a "Use a token instead" link on the device-code screen.',
    },
    {
      a: 'KM',
      t: 'yesterday',
      b: 'Looks good to me. The keychain test is flaky on Linux CI, not a regression.',
    },
  ],
  files: 12,
  adds: 418,
  dels: 37,
};

const CHURN: Readonly<Record<string, readonly [number, number]>> = {
  c0: [2400, 0],
  c1: [860, 40],
  c24: [1900, 1650],
  c8: [520, 90],
  c17: [640, 120],
  c4: [380, 210],
  c7: [290, 12],
  c9: [340, 20],
  c22: [96, 41],
  c26: [48, 22],
};

/** Lines added/deleted and files touched by a commit. Merges report zero. */
export function churn(c: Commit): Churn {
  if (c.churn) return c.churn;
  if (c.parents.length > 1) return { add: 0, del: 0, files: 0 };
  if (isObjectId(c.id)) return { add: 0, del: 0, files: 0 };
  const fl = filesFor(c).length;
  const o = CHURN[c.id];
  if (o) return { add: o[0], del: o[1], files: fl };
  if (c.files) return { add: fl * 38, del: fl * 11, files: fl };
  const x = hash(c.id + 'c');
  const a = Math.round(Math.pow((x % 1000) / 1000, 2.2) * 600) + 6;
  return { add: a, del: Math.round((a * ((x >>> 10) % 60)) / 100), files: fl };
}

export interface RecentRepo {
  readonly name: string;
  readonly path: string;
  readonly branch: string;
  readonly when: string;
  readonly favourite: boolean;
}

export const RECENT_REPOS: readonly RecentRepo[] = [
  {
    name: 'git-averse-demo',
    path: '~/code/git-averse-demo',
    branch: 'develop',
    when: 'just now',
    favourite: true,
  },
  { name: 'linux', path: '~/src/linux', branch: 'master', when: '2 days ago', favourite: true },
  {
    name: 'electron-shell',
    path: '~/code/electron-shell',
    branch: 'main',
    when: 'last week',
    favourite: false,
  },
  { name: 'dotfiles', path: '~/dotfiles', branch: 'main', when: '3 weeks ago', favourite: false },
  {
    name: 'design-tokens',
    path: '~/code/design-tokens',
    branch: 'main',
    when: '2 months ago',
    favourite: false,
  },
];
