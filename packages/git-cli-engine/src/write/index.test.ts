import { describe, expect, it } from 'vitest';

import * as barrel from './index.js';

describe('write barrel', () => {
  it('exports only createGitCliWriteEngine at runtime', () => {
    expect(Object.keys(barrel)).toEqual(['createGitCliWriteEngine']);
    expect(typeof barrel.createGitCliWriteEngine).toBe('function');
  });
});
