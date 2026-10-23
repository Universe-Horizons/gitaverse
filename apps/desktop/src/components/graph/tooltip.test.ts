import { describe, expect, it } from 'vitest';

import { tooltipPosition } from './Universe';

const star = { id: 'x', left: 500, right: 532, top: 200, bottom: 232 };

describe('tooltipPosition', () => {
  it('sits to the right of the star, vertically centred', () => {
    expect(tooltipPosition(star, 1440, 900)).toMatchObject({
      position: 'fixed',
      left: 544,
      top: 157,
    });
  });

  it('flips to the left near the right edge', () => {
    const p = tooltipPosition({ ...star, left: 1300, right: 1332 }, 1440, 900);
    expect(p.left).toBe(1300 - 12 - 280);
  });

  it('stays inside the window vertically', () => {
    expect(tooltipPosition({ ...star, top: 0, bottom: 10 }, 1440, 900).top).toBe(8);
    expect(tooltipPosition({ ...star, top: 890, bottom: 899 }, 1440, 900).top).toBe(900 - 118 - 8);
  });
});
