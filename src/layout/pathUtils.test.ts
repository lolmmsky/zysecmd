import { describe, expect, it } from 'vitest';
import {
  formatDroppedPaths,
  normalizePathKey,
  splitPathSegments,
  windowsPathToWsl,
} from './pathUtils';

describe('splitPathSegments', () => {
  it('splits standard Windows paths', () => {
    expect(splitPathSegments('L:\\aisoft\\rustcmd')).toEqual([
      { label: 'L:\\', fullPath: 'L:\\', isRoot: true },
      { label: 'aisoft', fullPath: 'L:\\aisoft', isRoot: false },
      { label: 'rustcmd', fullPath: 'L:\\aisoft\\rustcmd', isRoot: false },
    ]);
  });

  it('splits forward-slash Windows paths', () => {
    expect(splitPathSegments('L:/aisoft/rustcmd')).toEqual([
      { label: 'L:\\', fullPath: 'L:\\', isRoot: true },
      { label: 'aisoft', fullPath: 'L:\\aisoft', isRoot: false },
      { label: 'rustcmd', fullPath: 'L:\\aisoft\\rustcmd', isRoot: false },
    ]);
  });

  it('handles Windows drive roots and trailing slashes', () => {
    expect(splitPathSegments('C:\\')).toEqual([
      { label: 'C:\\', fullPath: 'C:\\', isRoot: true },
    ]);
    expect(splitPathSegments('D:')).toEqual([
      { label: 'D:\\', fullPath: 'D:\\', isRoot: true },
    ]);
    expect(splitPathSegments('C:\\Users\\demo\\')).toEqual([
      { label: 'C:\\', fullPath: 'C:\\', isRoot: true },
      { label: 'Users', fullPath: 'C:\\Users', isRoot: false },
      { label: 'demo', fullPath: 'C:\\Users\\demo', isRoot: false },
    ]);
  });

  it('splits POSIX paths and root', () => {
    expect(splitPathSegments('/home/user/proj')).toEqual([
      { label: '/', fullPath: '/', isRoot: true },
      { label: 'home', fullPath: '/home', isRoot: false },
      { label: 'user', fullPath: '/home/user', isRoot: false },
      { label: 'proj', fullPath: '/home/user/proj', isRoot: false },
    ]);
    expect(splitPathSegments('/')).toEqual([
      { label: '/', fullPath: '/', isRoot: true },
    ]);
    expect(splitPathSegments('/home/user/proj/')).toEqual([
      { label: '/', fullPath: '/', isRoot: true },
      { label: 'home', fullPath: '/home', isRoot: false },
      { label: 'user', fullPath: '/home/user', isRoot: false },
      { label: 'proj', fullPath: '/home/user/proj', isRoot: false },
    ]);
  });

  it('preserves spaces and Unicode characters', () => {
    expect(splitPathSegments('D:\\My Projects\\中文 目录\\测试')).toEqual([
      { label: 'D:\\', fullPath: 'D:\\', isRoot: true },
      { label: 'My Projects', fullPath: 'D:\\My Projects', isRoot: false },
      { label: '中文 目录', fullPath: 'D:\\My Projects\\中文 目录', isRoot: false },
      { label: '测试', fullPath: 'D:\\My Projects\\中文 目录\\测试', isRoot: false },
    ]);
    expect(splitPathSegments('/mnt/d/我的 项目/demo')).toEqual([
      { label: '/', fullPath: '/', isRoot: true },
      { label: 'mnt', fullPath: '/mnt', isRoot: false },
      { label: 'd', fullPath: '/mnt/d', isRoot: false },
      { label: '我的 项目', fullPath: '/mnt/d/我的 项目', isRoot: false },
      { label: 'demo', fullPath: '/mnt/d/我的 项目/demo', isRoot: false },
    ]);
  });

  it('returns empty array for empty, whitespace, UNC, or unrooted placeholders', () => {
    expect(splitPathSegments('')).toEqual([]);
    expect(splitPathSegments('   ')).toEqual([]);
    expect(splitPathSegments('~')).toEqual([]);
    expect(splitPathSegments('\\\\server\\share')).toEqual([]);
    expect(splitPathSegments('//server/share')).toEqual([]);
    expect(splitPathSegments('\\/server/share')).toEqual([]);
    expect(splitPathSegments('/\\server/share')).toEqual([]);
    expect(splitPathSegments('\\??\\C:\\Windows')).toEqual([]);
  });
});

describe('windowsPathToWsl', () => {
  it('converts Windows drive paths to /mnt/<drive> paths and leaves non-drive paths as null', () => {
    expect(windowsPathToWsl('L:\\aisoft\\rustcmd')).toBe('/mnt/l/aisoft/rustcmd');
    expect(windowsPathToWsl('D:/My Projects/中文/')).toBe('/mnt/d/My Projects/中文');
    expect(windowsPathToWsl('C:\\')).toBe('/mnt/c');
    expect(windowsPathToWsl('E:')).toBe('/mnt/e');
    expect(windowsPathToWsl('/home/user/proj')).toBeNull();
    expect(windowsPathToWsl('\\\\server\\share')).toBeNull();
  });
});

describe('normalizePathKey', () => {
  it('normalizes slashes, case, and trailing separators while preserving roots', () => {
    expect(normalizePathKey('L:\\aisoft\\rustcmd')).toBe('l:/aisoft/rustcmd');
    expect(normalizePathKey('l:/aisoft/rustcmd/')).toBe('l:/aisoft/rustcmd');
    expect(normalizePathKey('  l:/aisoft/rustcmd///  ')).toBe('l:/aisoft/rustcmd');
    expect(normalizePathKey('C:\\')).toBe('c:/');
    expect(normalizePathKey('C:')).toBe('c:/');
    expect(normalizePathKey('C:///')).toBe('c:/');
    expect(normalizePathKey('L:\\aisoft\\\\rustcmd')).toBe('l:/aisoft/rustcmd');
    expect(normalizePathKey('/')).toBe('/');
    expect(normalizePathKey('///')).toBe('/');
    expect(normalizePathKey('/Home/User')).toBe('/Home/User');
  });
});

describe('formatDroppedPaths', () => {
  it('quotes cmd paths safely, strips trailing backslash, and blocks %/!/" expansion', () => {
    expect(formatDroppedPaths(['L:\\a\\b.txt', 'C:\\My Docs\\a&b.txt'], 'cmd')).toBe(
      'L:\\a\\b.txt "C:\\My Docs\\a&b.txt"',
    );
    expect(formatDroppedPaths(['C:\\My Folder\\', 'C:\\', 'C:\\dir\nname'], 'cmd')).toBe(
      '"C:\\My Folder" C:\\ C:\\dirname',
    );
    expect(
      formatDroppedPaths(['C:\\bad"name\\x.txt', 'C:\\%TEMP%\\x.txt', 'C:\\!bang!\\x.txt'], 'cmd'),
    ).toBe('');
  });

  it('escapes PowerShell single quotes including Unicode curly quotes', () => {
    expect(
      formatDroppedPaths(["C:\\Users\\o'brien\\file.txt", 'C:\\a\u2019b.txt', 'C:\\plain.txt'], 'pwsh'),
    ).toBe("'C:\\Users\\o''brien\\file.txt' 'C:\\a\u2019\u2019b.txt' C:\\plain.txt");
  });

  it('formats bash and WSL paths with POSIX single quoting', () => {
    expect(formatDroppedPaths(["D:\\My Dir\\o'brien.sh", 'D:\\simple\\a.txt'], 'bash', false)).toBe(
      "'D:/My Dir/o'\\''brien.sh' D:/simple/a.txt",
    );
    expect(formatDroppedPaths(["D:\\My Dir\\o'brien.sh", 'L:\\plain\\a.txt'], 'bash', true)).toBe(
      "'/mnt/d/My Dir/o'\\''brien.sh' /mnt/l/plain/a.txt",
    );
  });

  it('skips empty entries after stripping control characters', () => {
    expect(formatDroppedPaths(['', '\x00\x1b', '   ', 'C:\\ok.txt'], 'cmd')).toBe('C:\\ok.txt');
  });
});
