import { describe, expect, it } from 'vitest';

import * as barrel from '../index.js';

import * as settings from './index.js';

describe('module barrel', () => {
  it('exports the services of the plan', () => {
    for (const name of [
      'SettingsService',
      'ProfileService',
      'ExternalToolsService',
      'EditorDetector',
      'NotificationService',
    ]) {
      expect(typeof (settings as Record<string, unknown>)[name]).toBe('function');
    }
  });

  it('is re-exported by the package barrel without name clashes', () => {
    for (const name of Object.keys(settings)) {
      expect((barrel as Record<string, unknown>)[name], name).toBe(
        (settings as Record<string, unknown>)[name],
      );
    }
  });
});
