import { describe, expect, it } from 'vitest';

import { FakeEnv } from '@git-averse/testing';

import { selectShell } from './shell.js';

describe('selectShell', () => {
  it('linux: $SHELL when absolute, else /bin/bash', () => {
    expect(
      selectShell(new FakeEnv({ platform: 'linux', vars: { SHELL: '/usr/bin/fish' } })),
    ).toEqual({
      executable: '/usr/bin/fish',
      args: [],
    });
    expect(selectShell(new FakeEnv({ platform: 'linux' })).executable).toBe('/bin/bash');
  });

  it('darwin: $SHELL or /bin/zsh', () => {
    expect(selectShell(new FakeEnv({ platform: 'darwin' })).executable).toBe('/bin/zsh');
    expect(
      selectShell(new FakeEnv({ platform: 'darwin', vars: { SHELL: '/bin/bash' } })).executable,
    ).toBe('/bin/bash');
  });

  it('win32: COMSPEC (any case) when absolute, else powershell.exe', () => {
    const e = new FakeEnv({
      platform: 'win32',
      vars: { ComSpec: 'C:\\Windows\\System32\\cmd.exe' },
    });
    expect(selectShell(e).executable).toBe('C:\\Windows\\System32\\cmd.exe');
    expect(selectShell(new FakeEnv({ platform: 'win32' })).executable).toBe('powershell.exe');
  });

  it.each(['', 'bash', './sh', 'relative/zsh', '/bin/sh\0evil'])(
    'ignores an unusable $SHELL (%j)',
    (v) => {
      expect(selectShell(new FakeEnv({ platform: 'linux', vars: { SHELL: v } })).executable).toBe(
        '/bin/bash',
      );
    },
  );

  it('does not accept a POSIX path as COMSPEC on win32', () => {
    expect(
      selectShell(new FakeEnv({ platform: 'win32', vars: { COMSPEC: '/bin/sh' } })).executable,
    ).toBe('powershell.exe');
  });
});
