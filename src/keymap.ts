export interface KeyEventLike {
  key: string;
  code?: string;
  ctrlKey: boolean;
  shiftKey: boolean;
  altKey: boolean;
  metaKey?: boolean;
}

export const DEFAULT_KEYBINDINGS: Record<string, string> = {
  'ctrl+shift+t': 'new_tab',
  'ctrl+shift+n': 'new_window',
  'ctrl+shift+w': 'close_pane',
  'ctrl+shift+d': 'split_right',
  'ctrl+shift+e': 'split_down',
  'alt+arrowleft': 'focus_left',
  'alt+arrowright': 'focus_right',
  'alt+arrowup': 'focus_up',
  'alt+arrowdown': 'focus_down',
  'ctrl+alt+arrowleft': 'resize_left',
  'ctrl+alt+arrowright': 'resize_right',
  'ctrl+alt+arrowup': 'resize_up',
  'ctrl+alt+arrowdown': 'resize_down',
  'ctrl+shift+enter': 'toggle_zoom',
  'ctrl+tab': 'next_tab',
  'ctrl+shift+tab': 'prev_tab',
  'ctrl+1': 'tab_1',
  'ctrl+2': 'tab_2',
  'ctrl+3': 'tab_3',
  'ctrl+4': 'tab_4',
  'ctrl+5': 'tab_5',
  'ctrl+6': 'tab_6',
  'ctrl+7': 'tab_7',
  'ctrl+8': 'tab_8',
  'ctrl+9': 'tab_9',
  'ctrl+shift+p': 'command_palette',
  'ctrl+r': 'history_search',
  'ctrl+shift+r': 'favorites',
  'ctrl+shift+g': 'dir_jump',
  'ctrl+shift+s': 'ssh_manager',
  'ctrl+arrowup': 'prev_block',
  'ctrl+arrowdown': 'next_block',
  'ctrl+shift+c': 'copy_or_copy_block',
  'ctrl+shift+v': 'paste',
  'ctrl+f': 'find',
  'ctrl+,': 'open_settings',
};

const BARE_MODIFIERS = new Set([
  'control',
  'ctrl',
  'alt',
  'option',
  'shift',
  'meta',
  'os',
  'super',
  'cmd',
  'altgraph',
]);

function formatCombo(
  ctrl: boolean,
  alt: boolean,
  shift: boolean,
  meta: boolean,
  key: string,
): string {
  const parts: string[] = [];
  if (ctrl) parts.push('ctrl');
  if (alt) parts.push('alt');
  if (shift) parts.push('shift');
  if (meta) parts.push('meta');
  parts.push(key);
  return parts.join('+');
}

export function normalizeCombo(e: KeyEventLike): string {
  const rawKey = e.key;
  if (!rawKey) return '';
  const key = rawKey === ' ' ? 'space' : rawKey.toLowerCase();
  if (BARE_MODIFIERS.has(key)) return '';
  return formatCombo(e.ctrlKey, e.altKey, e.shiftKey, Boolean(e.metaKey), key);
}

function normalizeComboString(combo: string): string {
  let ctrl = false;
  let alt = false;
  let shift = false;
  let meta = false;
  let key = '';

  for (const rawPart of combo.split('+')) {
    const part = rawPart === ' ' ? 'space' : rawPart.trim().toLowerCase();
    if (!part) continue;
    if (part === 'ctrl' || part === 'control') {
      ctrl = true;
    } else if (part === 'alt' || part === 'option') {
      alt = true;
    } else if (part === 'shift') {
      shift = true;
    } else if (part === 'meta' || part === 'super' || part === 'cmd') {
      meta = true;
    } else {
      key = part;
    }
  }

  if (!key) return '';
  return formatCombo(ctrl, alt, shift, meta, key);
}

/**
 * Resolves a key event to an action ID using `DEFAULT_KEYBINDINGS` and normalized `overrides`.
 * When `ctrlRTakeover` is `false` and no explicit override exists for `'ctrl+r'`,
 * returns `null` so the shell receives `Ctrl+R`. Explicit overrides (including
 * rebinding `history_search` to another combo, overriding `'ctrl+r'` to another
 * action, or unbinding via `''`) always take precedence.
 */
export function resolveAction(
  e: KeyEventLike,
  overrides: Record<string, string> = {},
  ctrlRTakeover = true,
): string | null {
  const combo = normalizeCombo(e);
  if (!combo) return null;

  const normalizedOverrides: Record<string, string> = {};
  for (const [rawCombo, action] of Object.entries(overrides)) {
    const norm = normalizeComboString(rawCombo);
    if (norm) normalizedOverrides[norm] = action;
  }

  if (Object.prototype.hasOwnProperty.call(normalizedOverrides, combo)) {
    const action = normalizedOverrides[combo];
    return action === '' ? null : action;
  }

  const defaultAction = DEFAULT_KEYBINDINGS[combo];
  if (!defaultAction) return null;
  if (defaultAction === 'history_search' && combo === 'ctrl+r' && !ctrlRTakeover) {
    return null;
  }
  return defaultAction;
}

/**
 * Returns a map from `actionId` to the active keybinding combo string,
 * reflecting `overrides` (including unbinding via `''`) and `ctrlRTakeover`.
 * When an action has both a default combo and an explicit override, the override wins.
 */
export function buildEffectiveShortcuts(
  overrides: Record<string, string> = {},
  ctrlRTakeover = true,
): Map<string, string> {
  const effectiveCombos = new Map<string, string>();
  for (const [combo, action] of Object.entries(DEFAULT_KEYBINDINGS)) {
    if (action === 'history_search' && combo === 'ctrl+r' && !ctrlRTakeover) {
      continue;
    }
    effectiveCombos.set(combo, action);
  }

  const overrideActionCombos = new Map<string, string>();
  for (const [rawCombo, action] of Object.entries(overrides)) {
    const norm = normalizeComboString(rawCombo);
    if (!norm) continue;
    if (action === '') {
      effectiveCombos.delete(norm);
    } else {
      effectiveCombos.set(norm, action);
      if (!overrideActionCombos.has(action)) {
        overrideActionCombos.set(action, norm);
      }
    }
  }

  const byAction = new Map<string, string>(overrideActionCombos);
  for (const [combo, action] of effectiveCombos.entries()) {
    if (!byAction.has(action)) {
      byAction.set(action, combo);
    }
  }
  return byAction;
}
