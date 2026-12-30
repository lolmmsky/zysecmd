export interface TemplateParam {
  name: string;
  defaultValue: string;
}

const TOKEN_RE = /\{\{([^{}]*)\}\}/g;

function parseToken(raw: string): TemplateParam | null {
  const colonIdx = raw.indexOf(':');
  const name = (colonIdx === -1 ? raw : raw.slice(0, colonIdx)).trim();
  if (!name) return null;
  const defaultValue = colonIdx === -1 ? '' : raw.slice(colonIdx + 1);
  return { name, defaultValue };
}

export function parseParams(template: string): TemplateParam[] {
  const params: TemplateParam[] = [];
  const indexByName = new Map<string, number>();

  for (const match of template.matchAll(TOKEN_RE)) {
    const token = parseToken(match[1]);
    if (!token) continue;

    const existingIdx = indexByName.get(token.name);
    if (existingIdx === undefined) {
      indexByName.set(token.name, params.length);
      params.push(token);
    } else if (params[existingIdx].defaultValue === '' && token.defaultValue !== '') {
      params[existingIdx].defaultValue = token.defaultValue;
    }
  }

  return params;
}

export function renderTemplate(template: string, values: Record<string, string>): string {
  const defaults = new Map<string, string>();
  for (const param of parseParams(template)) {
    defaults.set(param.name, param.defaultValue);
  }

  return template.replace(TOKEN_RE, (match, raw: string) => {
    const token = parseToken(raw);
    if (!token) return match;

    const provided = Object.prototype.hasOwnProperty.call(values, token.name)
      ? values[token.name]
      : undefined;
    if (provided !== undefined && provided.length > 0) {
      return provided;
    }
    return defaults.get(token.name) ?? token.defaultValue;
  });
}

export function normalizeSortOrder(value: unknown): number {
  if (typeof value === 'number') {
    if (!Number.isFinite(value)) return 0;
    const truncated = Math.trunc(value);
    return truncated === 0 ? 0 : truncated;
  }
  if (typeof value === 'string') {
    const trimmed = value.trim();
    if (!trimmed) return 0;
    const parsed = Number(trimmed);
    if (!Number.isFinite(parsed)) return 0;
    const truncated = Math.trunc(parsed);
    return truncated === 0 ? 0 : truncated;
  }
  return 0;
}

export type PrepareFavoriteResult =
  | { ok: true; command: string }
  | { ok: false; reason: string };

export function prepareFavoriteCommand(
  rendered: string,
  execute: boolean,
): PrepareFavoriteResult {
  const stripped = rendered.replace(/[\r\n]+$/, '');
  if (stripped.trim().length === 0) {
    return { ok: false, reason: '命令不能为空' };
  }
  if (!execute && /[\r\n]/.test(stripped)) {
    return {
      ok: false,
      reason: '多行模板不支持「填入不执行」，请直接执行或改为单行',
    };
  }
  return { ok: true, command: stripped };
}
