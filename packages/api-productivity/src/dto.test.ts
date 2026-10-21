/** DTO mappers: shapes, omitted optionals, copies, redaction and byte helpers. */
import { describe, expect, it } from 'vitest';

import type { Profile, SearchHit, Workspace } from '@git-averse/application';
import { AppError } from '@git-averse/kernel';

import { hunk } from './__fixtures__/fakes.js';
import { fromBytes, productivityDto, redactedText, toBytes } from './dto.js';

describe('byte helpers', () => {
  it('encode as UTF-8 and decode back', () => {
    const text = 'héllo €日本語🎉\r\n\u001b[31mred\u001b[0m';
    const bytes = toBytes(text);
    expect(bytes).toBeInstanceOf(Uint8Array);
    expect(bytes.length).toBeGreaterThan(text.length);
    expect(fromBytes(bytes)).toBe(text);
  });

  it('a lone surrogate becomes U+FFFD, never an exception', () => {
    expect([...toBytes('a\ud800b')]).toEqual([0x61, 0xef, 0xbf, 0xbd, 0x62]);
  });

  it('invalid UTF-8 decodes with replacement characters', () => {
    expect(fromBytes(new Uint8Array([0x61, 0xff, 0x62]))).toBe('a�b');
  });

  it('empty input', () => {
    expect(toBytes('').length).toBe(0);
    expect(fromBytes(new Uint8Array())).toBe('');
  });
});

describe('redactedText', () => {
  it('removes URL credentials and bearer tokens, leaves other text alone', () => {
    expect(redactedText('see https://user:hunter2@example.test/x')).not.toContain('hunter2');
    expect(redactedText('Authorization: Bearer abc.def.ghi')).not.toContain('abc.def.ghi');
    expect(redactedText('plain ünï 日本語 text')).toBe('plain ünï 日本語 text');
  });
});

describe('productivityDto', () => {
  it('itemError keeps the code and redacts message text and params', () => {
    const e = AppError.create({
      code: 'Io',
      message: {
        key: 'k',
        fallback: 'cannot read https://u:pw12345@example.test/r',
        params: { url: 'https://u:pw12345@example.test/r', n: 3 },
      },
    });
    const dto = productivityDto.itemError(e);
    expect(dto.code).toBe('Io');
    expect(JSON.stringify(dto)).not.toContain('pw12345');
    expect(dto.message.params?.['n']).toBe(3);
  });

  it('blameHunk copies the lines and omits absent members', () => {
    const lines = ['a', 'b'];
    const h = hunk(1, lines);
    const dto = productivityDto.blameHunk(h, true);
    expect(dto.lines).toEqual(['a', 'b']);
    expect(dto.lines).not.toBe(lines);
    expect(dto).not.toHaveProperty('previous');
    expect(productivityDto.blameHunk(h, false)).not.toHaveProperty('lines');
  });

  it('searchHit copies ranges and omits an absent detail and repo', () => {
    const hit: SearchHit = {
      kind: 'branch',
      id: 'main',
      label: 'main',
      score: 10,
      ranges: [[0, 2]],
    };
    const dto = productivityDto.searchHit(hit);
    expect(dto).toEqual({ kind: 'branch', id: 'main', label: 'main', score: 10, ranges: [[0, 2]] });
    expect(dto.ranges[0]).not.toBe(hit.ranges[0]);
  });

  it('workspace drops absent optionals and copies lists', () => {
    const w: Workspace = {
      id: 'w',
      name: 'W',
      kind: 'manual',
      hidden: false,
      favourite: false,
      order: 0,
      repos: [{ id: 'r', path: '/r', name: 'r', favourite: false }],
      excluded: ['/x'],
      createdAt: 1,
    };
    const dto = productivityDto.workspace(w);
    expect(dto).toEqual({
      id: 'w',
      name: 'W',
      kind: 'manual',
      hidden: false,
      favourite: false,
      order: 0,
      repos: [{ id: 'r', path: '/r', name: 'r', favourite: false }],
      excluded: ['/x'],
      createdAt: 1,
    });
    expect(dto.excluded).not.toBe(w.excluded);
  });

  it('profile reports the tab count and no tabs', () => {
    const p: Profile = {
      id: 'p',
      name: 'P',
      identity: {},
      avatar: { kind: 'initials' },
      integrations: [],
      preferences: { a: 1 },
      tabs: [{ path: '/a', order: 0 } as never, { path: '/b', order: 1 } as never],
      gitconfigSync: false,
      createdAt: 1,
      updatedAt: 2,
    };
    const dto = productivityDto.profile(p);
    expect(dto.tabCount).toBe(2);
    expect(dto).not.toHaveProperty('tabs');
    expect(dto.preferences).not.toBe(p.preferences);
  });

  it('keybindings keep the longer sequence of prefix conflicts and omit absent members', () => {
    const dto = productivityDto.keybindings({
      bindings: [{ chord: 'ctrl+k', command: 'a', source: 'default' }],
      overridden: [],
      conflicts: [
        { chord: 'ctrl+k', kind: 'prefix', commands: ['a', 'b'], with: 'ctrl+k ctrl+c' },
        { chord: 'ctrl+j', kind: 'duplicate', commands: ['a', 'b'] },
      ],
      issues: [{ index: 2, reason: 'bad' }],
    });
    expect(dto.conflicts[0]).toMatchObject({ with: 'ctrl+k ctrl+c' });
    expect(dto.conflicts[1]).not.toHaveProperty('with');
    expect(dto.bindings[0]).not.toHaveProperty('when');
  });

  it('delivered notification without title or data', () => {
    const dto = productivityDto.delivered({
      id: 4,
      notification: { severity: 'info', source: 's', message: { key: 'k', fallback: 'f' } },
      route: 'toast',
      position: 'top-left',
      at: 9,
      suppressedRepeats: 2,
    });
    expect(dto).toEqual({
      id: 4,
      severity: 'info',
      source: 's',
      message: { key: 'k', fallback: 'f' },
      route: 'toast',
      position: 'top-left',
      at: 9,
      suppressedRepeats: 2,
    });
  });

  it('terminalInfo keeps the exit signal only when present', () => {
    const base = {
      id: 't',
      repoId: 'r',
      worktree: '/r',
      cwd: '/r',
      state: 'exited' as const,
      cols: 80,
      rows: 24,
      pid: 3,
      bufferedChars: 0,
    };
    expect(productivityDto.terminalInfo({ ...base, exit: { exitCode: 1 } } as never).exit).toEqual({
      exitCode: 1,
    });
    expect(
      productivityDto.terminalInfo({ ...base, exit: { exitCode: 1, signal: 9 } } as never).exit,
    ).toEqual({ exitCode: 1, signal: 9 });
    expect(productivityDto.terminalInfo({ ...base, state: 'running' } as never)).not.toHaveProperty(
      'exit',
    );
  });

  it('written drops the undo internals and keeps warnings with their details', () => {
    const dto = productivityDto.written({
      opId: 'op',
      value: {
        path: 'a.txt',
        created: true,
        changed: true,
        bytes: 3,
        staged: false,
        createdDirs: ['d'],
        before: null,
        after: 'ffff',
        indexAfter: null,
        version: { mtimeMs: 1, size: 3 },
      },
      warnings: [
        {
          code: 'w1',
          message: { key: 'k', fallback: 'see https://u:pw@x.test' },
          details: { n: 1 },
        },
        { code: 'w2', message: { key: 'k2', fallback: 'plain' } },
      ],
    });
    expect(dto).not.toHaveProperty('journalEntryId');
    expect(dto.value).not.toHaveProperty('after');
    expect(dto.warnings[0]?.details).toEqual({ n: 1 });
    expect(dto.warnings[1]).not.toHaveProperty('details');
    expect(JSON.stringify(dto)).not.toContain(':pw@');
  });
});
