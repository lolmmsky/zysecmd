const MINUTE_MS = 60_000;
const HOUR_MS = 3_600_000;
const DAY_MS = 86_400_000;

export type CdShellKind = 'cmd' | 'pwsh' | 'bash';

export type CdCommandResult =
  | { ok: true; command: string }
  | { ok: false; reason: string };

function stripControlChars(input: string): string {
  let out = '';
  for (let i = 0; i < input.length; i += 1) {
    const code = input.charCodeAt(i);
    if (code >= 0x20 && code !== 0x7f) {
      out += input[i];
    }
  }
  return out;
}

export function resolveCdShell(profileOrCommand: string): CdShellKind {
  const base =
    profileOrCommand.trim().split(/[\\/]/).pop()?.toLowerCase() ??
    profileOrCommand.trim().toLowerCase();

  if (
    base === 'pwsh' ||
    base === 'pwsh.exe' ||
    base === 'powershell' ||
    base === 'powershell.exe'
  ) {
    return 'pwsh';
  }

  if (
    base === 'bash' ||
    base === 'bash.exe' ||
    base === 'git-bash' ||
    base === 'wsl' ||
    base === 'wsl.exe' ||
    base.startsWith('wsl:')
  ) {
    return 'bash';
  }

  return 'cmd';
}

export function buildCdCommand(path: string, shellOrProfile: string): CdCommandResult {
  const clean = stripControlChars(path);
  if (clean.trim().length === 0) {
    return { ok: false, reason: '目录路径为空' };
  }

  const kind = resolveCdShell(shellOrProfile);
  if (kind === 'pwsh') {
    const escaped = clean.replace(/['\u2018\u2019\u201a\u201b]/g, '$&$&');
    return { ok: true, command: `Set-Location -LiteralPath '${escaped}'\r` };
  }

  if (kind === 'bash') {
    const escaped = clean.replace(/'/g, "'\\''");
    return { ok: true, command: `cd '${escaped}'\r` };
  }

  if (/["%!]/.test(clean)) {
    return {
      ok: false,
      reason: 'cmd.exe 下无法安全跳转包含 "、% 或 ! 的路径',
    };
  }

  return { ok: true, command: `cd /d "${clean}"\r` };
}

export function formatRelativeTime(tsMs: number, nowMs: number = Date.now()): string {
  const diffMs = Math.max(0, nowMs - tsMs);
  if (diffMs < MINUTE_MS) {
    return '刚刚';
  }
  if (diffMs < HOUR_MS) {
    return `${Math.floor(diffMs / MINUTE_MS)}分钟前`;
  }
  if (diffMs < DAY_MS) {
    return `${Math.floor(diffMs / HOUR_MS)}小时前`;
  }
  return `${Math.floor(diffMs / DAY_MS)}天前`;
}
