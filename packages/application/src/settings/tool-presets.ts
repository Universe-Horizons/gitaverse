/**
 * Built-in external tool presets (Strategy pattern: one strategy per platform). Each preset
 * lists command templates in order of preference; a launch tries them until a program starts.
 */
import type { Platform } from '@git-averse/ports';

import type { ToolKind } from './settings-model.js';

/** One external tool the user can pick. */
export interface ToolPreset {
  readonly id: string;
  readonly name: string;
  readonly kind: ToolKind;
  /**
   * Command templates per platform, best first. A program that is an absolute path is only
   * tried when it exists; a bare name is looked up on `PATH` by the process spawner.
   */
  readonly commands: Readonly<Partial<Record<Platform, readonly string[]>>>;
}

const all = (...c: readonly string[]): ToolPreset['commands'] => ({
  linux: c,
  darwin: c,
  win32: c,
});

const diff = (id: string, name: string, commands: ToolPreset['commands']): ToolPreset => ({
  id,
  name,
  kind: 'diff',
  commands,
});
const merge = (id: string, name: string, commands: ToolPreset['commands']): ToolPreset => ({
  id,
  name,
  kind: 'merge',
  commands,
});
const editor = (id: string, name: string, commands: ToolPreset['commands']): ToolPreset => ({
  id,
  name,
  kind: 'editor',
  commands,
});

/** The built-in presets (F-036, F-097, F-137, F-143). */
export const toolPresets: readonly ToolPreset[] = [
  diff('beyond-compare', 'Beyond Compare', {
    linux: ['bcompare "{local}" "{remote}"'],
    darwin: ['bcomp "{local}" "{remote}"', 'bcompare "{local}" "{remote}"'],
    win32: [
      '"C:\\Program Files\\Beyond Compare 4\\BCompare.exe" "{local}" "{remote}"',
      'BCompare.exe "{local}" "{remote}"',
    ],
  }),
  diff('kaleidoscope', 'Kaleidoscope', { darwin: ['ksdiff "{local}" "{remote}"'] }),
  diff('p4merge', 'P4Merge', all('p4merge "{local}" "{remote}"')),
  diff('araxis', 'Araxis Merge', {
    linux: ['araxis "{local}" "{remote}"'],
    darwin: ['araxisgitdiff "{local}" "{remote}"', 'compare "{local}" "{remote}"'],
    win32: ['compare.exe "{local}" "{remote}"'],
  }),
  diff('kdiff3', 'KDiff3', all('kdiff3 "{local}" "{remote}"')),
  diff('meld', 'Meld', all('meld "{local}" "{remote}"')),
  diff('vscode', 'Visual Studio Code', all('code --wait --diff "{local}" "{remote}"')),
  merge('beyond-compare', 'Beyond Compare', {
    linux: ['bcompare "{local}" "{remote}" "{base}" "{merged}"'],
    darwin: ['bcomp "{local}" "{remote}" "{base}" "{merged}"'],
    win32: [
      '"C:\\Program Files\\Beyond Compare 4\\BCompare.exe" "{local}" "{remote}" "{base}" "{merged}"',
      'BCompare.exe "{local}" "{remote}" "{base}" "{merged}"',
    ],
  }),
  merge('p4merge', 'P4Merge', all('p4merge "{base}" "{local}" "{remote}" "{merged}"')),
  merge('araxis', 'Araxis Merge', {
    linux: ['araxis -wait -merge -3 -a1 "{base}" "{local}" "{remote}" "{merged}"'],
    darwin: ['araxisgitmerge "{remote}" "{base}" "{local}" "{merged}"'],
    win32: ['compare.exe -wait -merge -3 -a1 "{base}" "{local}" "{remote}" "{merged}"'],
  }),
  merge('kdiff3', 'KDiff3', all('kdiff3 "{base}" "{local}" "{remote}" -o "{merged}"')),
  merge('meld', 'Meld', all('meld "{local}" "{base}" "{remote}" --output "{merged}"')),
  merge(
    'vscode',
    'Visual Studio Code',
    all('code --wait --merge "{remote}" "{local}" "{base}" "{merged}"'),
  ),
  editor('vscode', 'Visual Studio Code', all('code --goto "{file}:{line}"')),
  editor('vscode-insiders', 'VS Code Insiders', all('code-insiders --goto "{file}:{line}"')),
  editor('vscodium', 'VSCodium', all('codium --goto "{file}:{line}"')),
  editor('sublime', 'Sublime Text', {
    linux: ['subl "{file}:{line}"'],
    darwin: ['subl "{file}:{line}"'],
    win32: [
      '"C:\\Program Files\\Sublime Text\\subl.exe" "{file}:{line}"',
      'subl.exe "{file}:{line}"',
    ],
  }),
  editor('intellij', 'IntelliJ IDEA', all('idea --line {line} "{file}"')),
  editor('webstorm', 'WebStorm', all('webstorm --line {line} "{file}"')),
  editor('zed', 'Zed', all('zed "{file}:{line}"')),
  editor('notepad-plus-plus', 'Notepad++', {
    win32: [
      '"C:\\Program Files\\Notepad++\\notepad++.exe" -n{line} "{file}"',
      'notepad++.exe -n{line} "{file}"',
    ],
  }),
  editor('textmate', 'TextMate', { darwin: ['mate --line {line} "{file}"'] }),
  editor('kate', 'Kate', { linux: ['kate --line {line} "{file}"'] }),
  editor('gedit', 'gedit', { linux: ['gedit +{line} "{file}"'] }),
  {
    id: 'default-terminal',
    name: 'System terminal',
    kind: 'terminal',
    commands: {
      linux: [
        'x-terminal-emulator',
        'gnome-terminal --working-directory="{repo}"',
        'konsole --workdir "{repo}"',
        'xfce4-terminal --working-directory="{repo}"',
        'xterm',
      ],
      darwin: ['open -a Terminal "{repo}"'],
      win32: ['wt.exe -d "{repo}"', 'powershell.exe -NoExit'],
    },
  },
  {
    id: 'default-file-manager',
    name: 'System file manager',
    kind: 'fileManager',
    commands: {
      linux: ['xdg-open "{repo}"', 'gio open "{repo}"'],
      darwin: ['open "{repo}"'],
      win32: ['explorer.exe "{repo}"'],
    },
  },
];

/** Presets of `kind` that exist on `platform`. */
export function presetsFor(kind: ToolKind, platform: Platform): readonly ToolPreset[] {
  return toolPresets.filter((p) => p.kind === kind && (p.commands[platform]?.length ?? 0) > 0);
}

/** The preset with `id` for `kind`, if any. */
export function findPreset(kind: ToolKind, id: string): ToolPreset | undefined {
  return toolPresets.find((p) => p.kind === kind && p.id === id);
}

/** The preset `auto` resolves to for `terminal` and `fileManager`. */
export function defaultPresetId(kind: ToolKind): string | undefined {
  if (kind === 'terminal') return 'default-terminal';
  if (kind === 'fileManager') return 'default-file-manager';
  return undefined;
}
