/**
 * Pure helpers: co-author trailers, template comment stripping, ignore-file edits and targets,
 * the init template catalogue and `InitService` over in-memory ports.
 */
import { describe, expect, it } from 'vitest';

import { parseTrailers, unsafeRepoPath, type RepositoryInfo } from '@git-averse/domain';
import { ok } from '@git-averse/kernel';
import { InMemoryFileSystem } from '@git-averse/testing';

import { expectErr, expectOk } from './__fixtures__/checks.js';
import { appendIgnoreLine, ignoreTarget } from './handlers/ignore.js';
import { InitService, yearOf } from './init-service.js';
import { initTemplates, renderGitignore, renderLicence } from './init-templates.js';
import { coAuthorToken, previewTrailers, stripTemplateComments } from './trailers.js';

describe('previewTrailers', () => {
  const ada = { name: 'Ada Lovelace', email: 'ada@example.com' };
  const grace = { name: 'Grace Hopper', email: 'grace@example.com' };

  it('adds a trailer block after a blank line', () => {
    expect(previewTrailers('Subject', [ada])).toBe(
      'Subject\n\nCo-authored-by: Ada Lovelace <ada@example.com>',
    );
    expect(previewTrailers('Subject\n\nBody\n\n\n', [ada, grace])).toBe(
      'Subject\n\nBody\n\nCo-authored-by: Ada Lovelace <ada@example.com>\nCo-authored-by: Grace Hopper <grace@example.com>',
    );
  });

  it('appends to an existing trailer block and skips co-authors already there (case-insensitive)', () => {
    const msg =
      'Subject\n\nBody\n\nSigned-off-by: Me <me@x>\nCo-authored-by: Ada <ADA@example.com>';
    expect(previewTrailers(msg, [ada, grace])).toBe(
      `${msg}\nCo-authored-by: Grace Hopper <grace@example.com>`,
    );
    expect(previewTrailers(msg, [ada])).toBe(msg);
  });

  it('ignores identities without an e-mail and strips characters that break the header', () => {
    expect(previewTrailers('S', [{ name: 'Nobody', email: '' }])).toBe('S');
    expect(previewTrailers('S', [{ name: 'Evil <x>\nName', email: 'e@x' }])).toBe(
      'S\n\nCo-authored-by: Evil xName <e@x>',
    );
    expect(previewTrailers('S\r\n', [])).toBe('S');
  });

  it('produces trailers git parses', () => {
    const out = previewTrailers('Subject\n\nBody', [ada, grace]);
    const parsed = parseTrailers(out.slice(out.indexOf('\n') + 1));
    expect(parsed.trailers.filter((t) => t.token === coAuthorToken)).toHaveLength(2);
  });
});

describe('stripTemplateComments', () => {
  it('drops comment lines and trailing blank lines, normalising CRLF', () => {
    expect(stripTemplateComments('# a\r\nTitle\r\n\r\n# b\r\nBody\r\n\r\n')).toBe('Title\n\nBody');
    expect(stripTemplateComments(';x\n#y\n', ';')).toBe('#y');
    expect(stripTemplateComments('#only\n#comments\n')).toBe('');
    expect(stripTemplateComments('keep #inline\n', '')).toBe('keep #inline');
  });
});

describe('ignore edits', () => {
  const info = { worktree: unsafeRepoPath('/repo'), commonDir: unsafeRepoPath('/repo/.git') };

  it('appends a line keeping existing lines and line endings', () => {
    expect(appendIgnoreLine(null, '*.log')).toBe('*.log\n');
    expect(appendIgnoreLine('', '*.log')).toBe('*.log\n');
    expect(appendIgnoreLine('a\nb', '*.log')).toBe('a\nb\n*.log\n');
    expect(appendIgnoreLine('a\r\nb\r\n', '*.log')).toBe('a\r\nb\r\n*.log\r\n');
    expect(appendIgnoreLine('a\n*.log   \n', '*.log')).toBeNull();
  });

  it('resolves root, nested and exclude targets', () => {
    expect(expectOk(ignoreTarget(info, { pattern: 'x', file: 'root' }))).toMatchObject({
      display: '.gitignore',
      line: 'x',
      file: '/repo/.gitignore',
    });
    expect(expectOk(ignoreTarget(info, { pattern: 'src/gen/', file: 'nested' }))).toMatchObject({
      display: 'src/.gitignore',
      line: '/gen/',
      file: '/repo/src/.gitignore',
      dir: '/repo/src',
    });
    expect(
      expectOk(ignoreTarget(info, { pattern: '/top/a b/c.tmp', file: 'nested' })),
    ).toMatchObject({ display: 'top/a b/.gitignore', line: '/c.tmp' });
    expect(expectOk(ignoreTarget(info, { pattern: 'plain.txt', file: 'nested' }))).toMatchObject({
      display: '.gitignore',
      line: 'plain.txt',
    });
    expect(expectOk(ignoreTarget(info, { pattern: 'p', file: 'exclude' }))).toMatchObject({
      display: 'info/exclude',
      file: '/repo/.git/info/exclude',
    });
    expectErr(ignoreTarget(info, { pattern: 'a*/b', file: 'nested' }), 'InvalidArgument');
    expectErr(ignoreTarget(info, { pattern: '!keep/x', file: 'nested' }), 'InvalidArgument');
    expectErr(
      ignoreTarget({ worktree: null, commonDir: info.commonDir }, { pattern: 'x', file: 'root' }),
      'PreconditionFailed',
    );
    expect(
      ignoreTarget({ worktree: null, commonDir: info.commonDir }, { pattern: 'x', file: 'exclude' })
        .ok,
    ).toBe(true);
  });
});

describe('init templates', () => {
  it('every gitignore set is non-empty, newline-terminated and free of CR', () => {
    expect(initTemplates.gitignore.size).toBeGreaterThanOrEqual(15);
    for (const [name, text] of initTemplates.gitignore) {
      expect(text.trim().length, name).toBeGreaterThan(0);
      expect(text.endsWith('\n'), name).toBe(true);
      expect(text.includes('\r'), name).toBe(false);
    }
  });

  it('every licence has the placeholders it needs and renders them', () => {
    expect([...initTemplates.licences.keys()]).toEqual([
      'MIT',
      'ISC',
      'BSD-2-Clause',
      'BSD-3-Clause',
      '0BSD',
      'Unlicense',
    ]);
    for (const [id, text] of initTemplates.licences) {
      const rendered = renderLicence(text, { year: 2026, holder: 'Ada' });
      expect(rendered.includes('{{'), id).toBe(false);
      if (id !== 'Unlicense') {
        expect(text, id).toContain('{{year}}');
        expect(rendered, id).toContain('2026');
        expect(rendered, id).toContain('Ada');
      }
      expect(rendered.endsWith('\n'), id).toBe(true);
    }
    // Replacement patterns in a holder are literal text; line breaks are flattened.
    expect(
      renderLicence('(c) {{year}} {{holder}}\n', { year: 2026, holder: "A $& B $' C\nD" }),
    ).toBe("(c) 2026 A $& B $' C D\n");
    expect(initTemplates.licences.get('BSD-3-Clause')).toContain('3. Neither the name');
    expect(initTemplates.licences.get('BSD-2-Clause')).not.toContain('3. Neither the name');
  });

  it('renders combined gitignores and READMEs', () => {
    expect(renderGitignore(['macOS', 'Linux'])).toMatch(
      /^# --- macOS ---\n\.DS_Store[\s\S]*\n# --- Linux ---\n/,
    );
    expect(initTemplates.readme('My Project')).toBe('# My Project\n');
    expect(initTemplates.readme('multi\nline')).toBe('# multi line\n');
    expect(initTemplates.readme('  ')).toBe('# New project\n');
  });

  it('computes calendar years without Date', () => {
    expect(yearOf(0)).toBe(1970);
    expect(yearOf(951_782_400_000)).toBe(2000); // 2000-02-29
    expect(yearOf(1_798_761_599_999)).toBe(2026); // 2026-12-31T23:59:59.999Z
    expect(yearOf(1_798_761_600_000)).toBe(2027);
    expect(yearOf(-1)).toBe(1969);
  });
});

describe('InitService', () => {
  function service(fs: InMemoryFileSystem, bare = false) {
    const calls: unknown[] = [];
    const info = (path: string): RepositoryInfo => ({
      id: 'r' as never,
      worktree: bare ? null : unsafeRepoPath(path),
      gitDir: unsafeRepoPath(`${path}/.git`),
      commonDir: unsafeRepoPath(`${path}/.git`),
      isBare: bare,
      isShallow: false,
      objectFormat: 'sha1',
    });
    const s = new InitService({
      discovery: {
        init: (path, opts) => {
          calls.push([path, opts]);
          return Promise.resolve(ok(info(path)));
        },
      },
      fs,
      clock: { now: () => 1_798_761_600_000 },
    });
    return { s, calls };
  }

  it('writes the chosen templates after git init (year from the clock, default holder)', async () => {
    const fs = new InMemoryFileSystem();
    fs.seed({ '/p/x/.keep': '' });
    const { s, calls } = service(fs);
    const r = expectOk(
      await s.init('/p/x', {
        gitignoreTemplates: ['Go', 'Go'],
        licence: 'MIT',
        readme: true,
        initialBranch: 'main',
      }),
    );
    expect(calls).toEqual([['/p/x', { initialBranch: 'main' }]]);
    expect(r.created).toEqual(['.gitignore', 'LICENSE', 'README.md']);
    expect(expectOk(await fs.readText('/p/x/LICENSE'))).toContain('Copyright (c) 2027 the authors');
    expect(expectOk(await fs.readText('/p/x/README.md'))).toBe('# x\n');
    expect(expectOk(await fs.readText('/p/x/.gitignore')).match(/# --- Go ---/g)).toHaveLength(1);
  });

  it('validates templates before creating anything', async () => {
    const fs = new InMemoryFileSystem();
    const { s, calls } = service(fs);
    expectErr(await s.init('/p/y', { gitignoreTemplates: ['Cobol'] }), 'InvalidArgument');
    expectErr(await s.init('/p/y', { licence: { id: 'WTFPL' } }), 'InvalidArgument');
    expect(calls).toEqual([]);
    expect(expectOk(await s.init('/p/y', { readme: false })).created).toEqual([]);
  });

  it('writes nothing into a bare repository', async () => {
    const fs = new InMemoryFileSystem();
    const { s } = service(fs, true);
    const r = expectOk(await s.init('/p/z.git', { bare: true, readme: true, licence: 'ISC' }));
    expect(r).toMatchObject({ created: [], skipped: [] });
  });
});
