import { describe, expect, it } from 'vitest';

import { addedFileHunk, bodyWithoutTrailers } from './service.js';

describe('bodyWithoutTrailers', () => {
  it('drops a final block of trailers', () => {
    expect(
      bodyWithoutTrailers(
        'Explains the change.\n\nMore detail.\n\nCo-Authored-By: Claude <noreply@anthropic.com>\nClaude-Session: https://claude.ai/x\n',
      ),
    ).toBe('Explains the change.\n\nMore detail.');
  });

  it('keeps a body without trailers, and a paragraph that only looks like one line of prose', () => {
    expect(bodyWithoutTrailers('Just text.\n\nSecond paragraph.')).toBe(
      'Just text.\n\nSecond paragraph.',
    );
    expect(bodyWithoutTrailers('Note: this is prose,\nnot a trailer block')).toBe(
      'Note: this is prose,\nnot a trailer block',
    );
  });

  it('a body made only of trailers becomes empty', () => {
    expect(bodyWithoutTrailers('Signed-off-by: Ana <ana@example.dev>')).toBe('');
    expect(bodyWithoutTrailers('')).toBe('');
  });
});

describe('addedFileHunk', () => {
  it('turns a text file into one all-added hunk', () => {
    expect(addedFileHunk('a\r\nb\n')).toEqual([
      {
        h: '@@ -0,0 +1,2 @@',
        lines: [
          ['+', null, 1, 'a'],
          ['+', null, 2, 'b'],
        ],
      },
    ]);
    expect(addedFileHunk('')).toEqual([]);
  });
});
