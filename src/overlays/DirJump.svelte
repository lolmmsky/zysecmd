<script lang="ts">
  import { onMount } from 'svelte';
  import { dirsSearch, type DirHit } from '../ipc';
  import { buildCdCommand, formatRelativeTime, type CdShellKind } from './format';

  interface Props {
    shellKind: CdShellKind;
    onClose: () => void;
    onSelect: (cdCommand: string) => void;
  }

  let { shellKind, onClose, onSelect }: Props = $props();

  let query = $state('');
  let hits = $state<DirHit[]>([]);
  let selectedIndex = $state(0);
  let loading = $state(false);
  let errorMsg = $state<string | null>(null);
  let inputEl = $state<HTMLInputElement | undefined>();
  let listEl = $state<HTMLDivElement | undefined>();

  let requestSeq = 0;

  async function fetchResults(nextQuery: string) {
    const seq = ++requestSeq;
    loading = true;
    errorMsg = null;

    try {
      const results = await dirsSearch({ query: nextQuery, limit: 50 });
      if (seq !== requestSeq) return;
      hits = results;
      selectedIndex = 0;
      scrollSelectedIntoView();
    } catch (err) {
      if (seq !== requestSeq) return;
      errorMsg = err instanceof Error ? err.message : String(err);
    } finally {
      if (seq === requestSeq) {
        loading = false;
      }
    }
  }

  $effect(() => {
    void fetchResults(query);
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

  function selectHit(hit: DirHit) {
    const result = buildCdCommand(hit.path, shellKind);
    if (!result.ok) {
      errorMsg = result.reason;
      return;
    }
    errorMsg = null;
    onSelect(result.command);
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
        selectHit(selected);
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
  <div class="overlay-card" role="dialog" aria-modal="true" aria-label="常用目录跳转">
    <div class="overlay-header">
      <span class="overlay-badge">Ctrl+Shift+G</span>
      <input
        type="text"
        class="overlay-input"
        placeholder="搜索常用目录..."
        bind:this={inputEl}
        bind:value={query}
        onkeydown={handleKeyDown}
        aria-label="搜索常用目录"
        autocomplete="off"
        spellcheck="false"
      />
      <button type="button" class="close-btn" aria-label="关闭目录跳转" onclick={onClose}>×</button>
    </div>

    {#if errorMsg}
      <div class="overlay-error" role="alert">{errorMsg}</div>
    {/if}

    <div class="overlay-list" role="listbox" aria-label="常用目录列表" bind:this={listEl}>
      {#if hits.length === 0}
        <div class="empty-state">{loading ? '搜索中...' : '暂无匹配的常用目录'}</div>
      {:else}
        {#each hits as hit, idx (hit.path)}
          <div
            class={['result-row', idx === selectedIndex && 'selected']}
            role="option"
            aria-selected={idx === selectedIndex}
            data-index={idx}
            tabindex="-1"
            onmouseenter={() => {
              selectedIndex = idx;
            }}
            onclick={() => selectHit(hit)}
            onkeydown={(e) => {
              if (e.key === 'Enter') selectHit(hit);
            }}
          >
            <div class="result-path" title={hit.path}>{hit.path}</div>
            <div class="result-meta">
              <span class="meta-pill">×{hit.visitCount}</span>
              <span class="meta-time">{formatRelativeTime(hit.lastVisit)}</span>
            </div>
          </div>
        {/each}
      {/if}
    </div>

    <div class="overlay-footer">
      <span>↑↓ 选择</span>
      <span>Enter 跳转</span>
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
    width: min(640px, calc(100vw - 32px));
    max-height: min(72vh, 520px);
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
    justify-content: space-between;
    gap: 12px;
    padding: 8px 10px;
    border-left: 2px solid transparent;
    border-radius: 6px;
    cursor: pointer;
    transition: background-color 90ms ease, border-color 90ms ease;
  }

  .result-row.selected {
    background-color: rgba(45, 212, 191, 0.12);
    border-left-color: var(--accent);
  }

  .result-path {
    flex: 1 1 auto;
    min-width: 0;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
    color: var(--fg);
    font-family: var(--font-mono);
    font-size: 13px;
  }

  .result-meta {
    flex-shrink: 0;
    display: flex;
    align-items: center;
    gap: 8px;
    font-size: 11.5px;
    color: var(--fg-muted);
  }

  .meta-pill {
    color: var(--accent-alt);
    font-family: var(--font-mono);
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
