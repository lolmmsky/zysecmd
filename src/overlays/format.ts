const MINUTE_MS = 60_000;
const HOUR_MS = 3_600_000;
const DAY_MS = 86_400_000;

export function buildCdCommand(path: string, profileName: string): string {
  const clean = path.replace(/[\r\n\0]/g, '');
  const profile = profileName.trim().toLowerCase();

  if (
    profile === 'pwsh' ||
    profile === 'pwsh.exe' ||
    profile === 'powershell' ||
    profile === 'powershell.exe'
  ) {
    return `Set-Location -LiteralPath '${clean.replace(/'/g, "''")}'\r`;
  }

  if (
    profile === 'bash' ||
    profile === 'bash.exe' ||
    profile === 'git-bash' ||
    profile === 'wsl' ||
    profile === 'wsl.exe' ||
    profile.startsWith('wsl:')
  ) {
    return `cd '${clean.replace(/'/g, "'\\''")}'\r`;
  }

  return `cd /d "${clean.replace(/"/g, '')}"\r`;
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
