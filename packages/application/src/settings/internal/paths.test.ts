import { describe, expect, it } from 'vitest';

import { isAbsolutePath, joinPath, separatorOf, splitPathList } from './paths.js';

describe('paths', () => {
  it('separatorOf', () => {
    expect(separatorOf('win32')).toBe('\\');
    expect(separatorOf('linux')).toBe('/');
    expect(separatorOf('darwin')).toBe('/');
  });

  it('joinPath avoids doubled separators', () => {
    expect(joinPath('linux', '/usr/bin/', 'code')).toBe('/usr/bin/code');
    expect(joinPath('linux', '/usr/bin', '/code')).toBe('/usr/bin/code');
    expect(joinPath('win32', 'C:\\Tools\\', 'code.cmd')).toBe('C:\\Tools\\code.cmd');
    expect(joinPath('win32', 'C:\\Tools', '\\code.cmd')).toBe('C:\\Tools\\code.cmd');
    expect(joinPath('linux', '', 'a', '', 'b')).toBe('a/b');
    expect(joinPath('linux')).toBe('');
  });

  it('isAbsolutePath', () => {
    expect(isAbsolutePath('linux', '/a')).toBe(true);
    expect(isAbsolutePath('linux', 'a')).toBe(false);
    expect(isAbsolutePath('linux', 'C:\\a')).toBe(false);
    expect(isAbsolutePath('win32', 'C:\\a')).toBe(true);
    expect(isAbsolutePath('win32', 'c:/a')).toBe(true);
    expect(isAbsolutePath('win32', '\\\\srv\\share')).toBe(true);
    expect(isAbsolutePath('win32', 'a\\b')).toBe(false);
    expect(isAbsolutePath('win32', '\\\\')).toBe(false);
  });

  it('splitPathList skips empty entries and unquotes on Windows', () => {
    expect(splitPathList('/a::/b:', ':')).toEqual(['/a', '/b']);
    expect(splitPathList('C:\\a;"C:\\b c";;', ';')).toEqual(['C:\\a', 'C:\\b c']);
    expect(splitPathList(undefined, ':')).toEqual([]);
    expect(splitPathList('', ';')).toEqual([]);
  });
});
