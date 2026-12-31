import type { CustomTheme } from '../ipc';

export interface TerminalTheme {
  id: string;
  name: string;
  isDark: boolean;
  background: string;
  foreground: string;
  cursor: string;
  selectionBackground: string;
  black: string;
  red: string;
  green: string;
  yellow: string;
  blue: string;
  magenta: string;
  cyan: string;
  white: string;
  brightBlack: string;
  brightRed: string;
  brightGreen: string;
  brightYellow: string;
  brightBlue: string;
  brightMagenta: string;
  brightCyan: string;
  brightWhite: string;
}

export const BUILTIN_THEMES: Record<string, TerminalTheme> = {
  'zyse-dark': {
    id: 'zyse-dark',
    name: 'Zyse Dark',
    isDark: true,
    background: '#0F172A',
    foreground: '#E2E8F0',
    cursor: '#2DD4BF',
    selectionBackground: 'rgba(56, 189, 248, 0.3)',
    black: '#0F172A',
    red: '#F87171',
    green: '#4ADE80',
    yellow: '#FBBF24',
    blue: '#38BDF8',
    magenta: '#C084FC',
    cyan: '#2DD4BF',
    white: '#E2E8F0',
    brightBlack: '#475569',
    brightRed: '#FCA5A5',
    brightGreen: '#86EFAC',
    brightYellow: '#FDE68A',
    brightBlue: '#7DD3FC',
    brightMagenta: '#D8B4FE',
    brightCyan: '#5EEAD4',
    brightWhite: '#F8FAFC',
  },
  'zyse-light': {
    id: 'zyse-light',
    name: 'Zyse Light',
    isDark: false,
    background: '#F8FAFC',
    foreground: '#0F172A',
    cursor: '#0D9488',
    selectionBackground: 'rgba(14, 165, 233, 0.24)',
    black: '#1E293B',
    red: '#DC2626',
    green: '#16A34A',
    yellow: '#CA8A04',
    blue: '#0284C7',
    magenta: '#9333EA',
    cyan: '#0D9488',
    white: '#CBD5E1',
    brightBlack: '#64748B',
    brightRed: '#EF4444',
    brightGreen: '#22C55E',
    brightYellow: '#EAB308',
    brightBlue: '#0EA5E9',
    brightMagenta: '#A855F7',
    brightCyan: '#14B8A6',
    brightWhite: '#F1F5F9',
  },
  'tokyo-night': {
    id: 'tokyo-night',
    name: 'Tokyo Night',
    isDark: true,
    background: '#1A1B26',
    foreground: '#C0CAF5',
    cursor: '#C0CAF5',
    selectionBackground: 'rgba(51, 70, 124, 0.72)',
    black: '#15161E',
    red: '#F7768E',
    green: '#9ECE6A',
    yellow: '#E0AF68',
    blue: '#7AA2F7',
    magenta: '#BB9AF7',
    cyan: '#7DCFFF',
    white: '#A9B1D6',
    brightBlack: '#414868',
    brightRed: '#F7768E',
    brightGreen: '#9ECE6A',
    brightYellow: '#E0AF68',
    brightBlue: '#7AA2F7',
    brightMagenta: '#BB9AF7',
    brightCyan: '#7DCFFF',
    brightWhite: '#C0CAF5',
  },
  'catppuccin-mocha': {
    id: 'catppuccin-mocha',
    name: 'Catppuccin Mocha',
    isDark: true,
    background: '#1E1E2E',
    foreground: '#CDD6F4',
    cursor: '#F5E0DC',
    selectionBackground: 'rgba(88, 91, 112, 0.65)',
    black: '#45475A',
    red: '#F38BA8',
    green: '#A6E3A1',
    yellow: '#F9E2AF',
    blue: '#89B4FA',
    magenta: '#F5C2E7',
    cyan: '#94E2D5',
    white: '#BAC2DE',
    brightBlack: '#585B70',
    brightRed: '#F38BA8',
    brightGreen: '#A6E3A1',
    brightYellow: '#F9E2AF',
    brightBlue: '#89B4FA',
    brightMagenta: '#F5C2E7',
    brightCyan: '#94E2D5',
    brightWhite: '#A6ADC8',
  },
};

const STRICT_HEX_RE = /^#(?:[0-9a-fA-F]{3}|[0-9a-fA-F]{6}|[0-9a-fA-F]{8})$/;
const STRICT_RGB_RE =
  /^rgba?\(\s*(\d{1,3})\s*,\s*(\d{1,3})\s*,\s*(\d{1,3})(?:\s*,\s*(\d*\.?\d+))?\s*\)$/i;
const STRICT_NUMBER_RE = /^[+-]?(?:\d+\.?\d*|\.\d+)(?:[eE][+-]?\d+)?$/;

function isSafeHexColor(value: unknown): value is string {
  return typeof value === 'string' && STRICT_HEX_RE.test(value);
}

function isSafeSelectionColor(value: unknown): value is string {
  if (isSafeHexColor(value)) return true;
  if (typeof value !== 'string') return false;
  const match = STRICT_RGB_RE.exec(value);
  if (!match) return false;
  const isRgba = value.toLowerCase().startsWith('rgba(');
  const hasAlpha = match[4] !== undefined;
  if (isRgba !== hasAlpha) return false;
  const r = Number.parseInt(match[1], 10);
  const g = Number.parseInt(match[2], 10);
  const b = Number.parseInt(match[3], 10);
  if (r > 255 || g > 255 || b > 255) return false;
  if (hasAlpha) {
    const a = Number.parseFloat(match[4]);
    if (!Number.isFinite(a) || a < 0 || a > 1) return false;
  }
  return true;
}

function safeHexOrFallback(value: unknown, fallback: string): string {
  return isSafeHexColor(value) ? value : fallback;
}

function parseHexRgb(color: string): [number, number, number] | null {
  const trimmed = color.trim();
  const shortMatch = /^#([0-9a-fA-F]{3})$/.exec(trimmed);
  if (shortMatch) {
    const [r, g, b] = shortMatch[1].split('').map((ch) => Number.parseInt(ch + ch, 16));
    return [r, g, b];
  }
  const fullMatch = /^#([0-9a-fA-F]{6})([0-9a-fA-F]{2})?$/.exec(trimmed);
  if (fullMatch) {
    const hex = fullMatch[1];
    return [
      Number.parseInt(hex.slice(0, 2), 16),
      Number.parseInt(hex.slice(2, 4), 16),
      Number.parseInt(hex.slice(4, 6), 16),
    ];
  }
  return null;
}

function normalizeHexColor(raw: unknown, fieldName: string): string {
  if (typeof raw !== 'string') {
    throw new Error(`配色缺少或无效的颜色字段: ${fieldName}`);
  }
  const trimmed = raw.trim();
  const shortMatch = /^#([0-9a-fA-F]{3})$/.exec(trimmed);
  if (shortMatch) {
    const [r, g, b] = shortMatch[1].toUpperCase().split('');
    return `#${r}${r}${g}${g}${b}${b}`;
  }
  const fullMatch = /^#([0-9a-fA-F]{6})([0-9a-fA-F]{2})?$/.exec(trimmed);
  if (fullMatch) {
    return `#${fullMatch[1].toUpperCase()}${fullMatch[2] ? fullMatch[2].toUpperCase() : ''}`;
  }
  throw new Error(`无效的颜色值 (${fieldName}): ${trimmed}`);
}

function isDarkColor(hex: string): boolean {
  const rgb = parseHexRgb(hex);
  if (!rgb) return true;
  const [r, g, b] = rgb.map((v) => {
    const s = v / 255;
    return s <= 0.03928 ? s / 12.92 : Math.pow((s + 0.055) / 1.055, 2.4);
  });
  const luminance = 0.2126 * r + 0.7152 * g + 0.0722 * b;
  return luminance < 0.4;
}

function defaultSelectionBg(isDark: boolean): string {
  return isDark ? 'rgba(56, 189, 248, 0.3)' : 'rgba(14, 165, 233, 0.24)';
}

function mixHex(baseHex: string, targetHex: string, weight: number): string {
  const a = parseHexRgb(baseHex);
  const b = parseHexRgb(targetHex);
  if (!a || !b) return baseHex;
  const mix = (x: number, y: number) =>
    Math.min(255, Math.max(0, Math.round(x * (1 - weight) + y * weight)))
      .toString(16)
      .padStart(2, '0')
      .toUpperCase();
  return `#${mix(a[0], b[0])}${mix(a[1], b[1])}${mix(a[2], b[2])}`;
}

export function slugifyThemeId(name: string): string {
  const base = name
    .trim()
    .toLowerCase()
    .replace(/[^a-z0-9]+/g, '-')
    .replace(/^-+|-+$/g, '');
  return base || 'custom-theme';
}

export function themeToCustomTheme(theme: TerminalTheme): CustomTheme {
  return {
    name: theme.name,
    background: theme.background,
    foreground: theme.foreground,
    cursor: theme.cursor,
    selection_background: theme.selectionBackground,
    black: theme.black,
    red: theme.red,
    green: theme.green,
    yellow: theme.yellow,
    blue: theme.blue,
    magenta: theme.magenta,
    cyan: theme.cyan,
    white: theme.white,
    bright_black: theme.brightBlack,
    bright_red: theme.brightRed,
    bright_green: theme.brightGreen,
    bright_yellow: theme.brightYellow,
    bright_blue: theme.brightBlue,
    bright_magenta: theme.brightMagenta,
    bright_cyan: theme.brightCyan,
    bright_white: theme.brightWhite,
  };
}

export function resolveTheme(
  id: string,
  customThemes?: Record<string, CustomTheme>,
): TerminalTheme {
  const builtin = BUILTIN_THEMES[id];
  if (builtin) return builtin;

  const custom = customThemes?.[id];
  if (custom) {
    const base = BUILTIN_THEMES['zyse-dark'];
    const background = safeHexOrFallback(custom.background, base.background);
    const isDark = isDarkColor(background);
    const selectionBackground = isSafeSelectionColor(custom.selection_background)
      ? custom.selection_background
      : defaultSelectionBg(isDark);
    return {
      id,
      name: custom.name || id,
      isDark,
      background,
      foreground: safeHexOrFallback(custom.foreground, base.foreground),
      cursor: safeHexOrFallback(custom.cursor, base.cursor),
      selectionBackground,
      black: safeHexOrFallback(custom.black, base.black),
      red: safeHexOrFallback(custom.red, base.red),
      green: safeHexOrFallback(custom.green, base.green),
      yellow: safeHexOrFallback(custom.yellow, base.yellow),
      blue: safeHexOrFallback(custom.blue, base.blue),
      magenta: safeHexOrFallback(custom.magenta, base.magenta),
      cyan: safeHexOrFallback(custom.cyan, base.cyan),
      white: safeHexOrFallback(custom.white, base.white),
      brightBlack: safeHexOrFallback(custom.bright_black, base.brightBlack),
      brightRed: safeHexOrFallback(custom.bright_red, base.brightRed),
      brightGreen: safeHexOrFallback(custom.bright_green, base.brightGreen),
      brightYellow: safeHexOrFallback(custom.bright_yellow, base.brightYellow),
      brightBlue: safeHexOrFallback(custom.bright_blue, base.brightBlue),
      brightMagenta: safeHexOrFallback(custom.bright_magenta, base.brightMagenta),
      brightCyan: safeHexOrFallback(custom.bright_cyan, base.brightCyan),
      brightWhite: safeHexOrFallback(custom.bright_white, base.brightWhite),
    };
  }

  return BUILTIN_THEMES['zyse-dark'];
}

export function importWindowsTerminalTheme(jsonText: string): TerminalTheme {
  let parsed: unknown;
  try {
    parsed = JSON.parse(jsonText);
  } catch (err) {
    const detail = err instanceof Error ? err.message : String(err);
    throw new Error(`Windows Terminal 配色 JSON 解析失败: ${detail}`);
  }

  if (typeof parsed !== 'object' || parsed === null || Array.isArray(parsed)) {
    throw new Error('Windows Terminal 配色必须是 JSON 对象');
  }

  const obj = parsed as Record<string, unknown>;
  const name =
    typeof obj.name === 'string' && obj.name.trim().length > 0
      ? obj.name.trim()
      : 'Imported WT Theme';
  const background = normalizeHexColor(obj.background, 'background');
  const foreground = normalizeHexColor(obj.foreground, 'foreground');
  const cursor =
    typeof obj.cursorColor === 'string' && obj.cursorColor.trim().length > 0
      ? normalizeHexColor(obj.cursorColor, 'cursorColor')
      : foreground;
  const isDark = isDarkColor(background);
  const selectionBackground =
    typeof obj.selectionBackground === 'string' && obj.selectionBackground.trim().length > 0
      ? normalizeHexColor(obj.selectionBackground, 'selectionBackground')
      : defaultSelectionBg(isDark);

  return {
    id: slugifyThemeId(name),
    name,
    isDark,
    background,
    foreground,
    cursor,
    selectionBackground,
    black: normalizeHexColor(obj.black, 'black'),
    red: normalizeHexColor(obj.red, 'red'),
    green: normalizeHexColor(obj.green, 'green'),
    yellow: normalizeHexColor(obj.yellow, 'yellow'),
    blue: normalizeHexColor(obj.blue, 'blue'),
    magenta: normalizeHexColor(obj.purple, 'purple'),
    cyan: normalizeHexColor(obj.cyan, 'cyan'),
    white: normalizeHexColor(obj.white, 'white'),
    brightBlack: normalizeHexColor(obj.brightBlack, 'brightBlack'),
    brightRed: normalizeHexColor(obj.brightRed, 'brightRed'),
    brightGreen: normalizeHexColor(obj.brightGreen, 'brightGreen'),
    brightYellow: normalizeHexColor(obj.brightYellow, 'brightYellow'),
    brightBlue: normalizeHexColor(obj.brightBlue, 'brightBlue'),
    brightMagenta: normalizeHexColor(obj.brightPurple, 'brightPurple'),
    brightCyan: normalizeHexColor(obj.brightCyan, 'brightCyan'),
    brightWhite: normalizeHexColor(obj.brightWhite, 'brightWhite'),
  };
}

function unescapeXml(text: string): string {
  return text
    .replace(/&lt;/g, '<')
    .replace(/&gt;/g, '>')
    .replace(/&quot;/g, '"')
    .replace(/&apos;/g, "'")
    .replace(/&amp;/g, '&');
}

function extractTagContent(source: string, tagName: string, startPos = 0): { content: string; nextPos: number } | null {
  const openTag = `<${tagName}>`;
  const closeTag = `</${tagName}>`;
  const openIdx = source.indexOf(openTag, startPos);
  if (openIdx < 0) return null;
  const contentStart = openIdx + openTag.length;
  const closeIdx = source.indexOf(closeTag, contentStart);
  if (closeIdx < 0) return null;
  return {
    content: source.slice(contentStart, closeIdx),
    nextPos: closeIdx + closeTag.length,
  };
}

function findMatchingDictEnd(source: string, openEndPos: number): number {
  let depth = 1;
  let pos = openEndPos;
  const tokenRe = /<\/?dict\b[^>]*>/g;
  tokenRe.lastIndex = pos;
  let match: RegExpExecArray | null;
  while ((match = tokenRe.exec(source)) !== null) {
    const token = match[0];
    if (token.startsWith('</dict')) {
      depth -= 1;
      if (depth === 0) {
        return match.index;
      }
    } else if (!token.endsWith('/>')) {
      depth += 1;
    }
    pos = tokenRe.lastIndex;
  }
  return -1;
}

function parseTopLevelDictEntries(dictBody: string): Map<string, string> {
  const map = new Map<string, string>();
  let pos = 0;

  while (pos < dictBody.length) {
    const keyTag = extractTagContent(dictBody, 'key', pos);
    if (!keyTag) break;
    const keyName = unescapeXml(keyTag.content).trim();
    pos = keyTag.nextPos;

    while (pos < dictBody.length && /\s/.test(dictBody[pos])) {
      pos += 1;
    }

    if (dictBody.startsWith('<dict>', pos)) {
      const innerStart = pos + '<dict>'.length;
      const innerEnd = findMatchingDictEnd(dictBody, innerStart);
      if (innerEnd < 0) {
        throw new Error('iTerm plist XML 格式无效：未闭合的 <dict> 标签');
      }
      map.set(keyName, dictBody.slice(innerStart, innerEnd));
      pos = innerEnd + '</dict>'.length;
    } else {
      const nextValueMatch = /^<([a-zA-Z]+)\b[^>]*>([\s\S]*?)<\/\1>/.exec(dictBody.slice(pos));
      if (nextValueMatch) {
        pos += nextValueMatch[0].length;
      } else {
        const selfCloseMatch = /^<[a-zA-Z]+\b[^>]*\/>/.exec(dictBody.slice(pos));
        if (selfCloseMatch) {
          pos += selfCloseMatch[0].length;
        }
      }
    }
  }

  return map;
}

function stripXmlComments(xml: string): string {
  const parts: string[] = [];
  let pos = 0;
  while (pos < xml.length) {
    const start = xml.indexOf('<!--', pos);
    if (start < 0) {
      parts.push(xml.slice(pos));
      break;
    }
    parts.push(xml.slice(pos, start));
    const end = xml.indexOf('-->', start + 4);
    if (end < 0) {
      throw new Error('iTerm plist XML 无效：未闭合的注释');
    }
    pos = end + 3;
  }
  return parts.join('');
}

function parseColorChannel(colorDictBody: string, componentName: string, entryName: string): number {
  const escaped = componentName.replace(/[.*+?^${}()|[\]\\]/g, '\\$&');
  const re = new RegExp(
    `<key>\\s*${escaped}\\s*</key>\\s*<(real|integer)>\\s*([^<]+?)\\s*</\\1>`,
  );
  const match = re.exec(colorDictBody);
  if (!match) {
    throw new Error(`iTerm 配色缺少 ${entryName} 的 ${componentName}`);
  }
  const rawNum = match[2].trim();
  if (!STRICT_NUMBER_RE.test(rawNum)) {
    throw new Error(`iTerm 配色 ${entryName} 的 ${componentName} 不是有效数字`);
  }
  const value = Number.parseFloat(rawNum);
  if (!Number.isFinite(value)) {
    throw new Error(`iTerm 配色 ${entryName} 的 ${componentName} 不是有效数字`);
  }
  const clamped = Math.min(1, Math.max(0, value));
  return Math.round(clamped * 255);
}

function parseItermColorEntry(entries: Map<string, string>, entryName: string): string {
  const body = entries.get(entryName);
  if (body === undefined) {
    throw new Error(`iTerm 配色缺少颜色项: ${entryName}`);
  }
  const r = parseColorChannel(body, 'Red Component', entryName);
  const g = parseColorChannel(body, 'Green Component', entryName);
  const b = parseColorChannel(body, 'Blue Component', entryName);
  const toHex = (n: number) => n.toString(16).padStart(2, '0').toUpperCase();
  return `#${toHex(r)}${toHex(g)}${toHex(b)}`;
}

export function importItermColors(plistXml: string, name = 'Imported iTerm Theme'): TerminalTheme {
  const cleaned = stripXmlComments(plistXml);
  const rootOpen = cleaned.indexOf('<dict>');
  if (rootOpen < 0) {
    throw new Error('iTerm plist XML 无效：未找到根 <dict> 节点');
  }
  const innerStart = rootOpen + '<dict>'.length;
  const innerEnd = findMatchingDictEnd(cleaned, innerStart);
  if (innerEnd < 0) {
    throw new Error('iTerm plist XML 无效：根 <dict> 未正确闭合');
  }

  const entries = parseTopLevelDictEntries(cleaned.slice(innerStart, innerEnd));
  const background = parseItermColorEntry(entries, 'Background Color');
  const foreground = parseItermColorEntry(entries, 'Foreground Color');
  const cursor = entries.has('Cursor Color')
    ? parseItermColorEntry(entries, 'Cursor Color')
    : foreground;
  const isDark = isDarkColor(background);
  const selectionBackground = entries.has('Selection Color')
    ? parseItermColorEntry(entries, 'Selection Color')
    : defaultSelectionBg(isDark);
  const trimmedName = name.trim() || 'Imported iTerm Theme';

  return {
    id: slugifyThemeId(trimmedName),
    name: trimmedName,
    isDark,
    background,
    foreground,
    cursor,
    selectionBackground,
    black: parseItermColorEntry(entries, 'Ansi 0 Color'),
    red: parseItermColorEntry(entries, 'Ansi 1 Color'),
    green: parseItermColorEntry(entries, 'Ansi 2 Color'),
    yellow: parseItermColorEntry(entries, 'Ansi 3 Color'),
    blue: parseItermColorEntry(entries, 'Ansi 4 Color'),
    magenta: parseItermColorEntry(entries, 'Ansi 5 Color'),
    cyan: parseItermColorEntry(entries, 'Ansi 6 Color'),
    white: parseItermColorEntry(entries, 'Ansi 7 Color'),
    brightBlack: parseItermColorEntry(entries, 'Ansi 8 Color'),
    brightRed: parseItermColorEntry(entries, 'Ansi 9 Color'),
    brightGreen: parseItermColorEntry(entries, 'Ansi 10 Color'),
    brightYellow: parseItermColorEntry(entries, 'Ansi 11 Color'),
    brightBlue: parseItermColorEntry(entries, 'Ansi 12 Color'),
    brightMagenta: parseItermColorEntry(entries, 'Ansi 13 Color'),
    brightCyan: parseItermColorEntry(entries, 'Ansi 14 Color'),
    brightWhite: parseItermColorEntry(entries, 'Ansi 15 Color'),
  };
}

export function applyThemeCssVars(theme: TerminalTheme, opacity: number): void {
  if (typeof document === 'undefined') return;
  const root = document.documentElement;
  const safeOpacity = Number.isFinite(opacity) ? Math.min(1, Math.max(0.3, opacity)) : 1;
  const bgRgb = parseHexRgb(theme.background) ?? [15, 23, 42];
  const bgChrome = theme.isDark
    ? mixHex(theme.background, '#000000', 0.25)
    : mixHex(theme.background, '#E2E8F0', 0.55);
  const bgElevated = theme.isDark
    ? mixHex(theme.background, '#FFFFFF', 0.08)
    : mixHex(theme.background, '#FFFFFF', 0.75);
  const borderSubtle = theme.isDark
    ? mixHex(theme.background, '#FFFFFF', 0.09)
    : mixHex(theme.background, '#0F172A', 0.12);
  const border = theme.isDark
    ? mixHex(theme.background, '#FFFFFF', 0.18)
    : mixHex(theme.background, '#0F172A', 0.22);
  const fgMuted = mixHex(theme.foreground, theme.background, 0.38);
  const accentFg = isDarkColor(theme.cursor) ? '#F8FAFC' : '#0B1220';

  root.style.colorScheme = theme.isDark ? 'dark' : 'light';
  root.style.setProperty('--bg', theme.background);
  root.style.setProperty('--bg-chrome', bgChrome);
  root.style.setProperty('--bg-elevated', bgElevated);
  root.style.setProperty('--border-subtle', borderSubtle);
  root.style.setProperty('--border', border);
  root.style.setProperty('--fg', theme.foreground);
  root.style.setProperty('--fg-muted', fgMuted);
  root.style.setProperty('--accent', theme.cursor);
  root.style.setProperty('--accent-fg', accentFg);
  root.style.setProperty('--accent-alt', theme.blue);
  root.style.setProperty('--danger', theme.red);
  root.style.setProperty(
    '--terminal-bg',
    `rgba(${bgRgb[0]}, ${bgRgb[1]}, ${bgRgb[2]}, ${safeOpacity})`,
  );
  root.style.setProperty('--terminal-opacity', String(safeOpacity));
}
