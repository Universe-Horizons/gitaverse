import { afterEach, describe, expect, it } from 'vitest';

import { worldHarness, type WorldHarness } from './__fixtures__/world.js';
import { ProxyService, isValidProxyUrl, validateProxySettings } from './proxy-service.js';

describe('isValidProxyUrl', () => {
  it.each([
    'http://proxy.test',
    'http://proxy.test:3128',
    'https://proxy.example.com:443/',
    'socks5://127.0.0.1:1080',
    'socks5h://proxy.test:1080',
    'socks4a://p.test:1',
    'http://[::1]:8080',
    'http://proxy-1.corp.test:65535',
  ])('accepts %s', (url) => {
    expect(isValidProxyUrl(url)).toBe(true);
  });

  it.each([
    'http://user:fake-pass@proxy.test:3128',
    'http://user@proxy.test',
    'ftp://proxy.test',
    'proxy.test:3128',
    'http://proxy.test:0',
    'http://proxy.test:65536',
    'http://proxy.test:99999',
    'http://proxy.test/path',
    'http://proxy.test?q=1',
    'http://pro xy.test',
    'http://proxy.test\n',
    '-http://proxy.test',
    '',
  ])('refuses %j', (url) => {
    expect(isValidProxyUrl(url)).toBe(false);
  });
});

describe('validateProxySettings', () => {
  it('accepts a complete setting', () => {
    expect(
      validateProxySettings({
        url: 'http://proxy.test:3128',
        noProxy: 'localhost,127.0.0.1,.corp.test',
        caInfo: '/etc/ssl/corp.pem',
      }).ok,
    ).toBe(true);
    expect(validateProxySettings({ caInfo: 'C:\\certs\\corp.pem' }).ok).toBe(true);
    expect(validateProxySettings({ caInfo: '\\\\server\\share\\ca.pem' }).ok).toBe(true);
  });

  it.each([
    [{ url: 'http://u:p@proxy.test' }, 'url'],
    [{ noProxy: 'a;rm -rf /' }, 'noProxy'],
    [{ caInfo: 'relative/ca.pem' }, 'caInfo'],
    [{ caInfo: '/etc/ca\u0000.pem' }, 'caInfo'],
    [{ caInfo: '' }, 'caInfo'],
  ])('refuses %j (%s)', (s, what) => {
    const r = validateProxySettings(s);
    expect(r.ok).toBe(false);
    if (!r.ok) {
      expect(r.error.code).toBe('InvalidArgument');
      expect(r.error.details['what']).toBe(what);
    }
  });
});

describe('ProxyService', () => {
  let h: WorldHarness | undefined;
  afterEach(async () => {
    await h?.dispose();
    h = undefined;
  });

  it('configure sets, replaces and clears the per-command settings', () => {
    const p = new ProxyService();
    expect(p.current()).toBeUndefined();
    expect(p.configure({ url: 'http://proxy.test:3128' }).ok).toBe(true);
    expect(p.current()).toEqual({ url: 'http://proxy.test:3128' });
    expect(p.configure({ url: 'http://u:p@x.test' }).ok).toBe(false);
    expect(p.current()).toEqual({ url: 'http://proxy.test:3128' });
    expect(p.configure({}).ok).toBe(true);
    expect(p.current()).toBeUndefined();
    p.configure({ caInfo: '/ca.pem' });
    expect(p.configure(null).ok).toBe(true);
    expect(p.current()).toBeUndefined();
  });

  it('reads and writes http.proxy and http.sslCAInfo under the write lock', async () => {
    h = await worldHarness();
    const p = new ProxyService();
    expect(await p.read(h.session)).toEqual({ ok: true, value: { proxy: null, caInfo: null } });
    const writes: unknown[] = [];
    h.session.lock.events.on('writeStart', (e) => writes.push(e));
    const w = await p.write(
      h.session,
      { proxy: 'http://proxy.test:3128', caInfo: '/etc/ssl/corp.pem' },
      'global',
    );
    expect(w.ok).toBe(true);
    expect(writes).toEqual([{ touches: ['config'] }]);
    expect(await p.read(h.session)).toEqual({
      ok: true,
      value: { proxy: 'http://proxy.test:3128', caInfo: '/etc/ssl/corp.pem' },
    });
    expect((await p.write(h.session, { proxy: null }, 'local')).ok).toBe(true);
    expect(h.world.getConfig('http.proxy')).toBeNull();
    expect(h.world.getConfig('http.sslCAInfo')).toBe('/etc/ssl/corp.pem');
  });

  it('refuses invalid values without writing anything', async () => {
    h = await worldHarness();
    const p = new ProxyService();
    for (const change of [{ proxy: 'http://u:fake@p.test' }, { caInfo: 'rel.pem' }]) {
      const r = await p.write(h.session, change, 'local');
      expect(r.ok).toBe(false);
    }
    expect(h.world.config.filter((e) => e.key.startsWith('http.'))).toEqual([]);
  });

  it('reports config failures', async () => {
    h = await worldHarness();
    const p = new ProxyService();
    h.world.failNext('config.get', 'Io');
    expect((await p.read(h.session)).ok).toBe(false);
    h.world.failNext('config.get', 'Io');
    h.world.failNext('config.get', 'Io');
    const r = await p.read(h.session);
    expect(r.ok).toBe(false);
    h.world.failNext('config.set', 'Io');
    expect((await p.write(h.session, { proxy: 'http://p.test' }, 'local')).ok).toBe(false);
  });

  it('second read failure is reported too', async () => {
    h = await worldHarness();
    const p = new ProxyService();
    // First get succeeds, second fails.
    const get = h.world.engine.config.get.bind(h.world.engine.config);
    let n = 0;
    Object.assign(h.world.engine.config, {
      get: (...args: Parameters<typeof get>) => {
        n++;
        if (n === 2) h?.world.failNext('config.get', 'Io');
        return get(...args);
      },
    });
    expect((await p.read(h.session)).ok).toBe(false);
  });
});
