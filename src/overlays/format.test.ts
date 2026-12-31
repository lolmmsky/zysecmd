import { describe, expect, it } from 'vitest';
import { buildCdCommand, formatRelativeTime, isCmdShellName, resolveCdShell } from './format';

describe('resolveCdShell', () => {
  it('resolves profile names and executable paths', () => {
    expect(resolveCdShell('cmd')).toBe('cmd');
    expect(resolveCdShell('C:\\Windows\\System32\\cmd.exe')).toBe('cmd');
    expect(resolveCdShell('pwsh')).toBe('pwsh');
    expect(resolveCdShell('C:\\Program Files\\PowerShell\\7\\pwsh.exe')).toBe('pwsh');
    expect(resolveCdShell('powershell')).toBe('pwsh');
    expect(resolveCdShell('git-bash')).toBe('bash');
    expect(resolveCdShell('C:\\Program Files\\Git\\bin\\bash.exe')).toBe('bash');
    expect(resolveCdShell('wsl:Ubuntu')).toBe('bash');
    expect(resolveCdShell('wsl.exe')).toBe('bash');
    expect(resolveCdShell('git-bash.exe')).toBe('bash');
    expect(resolveCdShell('nu.exe')).toBe('bash');
    expect(resolveCdShell('zsh')).toBe('bash');
    expect(resolveCdShell('fish')).toBe('bash');
    expect(resolveCdShell('sh')).toBe('bash');
    expect(resolveCdShell('custom-shell')).toBe('bash');

    expect(isCmdShellName('cmd')).toBe(true);
    expect(isCmdShellName('cmd.exe')).toBe(true);
    expect(isCmdShellName('C:\\Windows\\System32\\cmd.exe')).toBe(true);
    expect(isCmdShellName('nu.exe')).toBe(false);
    expect(isCmdShellName('zsh')).toBe(false);
    expect(isCmdShellName('fish')).toBe(false);
    expect(isCmdShellName('sh')).toBe(false);
    expect(isCmdShellName('git-bash.exe')).toBe(false);
    expect(isCmdShellName('pwsh.exe')).toBe(false);
    expect(isCmdShellName('custom-shell')).toBe(false);
  });
});

describe('buildCdCommand', () => {
  it('formats safe cmd cd /d command and strips ASCII control chars', () => {
    expect(buildCdCommand('L:\\aisoft\\rustcmd', 'cmd')).toEqual({
      ok: true,
      command: 'cd /d "L:\\aisoft\\rustcmd"\r',
    });
    expect(buildCdCommand('C:\\demo\x03\x1b\r\n\0\x7f', 'CMD')).toEqual({
      ok: true,
      command: 'cd /d "C:\\demo"\r',
    });
  });

  it('rejects cmd paths containing double quotes, percent signs, or exclamation marks', () => {
    const withQuote = buildCdCommand('C:\\bad"path', 'cmd');
    expect(withQuote.ok).toBe(false);

    const withPercent = buildCdCommand('C:\\%OS%\\dir', 'cmd');
    expect(withPercent.ok).toBe(false);

    const withBang = buildCdCommand('C:\\!VAR!\\dir', 'cmd.exe');
    expect(withBang.ok).toBe(false);
  });

  it('escapes ASCII and curly single quotes for PowerShell and strips control chars', () => {
    expect(buildCdCommand("D:\\my 'proj'", 'pwsh')).toEqual({
      ok: true,
      command: "Set-Location -LiteralPath 'D:\\my ''proj'''\r",
    });
    expect(buildCdCommand('D:\\a\u2018b\u2019c\u201ad\u201be\x03\x1b', 'powershell')).toEqual({
      ok: true,
      command: "Set-Location -LiteralPath 'D:\\a\u2018\u2018b\u2019\u2019c\u201a\u201ad\u201b\u201be'\r",
    });
    expect(buildCdCommand('C:\\Users\\demo\n', 'C:\\Program Files\\PowerShell\\7\\pwsh.exe')).toEqual(
      {
        ok: true,
        command: "Set-Location -LiteralPath 'C:\\Users\\demo'\r",
      },
    );
  });

  it('formats bash / git-bash / wsl cd command, escapes single quotes, and strips control chars', () => {
    expect(buildCdCommand("/home/user/it's here", 'git-bash')).toEqual({
      ok: true,
      command: "cd '/home/user/it'\\''s here'\r",
    });
    expect(buildCdCommand('/mnt/l/aisoft/rustcmd\x1b\r\0', 'wsl:Ubuntu')).toEqual({
      ok: true,
      command: "cd '/mnt/l/aisoft/rustcmd'\r",
    });
    expect(buildCdCommand('/tmp/a b', 'bash')).toEqual({
      ok: true,
      command: "cd '/tmp/a b'\r",
    });
    expect(buildCdCommand('~', 'wsl:Ubuntu')).toEqual({
      ok: true,
      command: 'cd ~\r',
    });
    expect(buildCdCommand('~/', 'bash')).toEqual({
      ok: true,
      command: 'cd ~\r',
    });
    expect(buildCdCommand("~/my dir/it's here", 'bash')).toEqual({
      ok: true,
      command: "cd ~/'my dir/it'\\''s here'\r",
    });
  });

  it('rejects empty paths after stripping control chars', () => {
    expect(buildCdCommand('\r\n\x03\x1b\0', 'cmd').ok).toBe(false);
    expect(buildCdCommand('   ', 'pwsh').ok).toBe(false);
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
