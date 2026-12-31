import { describe, expect, it } from 'vitest';
import {
  BUILTIN_THEMES,
  importItermColors,
  importWindowsTerminalTheme,
  resolveTheme,
} from './themes';

const SAMPLE_WT_THEME = {
  name: 'Nord Sample',
  background: '#2E3440',
  foreground: '#D8DEE9',
  cursorColor: '#88C0D0',
  selectionBackground: '#434C5E',
  black: '#3B4252',
  red: '#BF616A',
  green: '#A3BE8C',
  yellow: '#EBCB8B',
  blue: '#81A1C1',
  purple: '#B48EAD',
  cyan: '#88C0D0',
  white: '#E5E9F0',
  brightBlack: '#4C566A',
  brightRed: '#BF616A',
  brightGreen: '#A3BE8C',
  brightYellow: '#EBCB8B',
  brightBlue: '#81A1C1',
  brightPurple: '#B48EAD',
  brightCyan: '#8FBCBB',
  brightWhite: '#ECEFF4',
};

function makeItermDict(name: string, r: number, g: number, b: number): string {
  return `
  <key>${name}</key>
  <dict>
    <key>Blue Component</key>
    <real>${b}</real>
    <key>Green Component</key>
    <real>${g}</real>
    <key>Red Component</key>
    <real>${r}</real>
  </dict>`;
}

describe('themes', () => {
  it('provides builtin themes and falls back to zyse-dark', () => {
    expect(BUILTIN_THEMES['zyse-dark']).toBeDefined();
    expect(BUILTIN_THEMES['zyse-light']).toBeDefined();
    expect(BUILTIN_THEMES['tokyo-night']).toBeDefined();
    expect(BUILTIN_THEMES['catppuccin-mocha']).toBeDefined();

    expect(resolveTheme('tokyo-night').id).toBe('tokyo-night');
    expect(resolveTheme('nonexistent-theme').id).toBe('zyse-dark');
    expect(
      resolveTheme('my-custom', {
        'my-custom': {
          name: 'My Custom',
          background: '#FFFFFF',
          foreground: '#111111',
          cursor: '#000000',
          selection_background: '#CBD5E1',
          black: '#000000',
          red: '#AA0000',
          green: '#00AA00',
          yellow: '#AA5500',
          blue: '#0000AA',
          magenta: '#AA00AA',
          cyan: '#00AAAA',
          white: '#AAAAAA',
          bright_black: '#555555',
          bright_red: '#FF5555',
          bright_green: '#55FF55',
          bright_yellow: '#FFFF55',
          bright_blue: '#5555FF',
          bright_magenta: '#FF55FF',
          bright_cyan: '#55FFFF',
          bright_white: '#FFFFFF',
        },
      }),
    ).toMatchObject({
      id: 'my-custom',
      name: 'My Custom',
      isDark: false,
      background: '#FFFFFF',
      brightWhite: '#FFFFFF',
    });
  });

  it('imports Windows Terminal JSON theme mapping all 16 ANSI colors + bg/fg/cursor', () => {
    const theme = importWindowsTerminalTheme(JSON.stringify(SAMPLE_WT_THEME));
    expect(theme.name).toBe('Nord Sample');
    expect(theme.isDark).toBe(true);
    expect(theme.background).toBe('#2E3440');
    expect(theme.foreground).toBe('#D8DEE9');
    expect(theme.cursor).toBe('#88C0D0');
    expect(theme.selectionBackground).toBe('#434C5E');
    expect(theme.black).toBe('#3B4252');
    expect(theme.red).toBe('#BF616A');
    expect(theme.green).toBe('#A3BE8C');
    expect(theme.yellow).toBe('#EBCB8B');
    expect(theme.blue).toBe('#81A1C1');
    expect(theme.magenta).toBe('#B48EAD');
    expect(theme.cyan).toBe('#88C0D0');
    expect(theme.white).toBe('#E5E9F0');
    expect(theme.brightBlack).toBe('#4C566A');
    expect(theme.brightRed).toBe('#BF616A');
    expect(theme.brightGreen).toBe('#A3BE8C');
    expect(theme.brightYellow).toBe('#EBCB8B');
    expect(theme.brightBlue).toBe('#81A1C1');
    expect(theme.brightMagenta).toBe('#B48EAD');
    expect(theme.brightCyan).toBe('#8FBCBB');
    expect(theme.brightWhite).toBe('#ECEFF4');
  });

  it('throws clear error for invalid Windows Terminal JSON', () => {
    expect(() => importWindowsTerminalTheme('{not json')).toThrow(/JSON/i);
    expect(() => importWindowsTerminalTheme(JSON.stringify({ name: 'Missing Colors' }))).toThrow(
      /缺少|无效/,
    );
    expect(() =>
      importWindowsTerminalTheme(
        JSON.stringify({ ...SAMPLE_WT_THEME, brightWhite: 'not-a-color' }),
      ),
    ).toThrow(/brightWhite|颜色/);
  });

  it('imports iTerm plist XML converting sRGB floats to #RRGGBB', () => {
    const entries = [
      makeItermDict('Background Color', 0.0, 0.0, 0.0),
      makeItermDict('Foreground Color', 1.0, 1.0, 1.0),
      makeItermDict('Cursor Color', 0.0, 0.5, 1.0),
      makeItermDict('Selection Color', 0.2, 0.4, 0.6),
      makeItermDict('Ansi 0 Color', 0.0, 0.0, 0.0),
      makeItermDict('Ansi 1 Color', 1.0, 0.0, 0.0),
      makeItermDict('Ansi 2 Color', 0.0, 1.0, 0.0),
      makeItermDict('Ansi 3 Color', 1.0, 1.0, 0.0),
      makeItermDict('Ansi 4 Color', 0.0, 0.0, 1.0),
      makeItermDict('Ansi 5 Color', 1.0, 0.0, 1.0),
      makeItermDict('Ansi 6 Color', 0.0, 1.0, 1.0),
      makeItermDict('Ansi 7 Color', 0.8, 0.8, 0.8),
      makeItermDict('Ansi 8 Color', 0.4, 0.4, 0.4),
      makeItermDict('Ansi 9 Color', 1.0, 0.2, 0.2),
      makeItermDict('Ansi 10 Color', 0.2, 1.0, 0.2),
      makeItermDict('Ansi 11 Color', 1.0, 1.0, 0.2),
      makeItermDict('Ansi 12 Color', 0.2, 0.2, 1.0),
      makeItermDict('Ansi 13 Color', 1.0, 0.2, 1.0),
      makeItermDict('Ansi 14 Color', 0.2, 1.0, 1.0),
      makeItermDict('Ansi 15 Color', 1.0, 1.0, 1.0),
    ].join('\n');

    const xml = `<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
${entries}
</dict>
</plist>`;

    const theme = importItermColors(xml);
    expect(theme.isDark).toBe(true);
    expect(theme.background).toBe('#000000');
    expect(theme.foreground).toBe('#FFFFFF');
    expect(theme.cursor).toBe('#0080FF');
    expect(theme.selectionBackground).toBe('#336699');
    expect(theme.red).toBe('#FF0000');
    expect(theme.green).toBe('#00FF00');
    expect(theme.blue).toBe('#0000FF');
    expect(theme.magenta).toBe('#FF00FF');
    expect(theme.cyan).toBe('#00FFFF');
    expect(theme.white).toBe('#CCCCCC');
    expect(theme.brightBlack).toBe('#666666');
    expect(theme.brightWhite).toBe('#FFFFFF');
  });

  it('rejects incomplete or invalid iTerm plist XML', () => {
    expect(() => importItermColors('<plist></plist>')).toThrow(/缺少|无效|dict/i);
    expect(() =>
      importItermColors(
        `<plist><dict>${makeItermDict('Background Color', 0, 0, 0)}</dict></plist>`,
      ),
    ).toThrow(/缺少/);
    expect(() =>
      importItermColors(
        `<plist><!-- unclosed comment <dict></dict></plist>`,
      ),
    ).toThrow(/注释/);
    expect(() =>
      importItermColors(
        `<plist><dict>
          <key>Background Color</key>
          <dict>
            <key>Red Component</key><real>0.5</integer>
            <key>Green Component</key><real>0.5</real>
            <key>Blue Component</key><real>0.5</real>
          </dict>
        </dict></plist>`,
      ),
    ).toThrow(/缺少|无效/);
    expect(() =>
      importItermColors(
        `<plist><dict>
          <key>Background Color</key>
          <dict>
            <key>Red Component</key><real>0.5abc</real>
            <key>Green Component</key><real>0.5</real>
            <key>Blue Component</key><real>0.5</real>
          </dict>
        </dict></plist>`,
      ),
    ).toThrow(/有效数字/);
  });

  it('normalizes 3/8-digit WT hex, handles omitted selectionBackground, and sanitizes custom colors', () => {
    const wt = {
      ...SAMPLE_WT_THEME,
      background: '#012',
      foreground: '#abcdef80',
    };
    delete (wt as Partial<typeof SAMPLE_WT_THEME>).selectionBackground;
    const imported = importWindowsTerminalTheme(JSON.stringify(wt));
    expect(imported.background).toBe('#001122');
    expect(imported.foreground).toBe('#ABCDEF80');
    expect(imported.selectionBackground).toMatch(/^rgba\(/);

    const sanitized = resolveTheme('untrusted', {
      untrusted: {
        name: 'Untrusted',
        background: '#fff; background: url(evil)',
        foreground: 'javascript:alert(1)',
        cursor: '#0D9488',
        selection_background: 'rgba(999, 0, 0, 0.5)',
        black: '#000',
        red: '#f00',
        green: '#0f0',
        yellow: '#ff0',
        blue: '#00f',
        magenta: '#f0f',
        cyan: '#0ff',
        white: '#fff',
        bright_black: 'bad',
        bright_red: '#f55',
        bright_green: '#5f5',
        bright_yellow: '#ff5',
        bright_blue: '#55f',
        bright_magenta: '#f5f',
        bright_cyan: '#5ff',
        bright_white: '#fff',
      },
    });
    expect(sanitized.background).toBe(BUILTIN_THEMES['zyse-dark'].background);
    expect(sanitized.foreground).toBe(BUILTIN_THEMES['zyse-dark'].foreground);
    expect(sanitized.cursor).toBe('#0D9488');
    expect(sanitized.brightBlack).toBe(BUILTIN_THEMES['zyse-dark'].brightBlack);
    expect(sanitized.selectionBackground).toMatch(/^rgba\(/);
  });

  it('supports scientific-notation iTerm RGB values and optional cursorColor in WT/iTerm', () => {
    const wtNoCursor = { ...SAMPLE_WT_THEME } as Partial<typeof SAMPLE_WT_THEME>;
    delete wtNoCursor.cursorColor;
    const wtParsed = importWindowsTerminalTheme(JSON.stringify(wtNoCursor));
    expect(wtParsed.cursor).toBe(wtParsed.foreground);

    const sciEntries = [
      `<key>Background Color</key><dict><key>Red Component</key><real>5.9604644775390625e-08</real><key>Green Component</key><real>0</real><key>Blue Component</key><real>1e-2</real></dict>`,
      `<key>Foreground Color</key><dict><key>Red Component</key><real>1e0</real><key>Green Component</key><real>1.0</real><key>Blue Component</key><real>1</real></dict>`,
      ...Array.from({ length: 16 }, (_, i) => makeItermDict(`Ansi ${i} Color`, 0.5, 0.5, 0.5)),
    ].join('\n');
    const itermParsed = importItermColors(`<plist><dict>${sciEntries}</dict></plist>`, 'Sci');
    expect(itermParsed.background).toBe('#000003');
    expect(itermParsed.foreground).toBe('#FFFFFF');
    expect(itermParsed.cursor).toBe('#FFFFFF');
  });
});
