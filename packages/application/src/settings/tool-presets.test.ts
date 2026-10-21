import { describe, expect, it } from 'vitest';

import { LaunchCommandBuilder, parseCommandTemplate } from './command-template.js';
import { toolKinds } from './settings-model.js';
import { defaultPresetId, findPreset, presetsFor, toolPresets } from './tool-presets.js';

describe('tool presets', () => {
  it('every template parses and uses only known placeholders', () => {
    for (const p of toolPresets) {
      for (const [platform, templates] of Object.entries(p.commands)) {
        expect(templates.length, `${p.kind}/${p.id}/${platform}`).toBeGreaterThan(0);
        for (const t of templates) {
          const r = parseCommandTemplate(t);
          expect(r.ok, `${p.kind}/${p.id}/${platform}: ${t}`).toBe(true);
        }
      }
    }
  });

  it('ids are unique per kind and well formed', () => {
    const seen = new Set<string>();
    for (const p of toolPresets) {
      expect(p.id).toMatch(/^[a-z0-9][a-z0-9-]{0,40}$/);
      expect(seen.has(`${p.kind}/${p.id}`)).toBe(false);
      seen.add(`${p.kind}/${p.id}`);
    }
  });

  it('diff and merge presets cover the tools of F-036 and F-097', () => {
    const diff = presetsFor('diff', 'linux').map((p) => p.id);
    for (const id of ['beyond-compare', 'p4merge', 'kdiff3', 'meld', 'vscode', 'araxis'])
      expect(diff).toContain(id);
    expect(presetsFor('diff', 'darwin').map((p) => p.id)).toContain('kaleidoscope');
    expect(presetsFor('diff', 'linux').map((p) => p.id)).not.toContain('kaleidoscope');
    const merge = presetsFor('merge', 'win32').map((p) => p.id);
    for (const id of ['beyond-compare', 'p4merge', 'kdiff3', 'meld', 'vscode', 'araxis'])
      expect(merge).toContain(id);
  });

  it('merge templates use all of local, remote, base and merged', () => {
    for (const p of presetsFor('merge', 'linux')) {
      const t = p.commands.linux?.[0] ?? '';
      for (const ph of ['{local}', '{remote}', '{base}', '{merged}']) expect(t, p.id).toContain(ph);
    }
  });

  it('diff templates need only local and remote, editors only file and line', () => {
    const ctx = { local: '/l', remote: '/r', file: '/f', line: 3, repo: '/repo' };
    for (const kind of ['diff', 'editor', 'terminal', 'fileManager'] as const) {
      for (const p of presetsFor(kind, 'linux')) {
        for (const t of p.commands.linux ?? []) {
          expect(
            new LaunchCommandBuilder().template(t).context(ctx).build().ok,
            `${kind}/${p.id}: ${t}`,
          ).toBe(true);
        }
      }
    }
  });

  it('every kind has presets on every platform', () => {
    for (const platform of ['linux', 'darwin', 'win32'] as const) {
      for (const kind of toolKinds)
        expect(presetsFor(kind, platform).length, `${kind}/${platform}`).toBeGreaterThan(0);
    }
  });

  it('findPreset and defaultPresetId', () => {
    expect(findPreset('editor', 'vscode')?.name).toBe('Visual Studio Code');
    expect(findPreset('editor', 'meld')).toBeUndefined();
    expect(defaultPresetId('terminal')).toBe('default-terminal');
    expect(defaultPresetId('fileManager')).toBe('default-file-manager');
    expect(defaultPresetId('editor')).toBeUndefined();
    expect(defaultPresetId('diff')).toBeUndefined();
  });

  it('Windows templates quote programs with spaces', () => {
    for (const p of toolPresets) {
      for (const t of p.commands.win32 ?? []) {
        if (t.includes('Program Files')) expect(t.startsWith('"')).toBe(true);
      }
    }
  });
});
