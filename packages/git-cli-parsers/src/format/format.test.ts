import { describe, expect, it } from 'vitest';

import { expectParseError, unwrap } from '../__fixtures__/bytes.js';

import { FormatSpec, forEachRefAtoms, type FormatCapabilities } from './format-spec.js';
import { parseGitVersion } from './git-version.js';

const v = (minor: number): FormatCapabilities => ({
  version: { major: 2, minor, patch: 0, raw: `2.${String(minor)}.0` },
  aheadBehindFormat: minor >= 41,
});

describe('FormatSpec', () => {
  it('exposes the RS sentinel', () => {
    expect(FormatSpec.RS).toBe(0x1e);
  });

  it('builds the graph format: RS then 6 NUL-separated placeholders', () => {
    const f = FormatSpec.graph(v(39));
    expect(f).toEqual({ format: '%x1e%H%x00%P%x00%at%x00%aN%x00%aE%x00%s', fields: 6 });
    expect(FormatSpec.graph(v(45))).toEqual(f);
  });

  it('builds the full commit format with opt-in signature fields', () => {
    const plain = FormatSpec.commitFull(v(43), { signatures: false });
    expect(plain.fields).toBe(13);
    expect(plain.format.startsWith('%x1e%H%x00%T%x00%P')).toBe(true);
    expect(plain.format).not.toContain('%G?');
    const signed = FormatSpec.commitFull(v(43), { signatures: true });
    expect(signed.fields).toBe(16);
    expect(signed.format.endsWith('%b%x00%G?%x00%GS%x00%GK')).toBe(true);
  });

  it('field count always equals the number of placeholders', () => {
    for (const f of [
      FormatSpec.graph(v(43)),
      FormatSpec.commitFull(v(43), { signatures: true }),
      FormatSpec.commitFull(v(43), { signatures: false }),
      FormatSpec.stashList(),
      FormatSpec.fileHistory(v(43)),
    ]) {
      expect(f.format.startsWith('%x1e')).toBe(true);
      expect(f.format.split('%x00').length).toBe(f.fields);
    }
  });

  it('builds stash and file history formats', () => {
    expect(FormatSpec.stashList()).toEqual({
      format: '%x1e%gd%x00%H%x00%P%x00%ct%x00%gs',
      fields: 5,
    });
    expect(FormatSpec.fileHistory(v(39)).fields).toBe(7);
  });

  it('builds the cheap for-each-ref format terminated by NUL RS', () => {
    const f = FormatSpec.forEachRef(v(43));
    expect(f.atoms).toEqual([
      'refname',
      'objectname',
      'objecttype',
      '*objectname',
      'HEAD',
      'upstream',
      'upstream:remotename',
      'upstream:track,nobracket',
      'worktreepath',
    ]);
    expect(f.fields).toBe(9);
    expect(f.format).toBe(`${f.atoms.map((a) => `%(${a})`).join('%00')}%00%1e`);
  });

  it('adds annotation atoms and %(ahead-behind:HEAD) only when supported', () => {
    const both = FormatSpec.forEachRef(v(41), { enrich: ['annotation', 'aheadBehindHead'] });
    expect(both.atoms.slice(9)).toEqual([
      'taggername',
      'taggeremail',
      'taggerdate:raw',
      'contents:subject',
      'contents:body',
      'ahead-behind:HEAD',
    ]);
    expect(both.fields).toBe(15);
    const old = FormatSpec.forEachRef(v(40), { enrich: ['aheadBehindHead'] });
    expect(old.atoms).not.toContain('ahead-behind:HEAD');
    expect(FormatSpec.forEachRef(v(43), { enrich: [] }).fields).toBe(9);
    for (const a of both.atoms) expect(forEachRefAtoms).toContain(a);
  });
});

describe('parseGitVersion', () => {
  it.each([
    ['git version 2.43.0\n', 2, 43, 0, '2.43.0'],
    ['git version 2.39.2 (Apple Git-143)', 2, 39, 2, '2.39.2 (Apple Git-143)'],
    ['git version 2.43.0.windows.1\r\n', 2, 43, 0, '2.43.0.windows.1'],
    ['git version 2.45.0.rc1', 2, 45, 0, '2.45.0.rc1'],
    ['git version 2.40', 2, 40, 0, '2.40'],
    ['  git version 3.0.1  ', 3, 0, 1, '3.0.1'],
  ])('parses %j', (text, major, minor, patch, raw) => {
    expect(unwrap(parseGitVersion(text))).toEqual({ major, minor, patch, raw });
  });

  it.each([
    '',
    'git version',
    'git version x.y',
    'hub version 2.43.0',
    'git version 2.43.0\nextra',
  ])('rejects %j', (text) => {
    expectParseError(parseGitVersion(text), /not a git version/);
  });
});
