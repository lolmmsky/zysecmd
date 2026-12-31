export interface PathSegment {
  label: string;
  fullPath: string;
  isRoot: boolean;
}

const WINDOWS_DRIVE_RE = /^([a-zA-Z]:)(?:[\\/]+(.*))?$/;

export function splitPathSegments(cwd: string): PathSegment[] {
  const trimmed = cwd.trim();
  if (trimmed.length === 0) {
    return [];
  }

  if (
    trimmed.startsWith('\\\\') ||
    trimmed.startsWith('//') ||
    trimmed.startsWith('\\/') ||
    trimmed.startsWith('/\\') ||
    trimmed.startsWith('\\??\\') ||
    trimmed === '\\??'
  ) {
    return [];
  }

  const winMatch = WINDOWS_DRIVE_RE.exec(trimmed);
  if (winMatch) {
    const driveRoot = `${winMatch[1]}\\`;
    const segments: PathSegment[] = [
      { label: driveRoot, fullPath: driveRoot, isRoot: true },
    ];
    const rest = winMatch[2] ?? '';
    const parts = rest.split(/[\\/]+/).filter(Boolean);
    let acc = driveRoot;
    for (const part of parts) {
      acc = acc.endsWith('\\') ? `${acc}${part}` : `${acc}\\${part}`;
      segments.push({ label: part, fullPath: acc, isRoot: false });
    }
    return segments;
  }

  if (trimmed.startsWith('/')) {
    const segments: PathSegment[] = [{ label: '/', fullPath: '/', isRoot: true }];
    const parts = trimmed.slice(1).split(/\/+/).filter(Boolean);
    let acc = '';
    for (const part of parts) {
      acc = `${acc}/${part}`;
      segments.push({ label: part, fullPath: acc, isRoot: false });
    }
    return segments;
  }

  return [];
}

export function windowsPathToWsl(path: string): string | null {
  const trimmed = path.trim();
  const match = WINDOWS_DRIVE_RE.exec(trimmed);
  if (!match) {
    return null;
  }
  const driveLetter = match[1][0].toLowerCase();
  const rest = (match[2] ?? '').replace(/\\/g, '/').replace(/^\/+|\/+$/g, '');
  return rest.length > 0 ? `/mnt/${driveLetter}/${rest}` : `/mnt/${driveLetter}`;
}

/** Mirrors Rust's `store::db::normalize_path_key` for case/slash-insensitive path matching. */
export function normalizePathKey(path: string): string {
  let s = path.trim().replace(/\\/g, '/').replace(/\/+/g, '/');
  while (s.endsWith('/')) {
    const isPosixRoot = s.length === 1;
    const isWinDriveRoot = s.length === 3 && /^[a-zA-Z]:$/.test(s.slice(0, 2));
    if (isPosixRoot || isWinDriveRoot) {
      break;
    }
    s = s.slice(0, -1);
  }
  if (s.length === 2 && /^[a-zA-Z]:$/.test(s)) {
    s = `${s}/`;
  }
  return /^[a-zA-Z]:\//.test(s) ? s.toLowerCase() : s;
}

function stripAsciiControlChars(input: string): string {
  let out = '';
  for (let i = 0; i < input.length; i += 1) {
    const code = input.charCodeAt(i);
    if (code >= 0x20 && code !== 0x7f) {
      out += input[i];
    }
  }
  return out;
}

const POSIX_NEEDS_QUOTE_RE = /[\s'"$`\\;|&<>()!*?[\]{}#~]/;
const PWSH_NEEDS_QUOTE_RE = /[\s'"\u2018-\u201b$`&|;<>(){}[\]@#,~]/;
const CMD_NEEDS_QUOTE_RE = /[\s&|<>^();,=]/;
const CMD_UNSAFE_EXPAND_RE = /["%!]/;

/**
 * Formats dropped local file/folder paths for safe pasting into the active shell.
 */
export function formatDroppedPaths(
  paths: readonly string[],
  shellKind: 'cmd' | 'pwsh' | 'bash',
  isWsl = false,
): string {
  const formatted: string[] = [];

  for (const raw of paths) {
    const clean = stripAsciiControlChars(raw).trim();
    if (!clean) continue;

    if (isWsl) {
      const wslPath = windowsPathToWsl(clean) ?? clean;
      if (POSIX_NEEDS_QUOTE_RE.test(wslPath)) {
        formatted.push(`'${wslPath.replace(/'/g, "'\\''")}'`);
      } else {
        formatted.push(wslPath);
      }
      continue;
    }

    if (shellKind === 'bash') {
      const normalized = WINDOWS_DRIVE_RE.test(clean) ? clean.replace(/\\/g, '/') : clean;
      if (POSIX_NEEDS_QUOTE_RE.test(normalized)) {
        formatted.push(`'${normalized.replace(/'/g, "'\\''")}'`);
      } else {
        formatted.push(normalized);
      }
      continue;
    }

    if (shellKind === 'pwsh') {
      if (PWSH_NEEDS_QUOTE_RE.test(clean)) {
        formatted.push(`'${clean.replace(/['\u2018\u2019\u201a\u201b]/g, '$&$&')}'`);
      } else {
        formatted.push(clean);
      }
      continue;
    }

    // Reject ", %, and ! in cmd.exe because double quotes do not suppress %VAR% / !VAR! expansion.
    if (CMD_UNSAFE_EXPAND_RE.test(clean)) {
      continue;
    }
    // Strip trailing backslashes on non-root Windows paths so `"C:\dir\"` cannot escape the closing quote.
    let cmdSafe = clean;
    while (cmdSafe.length > 3 && cmdSafe.endsWith('\\')) {
      cmdSafe = cmdSafe.slice(0, -1);
    }
    if (!cmdSafe) continue;
    if (CMD_NEEDS_QUOTE_RE.test(cmdSafe) || (cmdSafe.length === 3 && /^[a-zA-Z]:\\$/.test(cmdSafe))) {
      // Avoid `"C:\"` escaping the closing quote in MSVC argv parsing.
      const isWinDriveRoot = cmdSafe.length === 3 && /^[a-zA-Z]:\\$/.test(cmdSafe);
      formatted.push(isWinDriveRoot ? cmdSafe : `"${cmdSafe}"`);
    } else {
      formatted.push(cmdSafe);
    }
  }

  return formatted.join(' ');
}
