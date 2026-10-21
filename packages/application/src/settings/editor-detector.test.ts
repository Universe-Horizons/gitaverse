import { describe, expect, it } from 'vitest';

import { FakeEnv, InMemoryFileSystem } from '@git-averse/testing';

import { EditorDetector } from './editor-detector.js';

function setup(
  platform: 'linux' | 'darwin' | 'win32',
  files: Record<string, string>,
  vars: Record<string, string> = {},
) {
  const fs = new InMemoryFileSystem({ windows: platform === 'win32' });
  fs.seed(files);
  const env = new FakeEnv({ platform, vars });
  return { fs, env, detector: new EditorDetector({ fs, env }) };
}
const ids = async (d: EditorDetector) => {
  const r = await d.detect();
  if (!r.ok) throw new Error('detect failed');
  return r.value;
};

describe('linux', () => {
  it('finds editors on PATH in preset order, once each', async () => {
    const t = setup(
      'linux',
      {
        '/usr/local/bin/subl': '',
        '/usr/bin/code': '',
        '/usr/local/bin/code': '',
        '/opt/x/zed': '',
      },
      { PATH: '/usr/local/bin:/usr/bin:/opt/x' },
    );
    const found = await ids(t.detector);
    expect(found.map((e) => [e.id, e.executable, e.source])).toEqual([
      ['vscode', '/usr/local/bin/code', 'path'],
      ['sublime', '/usr/local/bin/subl', 'path'],
      ['zed', '/opt/x/zed', 'path'],
    ]);
    expect(found[0]?.name).toBe('Visual Studio Code');
    expect(found[0]?.args).toEqual(['--goto', '{file}:{line}']);
  });

  it('PATH hits are preferred over known locations', async () => {
    const t = setup(
      'linux',
      { '/home/test/bin/code': '', '/snap/bin/code': '' },
      { PATH: '/home/test/bin' },
    );
    expect((await ids(t.detector))[0]).toMatchObject({
      executable: '/home/test/bin/code',
      source: 'path',
    });
  });

  it('falls back to known locations when not on PATH', async () => {
    const t = setup(
      'linux',
      { '/snap/bin/code': '', '/home/test/.local/bin/zed': '' },
      { PATH: '/nonexistent' },
    );
    const found = await ids(t.detector);
    expect(found.map((e) => [e.id, e.executable, e.source])).toEqual([
      ['vscode', '/snap/bin/code', 'known-location'],
      ['zed', '/home/test/.local/bin/zed', 'known-location'],
    ]);
  });

  it('ignores directories and unreadable PATH entries, handles an unset PATH', async () => {
    const t = setup('linux', { '/usr/bin/other': '' });
    t.fs.seedDir('/usr/bin/code');
    expect(await ids(t.detector)).toEqual([]);
    const t2 = setup('linux', {}, { PATH: '::/does/not/exist::' });
    expect(await ids(t2.detector)).toEqual([]);
  });

  it('does not offer editors for other platforms', async () => {
    const t = setup(
      'linux',
      { '/usr/local/bin/mate': '', '/usr/bin/notepad++.exe': '' },
      { PATH: '/usr/local/bin:/usr/bin' },
    );
    expect(await ids(t.detector)).toEqual([]);
  });

  it('finds linux-only editors', async () => {
    const t = setup('linux', { '/usr/bin/kate': '', '/usr/bin/gedit': '' }, { PATH: '/usr/bin' });
    expect((await ids(t.detector)).map((e) => e.id)).toEqual(['kate', 'gedit']);
  });
});

describe('macOS', () => {
  it('finds the app bundle binary and Homebrew links', async () => {
    const t = setup(
      'darwin',
      {
        '/Applications/Visual Studio Code.app/Contents/Resources/app/bin/code': '',
        '/opt/homebrew/bin/mate': '',
        '/Applications/Sublime Text.app/Contents/SharedSupport/bin/subl': '',
      },
      { PATH: '/usr/bin' },
    );
    const found = await ids(t.detector);
    expect(found.map((e) => e.id)).toEqual(['vscode', 'sublime', 'textmate']);
    expect(found.every((e) => e.source === 'known-location')).toBe(true);
  });

  it('prefers PATH', async () => {
    const t = setup(
      'darwin',
      { '/usr/local/bin/code': '', '/opt/homebrew/bin/code': '' },
      { PATH: '/opt/homebrew/bin:/usr/local/bin' },
    );
    expect((await ids(t.detector))[0]?.executable).toBe('/opt/homebrew/bin/code');
  });
});

describe('Windows', () => {
  it('searches PATH with PATHEXT, case-insensitively, with quoted entries', async () => {
    const t = setup(
      'win32',
      { 'C:\\Tools\\code.EXE': '', 'C:\\Program Files\\Sub Lime\\subl.exe': '' },
      {
        Path: 'C:\\Windows;"C:\\Program Files\\Sub Lime";C:\\Tools',
        PATHEXT: '.COM;.EXE;.BAT;.CMD',
      },
    );
    const found = await ids(t.detector);
    expect(found.map((e) => [e.id, e.executable.toLowerCase()])).toEqual([
      ['vscode', 'c:\\tools\\code.exe'],
      ['sublime', 'c:\\program files\\sub lime\\subl.exe'],
    ]);
  });

  it('never offers batch files (.cmd, .bat), even when PATHEXT lists them', async () => {
    const t = setup(
      'win32',
      {
        'C:\\Tools\\code.cmd': '',
        'C:\\Tools\\codium.bat': '',
        'C:\\Users\\test\\AppData\\Local\\Programs\\Microsoft VS Code\\bin\\code.cmd': '',
      },
      {
        PATH: 'C:\\Tools',
        PATHEXT: '.CMD;.BAT',
        LOCALAPPDATA: 'C:\\Users\\test\\AppData\\Local',
      },
    );
    expect(await ids(t.detector)).toEqual([]);
  });

  it('uses default extensions when PATHEXT is missing', async () => {
    const t = setup('win32', { 'C:\\T\\codium.exe': '' }, { PATH: 'C:\\T' });
    expect((await ids(t.detector)).map((e) => e.id)).toEqual(['vscodium']);
  });

  it('checks absolute install locations from the templates and expands environment variables', async () => {
    const t = setup(
      'win32',
      {
        'C:\\Program Files\\Notepad++\\notepad++.exe': '',
        'C:\\Users\\test\\AppData\\Local\\Programs\\Microsoft VS Code\\Code.exe': '',
        'C:\\Program Files\\Sublime Text\\subl.exe': '',
      },
      {
        PATH: 'C:\\Windows',
        LOCALAPPDATA: 'C:\\Users\\test\\AppData\\Local',
        ProgramFiles: 'C:\\Program Files',
      },
    );
    const found = await ids(t.detector);
    expect(found.map((e) => e.id)).toEqual(['vscode', 'sublime', 'notepad-plus-plus']);
  });

  it('skips known locations whose variables are not set', async () => {
    const t = setup(
      'win32',
      { 'C:\\Users\\test\\AppData\\Local\\Programs\\Microsoft VS Code\\Code.exe': '' },
      { PATH: 'C:\\Windows' },
    );
    expect(await ids(t.detector)).toEqual([]);
  });

  it('does not treat a macOS path as present', async () => {
    const t = setup('win32', {}, { PATH: 'C:\\Windows' });
    expect(await ids(t.detector)).toEqual([]);
  });
});

describe('robustness', () => {
  it('is cancellable', async () => {
    const t = setup('linux', { '/usr/bin/code': '' }, { PATH: '/usr/bin' });
    const c = new AbortController();
    c.abort();
    const r = await t.detector.detect({ signal: c.signal });
    expect(!r.ok && r.error.code).toBe('Cancelled');
  });

  it('can be cancelled while scanning PATH', async () => {
    const t = setup(
      'linux',
      {},
      { PATH: Array.from({ length: 50 }, (_, i) => `/d${String(i)}`).join(':') },
    );
    const c = new AbortController();
    const original = t.fs.stat.bind(t.fs);
    let calls = 0;
    t.fs.stat = async (p, o) => {
      if (++calls === 5) c.abort();
      return original(p, o);
    };
    const r = await t.detector.detect({ signal: c.signal });
    expect(!r.ok && r.error.code).toBe('Cancelled');
  });

  it('treats file system errors as "not installed there"', async () => {
    const t = setup('linux', { '/usr/bin/code': '' }, { PATH: '/usr/bin' });
    t.fs.failNext('stat', 'Io');
    const found = await ids(t.detector);
    expect(found.map((e) => e.id)).toContain('vscode');
  });

  it('handles a huge PATH', async () => {
    const dirs = Array.from({ length: 2000 }, (_, i) => `/bin${String(i)}`);
    const t = setup('linux', { '/bin1999/zed': '' }, { PATH: dirs.join(':') });
    expect((await ids(t.detector)).map((e) => e.id)).toEqual(['zed']);
  });
});
