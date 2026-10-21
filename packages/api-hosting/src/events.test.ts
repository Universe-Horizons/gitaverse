/** Unit tests of the event bridge: payload mapping, redaction, and release. */
import { describe, expect, it } from 'vitest';

import type { AccountEvents, CircuitEvents, OAuthEvents } from '@git-averse/application';
import { EventBus } from '@git-averse/kernel';

import { bridgeEvents, type HostingApiServices } from './methods.js';

function setup() {
  const accounts = { events: new EventBus<AccountEvents>() };
  const oauth = { events: new EventBus<OAuthEvents>() };
  const registry = {
    events: new EventBus<CircuitEvents & { 'provider.registered': { id: string } }>(),
  };
  const sent: { event: string; payload: unknown; scope: unknown }[] = [];
  const release = bridgeEvents(
    { accounts, oauth, registry } as unknown as Pick<
      HostingApiServices,
      'accounts' | 'oauth' | 'registry'
    >,
    {
      emit: (event, payload, scope) => {
        sent.push({ event, payload, scope });
      },
    },
  );
  return { accounts, oauth, registry, sent, release };
}

const account = {
  id: 'a',
  providerId: 'p',
  host: 'h',
  login: 'l',
  auth: 'pat' as const,
  scopes: [],
  owners: [],
  isDefault: true,
  addedAt: 1,
};

describe('bridgeEvents', () => {
  it('forwards every account, OAuth and circuit event unscoped, mapped through the DTOs', () => {
    const s = setup();
    s.accounts.events.emit('account.connected', { account });
    s.accounts.events.emit('account.updated', {
      account: { ...account, avatarUrl: 'https://u:pw-secret-9@h/a' },
    });
    s.accounts.events.emit('account.disconnected', { id: 'a', providerId: 'p', host: 'h' });
    s.oauth.events.emit('oauth.started', {
      info: {
        kind: 'device',
        flowId: 'f',
        providerId: 'p',
        host: 'h',
        userCode: 'U',
        verificationUri: 'https://h/d',
        expiresAt: 1,
      },
    });
    s.oauth.events.emit('oauth.completed', { flowId: 'f', accountId: 'a' });
    s.oauth.events.emit('oauth.failed', { flowId: 'f', code: 'AuthFailed', reason: 'denied' });
    s.oauth.events.emit('oauth.failed', { flowId: 'g', code: 'Cancelled' });
    s.registry.events.emit('circuit.opened', { name: 'n', retryAt: 5, reason: 'rate' });
    s.registry.events.emit('circuit.halfOpened', { name: 'n' });
    s.registry.events.emit('circuit.closed', { name: 'n' });
    s.registry.events.emit('provider.registered', { id: 'x' });
    expect(s.sent.map((e) => e.event)).toEqual([
      'account.connected',
      'account.updated',
      'account.disconnected',
      'oauth.started',
      'oauth.completed',
      'oauth.failed',
      'oauth.failed',
      'circuit.opened',
      'circuit.halfOpened',
      'circuit.closed',
    ]);
    expect(s.sent.every((e) => e.scope === undefined)).toBe(true);
    expect(s.sent[5]?.payload).toEqual({ flowId: 'f', code: 'AuthFailed', reason: 'denied' });
    expect(s.sent[6]?.payload).toEqual({ flowId: 'g', code: 'Cancelled' });
    expect(s.sent[6]?.payload).not.toHaveProperty('reason');
    expect(JSON.stringify(s.sent)).not.toContain('pw-secret-9');
    expect(s.sent[7]?.payload).toEqual({ name: 'n', retryAt: 5, reason: 'rate' });
  });

  it('release stops forwarding and is idempotent', () => {
    const s = setup();
    s.release.release();
    s.release.release();
    s.accounts.events.emit('account.connected', { account });
    s.oauth.events.emit('oauth.completed', { flowId: 'f', accountId: 'a' });
    s.registry.events.emit('circuit.closed', { name: 'n' });
    expect(s.sent).toEqual([]);
  });
});
