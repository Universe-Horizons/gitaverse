import * as fc from 'fast-check';
import { describe, expect, it } from 'vitest';

import {
  LaunchCommandBuilder,
  MAX_TEMPLATE_ARGS,
  MAX_TEMPLATE_LENGTH,
  parseCommandTemplate,
  templatePlaceholders,
  type LaunchContext,
} from './command-template.js';

const parsed = (t: string) => {
  const r = parseCommandTemplate(t);
  if (!r.ok) throw new Error(`parse failed: ${r.error.message.fallback}`);
  return r.value;
};
const build = (template: string, ctx: LaunchContext) =>
  new LaunchCommandBuilder().template(template).context(ctx).build();

describe('parseCommandTemplate', () => {
  it('splits on whitespace and honours quotes', () => {
    expect(parsed('code --wait --diff "{local}" \'{remote}\'')).toEqual({
      executable: 'code',
      args: ['--wait', '--diff', '{local}', '{remote}'],
    });
  });

  it('keeps spaces inside quotes and joins adjacent quoted parts', () => {
    expect(parsed('tool "a b"c d').args).toEqual(['a bc', 'd']);
    expect(parsed('tool ""').args).toEqual(['']);
  });

  it('supports quoted executables with spaces', () => {
    expect(parsed('"C:\\Program Files\\App\\app.exe" "{file}"')).toEqual({
      executable: 'C:\\Program Files\\App\\app.exe',
      args: ['{file}'],
    });
  });

  it('handles escapes only for quote and backslash inside double quotes', () => {
    expect(parsed('t "a\\"b" "c\\\\d" "e\\fg"').args).toEqual(['a"b', 'c\\d', 'e\\fg']);
  });

  it('treats tabs and newlines as separators', () => {
    expect(parsed('t\ta\nb\r\nc').args).toEqual(['a', 'b', 'c']);
  });

  it('allows several placeholders and literal text in one argument', () => {
    expect(parsed('t --goto={file}:{line}').args).toEqual(['--goto={file}:{line}']);
  });

  it.each([
    ['empty', ''],
    ['blank', '   '],
    ['unterminated quote', 't "abc'],
    ['unterminated single quote', "t 'abc"],
    ['placeholder in program', '{file} --x'],
    ['partial placeholder in program', 'my{repo}tool x'],
    ['unknown placeholder', 't {nope}'],
    ['stray brace', 't {file'],
    ['stray closing brace', 't file}'],
    ['control character', 't a\u0000b'],
    ['escape character', 't \u001b[31m'],
    ['empty program', '"" x'],
  ])('rejects %s', (_n, t) => {
    const r = parseCommandTemplate(t);
    expect(!r.ok && r.error.code).toBe('InvalidArgument');
  });

  it('rejects oversized templates and too many arguments', () => {
    expect(parseCommandTemplate(`t ${'a'.repeat(MAX_TEMPLATE_LENGTH)}`).ok).toBe(false);
    expect(
      parseCommandTemplate(
        `t ${Array.from({ length: MAX_TEMPLATE_ARGS + 1 }, () => 'a').join(' ')}`,
      ).ok,
    ).toBe(false);
    expect(
      parseCommandTemplate(`t ${Array.from({ length: MAX_TEMPLATE_ARGS }, () => 'a').join(' ')}`)
        .ok,
    ).toBe(true);
  });

  it('knows exactly the documented placeholders', () => {
    expect(templatePlaceholders).toEqual([
      'file',
      'repo',
      'line',
      'local',
      'remote',
      'base',
      'merged',
    ]);
    for (const p of templatePlaceholders) expect(parseCommandTemplate(`t {${p}}`).ok).toBe(true);
  });
});

describe('LaunchCommandBuilder', () => {
  it('substitutes values as single arguments, spaces and quotes included', () => {
    const r = build('editor "{file}" --line {line}', {
      file: '/tmp/my "odd" dir/a b.txt',
      line: 7,
    });
    expect(r).toEqual({
      ok: true,
      value: { executable: 'editor', args: ['/tmp/my "odd" dir/a b.txt', '--line', '7'] },
    });
  });

  it('uses the repo as working directory', () => {
    const r = build('open "{repo}"', { repo: '/work/repo' });
    expect(r.ok && r.value.cwd).toBe('/work/repo');
  });

  it('line defaults to 1', () => {
    const r = build('e +{line}', {});
    expect(r.ok && r.value.args).toEqual(['+1']);
  });

  it.each([0, -1, 1.5, Number.NaN, 1e9])('rejects line %s', (line) => {
    expect(build('e {line}', { line }).ok).toBe(false);
  });

  it('requires the values the template uses', () => {
    const r = build('diff "{local}" "{remote}"', { local: '/a' });
    expect(!r.ok && r.error.code).toBe('InvalidArgument');
    expect(!r.ok && r.error.message.params?.['name']).toBe('remote');
  });

  it('does not require values it does not use', () => {
    expect(build('x "{file}"', { file: '/a', base: '/b' }).ok).toBe(true);
  });

  it('refuses a whole-argument value that starts with a dash (option injection)', () => {
    expect(build('x {file}', { file: '--output=/etc/passwd' }).ok).toBe(false);
    expect(build('x "{file}"', { file: '-rf' }).ok).toBe(false);
  });

  it('refuses a leading value that starts with a dash even inside a larger argument', () => {
    expect(build('code --goto "{file}:{line}"', { file: '--inspect=0.0.0.0', line: 3 }).ok).toBe(
      false,
    );
    expect(build('subl {file}:{line}', { file: '-n', line: 1 }).ok).toBe(false);
    const fine = build('subl "{file}:{line}"', { file: '/a/-b', line: 2 });
    expect(fine.ok && fine.value.args).toEqual(['/a/-b:2']);
  });

  it('a dash inside a larger argument is fine', () => {
    expect(build('x --file={file}', { file: '-weird' }).ok).toBe(true);
  });

  it.each(['', 'a\u0000b', 'a\nb', 'a\rb'])('refuses unsafe path value %j', (file) => {
    expect(build('x "{file}"', { file }).ok).toBe(false);
  });

  it('never re-expands placeholders contained in values', () => {
    const r = build('x {file} {repo}', { file: '/a/{repo}', repo: '/r' });
    expect(r.ok && r.value.args).toEqual(['/a/{repo}', '/r']);
  });

  it('fails on a bad template and when none was set', () => {
    expect(build('"oops', {}).ok).toBe(false);
    expect(new LaunchCommandBuilder().build().ok).toBe(false);
  });

  it('a valid template after an invalid one recovers', () => {
    const b = new LaunchCommandBuilder().template('"oops').template('x a');
    expect(b.build().ok).toBe(true);
  });

  it('accepts a pre-parsed template and lists used placeholders', () => {
    const b = new LaunchCommandBuilder().parsed({
      executable: '/bin/x',
      args: ['{file}:{line}', '{repo}'],
    });
    expect([...b.usedPlaceholders()].sort()).toEqual(['file', 'line', 'repo']);
    expect(b.context({ file: '/f', repo: '/r' }).build()).toEqual({
      ok: true,
      value: { executable: '/bin/x', args: ['/f:1', '/r'], cwd: '/r' },
    });
  });

  it('the executable is never taken from a context value', () => {
    const r = build('prog {file}', { file: '/bin/sh' });
    expect(r.ok && r.value.executable).toBe('prog');
  });
});

describe('injection properties', () => {
  const dangerous = fc.string({ maxLength: 40 }).map((s) => `/base ${s}`);
  const shellish = fc.constantFrom(
    '; rm -rf /',
    '$(id)',
    '`id`',
    '| cat',
    '&& x',
    '"; x; "',
    "' x '",
    '\\',
    '*',
    '{file}',
    '{repo}',
    '\u0000x',
  );

  it('each substituted value becomes exactly one argument, unchanged', () => {
    fc.assert(
      fc.property(
        fc.array(
          fc.oneof(
            dangerous,
            shellish.map((s) => `/p/${s}`),
          ),
          { minLength: 1, maxLength: 4 },
        ),
        (values) => {
          const ctx: LaunchContext = {
            local: values[0] ?? '/x',
            remote: values[1] ?? '/y',
            base: values[2] ?? '/z',
            merged: values[3] ?? '/w',
          };
          const r = build('tool "{local}" "{remote}" "{base}" "{merged}"', ctx);
          const strings = [ctx.local, ctx.remote, ctx.base, ctx.merged].map((v) => v ?? '');
          if (strings.some((v) => v.includes('\u0000') || /[\r\n]/.test(v))) {
            expect(r.ok).toBe(false);
            return;
          }
          expect(r.ok).toBe(true);
          if (r.ok) expect(r.value.args).toEqual([ctx.local, ctx.remote, ctx.base, ctx.merged]);
        },
      ),
    );
  });

  it('parse then build never throws on arbitrary templates', () => {
    fc.assert(
      fc.property(fc.string({ maxLength: 120 }), (t) => {
        const r = build(t, {
          file: '/f',
          repo: '/r',
          local: '/l',
          remote: '/m',
          base: '/b',
          merged: '/g',
        });
        expect(typeof r.ok).toBe('boolean');
      }),
    );
  });
});
