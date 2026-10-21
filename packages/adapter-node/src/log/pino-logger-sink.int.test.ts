import { readFile, readdir, writeFile } from 'node:fs/promises';
import { join } from 'node:path';

import { afterEach, beforeEach, describe, expect, it } from 'vitest';

import { createLogger } from '@git-averse/kernel';

import { makeTempDir } from '../__fixtures__/helpers.js';

import { PinoLoggerSink } from './sinks.js';

describe('PinoLoggerSink', () => {
  let tmp: { readonly path: string; dispose(): Promise<void> };
  beforeEach(async () => {
    tmp = await makeTempDir();
  });
  afterEach(async () => {
    await tmp.dispose();
  });

  async function lines(file: string): Promise<Record<string, unknown>[]> {
    const content = await readFile(file, 'utf8');
    return content
      .split('\n')
      .filter((l) => l !== '')
      .map((l) => JSON.parse(l) as Record<string, unknown>); // pino writes JSON objects
  }

  it('writes every record to the file once dispose resolves (async destination)', async () => {
    const file = join(tmp.path, 'logs dir', 'core.log');
    const sink = new PinoLoggerSink({ file, level: 'debug' });
    const logger = createLogger([sink], 'trace', { clock: { now: () => 42 } }).child({
      repoId: 'r1',
    });
    for (let i = 0; i < 5000; i++) logger.info('record', { i });
    logger.trace('below the sink level');
    logger.warn('token ghp_aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa in https://u:secret@host/x');
    await sink.dispose();
    await sink.dispose();
    const out = await lines(file);
    expect(out).toHaveLength(5001);
    expect(out[0]).toMatchObject({ level: 30, msg: 'record', i: 0, repoId: 'r1', t: 42 });
    expect(out[4999]).toMatchObject({ i: 4999 });
    const last = JSON.stringify(out[5000]);
    expect(last).not.toContain('secret');
    expect(out[5000]).toMatchObject({ level: 40 });
    // Writes after dispose are dropped and flush still resolves.
    logger.error('late');
    await sink.flush();
    expect(await lines(file)).toHaveLength(5001);
  });

  it('flush makes buffered records visible without closing the file', async () => {
    const file = join(tmp.path, 'flush.log');
    const sink = new PinoLoggerSink({ file, level: 'info' });
    sink.write({ level: 'info', msg: 'one', fields: {} });
    await sink.flush();
    expect(await lines(file)).toHaveLength(1);
    sink.write({ level: 'error', msg: 'two', fields: { code: 'Io' } });
    await sink.flush();
    const out = await lines(file);
    expect(out[1]).toMatchObject({ level: 50, msg: 'two', code: 'Io' });
    await sink.dispose();
  });

  it('drops records and still resolves flush and dispose when the log file cannot be created', async () => {
    // The parent of the log directory is a regular file, so neither mkdir nor open can succeed.
    await writeFile(join(tmp.path, 'file'), '');
    const sink = new PinoLoggerSink({
      file: join(tmp.path, 'file', 'logs', 'core.log'),
      level: 'info',
    });
    const logger = createLogger([sink], 'info');
    for (let i = 0; i < 20_000; i++) logger.info('x'.repeat(200), { i });
    await sink.flush();
    for (let i = 0; i < 1000; i++) logger.error('after the failure');
    await sink.dispose();
    await sink.flush();
    expect(await readdir(tmp.path)).toEqual(['file']);
  }, 5000);

  it('silent level writes nothing; stderr destination flushes without closing stderr', async () => {
    const file = join(tmp.path, 'silent.log');
    const silent = new PinoLoggerSink({ file, level: 'silent' });
    silent.write({ level: 'error', msg: 'x', fields: {} });
    await silent.dispose();
    expect(await readFile(file, 'utf8')).toBe('');
    const stderrSink = new PinoLoggerSink({ level: 'error' });
    await stderrSink.flush();
    await stderrSink.dispose();
    expect(process.stderr.writable).toBe(true);
  });
});
