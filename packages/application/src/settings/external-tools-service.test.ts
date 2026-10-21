import { describe, expect, it } from 'vitest';

import { ok, err, AppError, type Result } from '@git-averse/kernel';
import { FakeEnv, InMemoryFileSystem } from '@git-averse/testing';

import { errorCode, settingsHarness, value } from './__fixtures__/harness.js';
import { EditorDetector } from './editor-detector.js';
import { ExternalToolsService } from './external-tools-service.js';
import type { ExternalLauncherPort, LaunchRequest, LaunchedTool } from './launcher.js';

class FakeLauncher implements ExternalLauncherPort {
  readonly requests: LaunchRequest[] = [];
  readonly missing = new Set<string>();
  failWith: AppError | undefined;
  launch(request: LaunchRequest): Result<LaunchedTool> {
    this.requests.push(request);
    if (this.failWith !== undefined) return err(this.failWith);
    if (this.missing.has(request.executable)) {
      return err(
        AppError.create({ code: 'NotFound', message: { key: 'x', fallback: 'not found' } }),
      );
    }
    return ok({ pid: 42, exit: Promise.resolve({ code: 0, signal: null }) });
  }
}

async function make(
  platform: 'linux' | 'darwin' | 'win32' = 'linux',
  files: Record<string, string> = {},
  vars: Record<string, string> = { PATH: '/usr/bin' },
) {
  const h = settingsHarness({ platform });
  await h.settings.load();
  const fs = new InMemoryFileSystem({ windows: platform === 'win32' });
  fs.seed(files);
  const env = new FakeEnv({ platform, vars });
  const launcher = new FakeLauncher();
  const editors = new EditorDetector({ fs, env });
  const tools = new ExternalToolsService({ settings: h.settings, launcher, env, fs, editors });
  return { ...h, fs, env, launcher, tools };
}

describe('presets', () => {
  it('lists presets available on the platform', async () => {
    const lin = await make('linux');
    expect(lin.tools.presets('diff').map((p) => p.id)).not.toContain('kaleidoscope');
    expect((await make('darwin')).tools.presets('diff').map((p) => p.id)).toContain('kaleidoscope');
    expect(lin.tools.presets().length).toBeGreaterThan(20);
    expect(new Set(lin.tools.presets().map((p) => p.kind))).toEqual(
      new Set(['diff', 'merge', 'editor', 'terminal', 'fileManager']),
    );
  });
});

describe('launch with presets', () => {
  it('launches a diff preset with local and remote as separate arguments', async () => {
    const t = await make();
    await t.settings.set('tools.diff', { preset: 'meld' });
    const r = value(
      await t.tools.launch('diff', {
        local: '/tmp/a b/old.txt',
        remote: '/tmp/new "x".txt',
        repo: '/repo',
      }),
    );
    expect(t.launcher.requests).toEqual([
      { executable: 'meld', args: ['/tmp/a b/old.txt', '/tmp/new "x".txt'], cwd: '/repo' },
    ]);
    expect(r).toMatchObject({ kind: 'diff', preset: 'meld', pid: 42 });
    expect(await r.exit).toEqual({ code: 0, signal: null });
  });

  it('launches a merge preset with base and merged', async () => {
    const t = await make();
    await t.settings.set('tools.merge', { preset: 'kdiff3' });
    value(await t.tools.launch('merge', { local: '/l', remote: '/r', base: '/b', merged: '/m' }));
    expect(t.launcher.requests[0]).toEqual({
      executable: 'kdiff3',
      args: ['/b', '/l', '/r', '-o', '/m'],
    });
  });

  it('a merge without a base is an InvalidArgument and starts nothing', async () => {
    const t = await make();
    await t.settings.set('tools.merge', { preset: 'meld' });
    expect(
      errorCode(await t.tools.launch('merge', { local: '/l', remote: '/r', merged: '/m' })),
    ).toBe('InvalidArgument');
    expect(t.launcher.requests).toEqual([]);
  });

  it('diff and merge with auto defer to git', async () => {
    const t = await make();
    for (const kind of ['diff', 'merge'] as const) {
      const r = await t.tools.launch(kind, { local: '/l', remote: '/r', base: '/b', merged: '/m' });
      expect(errorCode(r)).toBe('Unsupported');
    }
  });

  it('rejects an unknown preset and one unavailable on the platform', async () => {
    const t = await make();
    await t.settings.set('tools.diff', { preset: 'nope' });
    expect(errorCode(await t.tools.launch('diff', { local: '/l', remote: '/r' }))).toBe(
      'InvalidArgument',
    );
    await t.settings.set('tools.diff', { preset: 'kaleidoscope' });
    expect(errorCode(await t.tools.launch('diff', { local: '/l', remote: '/r' }))).toBe(
      'Unsupported',
    );
  });

  it('tries the next candidate when a program is not installed', async () => {
    const t = await make('darwin');
    await t.settings.set('tools.diff', { preset: 'beyond-compare' });
    t.launcher.missing.add('bcomp');
    const r = value(await t.tools.launch('diff', { local: '/l', remote: '/r' }));
    expect(t.launcher.requests.map((q) => q.executable)).toEqual(['bcomp', 'bcompare']);
    expect(r.command.executable).toBe('bcompare');
  });

  it('reports NotFound when no candidate exists', async () => {
    const t = await make();
    await t.settings.set('tools.diff', { preset: 'meld' });
    t.launcher.missing.add('meld');
    expect(errorCode(await t.tools.launch('diff', { local: '/l', remote: '/r' }))).toBe('NotFound');
  });

  it('skips absolute programs that do not exist and starts those that do', async () => {
    const t = await make(
      'win32',
      { 'C:\\Program Files\\Beyond Compare 4\\BCompare.exe': '' },
      { PATH: 'C:\\Windows' },
    );
    await t.settings.set('tools.diff', { preset: 'beyond-compare' });
    const r = value(await t.tools.launch('diff', { local: 'C:\\a.txt', remote: 'C:\\b.txt' }));
    expect(r.command.executable).toBe('C:\\Program Files\\Beyond Compare 4\\BCompare.exe');
    expect(t.launcher.requests).toHaveLength(1);

    const absent = await make('win32', {}, { PATH: 'C:\\Windows' });
    await absent.settings.set('tools.diff', { preset: 'beyond-compare' });
    value(await absent.tools.launch('diff', { local: 'C:\\a.txt', remote: 'C:\\b.txt' }));
    expect(absent.launcher.requests.map((q) => q.executable)).toEqual(['BCompare.exe']);
  });

  it('never starts a Windows batch file and says why', async () => {
    const t = await make('win32', {}, { PATH: 'C:\\Windows' });
    await t.settings.set('tools.editor', {
      preset: 'custom',
      template: '"C:\\Tools\\editor.CMD" "{file}"',
    });
    const r = await t.tools.launch('editor', { file: 'C:\\a & calc.txt' });
    expect(errorCode(r)).toBe('Unsupported');
    expect(!r.ok && r.error.message.key).toBe('error.settings.tool-batch-file');
    expect(t.launcher.requests).toEqual([]);

    await t.settings.set('tools.editor', { preset: 'custom', template: 'tool.bat "{file}"' });
    expect(errorCode(await t.tools.launch('editor', { file: 'C:\\a.txt' }))).toBe('Unsupported');
    expect(t.launcher.requests).toEqual([]);
  });

  it('batch file names are ordinary programs on other platforms', async () => {
    const t = await make('linux');
    await t.settings.set('tools.editor', { preset: 'custom', template: 'run.cmd "{file}"' });
    value(await t.tools.launch('editor', { file: '/a.txt' }));
    expect(t.launcher.requests.map((q) => q.executable)).toEqual(['run.cmd']);
  });

  it('propagates launcher errors other than NotFound immediately', async () => {
    const t = await make();
    await t.settings.set('tools.diff', { preset: 'meld' });
    t.launcher.failWith = AppError.create({ code: 'Io', message: { key: 'x', fallback: 'boom' } });
    expect(errorCode(await t.tools.launch('diff', { local: '/l', remote: '/r' }))).toBe('Io');
    expect(t.launcher.requests).toHaveLength(1);
  });

  it('is cancellable', async () => {
    const t = await make();
    await t.settings.set('tools.diff', { preset: 'meld' });
    const c = new AbortController();
    c.abort();
    expect(
      errorCode(await t.tools.launch('diff', { local: '/l', remote: '/r' }, { signal: c.signal })),
    ).toBe('Cancelled');
    expect(t.launcher.requests).toEqual([]);
  });

  it('refuses option-like paths', async () => {
    const t = await make();
    await t.settings.set('tools.diff', { preset: 'meld' });
    expect(errorCode(await t.tools.launch('diff', { local: '--help', remote: '/r' }))).toBe(
      'InvalidArgument',
    );
    expect(t.launcher.requests).toEqual([]);
  });
});

describe('custom templates', () => {
  it('launches the custom template of the app scope', async () => {
    const t = await make();
    await t.settings.set('tools.terminal', {
      preset: 'custom',
      template: 'alacritty --working-directory "{repo}"',
    });
    value(await t.tools.launch('terminal', { repo: '/work/my repo' }));
    expect(t.launcher.requests).toEqual([
      {
        executable: 'alacritty',
        args: ['--working-directory', '/work/my repo'],
        cwd: '/work/my repo',
      },
    ]);
  });

  it('a repository override wins over the app selection', async () => {
    const t = await make();
    await t.settings.set('tools.editor', { preset: 'custom', template: 'app-editor "{file}"' });
    await t.settings.set(
      'tools.editor',
      { preset: 'custom', template: 'repo-editor "{file}"' },
      { repo: '/work/a' },
    );
    value(await t.tools.launch('editor', { file: '/work/a/x.ts', repo: '/work/a' }));
    value(await t.tools.launch('editor', { file: '/work/b/x.ts', repo: '/work/b' }));
    expect(t.launcher.requests.map((q) => q.executable)).toEqual(['repo-editor', 'app-editor']);
  });

  it('the profile layer applies', async () => {
    const t = await make();
    t.settings.setProfileLayer({
      'tools.fileManager': { preset: 'custom', template: 'pcmanfm "{repo}"' },
    });
    value(await t.tools.launch('fileManager', { repo: '/r' }));
    expect(t.launcher.requests[0]?.executable).toBe('pcmanfm');
  });

  it('a template cannot run a program chosen by context values', async () => {
    const t = await make();
    const r = await t.settings.setByKey('tools.editor', {
      preset: 'custom',
      template: '{file} --x',
    });
    expect(errorCode(r)).toBe('InvalidArgument');
  });
});

describe('terminal and file manager defaults', () => {
  it('linux tries the terminal candidates in order', async () => {
    const t = await make('linux');
    t.launcher.missing.add('x-terminal-emulator');
    t.launcher.missing.add('gnome-terminal');
    const r = value(await t.tools.launch('terminal', { repo: '/r' }));
    expect(r.command.executable).toBe('konsole');
    expect(r.command.args).toEqual(['--workdir', '/r']);
  });

  it('macOS opens Terminal at the repo, Windows uses wt', async () => {
    const mac = await make('darwin');
    expect(value(await mac.tools.launch('terminal', { repo: '/r' })).command).toEqual({
      executable: 'open',
      args: ['-a', 'Terminal', '/r'],
      cwd: '/r',
    });
    const win = await make('win32', {}, { PATH: 'C:\\Windows' });
    expect(value(await win.tools.launch('terminal', { repo: 'C:\\r' })).command.executable).toBe(
      'wt.exe',
    );
  });

  it('file manager', async () => {
    const t = await make('linux');
    expect(value(await t.tools.launch('fileManager', { repo: '/r' })).command).toEqual({
      executable: 'xdg-open',
      args: ['/r'],
      cwd: '/r',
    });
    expect(errorCode(await t.tools.launch('fileManager', {}))).toBe('InvalidArgument');
  });
});

describe('editor auto detection', () => {
  it('uses the first detected editor with its absolute path', async () => {
    const t = await make('linux', { '/usr/bin/code': '', '/usr/bin/subl': '' });
    const r = value(await t.tools.launch('editor', { file: '/r/a.ts', line: 12, repo: '/r' }));
    expect(r.preset).toBe('vscode');
    expect(r.command).toEqual({
      executable: '/usr/bin/code',
      args: ['--goto', '/r/a.ts:12'],
      cwd: '/r',
    });
  });

  it('falls through to the next detected editor when the first is gone', async () => {
    const t = await make('linux', { '/usr/bin/code': '', '/usr/bin/subl': '' });
    t.launcher.missing.add('/usr/bin/code');
    expect(value(await t.tools.launch('editor', { file: '/a' })).preset).toBe('sublime');
  });

  it('reports NotFound when no editor is installed', async () => {
    const t = await make('linux');
    expect(errorCode(await t.tools.launch('editor', { file: '/a' }))).toBe('NotFound');
  });

  it('a preset choice does not run detection', async () => {
    const t = await make('linux');
    await t.settings.set('tools.editor', { preset: 'zed' });
    value(await t.tools.launch('editor', { file: '/a', line: 2 }));
    expect(t.launcher.requests[0]).toEqual({ executable: 'zed', args: ['/a:2'] });
  });

  it('auto without a detector is an error, not a crash', async () => {
    const h = settingsHarness();
    await h.settings.load();
    const tools = new ExternalToolsService({
      settings: h.settings,
      launcher: new FakeLauncher(),
      env: new FakeEnv(),
      fs: new InMemoryFileSystem(),
    });
    expect(errorCode(await tools.launch('editor', { file: '/a' }))).toBe('InvalidArgument');
  });

  it('propagates cancellation of the detection', async () => {
    const t = await make('linux', { '/usr/bin/code': '' });
    const c = new AbortController();
    c.abort();
    expect(errorCode(await t.tools.launch('editor', { file: '/a' }, { signal: c.signal }))).toBe(
      'Cancelled',
    );
  });
});

describe('resolve', () => {
  it('returns every candidate without starting anything', async () => {
    const t = await make('linux');
    await t.settings.set('tools.terminal', { preset: 'default-terminal' });
    const r = value(await t.tools.resolve('terminal', { repo: '/r' }));
    expect(r.map((c) => c.executable)).toEqual([
      'x-terminal-emulator',
      'gnome-terminal',
      'konsole',
      'xfce4-terminal',
      'xterm',
    ]);
    expect(t.launcher.requests).toEqual([]);
  });

  it('fails on a context that does not fit', async () => {
    const t = await make('linux');
    await t.settings.set('tools.diff', { preset: 'meld' });
    expect(errorCode(await t.tools.resolve('diff', {}))).toBe('InvalidArgument');
  });
});
