import { describe, expect, it } from 'vitest';
import {
  applyActionOverride,
  buildEffectiveShortcuts,
  DEFAULT_KEYBINDINGS,
  normalizeCombo,
  normalizeComboString,
  resolveAction,
  type KeyEventLike,
} from './keymap';

function ev(partial: Partial<KeyEventLike> & { key: string }): KeyEventLike {
  return {
    ctrlKey: false,
    shiftKey: false,
    altKey: false,
    ...partial,
  };
}

describe('keymap', () => {
  it('defines all Spec 4.2 default keybindings', () => {
    expect(DEFAULT_KEYBINDINGS['ctrl+shift+t']).toBe('new_tab');
    expect(DEFAULT_KEYBINDINGS['ctrl+shift+n']).toBe('new_window');
    expect(DEFAULT_KEYBINDINGS['ctrl+shift+w']).toBe('close_pane');
    expect(DEFAULT_KEYBINDINGS['ctrl+shift+d']).toBe('split_right');
    expect(DEFAULT_KEYBINDINGS['ctrl+shift+e']).toBe('split_down');
    expect(DEFAULT_KEYBINDINGS['alt+arrowleft']).toBe('focus_left');
    expect(DEFAULT_KEYBINDINGS['alt+arrowright']).toBe('focus_right');
    expect(DEFAULT_KEYBINDINGS['alt+arrowup']).toBe('focus_up');
    expect(DEFAULT_KEYBINDINGS['alt+arrowdown']).toBe('focus_down');
    expect(DEFAULT_KEYBINDINGS['ctrl+alt+arrowleft']).toBe('resize_left');
    expect(DEFAULT_KEYBINDINGS['ctrl+alt+arrowright']).toBe('resize_right');
    expect(DEFAULT_KEYBINDINGS['ctrl+alt+arrowup']).toBe('resize_up');
    expect(DEFAULT_KEYBINDINGS['ctrl+alt+arrowdown']).toBe('resize_down');
    expect(DEFAULT_KEYBINDINGS['ctrl+shift+enter']).toBe('toggle_zoom');
    expect(DEFAULT_KEYBINDINGS['ctrl+tab']).toBe('next_tab');
    expect(DEFAULT_KEYBINDINGS['ctrl+shift+tab']).toBe('prev_tab');
    for (let i = 1; i <= 9; i++) {
      expect(DEFAULT_KEYBINDINGS[`ctrl+${i}`]).toBe(`tab_${i}`);
    }
    expect(DEFAULT_KEYBINDINGS['ctrl+shift+p']).toBe('command_palette');
    expect(DEFAULT_KEYBINDINGS['ctrl+r']).toBe('history_search');
    expect(DEFAULT_KEYBINDINGS['ctrl+shift+r']).toBe('favorites');
    expect(DEFAULT_KEYBINDINGS['ctrl+shift+g']).toBe('dir_jump');
    expect(DEFAULT_KEYBINDINGS['ctrl+shift+s']).toBe('ssh_manager');
    expect(DEFAULT_KEYBINDINGS['ctrl+arrowup']).toBe('prev_block');
    expect(DEFAULT_KEYBINDINGS['ctrl+arrowdown']).toBe('next_block');
    expect(DEFAULT_KEYBINDINGS['ctrl+shift+c']).toBe('copy_or_copy_block');
    expect(DEFAULT_KEYBINDINGS['ctrl+shift+v']).toBe('paste');
    expect(DEFAULT_KEYBINDINGS['ctrl+f']).toBe('find');
    expect(DEFAULT_KEYBINDINGS['ctrl+,']).toBe('open_settings');
    expect(Object.keys(DEFAULT_KEYBINDINGS)).toHaveLength(36);
  });

  it('normalizeCombo orders modifiers as ctrl+alt+shift+<key>, lowercases, maps space, and ignores bare modifiers', () => {
    expect(
      normalizeCombo(ev({ key: 'T', ctrlKey: true, shiftKey: true, altKey: true })),
    ).toBe('ctrl+alt+shift+t');
    expect(normalizeCombo(ev({ key: ' ', ctrlKey: true }))).toBe('ctrl+space');
    expect(normalizeCombo(ev({ key: 'Control', ctrlKey: true }))).toBe('');
    expect(normalizeCombo(ev({ key: 'Shift', shiftKey: true }))).toBe('');
    expect(normalizeCombo(ev({ key: 'Alt', altKey: true }))).toBe('');
    expect(normalizeCombo(ev({ key: 'Meta', metaKey: true }))).toBe('');
    expect(normalizeCombo(ev({ key: 'r', metaKey: true }))).toBe('meta+r');
    expect(normalizeCombo(ev({ key: ',' , ctrlKey: true }))).toBe('ctrl+,');
  });

  it('resolveAction handles defaults, tab_1..tab_9, and ctrlRTakeover', () => {
    expect(resolveAction(ev({ key: 'r', ctrlKey: true }), {}, true)).toBe('history_search');
    expect(resolveAction(ev({ key: 'r', ctrlKey: true }), {}, false)).toBeNull();
    expect(resolveAction(ev({ key: 'r', ctrlKey: true }))).toBe('history_search');

    for (let i = 1; i <= 9; i++) {
      expect(resolveAction(ev({ key: String(i), ctrlKey: true }), {}, true)).toBe(`tab_${i}`);
    }

    expect(resolveAction(ev({ key: 'Control', ctrlKey: true }), {}, true)).toBeNull();
    expect(resolveAction(ev({ key: 'x', ctrlKey: true }), {}, true)).toBeNull();
  });

  it('resolveAction normalizes override keys and respects explicit ctrl+r and history_search overrides', () => {
    const overrides = {
      'Shift+Ctrl+T': 'custom_new_tab',
      'Control+K': 'history_search',
      'ctrl+f': '',
    };

    expect(resolveAction(ev({ key: 'T', ctrlKey: true, shiftKey: true }), overrides, true)).toBe(
      'custom_new_tab',
    );
    expect(resolveAction(ev({ key: 'k', ctrlKey: true }), overrides, false)).toBe(
      'history_search',
    );
    expect(resolveAction(ev({ key: 'r', ctrlKey: true }), overrides, false)).toBeNull();
    expect(resolveAction(ev({ key: 'f', ctrlKey: true }), overrides, true)).toBeNull();

    // Explicit override on ctrl+r wins even when ctrlRTakeover is false
    expect(
      resolveAction(ev({ key: 'r', ctrlKey: true }), { 'Ctrl+R': 'open_settings' }, false),
    ).toBe('open_settings');
    expect(
      resolveAction(ev({ key: 'r', ctrlKey: true }), { 'ctrl+r': 'history_search' }, false),
    ).toBe('history_search');
  });

  it('buildEffectiveShortcuts reflects defaults, ctrlRTakeover, unbinding, and rebinding', () => {
    const defaults = buildEffectiveShortcuts({}, true);
    expect(defaults.get('history_search')).toBe('ctrl+r');
    expect(defaults.get('command_palette')).toBe('ctrl+shift+p');

    const noTakeover = buildEffectiveShortcuts({}, false);
    expect(noTakeover.has('history_search')).toBe(false);

    const customized = buildEffectiveShortcuts(
      {
        'ctrl+f': '',
        'ctrl+r': '',
        'Control+K': 'history_search',
        'Shift+Alt+P': 'command_palette',
      },
      true,
    );
    expect(customized.has('find')).toBe(false);
    expect(customized.get('history_search')).toBe('ctrl+k');
    expect(customized.get('command_palette')).toBe('alt+shift+p');
  });

  it('normalizeComboString supports plus key, canonical ordering, and rejects malformed combos', () => {
    expect(normalizeComboString('ctrl++')).toBe('ctrl++');
    expect(normalizeComboString('ctrl+shift++')).toBe('ctrl+shift++');
    expect(normalizeComboString('ctrl+plus')).toBe('ctrl++');
    expect(normalizeComboString('+')).toBe('+');
    expect(normalizeComboString('Shift+Ctrl+T')).toBe('ctrl+shift+t');
    expect(normalizeComboString('ctrl+')).toBe('');
    expect(normalizeComboString('ctrl++a')).toBe('');
    expect(normalizeComboString('ctrl+shift')).toBe('');
  });

  it('handles BTreeMap-ordered unbind collisions and swapping defaults cleanly', () => {
    const collided = { 'alt+ctrl+k': 'find', 'ctrl+alt+k': '' };
    expect(resolveAction(ev({ key: 'k', ctrlKey: true, altKey: true }), collided, true)).toBe(
      'find',
    );
    expect(buildEffectiveShortcuts(collided, true).get('find')).toBe('ctrl+alt+k');

    const step1 = applyActionOverride({}, 'find', 'ctrl+f', 'ctrl+r');
    expect(step1.ok).toBe(true);
    if (!step1.ok) return;
    const step2 = applyActionOverride(step1.keybindings, 'history_search', 'ctrl+r', 'ctrl+f');
    expect(step2.ok).toBe(true);
    if (!step2.ok) return;
    expect(resolveAction(ev({ key: 'r', ctrlKey: true }), step2.keybindings, true)).toBe('find');
    expect(resolveAction(ev({ key: 'f', ctrlKey: true }), step2.keybindings, true)).toBe(
      'history_search',
    );

    const normalizedSave = applyActionOverride({}, 'find', 'ctrl+f', 'Shift+Alt+K');
    expect(normalizedSave).toEqual({
      ok: true,
      keybindings: { 'ctrl+f': '', 'alt+shift+k': 'find' },
    });
    expect(applyActionOverride({}, 'find', 'ctrl+f', 'ctrl+').ok).toBe(false);
  });
});
