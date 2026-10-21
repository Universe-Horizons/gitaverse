import { describe, expect, it } from 'vitest';

import type {
  CommitDetailsDto,
  DiffDto,
  GraphRowDto,
  RefsViewDto,
  StatusDto,
} from '@git-averse/api';
import { secret } from '@git-averse/kernel';

import {
  formatError,
  formatErrorJson,
  renderDetails,
  renderDiff,
  renderDoctor,
  renderGraph,
  renderHistory,
  renderMessage,
  renderRefs,
  renderStatus,
} from './format.js';

describe('renderMessage', () => {
  it('fills placeholders, leaves unknown ones and handles numbers', () => {
    expect(
      renderMessage({ key: 'k', fallback: '{a} of {b} and {c}', params: { a: 1, b: 'x' } }),
    ).toBe('1 of x and {c}');
    expect(renderMessage({ key: 'k', fallback: 'plain {text}' })).toBe('plain {text}');
    expect(renderMessage({ key: 'k', fallback: '{n}{n}', params: { n: 0 } })).toBe('00');
  });
});

describe('formatError', () => {
  it('prints one line: code and message', () => {
    expect(
      formatError({
        code: 'NotARepository',
        message: { key: 'k', fallback: '{path} is not a repository', params: { path: '/x y' } },
      }),
    ).toBe('error: NotARepository: /x y is not a repository');
  });

  it('collapses newlines of the message into one line', () => {
    const text = formatError({
      code: 'GitFailed',
      message: { key: 'k', fallback: 'line one\r\nline two\n' },
    });
    expect(text).toBe('error: GitFailed: line one line two');
  });

  it('redacts URL credentials in the message and in the stderr tail', () => {
    const text = formatError({
      code: 'GitFailed',
      message: { key: 'k', fallback: 'cannot reach https://user:hunter2@example.com/r.git' },
      details: { stderrTail: 'fatal: unable to access https://user:hunter2@example.com/r.git\n' },
    });
    expect(text).not.toContain('hunter2');
    expect(text).toContain('example.com');
    expect(text.split('\n')[1]).toMatch(/^ {2}fatal: unable to access/);
  });

  it('redacts registered secrets', () => {
    const token = secret('tok-4f9a7c11-very-secret');
    const text = formatError({
      code: 'AuthFailed',
      message: { key: 'k', fallback: 'bad token {t}', params: { t: token } },
    });
    expect(text).not.toContain('very-secret');
  });

  it('keeps only the last five lines of the stderr tail, indented', () => {
    const tail = Array.from({ length: 9 }, (_, i) => `l${String(i)}`).join('\n');
    const lines = formatError({
      code: 'GitFailed',
      message: { key: 'k', fallback: 'm' },
      details: { stderrTail: tail },
    }).split('\n');
    expect(lines).toEqual(['error: GitFailed: m', '  l4', '  l5', '  l6', '  l7', '  l8']);
  });

  it('ignores an empty or non-string stderr tail', () => {
    for (const stderrTail of ['', '  \n', 42, undefined]) {
      expect(
        formatError({ code: 'Io', message: { key: 'k', fallback: 'm' }, details: { stderrTail } }),
      ).toBe('error: Io: m');
    }
  });

  it('the JSON form is one line and redacted too', () => {
    const text = formatErrorJson({
      code: 'GitFailed',
      message: { key: 'k', fallback: 'https://u:pw123@h.example/x' },
      details: { command: ['git', 'clone', 'https://u:pw123@h.example/x'] },
    });
    expect(text).not.toContain('\n');
    expect(text).not.toContain('pw123');
    const parsed: unknown = JSON.parse(text);
    expect(parsed).toMatchObject({ error: { code: 'GitFailed', message: { key: 'k' } } });
  });
});

const commit = {
  oid: 'a'.repeat(40),
  tree: 'b'.repeat(40),
  parents: [],
  author: { name: 'Zoë', email: 'z@example.com', time: 1, offsetMinutes: 0 },
  committer: { name: 'Zoë', email: 'z@example.com', time: 1, offsetMinutes: 0 },
  subject: 'Subject ünï',
  body: 'Body line 1\r\nBody line 2\n',
};

describe('renderers', () => {
  it('doctor: ok and FAIL lines', () => {
    const text = renderDoctor({
      version: '1.2.3',
      protocol: 7,
      checks: [
        { id: 'git', ok: true, message: { key: 'a', fallback: 'git {v}', params: { v: '2.43' } } },
        { id: 'watcher', ok: false, message: { key: 'b', fallback: 'none' } },
      ],
    });
    expect(text).toBe(
      'git-averse-core 1.2.3 (protocol 7)\nok   git        git 2.43\nFAIL watcher    none\n',
    );
  });

  it('graph: short oid, lane, subject and labels; synthetic rows are marked; empty is empty', () => {
    const row = (over: Partial<GraphRowDto>): GraphRowDto => ({
      row: 0,
      oid: 'c'.repeat(40),
      lane: 3,
      color: 0,
      authorId: 0,
      time: 0,
      subject: 's',
      isMerge: false,
      edges: [],
      labels: [],
      ...over,
    });
    expect(renderGraph([])).toBe('');
    const text = renderGraph([
      row({
        subject: 'with\nnewline',
        labels: [
          { kind: 'branch', name: 'main', isHead: true, grouped: [], decorations: [] },
          { kind: 'tag', name: 'v1', isHead: false, grouped: [], decorations: [] },
        ],
      }),
      row({
        subject: '',
        synthetic: {
          kind: 'wip',
          id: 'w',
          worktreePath: '/p',
          isMain: true,
          counts: { staged: 0, unstaged: 0, untracked: 0, conflicted: 0 },
        },
      }),
    ]);
    expect(text).toBe('cccccccc  3 with newline (main, v1)\ncccccccc  3 [wip]\n');
  });

  it('refs: head, branches, remotes, tags, stashes', () => {
    const ref = (name: string, isHead = false) => ({
      name,
      oid: 'd'.repeat(40),
      objectType: 'commit' as const,
      isHead,
    });
    const view: RefsViewDto = {
      head: { kind: 'branch', ref: 'refs/heads/main', oid: 'd'.repeat(40) },
      local: [ref('main', true), ref('dev')],
      remotes: [{ remote: 'origin', refs: [ref('origin/main')] }],
      tags: [ref('v1')],
      stashes: [
        {
          index: 0,
          oid: 'e'.repeat(40),
          baseOid: 'e'.repeat(40),
          indexOid: 'e'.repeat(40),
          message: 'wip\nx',
          time: 0,
        },
      ],
      counts: { local: 2, remote: 1, tags: 1, stashes: 1 },
      generations: { refs: 0, head: 0, stash: 0 },
    };
    expect(renderRefs(view)).toBe(
      [
        'HEAD on refs/heads/main dddddddd',
        '* main dddddddd',
        '  dev dddddddd',
        '  origin/main dddddddd',
        '  tag v1 dddddddd',
        '  stash@{0} wip x',
        '',
      ].join('\n'),
    );
    expect(
      renderRefs({
        ...view,
        head: { kind: 'unborn' },
        local: [],
        remotes: [],
        tags: [],
        stashes: [],
      }),
    ).toBe('HEAD unborn\n');
  });

  it('status: branch, detached and unborn headers; renames; truncation', () => {
    const entry = (over: Partial<StatusDto['entries'][number]>): StatusDto['entries'][number] => ({
      path: 'a b.txt',
      index: '.',
      worktree: 'M',
      modes: { head: '100644', index: '100644', worktree: '100644' },
      pathLossy: false,
      ...over,
    });
    const base: StatusDto = {
      head: { kind: 'branch', ref: 'refs/heads/main' },
      entries: [entry({}), entry({ path: 'n', origPath: 'o', index: 'R', worktree: '.' })],
      operation: { kind: 'none' },
      untrackedMode: 'all',
      truncated: true,
    };
    expect(renderStatus(base)).toBe(
      '## refs/heads/main\n M a b.txt\nR  o -> n\n(list truncated)\n',
    );
    expect(
      renderStatus({
        ...base,
        head: { kind: 'detached', oid: 'f'.repeat(40) },
        entries: [],
        truncated: false,
      }),
    ).toBe('## HEAD (detached at ffffffff)\n');
    expect(renderStatus({ ...base, head: { kind: 'unborn' }, entries: [], truncated: false })).toBe(
      '## (no commits yet)\n',
    );
  });

  it('diff: statuses, renames, binary files, truncation, empty', () => {
    const f = (over: object) => ({ path: 'p', status: 'M' as const, binary: false, ...over });
    const d = {
      files: [
        f({ additions: 2, deletions: 1 }),
        f({ path: 'n', origPath: 'o', status: 'R' as const }),
        f({ path: 'img.png', binary: true }),
      ],
      truncated: true,
    } as DiffDto;
    expect(renderDiff(d)).toBe('M p +2 -1\nR o -> n +0 -0\nM img.png binary\n(list truncated)\n');
    expect(renderDiff({ files: [], truncated: false })).toBe('(no changes)\n');
  });

  it('history: one line per entry, empty marker', () => {
    expect(renderHistory([])).toBe('(no history)\n');
    expect(
      renderHistory([
        { commit: { oid: '1'.repeat(40), subject: 'fix\nit' }, status: 'M', path: 'a b' },
      ]),
    ).toBe('11111111 M a b fix it\n');
  });

  it('details: header, indented message, parents, refs and files', () => {
    const d = {
      commit,
      parents: [{ oid: '9'.repeat(40), parents: [], author: commit.author, subject: 'p' }],
      refs: [{ name: 'main', oid: commit.oid, objectType: 'commit', isHead: true }],
      files: {
        files: [{ path: 'x', status: 'A', binary: false, additions: 1, deletions: 0 }],
        truncated: false,
      },
      trailers: [],
      coAuthors: [],
    } as unknown as CommitDetailsDto;
    const text = renderDetails(d);
    expect(text).toContain(`commit ${commit.oid}`);
    expect(text).toContain('Author: Zoë <z@example.com>');
    expect(text).toContain('Parents: 99999999');
    expect(text).toContain('Refs: main');
    expect(text).toContain('\n    Subject ünï\n');
    expect(text).toContain('\n    Body line 1\n    Body line 2\n');
    expect(text.endsWith('A x +1 -0\n')).toBe(true);
  });
});
