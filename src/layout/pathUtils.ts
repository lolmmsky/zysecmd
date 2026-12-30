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
  let s = path.trim().replace(/\\/g, '/');
  while (s.endsWith('/')) {
    const isPosixRoot = s.length === 1;
    const isWinDriveRoot = s.length === 3 && /^[a-zA-Z]:$/.test(s.slice(0, 2));
    if (isPosixRoot || isWinDriveRoot) {
      break;
    }
    s = s.slice(0, -1);
  }
  return s.toLowerCase();
}
