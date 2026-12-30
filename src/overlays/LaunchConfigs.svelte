<script lang="ts">
  import { onDestroy, onMount, tick } from 'svelte';
  import {
    layoutDelete,
    layoutList,
    layoutLoad,
    layoutSave,
    windowNew,
    type LayoutSummary,
  } from '../ipc';
  import { formatRelativeTime } from './format';

  const LAST_SESSION_KEY = '__last_session__';

  interface Props {
    canSave: boolean;
    getCurrentLayoutJson: () => string;
    onAppendLayout: (name: string, json: string) => string | null;
    onClose: () => void;
  }

  let { canSave, getCurrentLayoutJson, onAppendLayout, onClose }: Props = $props();

  let layouts = $state<LayoutSummary[]>([]);
  let loading = $state(false);
  let saving = $state(false);
  let busyName = $state<string | null>(null);
  let saveName = $state('');
  let errorMsg = $state<string | null>(null);
  let statusMsg = $state<string | null>(null);
  let confirmDeleteName = $state<string | null>(null);
  let selectedIndex = $state(0);

  let nameInputEl = $state<HTMLInputElement | undefined>();
  let listEl = $state<HTMLDivElement | undefined>();
  let destroyed = false;

  $effect(() => {
    const len = layouts.length;
    if (len === 0) {
      selectedIndex = 0;
    } else if (selectedIndex >= len) {
      selectedIndex = len - 1;
    }
  });

  export function handleEscape(): boolean {
    if (confirmDeleteName !== null) {
      confirmDeleteName = null;
      return true;
    }
    return false;
  }

  function scrollSelectedIntoView() {
    requestAnimationFrame(() => {
      const item = listEl?.querySelector<HTMLElement>(`[data-index="${selectedIndex}"]`);
      item?.scrollIntoView({ block: 'nearest' });
    });
  }

  async function loadLayouts(selectName?: string) {
    loading = true;
    errorMsg = null;
    try {
      const rows = await layoutList();
      if (destroyed) return;
      layouts = rows;
      if (selectName) {
        const idx = rows.findIndex((item) => item.name === selectName);
        selectedIndex = idx >= 0 ? idx : 0;
        scrollSelectedIntoView();
      }
    } catch (err) {
      if (!destroyed) {
        errorMsg = err instanceof Error ? err.message : String(err);
      }
    } finally {
      if (!destroyed) {
        loading = false;
      }
    }
  }

  async function handleSave() {
    if (saving || !canSave) return;
    const trimmed = saveName.trim();
    if (!trimmed) {
      errorMsg = '启动配置名称不能为空';
      return;
    }
    if (trimmed === LAST_SESSION_KEY) {
      errorMsg = `名称不能为保留关键字 "${LAST_SESSION_KEY}"`;
      return;
    }

    saving = true;
    errorMsg = null;
    statusMsg = null;
    try {
      const json = getCurrentLayoutJson();
      await layoutSave(trimmed, json);
      if (destroyed) return;
      saveName = '';
      confirmDeleteName = null;
      statusMsg = `已保存启动配置 "${trimmed}"`;
      await loadLayouts(trimmed);
      await tick();
      nameInputEl?.focus();
    } catch (err) {
      if (!destroyed) {
        errorMsg = err instanceof Error ? err.message : String(err);
      }
    } finally {
      if (!destroyed) {
        saving = false;
      }
    }
  }

  async function handleOpenNewWindow(name: string) {
    if (busyName !== null) return;
    busyName = name;
    errorMsg = null;
    statusMsg = null;
    confirmDeleteName = null;
    try {
      await windowNew({ layoutName: name });
      if (!destroyed) {
        onClose();
      }
    } catch (err) {
      if (!destroyed) {
        errorMsg = err instanceof Error ? err.message : String(err);
      }
    } finally {
      if (!destroyed) {
        busyName = null;
      }
    }
  }

  async function handleAppendCurrent(name: string) {
    if (busyName !== null) return;
    busyName = name;
    errorMsg = null;
    statusMsg = null;
    confirmDeleteName = null;
    try {
      const json = await layoutLoad(name);
      if (destroyed) return;
      if (json === null) {
        errorMsg = `未找到启动配置 "${name}"`;
        await loadLayouts();
        return;
      }
      const errText = onAppendLayout(name, json);
      if (errText) {
        errorMsg = errText;
        return;
      }
      onClose();
    } catch (err) {
      if (!destroyed) {
        errorMsg = err instanceof Error ? err.message : String(err);
      }
    } finally {
      if (!destroyed) {
        busyName = null;
      }
    }
  }

  async function handleDelete(name: string) {
    if (busyName !== null || name === LAST_SESSION_KEY) return;
    busyName = name;
    errorMsg = null;
    statusMsg = null;
    try {
      await layoutDelete(name);
      if (destroyed) return;
      layouts = layouts.filter((item) => item.name !== name);
      confirmDeleteName = null;
      statusMsg = `已删除启动配置 "${name}"`;
    } catch (err) {
      if (!destroyed) {
        errorMsg = err instanceof Error ? err.message : String(err);
      }
    } finally {
      if (!destroyed) {
        busyName = null;
      }
    }
  }

  function handleKeyDown(e: KeyboardEvent) {
    if (e.key === 'Escape') {
      e.preventDefault();
      e.stopPropagation();
      if (!handleEscape()) {
        onClose();
      }
    } else if (e.key === 'ArrowDown' && layouts.length > 0) {
      e.preventDefault();
      selectedIndex = (selectedIndex + 1) % layouts.length;
      confirmDeleteName = null;
      scrollSelectedIntoView();
    } else if (e.key === 'ArrowUp' && layouts.length > 0) {
      e.preventDefault();
      selectedIndex = (selectedIndex - 1 + layouts.length) % layouts.length;
      confirmDeleteName = null;
      scrollSelectedIntoView();
    }
  }

  onMount(() => {
    nameInputEl?.focus();
    void loadLayouts();
  });

  onDestroy(() => {
    destroyed = true;
  });
</script>

<div
  class="overlay-backdrop"
  role="presentation"
  onclick={(e) => {
    if (e.target === e.currentTarget) {
      onClose();
    }
  }}
>
  <div class="overlay-card" role="dialog" aria-modal="true" aria-label="启动配置">
    <div class="overlay-header">
      <span class="overlay-badge">启动配置</span>
      <span class="header-desc">保存或一键打开窗口/标签/分屏布局</span>
      <button type="button" class="close-btn" aria-label="关闭启动配置" onclick={onClose}>
        ×
      </button>
    </div>

    <form
      class="save-bar"
      onsubmit={(e) => {
        e.preventDefault();
        void handleSave();
      }}
    >
      <input
        type="text"
        class="save-input"
        placeholder="输入名称，将当前窗口布局保存为启动配置..."
        bind:this={nameInputEl}
        bind:value={saveName}
        onkeydown={handleKeyDown}
        aria-label="启动配置名称"
        autocomplete="off"
        spellcheck="false"
      />
      <button type="submit" class="btn btn-primary" disabled={saving || !canSave}>
        {saving ? '保存中...' : '保存当前布局'}
      </button>
    </form>

    {#if errorMsg}
      <div class="overlay-error" role="alert">{errorMsg}</div>
    {/if}

    {#if statusMsg}
      <div class="overlay-status" role="status">{statusMsg}</div>
    {/if}

    <div class="overlay-list" role="listbox" aria-label="已保存的启动配置" bind:this={listEl}>
      {#if layouts.length === 0}
        <div class="empty-state">
          {#if loading}
            加载中...
          {:else}
            暂无启动配置，可在上方输入名称保存当前窗口布局
          {/if}
        </div>
      {:else}
        {#each layouts as item, idx (item.name)}
          <div
            class={['result-row', idx === selectedIndex && 'selected']}
            role="option"
            aria-selected={idx === selectedIndex}
            data-index={idx}
            tabindex="-1"
            onmouseenter={() => {
              selectedIndex = idx;
            }}
            onclick={() => {
              selectedIndex = idx;
            }}
            onkeydown={(e) => {
              if (e.target === e.currentTarget && e.key === 'Enter') {
                void handleOpenNewWindow(item.name);
              }
            }}
          >
            <div class="result-main">
              <div class="result-name" title={item.name}>{item.name}</div>
              <div class="result-meta">更新于 {formatRelativeTime(item.updatedAt)}</div>
            </div>

            <div class="row-actions">
              <button
                type="button"
                class="row-action-btn primary-action"
                disabled={busyName !== null}
                aria-label={`在新窗口打开启动配置 ${item.name}`}
                onclick={(e) => {
                  e.stopPropagation();
                  void handleOpenNewWindow(item.name);
                }}
              >
                新窗口打开
              </button>
              <button
                type="button"
                class="row-action-btn"
                disabled={busyName !== null}
                aria-label={`追加启动配置 ${item.name} 到当前窗口`}
                onclick={(e) => {
                  e.stopPropagation();
                  void handleAppendCurrent(item.name);
                }}
              >
                追加到当前窗口
              </button>
              {#if confirmDeleteName === item.name}
                <button
                  type="button"
                  class="row-action-btn danger-confirm"
                  disabled={busyName !== null}
                  aria-label={`确认删除启动配置 ${item.name}`}
                  onclick={(e) => {
                    e.stopPropagation();
                    void handleDelete(item.name);
                  }}
                >
                  确认删除
                </button>
              {:else}
                <button
                  type="button"
                  class="row-action-btn delete-btn"
                  disabled={busyName !== null}
                  aria-label={`删除启动配置 ${item.name}`}
                  onclick={(e) => {
                    e.stopPropagation();
                    confirmDeleteName = item.name;
                  }}
                >
                  删除
                </button>
              {/if}
            </div>
          </div>
        {/each}
      {/if}
    </div>

    <div class="overlay-footer">
      <span>仅保存布局、Profile 与目录，不保存屏幕输出</span>
      <span>同名保存会覆盖原配置</span>
      <span>Esc 关闭</span>
    </div>
  </div>
</div>

<style>
  .overlay-backdrop {
    position: fixed;
    inset: 0;
    z-index: 1500;
    display: flex;
    align-items: flex-start;
    justify-content: center;
    padding-top: min(11vh, 84px);
    background-color: rgba(2, 6, 23, 0.62);
    backdrop-filter: blur(2px);
  }

  .overlay-card {
    width: min(680px, calc(100vw - 32px));
    max-height: min(74vh, 560px);
    display: flex;
    flex-direction: column;
    overflow: hidden;
    background-color: var(--bg-chrome);
    border: 1px solid var(--border);
    border-radius: 10px;
    box-shadow: 0 24px 56px rgba(2, 6, 23, 0.72);
  }

  .overlay-header {
    display: flex;
    align-items: center;
    gap: 10px;
    padding: 10px 12px;
    border-bottom: 1px solid var(--border);
    background-color: var(--bg);
  }

  .overlay-badge {
    flex-shrink: 0;
    padding: 2px 7px;
    border: 1px solid var(--border);
    border-radius: 4px;
    background-color: var(--bg-elevated);
    color: var(--accent);
    font-size: 11.5px;
    font-weight: 500;
  }

  .header-desc {
    flex: 1 1 auto;
    min-width: 0;
    color: var(--fg-muted);
    font-size: 12px;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  .close-btn {
    flex-shrink: 0;
    width: 24px;
    height: 24px;
    padding: 0;
    border: none;
    border-radius: 4px;
    background: transparent;
    color: var(--fg-muted);
    font-size: 16px;
    line-height: 1;
    cursor: pointer;
  }

  .close-btn:hover {
    background-color: rgba(148, 163, 184, 0.16);
    color: var(--fg);
  }

  .save-bar {
    display: flex;
    align-items: center;
    gap: 8px;
    padding: 10px 12px;
    border-bottom: 1px solid var(--border-subtle);
    background-color: rgba(15, 23, 42, 0.6);
  }

  .save-input {
    flex: 1 1 auto;
    min-width: 0;
    padding: 6px 9px;
    border: 1px solid var(--border);
    border-radius: 6px;
    background-color: var(--bg);
    color: var(--fg);
    font-family: var(--font-ui);
    font-size: 13px;
    outline: none;
    transition: border-color 110ms ease;
  }

  .save-input:focus {
    border-color: var(--accent);
  }

  .save-input::placeholder {
    color: var(--fg-muted);
  }

  .btn {
    flex-shrink: 0;
    padding: 6px 12px;
    border: 1px solid transparent;
    border-radius: 6px;
    font-size: 12.5px;
    font-weight: 500;
    cursor: pointer;
    transition: background-color 100ms ease, opacity 100ms ease;
  }

  .btn:disabled {
    opacity: 0.55;
    cursor: not-allowed;
  }

  .btn-primary {
    background-color: var(--accent);
    color: #0b1220;
  }

  .btn-primary:hover:not(:disabled) {
    background-color: #5eead4;
  }

  .overlay-error {
    padding: 6px 12px;
    background-color: rgba(69, 10, 10, 0.5);
    border-bottom: 1px solid rgba(239, 68, 68, 0.4);
    color: #fca5a5;
    font-size: 12px;
  }

  .overlay-status {
    padding: 6px 12px;
    background-color: rgba(15, 118, 110, 0.22);
    border-bottom: 1px solid rgba(45, 212, 191, 0.35);
    color: var(--accent);
    font-size: 12px;
  }

  .overlay-list {
    flex: 1 1 auto;
    min-height: 110px;
    overflow-y: auto;
    padding: 4px;
  }

  .empty-state {
    padding: 28px 16px;
    text-align: center;
    color: var(--fg-muted);
    font-size: 13px;
  }

  .result-row {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 10px;
    padding: 9px 10px;
    border-left: 2px solid transparent;
    border-radius: 6px;
    transition: background-color 90ms ease, border-color 90ms ease;
  }

  .result-row.selected {
    background-color: rgba(45, 212, 191, 0.12);
    border-left-color: var(--accent);
  }

  .result-main {
    flex: 1 1 auto;
    min-width: 0;
    display: flex;
    flex-direction: column;
    gap: 2px;
  }

  .result-name {
    font-size: 13px;
    font-weight: 600;
    color: var(--fg);
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  .result-meta {
    font-size: 11.5px;
    color: var(--fg-muted);
  }

  .row-actions {
    flex-shrink: 0;
    display: flex;
    align-items: center;
    gap: 5px;
  }

  .row-action-btn {
    padding: 4px 8px;
    border: 1px solid var(--border);
    border-radius: 5px;
    background-color: var(--bg-elevated);
    color: var(--fg-muted);
    font-size: 11.5px;
    cursor: pointer;
    transition: background-color 90ms ease, border-color 90ms ease, color 90ms ease;
  }

  .row-action-btn:hover:not(:disabled) {
    color: var(--fg);
    border-color: var(--fg-muted);
  }

  .row-action-btn:disabled {
    opacity: 0.5;
    cursor: not-allowed;
  }

  .row-action-btn.primary-action {
    border-color: rgba(45, 212, 191, 0.45);
    color: var(--accent);
  }

  .row-action-btn.primary-action:hover:not(:disabled) {
    border-color: var(--accent);
    background-color: rgba(45, 212, 191, 0.14);
    color: var(--accent);
  }

  .row-action-btn.delete-btn:hover:not(:disabled),
  .row-action-btn.danger-confirm {
    background-color: rgba(239, 68, 68, 0.18);
    border-color: rgba(239, 68, 68, 0.45);
    color: #fca5a5;
  }

  .overlay-footer {
    display: flex;
    flex-wrap: wrap;
    gap: 14px;
    padding: 7px 12px;
    border-top: 1px solid var(--border-subtle);
    background-color: var(--bg);
    color: var(--fg-muted);
    font-size: 11.5px;
  }

  @media (max-width: 560px) {
    .result-row {
      flex-direction: column;
      align-items: flex-start;
    }

    .row-actions {
      flex-wrap: wrap;
    }
  }
</style>
