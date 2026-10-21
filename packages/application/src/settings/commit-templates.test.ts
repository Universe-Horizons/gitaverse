import * as fc from 'fast-check';
import { describe, expect, it } from 'vitest';

import { errorCode, settingsHarness, value } from './__fixtures__/harness.js';
import {
  CommitTemplates,
  normaliseTemplateBody,
  renderCommitTemplate,
  ticketFromBranch,
} from './commit-templates.js';

describe('ticketFromBranch', () => {
  it.each([
    ['feature/PROJ-123-login', 'PROJ-123'],
    ['PROJ-1', 'PROJ-1'],
    ['fix_ABC-99_thing', 'ABC-99'],
    ['bugfix/AB1-5', 'AB1-5'],
    ['two/ONE-1-and-TWO-2', 'ONE-1'],
  ])('%s -> %s', (branch, ticket) => {
    expect(ticketFromBranch(branch)).toBe(ticket);
  });

  it.each([
    'main',
    'feature/login',
    'proj-123',
    'A-1',
    'TOOLONGKEYWORD-1',
    'PROJ-',
    'xPROJ-1y',
    '12-34',
  ])('%s has no ticket', (branch) => {
    expect(ticketFromBranch(branch)).toBeUndefined();
  });
});

describe('normaliseTemplateBody', () => {
  it('converts CRLF and CR to LF and ends with one newline', () => {
    expect(normaliseTemplateBody('a\r\nb\rc')).toBe('a\nb\nc\n');
    expect(normaliseTemplateBody('a\n\n\n')).toBe('a\n');
  });
  it('keeps empty text empty and drops NUL', () => {
    expect(normaliseTemplateBody('')).toBe('');
    expect(normaliseTemplateBody('\n\r\n')).toBe('');
    expect(normaliseTemplateBody('a\u0000b')).toBe('ab\n');
  });
  it('preserves inner blank lines and unicode', () => {
    expect(normaliseTemplateBody('日本語\n\nbody \u{1F600}')).toBe('日本語\n\nbody \u{1F600}\n');
  });
  it('is idempotent', () => {
    fc.assert(
      fc.property(fc.string(), (s) => {
        const once = normaliseTemplateBody(s);
        expect(normaliseTemplateBody(once)).toBe(once);
        expect(once).not.toContain('\r');
      }),
    );
  });
});

describe('renderCommitTemplate', () => {
  it('expands branch, ticket and date', () => {
    expect(
      renderCommitTemplate('{ticket}: \n\nBranch: {branch}\nDate: {date}', {
        branch: 'feature/PROJ-7-x',
        date: '2026-03-05',
      }),
    ).toBe('PROJ-7: \n\nBranch: feature/PROJ-7-x\nDate: 2026-03-05\n');
  });

  it('an explicit ticket wins; missing values become empty', () => {
    expect(renderCommitTemplate('[{ticket}]', { branch: 'PROJ-1', ticket: 'X-9' })).toBe('[X-9]\n');
    expect(renderCommitTemplate('[{ticket}] {branch}{date}', {})).toBe('[] \n');
  });

  it('leaves unknown placeholders alone and does not expand values again', () => {
    expect(renderCommitTemplate('{other} {branch}', { branch: '{ticket}' })).toBe(
      '{other} {ticket}\n',
    );
  });

  it('normalises line endings of the template', () => {
    expect(renderCommitTemplate('a\r\n{branch}\r\n', { branch: 'b' })).toBe('a\nb\n');
  });

  it('never throws and never leaves a CR', () => {
    fc.assert(
      fc.property(fc.string(), fc.string(), (body, branch) => {
        const r = renderCommitTemplate(body, { branch });
        expect(r).not.toContain('\r');
      }),
    );
  });
});

async function make() {
  const h = settingsHarness();
  await h.settings.load();
  return { ...h, templates: new CommitTemplates(h.settings) };
}

describe('CommitTemplates', () => {
  it('saves, lists and persists templates', async () => {
    const t = await make();
    const a = value(await t.templates.save({ name: 'Bug fix', body: 'fix({ticket}): ' }));
    const b = value(await t.templates.save({ name: 'Feature', body: 'feat: ' }));
    expect(a.id).toBe('bug-fix');
    expect(b.id).toBe('feature');
    expect(t.templates.list().map((x) => x.name)).toEqual(['Bug fix', 'Feature']);
    const again = settingsHarness({ store: t.store });
    await again.settings.load();
    expect(new CommitTemplates(again.settings).list()).toHaveLength(2);
  });

  it('saving the same name replaces the body and keeps the id', async () => {
    const t = await make();
    const a = value(await t.templates.save({ name: 'Fix', body: 'one' }));
    const b = value(await t.templates.save({ name: ' fix ', body: 'two\r\nlines' }));
    expect(b.id).toBe(a.id);
    expect(t.templates.list()).toEqual([{ id: a.id, name: 'fix', body: 'two\nlines' }]);
  });

  it('generates unique ids for names that slug alike, including unicode names', async () => {
    const t = await make();
    const ids = [
      value(await t.templates.save({ name: 'A b', body: '' })).id,
      value(await t.templates.save({ name: 'A-b', body: '' })).id,
      value(await t.templates.save({ name: 'A  B!', body: '' })).id,
      value(await t.templates.save({ name: '日本語', body: '' })).id,
    ];
    expect(new Set(ids).size).toBe(4);
    for (const id of ids) expect(id).toMatch(/^[a-z0-9][a-z0-9-]*$/);
  });

  it('rejects empty names, oversized bodies and too many templates', async () => {
    const t = await make();
    expect(errorCode(await t.templates.save({ name: '  ', body: 'x' }))).toBe('InvalidArgument');
    expect(errorCode(await t.templates.save({ name: 'big', body: 'x'.repeat(10_001) }))).toBe(
      'InvalidArgument',
    );
    for (let i = 0; i < 100; i++)
      value(await t.templates.save({ name: `t${String(i)}`, body: '' }));
    expect(errorCode(await t.templates.save({ name: 'overflow', body: '' }))).toBe(
      'InvalidArgument',
    );
  });

  it('default template: set, render, clear on remove', async () => {
    const t = await make();
    const a = value(await t.templates.save({ name: 'Fix', body: 'fix({ticket}): ' }));
    expect(t.templates.defaultFor()).toBeUndefined();
    expect(value(t.templates.render(undefined, {}))).toBe('');
    value(await t.templates.setDefault(a.id));
    expect(t.templates.defaultFor()?.id).toBe(a.id);
    expect(value(t.templates.render(undefined, { branch: 'feat/PROJ-1' }))).toBe('fix(PROJ-1): \n');
    value(await t.templates.remove(a.id));
    expect(t.templates.list()).toEqual([]);
    expect(t.templates.defaultFor()).toBeUndefined();
    expect(t.settings.get('commit.defaultTemplateId')).toBeNull();
  });

  it('setDefault validates the id; null clears', async () => {
    const t = await make();
    expect(errorCode(await t.templates.setDefault('ghost'))).toBe('InvalidArgument');
    const a = value(await t.templates.save({ name: 'x', body: '' }));
    value(await t.templates.setDefault(a.id));
    value(await t.templates.setDefault(null));
    expect(t.templates.defaultFor()).toBeUndefined();
  });

  it('render by id and unknown id', async () => {
    const t = await make();
    const a = value(await t.templates.save({ name: 'x', body: '{branch}' }));
    expect(value(t.templates.render(a.id, { branch: 'main' }))).toBe('main\n');
    expect(errorCode(t.templates.render('ghost', {}))).toBe('InvalidArgument');
  });

  it('removing an unknown template is a no-op', async () => {
    const t = await make();
    const before = t.store.writes.length;
    value(await t.templates.remove('ghost'));
    expect(t.store.writes.length).toBe(before);
  });

  it('repository templates are separate from the app templates', async () => {
    const t = await make();
    value(await t.templates.save({ name: 'Global', body: 'g' }));
    const r = value(await t.templates.save({ name: 'Local', body: 'l' }, { repo: '/work/a' }));
    expect(t.templates.list().map((x) => x.name)).toEqual(['Global']);
    expect(t.templates.list('/work/a').map((x) => x.name)).toEqual(['Global', 'Local']);
    expect(t.templates.list('/work/b').map((x) => x.name)).toEqual(['Global']);
    expect(t.settings.get('commit.templates')).toHaveLength(1);
    value(await t.templates.setDefault(r.id, { repo: '/work/a' }));
    expect(t.templates.defaultFor('/work/a')?.name).toBe('Local');
    expect(t.templates.defaultFor()).toBeUndefined();
    expect(value(t.templates.render(undefined, {}, '/work/a'))).toBe('l\n');
    // A global template added later shows up in the repository too.
    const later = value(await t.templates.save({ name: 'Later', body: 'z' }));
    expect(t.templates.list('/work/a').map((x) => x.id)).toContain(later.id);
    value(await t.templates.remove(r.id, { repo: '/work/a' }));
    expect(t.settings.get('commit.defaultTemplateId', { repo: '/work/a' })).toBeNull();
  });

  it('a repository template overrides a global one with the same id and cannot remove global ones', async () => {
    const t = await make();
    value(await t.templates.save({ name: 'Fix', body: 'global' }));
    value(await t.templates.save({ name: 'Fix', body: 'repo' }, { repo: '/r' }));
    expect(t.templates.list('/r')).toEqual([{ id: 'fix', name: 'Fix', body: 'repo' }]);
    expect(t.templates.list()).toEqual([{ id: 'fix', name: 'Fix', body: 'global' }]);
    value(await t.templates.remove('fix', { repo: '/r' }));
    expect(t.templates.list('/r')).toEqual([{ id: 'fix', name: 'Fix', body: 'global' }]);
    value(await t.templates.remove('fix', { repo: '/r' }));
    expect(t.templates.list()).toHaveLength(1);
  });

  it('a default pointing at a deleted template yields none', async () => {
    const t = await make();
    await t.settings.set('commit.defaultTemplateId', 'gone');
    expect(t.templates.defaultFor()).toBeUndefined();
    expect(value(t.templates.render(undefined, {}))).toBe('');
  });
});
