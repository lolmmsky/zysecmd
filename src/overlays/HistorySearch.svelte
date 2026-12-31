<script lang="ts">
  import { onDestroy, onMount } from 'svelte';
  import { historyDelete, historySearch, type HistoryHit } from '../ipc';
  import { formatRelativeTime } from './format';

  interface Props {
    cwd: string | null;
    onClose: () => void;
    onSelect: (command: string, execute: boolean) => void;
  }

  let { cwd, onClose, onSelect }: Props = $props();

  let query = $state('');
  let hits = $state<HistoryHit[]>([]);
  let selectedIndex = $state(0);
  let loading = $state(false);
  let errorMsg = $state<string | null>(null);
  let inputEl = $state<HTMLInputElement | undefined>();
  let listEl = $state<HTMLDivElement | undefined>();

  let requestSeq = 0;
  let lastQuery = '';
  let mounted = true;
  const pendingDeletes = new Set<string>();
  const deletedCommands = new Set<string>();

  async function fetchResults(nextQuery: string, currentCwd: string | null) {
    const seq = ++requestSeq;
    const queryChanged = nextQuery !== lastQuery;
    lastQuery = nextQuery;
    loading = true;
    errorMsg = null;

    try {
      const results = await historySearch({
        query: nextQuery,
        cwd: currentCwd,
        limit: 50,
      });
      if (!mounted || seq !== requestSeq) return;
      const filtered = results.filter(
        (hit) => !pendingDeletes.has(hit.command) && !deletedCommands.has(hit.command),
      );
      hits = filtered;
      if (queryChanged) {
        selectedIndex = 0;
      } else if (selectedIndex >= filtered.length) {
        selectedIndex = Math.max(0, filtered.length - 1);
      }
      scrollSelectedIntoView();
    } catch (err) {
      if (!mounted || seq !== requestSeq) return;
      errorMsg = err instanceof Error ? err.message : String(err);
    } finally {
      if (mounted && seq === requestSeq) {
        loading = false;
      }
    }
  }

  $effect(() => {
    void fetchResults(query, cwd);
  });

  function scrollSelectedIntoView() {
    requestAnimationFrame(() => {
      const item = listEl?.querySelector<HTMLElement>(`[data-index="${selectedIndex}"]`);
      item?.scrollIntoView({ block: 'nearest' });
    });
  }

  function moveSelection(delta: number) {
    if (hits.length === 0) return;
    selectedIndex = (selectedIndex + delta + hits.length) % hits.length;
    scrollSelectedIntoView();
  }

  async function removeEntry(command: string) {
    errorMsg = null;
    pendingDeletes.add(command);
    try {
      await historyDelete(command);
      deletedCommands.add(command);
      if (!mounted) return;
      hits = hits.filter((hit) => hit.command !== command);
      if (selectedIndex >= hits.length) {
        selectedIndex = Math.max(0, hits.length - 1);
      }
      inputEl?.focus();
    } catch (err) {
      if (mounted) {
        errorMsg = err instanceof Error ? err.message : String(err);
      }
    } finally {
      pendingDeletes.delete(command);
    }
  }

  function handleKeyDown(e: KeyboardEvent) {
    if (e.key === 'ArrowDown') {
      e.preventDefault();
      moveSelection(1);
    } else if (e.key === 'ArrowUp') {
      e.preventDefault();
      moveSelection(-1);
    } else if (e.key === 'Enter') {
      e.preventDefault();
      const selected = hits[selectedIndex];
      if (selected) {
        onSelect(selected.command, true);
      }
    } else if (e.key === 'Tab') {
      e.preventDefault();
      const selected = hits[selectedIndex];
      if (selected) {
        onSelect(selected.command.replace(/[\r\n]+$/, ''), false);
      }
    } else if (e.key === 'Delete' && e.shiftKey) {
      e.preventDefault();
      const selected = hits[selectedIndex];
      if (selected) {
        void removeEntry(selected.command);
      }
    } else if (e.key === 'Escape') {
      e.preventDefault();
      e.stopPropagation();
      onClose();
    }
  }

  onMount(() => {
    inputEl?.focus();
  });

  onDestroy(() => {
    mounted = false;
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
  <div class="overlay-card" role="dialog" aria-modal="true" aria-label="历史命令搜索">
    <div class="overlay-header">
      <span class="overlay-badge">Ctrl+R</span>
      <input
        type="text"
        class="overlay-input"
        placeholder="搜索历史命令..."
        bind:this={inputEl}
        bind:value={query}
        onkeydown={handleKeyDown}
        aria-label="搜索历史命令"
        autocomplete="off"
        spellcheck="false"
      />
      <button type="button" class="close-btn" aria-label="关闭历史搜索" onclick={onClose}>×</button>
    </div>

    {#if errorMsg}
      <div class="overlay-error" role="alert">{errorMsg}</div>
    {/if}

    <div class="overlay-list" role="listbox" aria-label="历史命令列表" bind:this={listEl}>
      {#if hits.length === 0}
        <div class="empty-state">{loading ? '搜索中...' : '暂无匹配的历史命令'}</div>
      {:else}
        {#each hits as hit, idx (hit.command)}
          <div
            class={['result-row', idx === selectedIndex && 'selected']}
            role="option"
            aria-selected={idx === selectedIndex}
            data-index={idx}
            tabindex="-1"
            onmouseenter={() => {
              selectedIndex = idx;
            }}
            onclick={() => onSelect(hit.command, true)}
            onkeydown={(e) => {
              if (e.key === 'Enter') onSelect(hit.command, true);
            }}
          >
            <div class="result-main">
              <div class="result-cmd" title={hit.command}>{hit.command}</div>
              <div class="result-meta">
                {#if hit.lastCwd}
                  <span class="meta-cwd" title={hit.lastCwd}>{hit.lastCwd}</span>
                {/if}
                <span class="meta-pill">×{hit.runCount}</span>
                <span class="meta-time">{formatRelativeTime(hit.lastUsed)}</span>
                {#if hit.failCount > 0}
                  <span class="meta-fail" title={`失败 ${hit.failCount} 次`}>✗ {hit.failCount}</span>
                {/if}
              </div>
            </div>
            <button
              type="button"
              class="row-delete-btn"
              title="删除此条记录 (Shift+Delete)"
              aria-label={`删除历史记录 ${hit.command}`}
              onclick={(e) => {
                e.stopPropagation();
                void removeEntry(hit.command);
              }}
            >
              ×
            </button>
          </div>
        {/each}
      {/if}
    </div>

    <div class="overlay-footer">
      <span>↑↓ 选择</span>
      <span>Enter 执行</span>
      <span>Tab 填入</span>
      <span>Shift+Del 删除</span>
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
    max-height: min(72vh, 560px);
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
    gap: 8px;
    padding: 10px 12px;
    border-bottom: 1px solid var(--border);
    background-color: var(--bg);
  }

  .overlay-badge {
    flex-shrink: 0;
    padding: 2px 6px;
    border: 1px solid var(--border);
    border-radius: 4px;
    background-color: var(--bg-elevated);
    color: var(--accent);
    font-family: var(--font-mono);
    font-size: 11px;
  }

  .overlay-input {
    flex: 1 1 auto;
    min-width: 0;
    padding: 4px 2px;
    border: none;
    background: transparent;
    color: var(--fg);
    font-family: var(--font-mono);
    font-size: 13.5px;
    outline: none;
  }

  .overlay-input::placeholder {
    color: var(--fg-muted);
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

  .overlay-error {
    padding: 6px 12px;
    background-color: rgba(69, 10, 10, 0.5);
    border-bottom: 1px solid rgba(239, 68, 68, 0.4);
    color: #fca5a5;
    font-size: 12px;
  }

  .overlay-list {
    flex: 1 1 auto;
    min-height: 80px;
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
    gap: 8px;
    padding: 7px 10px;
    border-left: 2px solid transparent;
    border-radius: 6px;
    cursor: pointer;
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
    gap: 3px;
  }

  .result-cmd {
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
    color: var(--fg);
    font-family: var(--font-mono);
    font-size: 13px;
  }

  .result-meta {
    display: flex;
    align-items: center;
    gap: 8px;
    min-width: 0;
    font-size: 11.5px;
    color: var(--fg-muted);
  }

  .meta-cwd {
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
    font-family: var(--font-mono);
    max-width: 60%;
  }

  .meta-pill {
    flex-shrink: 0;
    color: var(--accent-alt);
    font-family: var(--font-mono);
  }

  .meta-time {
    flex-shrink: 0;
  }

  .meta-fail {
    flex-shrink: 0;
    color: #f87171;
    font-family: var(--font-mono);
  }

  .row-delete-btn {
    flex-shrink: 0;
    width: 22px;
    height: 22px;
    padding: 0;
    border: none;
    border-radius: 4px;
    background: transparent;
    color: var(--fg-muted);
    font-size: 14px;
    line-height: 1;
    opacity: 0.4;
    cursor: pointer;
    transition: opacity 90ms ease, background-color 90ms ease, color 90ms ease;
  }

  .result-row.selected .row-delete-btn,
  .row-delete-btn:hover {
    opacity: 1;
  }

  .row-delete-btn:hover {
    background-color: rgba(239, 68, 68, 0.2);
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
</style>
