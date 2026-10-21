import { describe, expect, it } from 'vitest';

import * as app from '../index.js';

import * as integrations from './index.js';

describe('integrations barrel', () => {
  it('exports the public services and helpers, also through the package barrel', () => {
    const names = [
      'ProviderRegistry',
      'AccountService',
      'RemoteMatcher',
      'OAuthService',
      'PullRequestService',
      'IssueService',
      'BranchFromIssue',
      'DefaultTrackerService',
      'PrDecorationProvider',
      'PrDecorationLoader',
      'CircuitBreaker',
      'withCircuitBreaker',
      'createIntegrationServices',
      'remotePortRefFetcher',
      'parseRemoteUrl',
      'renderBranchName',
      'matchAccount',
      'createPkce',
    ] as const;
    for (const n of names) {
      expect(typeof integrations[n]).toBe('function');
      expect(app[n]).toBe(integrations[n]);
    }
    expect(integrations.defaultBranchTemplate).toBe('{type}/{number}-{title}');
    expect(integrations.accountsDocumentName).toBe('integrations/accounts');
    expect(integrations.trackersDocumentName).toBe('integrations/trackers');
  });
});
