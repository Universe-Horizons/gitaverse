import { describe, expect, it } from 'vitest';

import {
  AppStateService,
  appStateKeys,
  appStateSchemas,
  documentNames,
  migrateDocument,
  migrations,
} from './index.js';

describe('appstate module barrel', () => {
  it('exposes the public surface of the plan (service, schemas, migrations)', () => {
    expect(typeof AppStateService).toBe('function');
    expect(Object.keys(appStateSchemas).sort()).toEqual([...appStateKeys].sort());
    expect(Object.keys(documentNames).sort()).toEqual([...appStateKeys].sort());
    expect(migrations.length).toBeGreaterThan(0);
    expect(Object.isFrozen(migrations)).toBe(true);
    expect(migrateDocument('recents', []).ok).toBe(true);
  });
});
