import { describe, expect, it } from 'vitest';
import { buildCdCommand, formatRelativeTime } from './format';

describe('buildCdCommand', () => {
  it('formats cmd cd /d command and strips quotes and control chars', () => {
    expect(buildCdCommand('L:\\aisoft\\rustcmd', 'cmd')).toBe('cd /d "L:\\aisoft\\rustcmd"\r');
    expect(buildCdCommand('C:\\bad"path\r\n\0', 'CMD')).toBe('cd /d "C:\\badpath"\r');
  });

  it('formats PowerShell Set-Location -LiteralPath and doubles single quotes', () => {
    expect(buildCdCommand("D:\\my 'proj'", 'pwsh')).toBe(
      "Set-Location -LiteralPath 'D:\\my ''proj'''\r",
    );
    expect(buildCdCommand('C:\\Users\\demo\n', 'powershell')).toBe(
      "Set-Location -LiteralPath 'C:\\Users\\demo'\r",
    );
  });

  it('formats bash / git-bash / wsl cd command and escapes single quotes', () => {
    expect(buildCdCommand("/home/user/it's here", 'git-bash')).toBe(
      "cd '/home/user/it'\\''s here'\r",
    );
    expect(buildCdCommand('/mnt/l/aisoft/rustcmd\r\0', 'wsl:Ubuntu')).toBe(
      "cd '/mnt/l/aisoft/rustcmd'\r",
    );
    expect(buildCdCommand('/tmp/a b', 'bash')).toBe("cd '/tmp/a b'\r");
  });
});

describe('formatRelativeTime', () => {
  const now = 1_700_000_000_000;

  it('formats relative buckets in Chinese', () => {
    expect(formatRelativeTime(now, now)).toBe('刚刚');
    expect(formatRelativeTime(now - 59_000, now)).toBe('刚刚');
    expect(formatRelativeTime(now + 10_000, now)).toBe('刚刚');
    expect(formatRelativeTime(now - 60_000, now)).toBe('1分钟前');
    expect(formatRelativeTime(now - 15 * 60_000, now)).toBe('15分钟前');
    expect(formatRelativeTime(now - 3_600_000, now)).toBe('1小时前');
    expect(formatRelativeTime(now - 5 * 3_600_000, now)).toBe('5小时前');
    expect(formatRelativeTime(now - 86_400_000, now)).toBe('1天前');
    expect(formatRelativeTime(now - 12 * 86_400_000, now)).toBe('12天前');
  });
});
