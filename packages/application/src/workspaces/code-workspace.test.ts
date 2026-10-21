import { describe, expect, it } from 'vitest';

import { errorCode, value } from './__fixtures__/fakes.js';
import {
  codeWorkspaceName,
  fileUriToPath,
  MAX_CODE_WORKSPACE_LENGTH,
  parseCodeWorkspace,
  stripJsonComments,
} from './code-workspace.js';

const FILE = '/home/me/ws/app.code-workspace';

describe('stripJsonComments', () => {
  it('removes comments and trailing commas but keeps strings', () => {
    const r = value(stripJsonComments('{ // c\n "a": "x // not", /* b */ "b": [1, 2,], }'));
    expect(JSON.parse(r)).toEqual({ a: 'x // not', b: [1, 2] });
  });
  it('accepts a BOM and CRLF', () => {
    expect(JSON.parse(value(stripJsonComments('\uFEFF{\r\n// x\r\n"a": 1\r\n}')))).toEqual({
      a: 1,
    });
  });
  it('rejects unterminated strings and comments', () => {
    expect(errorCode(stripJsonComments('{"a'))).toBe('ParseError');
    expect(errorCode(stripJsonComments('{ /* x'))).toBe('ParseError');
  });
});

describe('parseCodeWorkspace', () => {
  it('resolves relative folders against the file and keeps names', () => {
    const r = value(
      parseCodeWorkspace(
        '{"folders":[{"path":"../a","name":"Alpha"},{"path":"/abs/b"},{"path":"."}]}',
        FILE,
      ),
    );
    expect(r.folders).toEqual([
      { path: '/home/me/a', name: 'Alpha' },
      { path: '/abs/b' },
      { path: '/home/me/ws' },
    ]);
  });
  it('handles comments, trailing commas and unicode names', () => {
    const r = value(
      parseCodeWorkspace('// hi\n{"folders":[{"path":"ü/日本","name":"Ünï"},],}', FILE),
    );
    expect(r.folders[0]).toEqual({ path: '/home/me/ws/ü/日本', name: 'Ünï' });
  });
  it('maps file URIs and skips remote ones', () => {
    const r = value(
      parseCodeWorkspace(
        '{"folders":[{"uri":"file:///x/y%20z"},{"uri":"vscode-remote://ssh/x"},{"uri":"nonsense"}]}',
        FILE,
      ),
    );
    expect(r.folders).toEqual([{ path: '/x/y z' }]);
    expect(r.skipped).toEqual([
      { entry: 'vscode-remote://ssh/x', reason: 'remote' },
      { entry: 'nonsense', reason: 'invalid' },
    ]);
  });
  it('skips invalid, empty, NUL and duplicate entries', () => {
    const r = value(
      parseCodeWorkspace(
        '{"folders":[{"path":""},{"path":"a\\u0000b"},5,{"path":"a"},{"path":"./a/"}]}',
        FILE,
      ),
    );
    expect(r.folders).toEqual([{ path: '/home/me/ws/a' }]);
    expect(r.skipped.map((s) => s.reason)).toEqual(['invalid', 'invalid', 'invalid', 'duplicate']);
  });
  it('works with Windows paths', () => {
    const r = value(
      parseCodeWorkspace(
        '{"folders":[{"path":"..\\\\x"},{"path":"D:\\\\y"}]}',
        'C:\\w\\f.code-workspace',
      ),
    );
    expect(r.folders.map((f) => f.path)).toEqual(['C:\\x', 'D:\\y']);
  });
  it('no folders key is an empty workspace', () => {
    expect(value(parseCodeWorkspace('{"settings":{}}', FILE)).folders).toEqual([]);
  });
  it('errors', () => {
    expect(errorCode(parseCodeWorkspace('[]', FILE))).toBe('ParseError');
    expect(errorCode(parseCodeWorkspace('{"folders":3}', FILE))).toBe('ParseError');
    expect(errorCode(parseCodeWorkspace('{bad', FILE))).toBe('ParseError');
    expect(errorCode(parseCodeWorkspace('{}', 'rel/f'))).toBe('InvalidArgument');
    expect(errorCode(parseCodeWorkspace(' '.repeat(MAX_CODE_WORKSPACE_LENGTH + 1), FILE))).toBe(
      'InvalidArgument',
    );
    const many = JSON.stringify({
      folders: Array.from({ length: 5001 }, (_, i) => ({ path: `p${String(i)}` })),
    });
    expect(errorCode(parseCodeWorkspace(many, FILE))).toBe('InvalidArgument');
  });
  it('fileUriToPath and name', () => {
    expect(fileUriToPath('file:///c%3A/Users/x')).toBe('c:/Users/x');
    expect(fileUriToPath('file://srv/share/x')).toBe('\\\\srv\\share\\x');
    expect(fileUriToPath('file:///%E0%A4%A')).toBeUndefined();
    expect(fileUriToPath('http://x')).toBeUndefined();
    expect(codeWorkspaceName('/a/My.Proj.code-workspace')).toBe('My.Proj');
    expect(codeWorkspaceName('/a/.code-workspace')).toBe('.code-workspace');
  });
});
