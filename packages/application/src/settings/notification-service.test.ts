import * as fc from 'fast-check';
import { describe, expect, it } from 'vitest';

import { secret } from '@git-averse/kernel';

import { settingsHarness } from './__fixtures__/harness.js';
import {
  MAX_TRACKED_NOTIFICATIONS,
  NotificationService,
  type DeliveredNotification,
  type Notification,
  type NotificationEvents,
} from './notification-service.js';

async function make() {
  const h = settingsHarness();
  await h.settings.load();
  const service = new NotificationService({
    settings: h.settings,
    clock: h.clock,
    logger: h.logger,
  });
  const delivered: DeliveredNotification[] = [];
  const suppressed: NotificationEvents['notification.suppressed'][] = [];
  service.events.on('notification.delivered', (d) => delivered.push(d));
  service.events.on('notification.suppressed', (s) => suppressed.push(s));
  return { ...h, service, delivered, suppressed };
}

const n = (over: Partial<Notification> = {}): Notification => ({
  severity: 'info',
  source: 'test',
  message: { key: 'msg.hello', fallback: 'Hello' },
  ...over,
});

describe('delivery and routing', () => {
  it('delivers with the route of the severity and the configured position', async () => {
    const t = await make();
    await t.settings.set('ui.notificationPosition', 'top-left');
    t.service.notify(n());
    t.service.notify(n({ severity: 'error', message: { key: 'e', fallback: 'E' } }));
    expect(t.delivered.map((d) => [d.notification.severity, d.route, d.position])).toEqual([
      ['info', 'toast', 'top-left'],
      ['error', 'both', 'top-left'],
    ]);
    expect(t.delivered.map((d) => d.id)).toEqual([1, 2]);
    expect(t.delivered[0]?.at).toBe(t.clock.now());
  });

  it('route none suppresses with its own reason', async () => {
    const t = await make();
    await t.settings.set('notifications.routes', {
      info: 'none',
      success: 'toast',
      warning: 'toast',
      error: 'both',
    });
    t.service.notify(n());
    expect(t.delivered).toEqual([]);
    expect(t.suppressed.map((s) => s.reason)).toEqual(['route-none']);
  });

  it('honours custom routes', async () => {
    const t = await make();
    await t.settings.set('notifications.routes', {
      info: 'desktop',
      success: 'desktop',
      warning: 'both',
      error: 'toast',
    });
    t.service.notify(n());
    t.service.notify(n({ severity: 'warning' }));
    t.service.notify(n({ severity: 'error' }));
    expect(t.delivered.map((d) => d.route)).toEqual(['desktop', 'both', 'toast']);
  });
});

describe('filters', () => {
  it('disabled drops everything', async () => {
    const t = await make();
    await t.settings.set('notifications.enabled', false);
    t.service.notify(n({ severity: 'error' }));
    expect(t.delivered).toEqual([]);
    expect(t.suppressed[0]?.reason).toBe('disabled');
  });

  it.each([
    ['info', ['info', 'success', 'warning', 'error']],
    ['success', ['success', 'warning', 'error']],
    ['warning', ['warning', 'error']],
    ['error', ['error']],
  ] as const)('minSeverity %s', async (min, expected) => {
    const t = await make();
    await t.settings.set('notifications.minSeverity', min);
    for (const severity of ['info', 'success', 'warning', 'error'] as const) {
      t.service.notify(n({ severity, message: { key: severity, fallback: severity } }));
    }
    expect(t.delivered.map((d) => d.notification.severity)).toEqual(expected);
    expect(t.suppressed.every((s) => s.reason === 'below-minimum')).toBe(true);
  });

  it('muted sources are dropped', async () => {
    const t = await make();
    await t.settings.set('notifications.mutedSources', ['noisy']);
    t.service.notify(n({ source: 'noisy' }));
    t.service.notify(n({ source: 'other' }));
    expect(t.delivered.map((d) => d.notification.source)).toEqual(['other']);
    expect(t.suppressed[0]?.reason).toBe('muted-source');
  });

  it('settings changes apply to the next notification', async () => {
    const t = await make();
    t.service.notify(n());
    await t.settings.set('notifications.enabled', false);
    t.service.notify(n({ message: { key: 'other', fallback: 'x' } }));
    await t.settings.set('notifications.enabled', true);
    t.service.notify(n({ message: { key: 'third', fallback: 'x' } }));
    expect(t.delivered).toHaveLength(2);
  });

  it('the profile layer can mute notifications', async () => {
    const t = await make();
    t.settings.setProfileLayer({ 'notifications.enabled': false });
    t.service.notify(n());
    expect(t.delivered).toEqual([]);
  });
});

describe('de-duplication', () => {
  it('suppresses equal notifications inside the window and counts them', async () => {
    const t = await make();
    t.service.notify(n());
    await t.clock.advance(1000);
    t.service.notify(n());
    t.service.notify(n());
    expect(t.delivered).toHaveLength(1);
    expect(t.suppressed.map((s) => [s.reason, s.repeats])).toEqual([
      ['duplicate', 1],
      ['duplicate', 2],
    ]);
  });

  it('delivers again after the window and reports the suppressed repeats', async () => {
    const t = await make();
    t.service.notify(n());
    t.service.notify(n());
    t.service.notify(n());
    await t.clock.advance(5000);
    t.service.notify(n());
    expect(t.delivered.map((d) => d.suppressedRepeats)).toEqual([0, 2]);
    await t.clock.advance(5000);
    t.service.notify(n());
    expect(t.delivered.map((d) => d.suppressedRepeats)).toEqual([0, 2, 0]);
  });

  it('the window starts at the delivery, not at the last duplicate', async () => {
    const t = await make();
    t.service.notify(n());
    for (let i = 0; i < 5; i++) {
      await t.clock.advance(1200);
      t.service.notify(n());
    }
    expect(t.delivered).toHaveLength(2);
  });

  it('different severity, source, message or params are not duplicates', async () => {
    const t = await make();
    t.service.notify(n());
    t.service.notify(n({ severity: 'warning' }));
    t.service.notify(n({ source: 'other' }));
    t.service.notify(
      n({ message: { key: 'msg.hello', fallback: 'Hello', params: { name: 'a' } } }),
    );
    t.service.notify(
      n({ message: { key: 'msg.hello', fallback: 'Hello', params: { name: 'b' } } }),
    );
    expect(t.delivered).toHaveLength(5);
  });

  it('an explicit dedupeKey groups different messages', async () => {
    const t = await make();
    t.service.notify(n({ dedupeKey: 'push:/repo', message: { key: 'a', fallback: 'a' } }));
    t.service.notify(n({ dedupeKey: 'push:/repo', message: { key: 'b', fallback: 'b' } }));
    t.service.notify(n({ dedupeKey: 'push:/other' }));
    expect(t.delivered).toHaveLength(2);
  });

  it('window 0 disables de-duplication', async () => {
    const t = await make();
    await t.settings.set('notifications.dedupeWindowMs', 0);
    t.service.notify(n());
    t.service.notify(n());
    expect(t.delivered).toHaveLength(2);
  });

  it('a notification suppressed by a filter does not start a window', async () => {
    const t = await make();
    await t.settings.set('notifications.minSeverity', 'error');
    t.service.notify(n());
    await t.settings.set('notifications.minSeverity', 'info');
    t.service.notify(n());
    expect(t.delivered).toHaveLength(1);
  });

  it('a route-none notification still counts for the window (no flood after re-enabling)', async () => {
    const t = await make();
    await t.settings.set('notifications.routes', {
      info: 'none',
      success: 'toast',
      warning: 'toast',
      error: 'both',
    });
    t.service.notify(n());
    t.service.notify(n());
    expect(t.suppressed.map((s) => s.reason)).toEqual(['route-none', 'duplicate']);
  });

  it('reset forgets the state', async () => {
    const t = await make();
    t.service.notify(n());
    t.service.reset();
    t.service.notify(n());
    expect(t.delivered).toHaveLength(2);
  });

  it('keeps bounded state under a flood of distinct notifications', async () => {
    const t = await make();
    for (let i = 0; i < MAX_TRACKED_NOTIFICATIONS * 3; i++) {
      t.service.notify(n({ dedupeKey: `k${String(i)}` }));
    }
    expect(t.delivered).toHaveLength(MAX_TRACKED_NOTIFICATIONS * 3);
    // The oldest keys were forgotten, so an old key is delivered again; a recent one is not.
    t.service.notify(n({ dedupeKey: 'k0' }));
    t.service.notify(n({ dedupeKey: `k${String(MAX_TRACKED_NOTIFICATIONS * 3 - 1)}` }));
    expect(t.delivered).toHaveLength(MAX_TRACKED_NOTIFICATIONS * 3 + 1);
  });

  it('expired entries are pruned', async () => {
    const t = await make();
    for (let i = 0; i < 50; i++) t.service.notify(n({ dedupeKey: `k${String(i)}` }));
    await t.clock.advance(10_000);
    t.service.notify(n({ dedupeKey: 'fresh' }));
    t.service.notify(n({ dedupeKey: 'k3' }));
    expect(t.delivered).toHaveLength(52);
  });
});

describe('safety', () => {
  it('redacts secrets in messages and data before listeners see them', async () => {
    const t = await make();
    const token = secret('ghp_FAKE_TOKEN_0123456789');
    t.service.notify(
      n({
        message: {
          key: 'x',
          fallback: `Push failed for ${token}`,
          params: { remote: `https://user:${token}@example.org/r.git` },
        },
        data: { password: 'hunter2', url: `https://u:p4ss@host/x`, nested: { token } },
      }),
    );
    const text = JSON.stringify(t.delivered);
    expect(text).not.toContain('ghp_FAKE_TOKEN_0123456789');
    expect(text).not.toContain('hunter2');
    expect(text).not.toContain('p4ss');
    expect(t.delivered).toHaveLength(1);
  });

  it('never throws, even when a listener does, and keeps working', async () => {
    const t = await make();
    t.service.events.on('notification.delivered', () => {
      throw new Error('boom');
    });
    expect(() => {
      t.service.notify(n());
    }).not.toThrow();
    t.service.notify(n({ message: { key: 'again', fallback: 'x' } }));
    expect(t.logger.find(/listener threw/)).toHaveLength(2);
  });

  it('handles huge and unicode messages', async () => {
    const t = await make();
    t.service.notify(n({ message: { key: 'k', fallback: '日本語 \u{1F600} '.repeat(50_000) } }));
    expect(t.delivered).toHaveLength(1);
  });

  it('is a pure decision: every notification ends up delivered or suppressed exactly once', async () => {
    await fc.assert(
      fc.asyncProperty(
        fc.array(
          fc.record({
            severity: fc.constantFrom('info', 'success', 'warning', 'error'),
            key: fc.constantFrom('a', 'b', 'c'),
            advance: fc.integer({ min: 0, max: 3000 }),
          }),
          { maxLength: 40 },
        ),
        async (items) => {
          const t = await make();
          for (const i of items) {
            await t.clock.advance(i.advance);
            t.service.notify(n({ severity: i.severity, message: { key: i.key, fallback: i.key } }));
          }
          expect(t.delivered.length + t.suppressed.length).toBe(items.length);
          const ids = t.delivered.map((d) => d.id);
          expect(ids).toEqual([...ids].sort((a, b) => a - b));
        },
      ),
      { numRuns: 30 },
    );
  });
});
