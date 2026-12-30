import { describe, expect, it } from 'vitest';
import {
  normalizeSortOrder,
  parseParams,
  prepareFavoriteCommand,
  renderTemplate,
} from './template';

describe('template parser', () => {
  it('parses parameter with default value', () => {
    expect(parseParams('git checkout -b {{branch:feat/demo}}')).toEqual([
      { name: 'branch', defaultValue: 'feat/demo' },
    ]);
  });

  it('splits on the first colon and preserves whitespace in defaultValue', () => {
    expect(parseParams('curl {{url:https://example.com:8080/api}}{{sep: }}')).toEqual([
      { name: 'url', defaultValue: 'https://example.com:8080/api' },
      { name: 'sep', defaultValue: ' ' },
    ]);
  });

  it('trims param names and returns empty list when no placeholders exist', () => {
    expect(parseParams('echo hello')).toEqual([]);
    expect(parseParams('echo {{ name :world}}')).toEqual([
      { name: 'name', defaultValue: 'world' },
    ]);
  });

  it('deduplicates repeated params and keeps first non-empty default', () => {
    expect(parseParams('deploy {{env}} --check {{env}}')).toEqual([
      { name: 'env', defaultValue: '' },
    ]);
    expect(parseParams('deploy {{env}} --target {{env:prod}} --copy {{env:staging}}')).toEqual([
      { name: 'env', defaultValue: 'prod' },
    ]);
    expect(parseParams('deploy {{env:dev}} --target {{env:prod}}')).toEqual([
      { name: 'env', defaultValue: 'dev' },
    ]);
  });

  it('ignores malformed placeholders without crashing', () => {
    expect(parseParams('echo {{}} {{   }} {{:default}} {{ok:1}}')).toEqual([
      { name: 'ok', defaultValue: '1' },
    ]);
  });

  it('renders provided values and falls back to defaultValue', () => {
    const tpl = 'git checkout -b {{branch:feat/demo}} && echo {{msg}}';
    expect(renderTemplate(tpl, { branch: 'fix/bug', msg: 'done' })).toBe(
      'git checkout -b fix/bug && echo done',
    );
    expect(renderTemplate(tpl, { branch: '', msg: '' })).toBe(
      'git checkout -b feat/demo && echo ',
    );
    expect(renderTemplate(tpl, {})).toBe('git checkout -b feat/demo && echo ');
  });

  it('applies merged default consistently across repeated params', () => {
    expect(renderTemplate('deploy {{env}} --target {{env:prod}}', {})).toBe(
      'deploy prod --target prod',
    );
  });

  it('leaves malformed tokens untouched', () => {
    expect(renderTemplate('echo {{}} {{   }} {{:val}} {{x:ok}}', { x: 'hi' })).toBe(
      'echo {{}} {{   }} {{:val}} hi',
    );
  });

  it('does not interpret $ replacement patterns in user values', () => {
    expect(renderTemplate('echo {{val}}', { val: '$PATH $$ $& $1 $` $\'' })).toBe(
      'echo $PATH $$ $& $1 $` $\'',
    );
  });

  it('does not read prototype keys when rendering', () => {
    expect(renderTemplate('{{constructor}}|{{toString:fallback}}|{{hasOwnProperty}}', {})).toBe(
      '|fallback|',
    );
  });

  it('supports __proto__ param values via null-prototype dictionary', () => {
    const values: Record<string, string> = Object.create(null);
    values['__proto__'] = 'custom';
    expect(renderTemplate('echo {{__proto__:default}}', values)).toBe('echo custom');
  });
});

describe('normalizeSortOrder', () => {
  it('handles finite numbers, numeric strings, and invalid values', () => {
    expect(normalizeSortOrder(0)).toBe(0);
    expect(normalizeSortOrder(12.9)).toBe(12);
    expect(normalizeSortOrder(-3)).toBe(-3);
    expect(normalizeSortOrder(-0.5)).toBe(0);
    expect(normalizeSortOrder(null)).toBe(0);
    expect(normalizeSortOrder(Number.NaN)).toBe(0);
    expect(normalizeSortOrder(Number.POSITIVE_INFINITY)).toBe(0);
    expect(normalizeSortOrder('42')).toBe(42);
    expect(normalizeSortOrder(' -7.8 ')).toBe(-7);
    expect(normalizeSortOrder('')).toBe(0);
    expect(normalizeSortOrder('abc')).toBe(0);
  });
});

describe('prepareFavoriteCommand', () => {
  it('strips trailing CR/LF on both execute and insert', () => {
    expect(prepareFavoriteCommand('echo hi\r\n', true)).toEqual({
      ok: true,
      command: 'echo hi',
    });
    expect(prepareFavoriteCommand('echo hi\n\r', false)).toEqual({
      ok: true,
      command: 'echo hi',
    });
    expect(prepareFavoriteCommand(' echo secret\r\n', false)).toEqual({
      ok: true,
      command: ' echo secret',
    });
  });

  it('rejects multiline commands when execute is false and allows them when true', () => {
    expect(prepareFavoriteCommand('echo a\necho b\r\n', false)).toEqual({
      ok: false,
      reason: '多行模板不支持「填入不执行」，请直接执行或改为单行',
    });
    expect(prepareFavoriteCommand('echo a\recho b', false)).toEqual({
      ok: false,
      reason: '多行模板不支持「填入不执行」，请直接执行或改为单行',
    });
    expect(prepareFavoriteCommand('echo a\necho b\r\n', true)).toEqual({
      ok: true,
      command: 'echo a\necho b',
    });
  });

  it('rejects empty commands after stripping trailing newlines', () => {
    expect(prepareFavoriteCommand('', true)).toEqual({
      ok: false,
      reason: '命令不能为空',
    });
    expect(prepareFavoriteCommand('   \r\n', false)).toEqual({
      ok: false,
      reason: '命令不能为空',
    });
  });
});
