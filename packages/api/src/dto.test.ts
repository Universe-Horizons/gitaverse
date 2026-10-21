import { describe, expect, it } from 'vitest';

import type { GraphRowsView } from '@git-averse/application';
import {
  UNLOADED_ROW,
  unsafeOid,
  unsafeRefName,
  unsafeRepoId,
  unsafeRepoPath,
  unsafeRepoRelativePath,
  type Commit,
  type Ref,
  type WorkingTreeStatus,
} from '@git-averse/domain';
import { AppError, STDERR_TAIL_MAX, secret } from '@git-averse/kernel';

import { dto, graphRowsFromDto } from './dto.js';
import { toJsonObject, toJsonSafe } from './internal/json-safe.js';
import {
  blobSchema,
  commitDetailsSchema,
  commitSchema,
  diffSchema,
  errorDtoSchema,
  fileDiffSchema,
  graphRowsSchema,
  refSchema,
  refsViewSchema,
  statusSchema,
} from './schemas/common.js';

const A = unsafeOid('a'.repeat(40));
const B = unsafeOid('b'.repeat(40));
const C = unsafeOid('c'.repeat(40));
const who = {
  name: 'Zoë Ünïcode',
  email: 'zoe@example.com',
  time: 1_700_000_000,
  offsetMinutes: -330,
};

const commit: Commit = {
  oid: A,
  tree: B,
  parents: [B, C],
  author: who,
  committer: { ...who, name: 'Committer' },
  subject: 'Merge branch “feature”',
  body: 'line 1\r\nline 2\n\nCo-authored-by: X <x@example.com>',
  signature: { state: 'good', signer: 'Zoë', key: 'ABC' },
  trailers: [{ token: 'Co-authored-by', value: 'X <x@example.com>' }],
};

describe('dto mappers', () => {
  it('commit keeps every wire field and drops unknown ones', () => {
    const withExtra = { ...commit, internal: 'cache' } as Commit;
    const d = dto.commit(withExtra);
    expect(commitSchema.parse(d)).toEqual(d);
    expect('internal' in d).toBe(false);
    expect(d.parents).toEqual([B, C]);
    expect(d.parents).not.toBe(commit.parents);
    expect(d.body).toContain('\r\n');
  });

  it('commit without optional fields', () => {
    const plain: Commit = { ...commit };
    delete (plain as { signature?: unknown }).signature;
    delete (plain as { trailers?: unknown }).trailers;
    const d = dto.commit(plain);
    expect(d.signature).toBeUndefined();
    expect(d.trailers).toBeUndefined();
  });

  it('ref with tracking, annotation and ahead/behind', () => {
    const ref: Ref = {
      name: unsafeRefName('refs/tags/v1.0'),
      oid: A,
      objectType: 'tag',
      peeled: B,
      isHead: false,
      upstream: unsafeRefName('refs/remotes/origin/main'),
      upstreamRemote: 'origin',
      track: { ahead: 1, behind: 2, gone: false },
      worktreePath: '/work tree/with spaces',
      annotation: { tagger: who, subject: 'release', body: '', signature: { state: 'none' } },
      aheadBehindHead: { ahead: 0, behind: 3 },
    };
    const d = dto.ref(ref);
    expect(refSchema.parse(d)).toEqual(d);
    expect(d.annotation?.tagger?.name).toBe('Zoë Ünïcode');
    const bare = dto.ref({ name: ref.name, oid: A, objectType: 'commit', isHead: true });
    expect(refSchema.parse(bare)).toEqual(bare);
  });

  it('refs view groups remotes and keeps counts and generations', () => {
    const local: Ref = {
      name: unsafeRefName('refs/heads/main'),
      oid: A,
      objectType: 'commit',
      isHead: true,
    };
    const d = dto.refsView({
      head: { kind: 'branch', ref: local.name, oid: A },
      local: [local],
      remotes: [
        {
          remote: 'origin',
          refs: [{ ...local, name: unsafeRefName('refs/remotes/origin/main'), isHead: false }],
        },
      ],
      tags: [],
      stashes: [{ index: 0, oid: B, baseOid: A, indexOid: C, message: 'WIP on main', time: 5 }],
      counts: { local: 1, remote: 1, tags: 0, stashes: 1 },
      generations: { refs: 3, head: 2, stash: 1 },
    });
    expect(refsViewSchema.parse(d)).toEqual(d);
    expect(d.remotes[0]?.refs[0]?.name).toBe('refs/remotes/origin/main');
  });

  it('status with every operation kind', () => {
    const base: WorkingTreeStatus = {
      head: { kind: 'detached', oid: A },
      upstream: { ref: unsafeRefName('refs/remotes/origin/main'), ahead: 1, behind: 0 },
      entries: [
        {
          path: unsafeRepoRelativePath('dir with space/ñ.txt'),
          origPath: unsafeRepoRelativePath('old.txt'),
          index: 'R',
          worktree: 'M',
          modes: { head: '100644', index: '100644', worktree: '100755' },
          pathLossy: false,
        },
        {
          path: unsafeRepoRelativePath('sub'),
          index: 'U',
          worktree: 'U',
          submodule: { commitChanged: true, trackedChanges: false, untrackedChanges: true },
          conflict: 'bothModified',
          modes: { head: '160000', index: '160000', worktree: '160000' },
          pathLossy: true,
        },
      ],
      stashCount: 2,
      operation: { kind: 'none' },
      untrackedMode: 'all',
      truncated: false,
    };
    const ops: WorkingTreeStatus['operation'][] = [
      { kind: 'none' },
      { kind: 'bisect' },
      { kind: 'merge', heads: [A, B] },
      {
        kind: 'rebase',
        interactive: true,
        onto: A,
        headName: unsafeRefName('refs/heads/x'),
        current: 1,
        total: 3,
      },
      { kind: 'cherryPick', head: C },
      { kind: 'revert', head: C },
    ];
    for (const operation of ops) {
      const d = dto.status({ ...base, operation });
      expect(statusSchema.parse(d)).toEqual(d);
      expect(d.operation).toEqual(operation);
    }
    const minimal = dto.status({ ...base, upstream: undefined as never, entries: [] });
    expect(statusSchema.safeParse(minimal).success).toBe(true);
  });

  it('diff, file diff with words, blob and blob info', () => {
    const summary = {
      path: unsafeRepoRelativePath('a.txt'),
      status: 'M' as const,
      additions: 1,
      deletions: 1,
      binary: false,
    };
    const d = dto.diff({ files: [summary], truncated: true });
    expect(diffSchema.parse(d)).toEqual(d);
    const file = dto.fileDiff({
      ...summary,
      hunks: [
        {
          header: { oldStart: 1, oldLines: 1, newStart: 1, newLines: 1, section: 'fn()' },
          lines: [
            { kind: 'del', text: 'old\r', oldNo: 1 },
            { kind: 'add', text: 'new\r', newNo: 1, noNewline: true },
          ],
        },
      ],
      eol: 'crlf',
      truncated: false,
      noNewlineAtEof: { old: false, new: true },
      words: [
        {
          delIndex: 0,
          addIndex: 1,
          segments: [
            { kind: 'del', text: 'old' },
            { kind: 'add', text: 'new' },
          ],
          similarity: 0.2,
        },
      ],
    });
    expect(fileDiffSchema.parse(file)).toEqual(file);
    expect(file.words).toHaveLength(1);
    const noWords = dto.fileDiff({
      ...summary,
      hunks: [],
      eol: 'lf',
      truncated: false,
      noNewlineAtEof: { old: false, new: false },
    });
    expect(noWords.words).toBeUndefined();

    const backing = new Uint8Array([0, 104, 105, 0]);
    const bytes = backing.subarray(1, 3);
    const blob = dto.blob({
      oid: A,
      size: 2,
      bytes,
      truncated: false,
      info: { isBinary: false, mime: 'text/plain', size: 2 },
      text: { encoding: 'utf-8', eol: 'none', content: 'hi', lossy: false, bom: false },
    });
    expect(blobSchema.parse(blob)).toEqual(blob);
    expect(blob.bytes).toEqual(new Uint8Array([104, 105]));
    expect(blob.bytes.buffer).not.toBe(backing.buffer);
    expect(blob.bytes.byteOffset).toBe(0);
    // A Node Buffer from an adapter (its `.slice()` is a view) becomes a plain, copied Uint8Array.
    const pooled = Buffer.from([1, 2, 3, 4]);
    const fromBuffer = dto.blob({
      oid: A,
      size: 2,
      bytes: pooled.subarray(1, 3),
      truncated: false,
      info: { isBinary: true, size: 2 },
    });
    expect(Object.getPrototypeOf(fromBuffer.bytes)).toBe(Uint8Array.prototype);
    expect(fromBuffer.bytes.buffer).not.toBe(pooled.buffer);
    pooled.fill(0);
    expect([...fromBuffer.bytes]).toEqual([2, 3]);
    const binary = dto.blob({
      oid: A,
      size: 1,
      bytes: new Uint8Array([0]),
      truncated: true,
      info: { isBinary: true, size: 1 },
    });
    expect(binary.text).toBeUndefined();
  });

  it('commit details, history entries, config, repository and summaries', () => {
    const details = dto.commitDetails({
      commit,
      parents: [{ oid: B, parents: [], author: who, subject: 'p' }],
      refs: [],
      signature: { state: 'bad' },
      files: { files: [], truncated: false },
      trailers: [{ token: 'Signed-off-by', value: 'Zoë <z@example.com>' }],
      coAuthors: [{ name: 'X', email: 'x@example.com' }],
    });
    expect(commitDetailsSchema.parse(details)).toEqual(details);
    expect(
      dto.fileHistoryEntry({
        commit: { oid: A, parents: [], author: who, subject: 's' },
        path: unsafeRepoRelativePath('new.txt'),
        previousPath: unsafeRepoRelativePath('old.txt'),
        status: 'R',
      }),
    ).toMatchObject({ path: 'new.txt', previousPath: 'old.txt', status: 'R' });
    expect(
      dto.configEntry({
        key: 'user.name',
        value: 'Zoë',
        scope: 'global',
        origin: 'file:/h/.gitconfig',
      }),
    ).toEqual({
      key: 'user.name',
      value: 'Zoë',
      scope: 'global',
      origin: 'file:/h/.gitconfig',
    });
    const info = {
      id: unsafeRepoId('repo-1'),
      worktree: unsafeRepoPath('C:\\Users\\Zoë\\my repo'),
      gitDir: unsafeRepoPath('C:\\Users\\Zoë\\my repo\\.git'),
      commonDir: unsafeRepoPath('C:\\Users\\Zoë\\my repo\\.git'),
      isBare: false,
      isShallow: true,
      objectFormat: 'sha256' as const,
    };
    expect(dto.repository(info)).toMatchObject({
      id: 'repo-1',
      worktree: 'C:\\Users\\Zoë\\my repo',
    });
    expect(dto.repository(info, 'repo-1~wt')).toMatchObject({ id: 'repo-1~wt' });
    expect(dto.avatar({ kind: 'initials', initials: 'Z', color: 3 })).toEqual({
      kind: 'initials',
      initials: 'Z',
      color: 3,
    });
    expect(
      dto.avatar({
        kind: 'image',
        url: 'https://x/y',
        provider: 'gravatar',
        initials: 'Z',
        color: 1,
      }),
    ).toMatchObject({ kind: 'image', provider: 'gravatar' });
  });

  it('log records become JSON-safe and redacted', () => {
    const token = secret('log-token-xyz');
    const d = dto.logRecord({
      level: 'warn',
      msg: 'auth',
      time: 1,
      fields: { token, url: 'https://u:pw@host/x', err: new Error('e'), big: 10n, fn: () => 1 },
    });
    const text = JSON.stringify(d);
    expect(text).not.toContain('log-token-xyz');
    expect(text).not.toContain('pw@');
    expect(d.fields['big']).toBe('10');
    expect('fn' in d.fields).toBe(false);
  });
});

describe('dto.error (redaction)', () => {
  it('never contains a Secret, a URL credential or the cause', () => {
    const s = secret('ghp_supersecrettoken');
    const e = AppError.create({
      code: 'AuthFailed',
      message: {
        key: 'auth',
        fallback: 'denied for {url}',
        params: { url: 'https://me:pw@github.com/x', n: 1 },
      },
      details: {
        command: ['git', 'push', `https://x-access-token:${s}@github.com/o/r`],
        password: 'pw',
      },
      cause: new Error(s),
    });
    const d = dto.error(e);
    expect(errorDtoSchema.parse(d)).toEqual(d);
    const text = JSON.stringify(d);
    expect(text).not.toContain('ghp_supersecrettoken');
    expect(text).not.toContain('me:pw');
    expect(text).not.toContain('"pw"');
    expect('cause' in d).toBe(false);
    expect(d.message.params?.['n']).toBe(1);
  });

  it('masks secrets registered after the error was created', () => {
    const e = AppError.create({
      code: 'GitFailed',
      message: { key: 'k', fallback: 'failed' },
      details: { stderrTail: 'remote: token late-registered-secret-42 rejected' },
    });
    secret('late-registered-secret-42');
    expect(JSON.stringify(dto.error(e))).not.toContain('late-registered-secret-42');
  });

  it('keeps no more than the stderr tail and bounds every other string', () => {
    const head = 'HEAD-MARKER';
    const e = AppError.create({
      code: 'GitFailed',
      message: { key: 'k', fallback: 'x'.repeat(10_000) },
      details: {
        stderrTail: `${head}${'e'.repeat(20_000)}TAIL`,
        stdout: `${head}${'o'.repeat(20_000)}`,
        note: 'n'.repeat(20_000),
      },
    });
    // Details may also be built by hand (e.g. after a wire round-trip) with oversized output.
    const forged = { ...e, details: { ...e.details, stderr: `${head}${'s'.repeat(9000)}` } };
    for (const d of [dto.error(e), dto.error(forged)]) {
      const text = (k: string): string => JSON.stringify(d.details[k]);
      const tail = d.details['stderrTail'];
      expect(typeof tail === 'string' && tail.length).toBeLessThanOrEqual(STDERR_TAIL_MAX);
      expect(text('stderrTail').endsWith('TAIL"')).toBe(true);
      expect(text('stdout').includes(head)).toBe(false);
      expect(text('note').length).toBeLessThanOrEqual(STDERR_TAIL_MAX + 2);
      expect(d.message.fallback.length).toBeLessThanOrEqual(STDERR_TAIL_MAX);
    }
    expect(JSON.stringify(dto.error(forged).details['stderr']).includes(head)).toBe(false);
  });

  it('turns nested errors into error DTOs without their cause', () => {
    const inner = AppError.create({
      code: 'IndexLocked',
      message: { key: 'inner', fallback: 'locked', params: { p: 'x' } },
      details: { path: '.git/index.lock' },
      cause: new Error('inner cause'),
    });
    const outer = AppError.create({
      code: 'GitFailed',
      message: { key: 'outer', fallback: 'outer' },
      details: { errors: [inner], first: inner },
    });
    const d = dto.error(outer);
    expect(errorDtoSchema.parse(d)).toEqual(d);
    expect(d.details['first']).toEqual({
      code: 'IndexLocked',
      message: { key: 'inner', fallback: 'locked', params: { p: 'x' } },
      retryable: true,
      details: { path: '.git/index.lock' },
    });
    expect(JSON.stringify(d)).not.toContain('inner cause');
  });
});

describe('toJsonSafe', () => {
  it('handles every kind of value', () => {
    const cyclic: Record<string, unknown> = { name: 'c' };
    cyclic['self'] = cyclic;
    class Handle {
      readonly secret = 'x';
    }
    const json = toJsonSafe({
      n: 1,
      nan: Number.NaN,
      inf: Number.POSITIVE_INFINITY,
      b: true,
      nil: null,
      undef: undefined,
      sym: Symbol('s'),
      big: 1n,
      arr: [1, undefined, () => 1],
      map: new Map<unknown, unknown>([
        ['k', 1],
        [2, 'two'],
      ]),
      set: new Set([1, 'a']),
      bytes: new Uint8Array(10),
      buffer: new ArrayBuffer(3),
      err: new TypeError('bad'),
      handle: new Handle(),
      nullProto: Object.assign(Object.create(null) as object, { a: 1 }),
      cyclic,
    });
    expect(json).toEqual({
      n: 1,
      nan: 'NaN',
      inf: 'Infinity',
      b: true,
      nil: null,
      big: '1',
      arr: [1, null, null],
      map: { k: 1, '2': 'two' },
      set: [1, 'a'],
      bytes: '[binary 10 bytes]',
      buffer: '[binary 3 bytes]',
      err: { name: 'TypeError', message: 'bad' },
      handle: '[Handle]',
      nullProto: { a: 1 },
      cyclic: { name: 'c', self: '[Circular]' },
    });
  });

  it('caps depth and entry counts', () => {
    let deep: unknown = 'leaf';
    for (let i = 0; i < 20; i++) deep = { d: deep };
    expect(JSON.stringify(toJsonSafe(deep))).toContain('[Truncated]');
    const wide = Object.fromEntries(Array.from({ length: 1000 }, (_, i) => [`k${String(i)}`, i]));
    expect(Object.keys(toJsonObject(wide))).toHaveLength(256);
    expect(toJsonSafe(Array.from({ length: 1000 }, () => 1))).toHaveLength(256);
    expect(toJsonSafe(new Map(Array.from({ length: 1000 }, (_, i) => [i, i])))).toSatisfy(
      (m: object) => Object.keys(m).length === 256,
    );
    expect(toJsonSafe(new Set(Array.from({ length: 1000 }, (_, i) => i)))).toHaveLength(256);
    expect(toJsonObject('text')).toEqual({});
    expect(toJsonObject([1])).toEqual({});
  });

  it('does not cut surrogate pairs when bounding strings', () => {
    const emoji = '😀'.repeat(3000);
    const head = toJsonSafe({ note: emoji }) as { note: string };
    expect(head.note.length).toBeLessThanOrEqual(STDERR_TAIL_MAX);
    expect(head.note.endsWith('\ud83d')).toBe(false);
    const tail = toJsonSafe({ stderr: `x${emoji}` }) as { stderr: string };
    expect(tail.stderr.startsWith('\ude00')).toBe(false);
  });
});

describe('graph rows DTO', () => {
  const view: GraphRowsView = {
    from: 10,
    rows: [
      {
        oid: A,
        lane: 0,
        color: 2,
        edges: [
          { fromLane: 0, toLane: 0, toRow: 11, kind: 'parent' },
          { fromLane: 0, toLane: 1, toRow: UNLOADED_ROW, kind: 'merge' },
        ],
        authorId: 7,
        time: 1_700_000_000,
        subject: 'Merge “x” 🎉',
        isMerge: true,
        labels: [
          {
            kind: 'branch',
            ref: unsafeRefName('refs/heads/main'),
            name: 'main',
            isHead: true,
            grouped: [unsafeRefName('refs/remotes/origin/main')],
            decorations: [{ kind: 'pr', text: '#1', data: { open: true } }],
          },
        ],
      },
      {
        oid: B,
        lane: 0,
        color: 2,
        edges: [],
        authorId: -1,
        time: 0,
        subject: '',
        isMerge: false,
        labels: [],
        synthetic: {
          kind: 'wip',
          id: 'wip:/repo',
          worktreePath: unsafeRepoPath('/repo'),
          isMain: true,
          parent: A,
          counts: { staged: 1, unstaged: 2, untracked: 3, conflicted: 0 },
          operation: 'merge',
        },
      },
      {
        oid: C,
        lane: 1,
        color: 0,
        edges: [{ fromLane: 1, toLane: 0, toRow: 12, kind: 'parent' }],
        authorId: -1,
        time: 5,
        subject: 'On main: wip',
        isMerge: false,
        labels: [],
        synthetic: {
          kind: 'stash',
          id: `stash:${C}`,
          index: 0,
          oid: C,
          parent: A,
          message: 'wip',
          time: 5,
        },
      },
    ],
    authors: new Map([[7, { name: 'Zoë', email: 'z@example.com' }]]),
  };

  it('is columnar with typed arrays and validates', () => {
    const d = dto.graphRows(view);
    expect(graphRowsSchema.parse(d)).toEqual(d);
    expect(d.count).toBe(3);
    expect(d.lanes).toBeInstanceOf(Uint32Array);
    expect([...d.authorIds]).toEqual([7, -1, -1]);
    expect([...d.flags]).toEqual([1, 0, 0]);
    expect([...d.edgeOffsets]).toEqual([0, 2, 2, 3]);
    expect(d.edges.length).toBe(12);
    expect(d.edges[7]).toBe(1);
    expect(d.edges[6]).toBe(0xffffffff);
    expect(d.labels.map((l) => l.row)).toEqual([0]);
    expect(d.synthetic.map((s) => s.row)).toEqual([1, 2]);
    expect(d.authors).toEqual([{ id: 7, name: 'Zoë', email: 'z@example.com' }]);
  });

  it('decodes back to the rows', () => {
    const rows = graphRowsFromDto(dto.graphRows(view));
    expect(rows.map((r) => r.row)).toEqual([10, 11, 12]);
    expect(rows[0]).toMatchObject({
      oid: A,
      isMerge: true,
      author: { name: 'Zoë' },
      edges: [
        { fromLane: 0, toLane: 0, toRow: 11, kind: 'parent' },
        { fromLane: 0, toLane: 1, toRow: null, kind: 'merge' },
      ],
    });
    expect(rows[0]?.labels[0]?.grouped).toEqual(['refs/remotes/origin/main']);
    expect(rows[1]?.synthetic).toMatchObject({ kind: 'wip', counts: { untracked: 3 } });
    expect(rows[1]?.author).toBeUndefined();
    expect(rows[2]?.synthetic).toMatchObject({ kind: 'stash', index: 0 });
  });

  it('an empty window', () => {
    const d = dto.graphRows({ from: 0, rows: [], authors: new Map() });
    expect(graphRowsSchema.parse(d)).toEqual(d);
    expect([...d.edgeOffsets]).toEqual([0]);
    expect(graphRowsFromDto(d)).toEqual([]);
  });

  it('the schema rejects inconsistent columns', () => {
    const d = dto.graphRows(view);
    expect(graphRowsSchema.safeParse({ ...d, lanes: new Uint32Array(2) }).success).toBe(false);
    expect(graphRowsSchema.safeParse({ ...d, edgeOffsets: new Uint32Array(3) }).success).toBe(
      false,
    );
    expect(graphRowsSchema.safeParse({ ...d, edges: new Uint32Array(4) }).success).toBe(false);
    expect(graphRowsSchema.safeParse({ ...d, lanes: [0, 0, 1] }).success).toBe(false);
  });

  it('graph handle carries the repository id', () => {
    expect(
      dto.graphHandle(
        {
          id: 'graph-1',
          refsGeneration: 3,
          total: 10,
          complete: true,
          order: 'topo',
          commitGraph: 'absent',
        },
        'repo-1',
      ),
    ).toEqual({
      id: 'graph-1',
      repoId: 'repo-1',
      refsGeneration: 3,
      total: 10,
      complete: true,
      order: 'topo',
      commitGraph: 'absent',
    });
  });
});
