import { spawnSync } from 'node:child_process';
import { stat, readFile } from 'node:fs/promises';
import { tmpdir } from 'node:os';

import { describe, expect, it } from 'vitest';

import { PASSPHRASE_VARIABLE, askpassScriptText, createTempAskpass } from './index.js';

describe('askpassScriptText', () => {
  it('POSIX: a sh script printing the variable, never the value', () => {
    const t = askpassScriptText('linux');
    expect(t.startsWith('#!/bin/sh\n')).toBe(true);
    expect(t).toContain(`"$${PASSPHRASE_VARIABLE}"`);
  });

  it('Windows: a batch file with delayed expansion and CRLF', () => {
    const t = askpassScriptText('win32');
    expect(t).toContain('enabledelayedexpansion');
    expect(t).toContain(`!${PASSPHRASE_VARIABLE}!`);
    expect(t).toContain('\r\n');
  });
});

describe.skipIf(process.platform === 'win32')('createTempAskpass (real files)', () => {
  it('creates an executable, private script that prints the passphrase and is removed on dispose', async () => {
    const r = await createTempAskpass(tmpdir(), process.platform);
    if (!r.ok) throw new Error('expected Ok');
    const st = await stat(r.value.path);
    expect(st.mode & 0o777).toBe(0o700);
    expect(await readFile(r.value.path, 'utf8')).not.toContain('secret');
    const run = spawnSync(r.value.path, ['Enter passphrase:'], {
      env: { [PASSPHRASE_VARIABLE]: 'pa\'ss "wo$rd`\\!%*' },
      encoding: 'utf8',
    });
    expect(run.stdout).toBe('pa\'ss "wo$rd`\\!%*\n');
    await r.value.dispose();
    await expect(stat(r.value.path)).rejects.toThrow();
    await r.value.dispose();
  });

  it('keeps the directory private (0700)', async () => {
    const r = await createTempAskpass(tmpdir(), process.platform);
    if (!r.ok) throw new Error('expected Ok');
    const dir = r.value.path.replace(/\/[^/]+$/, '');
    expect((await stat(dir)).mode & 0o777).toBe(0o700);
    await r.value.dispose();
  });

  it('fails with Io when the temp directory is unusable', async () => {
    const r = await createTempAskpass('/definitely/not/a/dir', 'linux');
    expect(!r.ok && r.error.code).toBe('Io');
  });
});
