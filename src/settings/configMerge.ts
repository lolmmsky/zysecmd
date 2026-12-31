import type { AppConfig } from '../ipc';

function canonicalize(value: unknown): unknown {
  if (Array.isArray(value)) {
    return value.map(canonicalize);
  }
  if (value !== null && typeof value === 'object') {
    const out: Record<string, unknown> = {};
    for (const key of Object.keys(value as Record<string, unknown>).sort()) {
      out[key] = canonicalize((value as Record<string, unknown>)[key]);
    }
    return out;
  }
  return value;
}

export function configsEqual(a: AppConfig, b: AppConfig): boolean {
  return JSON.stringify(canonicalize(a)) === JSON.stringify(canonicalize(b));
}

function valuesEqual(a: unknown, b: unknown): boolean {
  return JSON.stringify(canonicalize(a)) === JSON.stringify(canonicalize(b));
}

function mergeObjectFields<T extends object>(base: T, draft: T, latest: T): T {
  const out = { ...latest } as Record<string, unknown>;
  const baseRec = base as Record<string, unknown>;
  const draftRec = draft as Record<string, unknown>;
  for (const key of Object.keys(draftRec)) {
    if (!valuesEqual(draftRec[key], baseRec[key])) {
      out[key] = draftRec[key];
    }
  }
  return out as T;
}

function mergeRecordMap<V>(
  base: Record<string, V>,
  draft: Record<string, V>,
  latest: Record<string, V>,
): Record<string, V> {
  const out: Record<string, V> = { ...latest };
  const keys = new Set([...Object.keys(base), ...Object.keys(draft)]);
  for (const key of keys) {
    const inBase = Object.prototype.hasOwnProperty.call(base, key);
    const inDraft = Object.prototype.hasOwnProperty.call(draft, key);
    if (inBase && !inDraft) {
      delete out[key];
    } else if (!inBase && inDraft) {
      out[key] = draft[key];
    } else if (inBase && inDraft && !valuesEqual(draft[key], base[key])) {
      out[key] = draft[key];
    }
  }
  return out;
}

/**
 * 3-way merges user edits (`base` -> `draft`) on top of the latest on-disk config (`latest`)
 * so saving from the Settings modal does not clobber concurrent external `config.toml` edits.
 */
export function mergeConfigChanges(
  base: AppConfig,
  draft: AppConfig,
  latest: AppConfig,
): AppConfig {
  return {
    general: mergeObjectFields(base.general, draft.general, latest.general),
    appearance: mergeObjectFields(base.appearance, draft.appearance, latest.appearance),
    history: mergeObjectFields(base.history, draft.history, latest.history),
    profiles: valuesEqual(draft.profiles, base.profiles)
      ? latest.profiles.map((p) => ({ ...p, args: [...p.args] }))
      : draft.profiles.map((p) => ({ ...p, args: [...p.args] })),
    keybindings: mergeRecordMap(base.keybindings, draft.keybindings, latest.keybindings),
    custom_themes: mergeRecordMap(
      base.custom_themes ?? {},
      draft.custom_themes ?? {},
      latest.custom_themes ?? {},
    ),
  };
}
