import { describe, expect, it } from 'vitest';
import type { AppConfig, CustomTheme } from '../ipc';
import { configsEqual, mergeConfigChanges } from './configMerge';

function makeTheme(name: string): CustomTheme {
  return {
    name,
    background: '#111111',
    foreground: '#eeeeee',
    cursor: '#00ff00',
    black: '#000000',
    red: '#ff0000',
    green: '#00ff00',
    yellow: '#ffff00',
    blue: '#0000ff',
    magenta: '#ff00ff',
    cyan: '#00ffff',
    white: '#ffffff',
    bright_black: '#444444',
    bright_red: '#ff4444',
    bright_green: '#44ff44',
    bright_yellow: '#ffff44',
    bright_blue: '#4444ff',
    bright_magenta: '#ff44ff',
    bright_cyan: '#44ffff',
    bright_white: '#ffffff',
  };
}

function makeConfig(): AppConfig {
  return {
    general: {
      default_profile: 'cmd',
      restore_session: 'always',
      confirm_close_running: true,
      notify_after_secs: 10,
      show_status_bar: true,
      minimize_to_tray: true,
      global_hotkey: '',
    },
    appearance: {
      theme: 'zyse-dark',
      font_family: 'Cascadia Mono',
      font_size: 14,
      line_height: 1.2,
      opacity: 1,
      cursor: 'bar',
    },
    history: {
      capture_from_shell: true,
      ignore_leading_space: true,
      ignore_patterns: ['^secret'],
      retention_days: 180,
      ctrl_r_takeover: true,
    },
    profiles: [{ name: 'cmd', command: 'cmd.exe', args: [], shell_integration: true }],
    keybindings: { 'ctrl+f': '', 'ctrl+k': 'find' },
    custom_themes: { keep: makeTheme('Keep'), drop: makeTheme('Drop') },
  };
}

describe('configMerge', () => {
  it('preserves external config.toml changes while applying user edits', () => {
    const base = makeConfig();
    const draft = structuredClone(base);
    draft.general.notify_after_secs = 30;
    draft.keybindings['ctrl+j'] = 'next_tab';
    delete draft.keybindings['ctrl+k'];
    delete draft.custom_themes.drop;

    const latest = structuredClone(base);
    latest.appearance.font_size = 18;
    latest.profiles.push({ name: 'pwsh', command: 'pwsh.exe', args: [], shell_integration: true });
    latest.keybindings['ctrl+shift+z'] = 'toggle_zoom';
    latest.custom_themes.external = makeTheme('External');

    const merged = mergeConfigChanges(base, draft, latest);
    expect(merged.general.notify_after_secs).toBe(30);
    expect(merged.appearance.font_size).toBe(18);
    expect(merged.profiles).toHaveLength(2);
    expect(merged.keybindings).toEqual({
      'ctrl+f': '',
      'ctrl+j': 'next_tab',
      'ctrl+shift+z': 'toggle_zoom',
    });
    expect(Object.keys(merged.custom_themes).sort()).toEqual(['external', 'keep']);
    expect(configsEqual(merged, merged)).toBe(true);
    expect(configsEqual(base, draft)).toBe(false);
  });
});
