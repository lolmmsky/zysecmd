import { describe, expect, it } from 'vitest';
import { splitPathSegments } from './pathUtils';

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

  it('returns empty array for empty, whitespace, or unrooted placeholders', () => {
    expect(splitPathSegments('')).toEqual([]);
    expect(splitPathSegments('   ')).toEqual([]);
    expect(splitPathSegments('~')).toEqual([]);
  });
});
