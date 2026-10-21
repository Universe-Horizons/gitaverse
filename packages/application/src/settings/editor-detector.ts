/**
 * `EditorDetector`: finds installed code editors (F-143) by searching `PATH` and the usual
 * install locations of each platform, using only `FileSystemPort` and `EnvPort`.
 */
import { AppError, err, ok, type AsyncResult, type CallOptions } from '@git-averse/kernel';
import type { EnvPort, FileSystemPort, Platform } from '@git-averse/ports';

import { parseCommandTemplate } from './command-template.js';
import { abortedError } from './internal/errors.js';
import { isAbsolutePath, isBatchFile, joinPath, splitPathList } from './internal/paths.js';
import { presetsFor } from './tool-presets.js';

/** An editor found on this machine. */
export interface DetectedEditor {
  /** The preset id (`vscode`, `sublime`, ...). */
  readonly id: string;
  readonly name: string;
  /** Absolute path of the program. */
  readonly executable: string;
  /** Argument templates (placeholders `{file}`, `{line}`). */
  readonly args: readonly string[];
  readonly source: 'path' | 'known-location';
}

/** Extra install locations per editor, beyond `PATH`. `~` is the home directory, `%VAR%` an environment variable. */
const knownLocations: Readonly<Record<string, Partial<Record<Platform, readonly string[]>>>> = {
  vscode: {
    linux: ['/usr/bin/code', '/usr/share/code/bin/code', '/snap/bin/code', '/usr/local/bin/code'],
    darwin: [
      '/Applications/Visual Studio Code.app/Contents/Resources/app/bin/code',
      '/usr/local/bin/code',
      '/opt/homebrew/bin/code',
    ],
    // The `bin\code.cmd` shim is a batch file (never launched); `Code.exe` takes the same options.
    win32: [
      '%LOCALAPPDATA%\\Programs\\Microsoft VS Code\\Code.exe',
      '%ProgramFiles%\\Microsoft VS Code\\Code.exe',
    ],
  },
  'vscode-insiders': {
    darwin: [
      '/Applications/Visual Studio Code - Insiders.app/Contents/Resources/app/bin/code-insiders',
    ],
    win32: ['%LOCALAPPDATA%\\Programs\\Microsoft VS Code Insiders\\Code - Insiders.exe'],
  },
  vscodium: {
    linux: ['/usr/bin/codium', '/snap/bin/codium'],
    darwin: ['/Applications/VSCodium.app/Contents/Resources/app/bin/codium'],
    win32: ['%LOCALAPPDATA%\\Programs\\VSCodium\\VSCodium.exe'],
  },
  sublime: {
    linux: ['/usr/bin/subl', '/opt/sublime_text/sublime_text', '/snap/bin/subl'],
    darwin: ['/Applications/Sublime Text.app/Contents/SharedSupport/bin/subl'],
    win32: ['%ProgramFiles%\\Sublime Text\\subl.exe'],
  },
  intellij: {
    linux: [
      '/snap/bin/intellij-idea-community',
      '/snap/bin/intellij-idea-ultimate',
      '~/.local/bin/idea',
    ],
    darwin: ['/usr/local/bin/idea'],
  },
  zed: { linux: ['~/.local/bin/zed', '/usr/bin/zeditor'], darwin: ['/usr/local/bin/zed'] },
  'notepad-plus-plus': {
    win32: [
      '%ProgramFiles%\\Notepad++\\notepad++.exe',
      '%ProgramFiles(x86)%\\Notepad++\\notepad++.exe',
    ],
  },
  textmate: { darwin: ['/usr/local/bin/mate', '/opt/homebrew/bin/mate'] },
};

/**
 * Only real executables: batch files (`.cmd`, `.bat`) need `cmd.exe`, which the launcher never
 * uses (see `isBatchFile`), so they are not offered even when `PATHEXT` lists them.
 */
const defaultPathExt = ['.exe', '.com'];

/** Detects installed editors. Pure over its ports: tests use `InMemoryFileSystem` and `FakeEnv`. */
export class EditorDetector {
  readonly #fs: FileSystemPort;
  readonly #env: EnvPort;

  constructor(deps: { readonly fs: FileSystemPort; readonly env: EnvPort }) {
    this.#fs = deps.fs;
    this.#env = deps.env;
  }

  /**
   * Editors found on `PATH` or in a known location, in preset order (each editor once, `PATH`
   * hits before known locations).
   *
   * @returns Err `Cancelled` when `o.signal` aborts; file system errors on a candidate only
   * mean "not installed there".
   */
  async detect(o?: CallOptions): AsyncResult<readonly DetectedEditor[]> {
    const platform = this.#env.platform;
    const dirs = splitPathList(this.#env.get('PATH'), this.#env.pathSeparator);
    const exts = this.#extensions();
    const found: DetectedEditor[] = [];
    for (const preset of presetsFor('editor', platform)) {
      const cancelled = abortedError(o);
      if (cancelled !== undefined) return err(cancelled);
      const hit = await this.#find(
        preset.id,
        preset.commands[platform] ?? [],
        dirs,
        exts,
        platform,
        o,
      );
      if (hit === 'cancelled') return err(AppError.cancelled());
      if (hit !== undefined) found.push({ ...hit, id: preset.id, name: preset.name });
    }
    return ok(found);
  }

  #extensions(): readonly string[] {
    if (this.#env.platform !== 'win32') return [''];
    const raw = this.#env.get('PATHEXT');
    const list =
      raw === undefined || raw.trim() === ''
        ? defaultPathExt
        : raw
            .split(';')
            .map((e) => e.trim().toLowerCase())
            .filter((e) => e === '.exe' || e === '.com');
    return list.length === 0 ? defaultPathExt : list;
  }

  async #find(
    id: string,
    templates: readonly string[],
    dirs: readonly string[],
    exts: readonly string[],
    platform: Platform,
    o: CallOptions | undefined,
  ): Promise<Omit<DetectedEditor, 'id' | 'name'> | 'cancelled' | undefined> {
    let firstArgs: readonly string[] | undefined;
    for (const template of templates) {
      const parsed = parseCommandTemplate(template);
      if (!parsed.ok) continue;
      const { executable, args } = parsed.value;
      firstArgs ??= args;
      if (platform === 'win32' && isBatchFile(executable)) continue;
      if (isAbsolutePath(platform, executable)) {
        if (await this.#isFile(executable)) return { executable, args, source: 'known-location' };
        continue;
      }
      const names =
        platform === 'win32' && !/\.[A-Za-z0-9]+$/.test(executable)
          ? exts.map((e) => `${executable}${e}`)
          : [executable];
      for (const dir of dirs) {
        if (abortedError(o) !== undefined) return 'cancelled';
        for (const name of names) {
          const candidate = joinPath(platform, dir, name);
          if (await this.#isFile(candidate)) return { executable: candidate, args, source: 'path' };
        }
      }
    }
    if (firstArgs === undefined) return undefined;
    for (const raw of knownLocations[id]?.[platform] ?? []) {
      if (abortedError(o) !== undefined) return 'cancelled';
      const candidate = this.#expand(raw);
      if (
        candidate !== undefined &&
        !(platform === 'win32' && isBatchFile(candidate)) &&
        (await this.#isFile(candidate))
      ) {
        return { executable: candidate, args: firstArgs, source: 'known-location' };
      }
    }
    return undefined;
  }

  #expand(path: string): string | undefined {
    const missing: string[] = [];
    const expanded = path
      .replace(/^~(?=[\\/]|$)/, this.#env.homeDir)
      .replace(/%([^%]+)%/g, (_m, name: string) => {
        const v = this.#env.get(name);
        if (v === undefined || v === '') missing.push(name);
        return v ?? '';
      });
    return missing.length > 0 ? undefined : expanded;
  }

  async #isFile(path: string): Promise<boolean> {
    const s = await this.#fs.stat(path);
    return s.ok && s.value !== null && s.value.kind === 'file';
  }
}
