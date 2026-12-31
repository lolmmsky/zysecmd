<script lang="ts">
  import { onDestroy, onMount, tick } from 'svelte';
  import { dirsSearch, type DirFavorite, type DirHit } from '../ipc';
  import { normalizePathKey } from '../layout/pathUtils';
  import { formatRelativeTime } from './format';

  type SelectResult = { ok: true } | { ok: false; reason: string };

  type DisplayRow =
    | { kind: 'favorite'; key: string; fav: DirFavorite }
    | { kind: 'recent'; key: string; hit: DirHit };

  interface Props {
    favorites: DirFavorite[];
    onClose: () => void;
    onSelectDir: (path: string) => Promise<SelectResult> | SelectResult;
    onToggleFavorite: (path: string, name?: string) => Promise<SelectResult> | SelectResult;
    onRenameFavorite: (item: DirFavorite, newName: string) => Promise<SelectResult> | SelectResult;
    onDeleteFavorite: (id: number) => Promise<SelectResult> | SelectResult;
  }

  let {
    favorites,
    onClose,
    onSelectDir,
    onToggleFavorite,
    onRenameFavorite,
    onDeleteFavorite,
  }: Props = $props();

  let query = $state('');
  let hits = $state<DirHit[]>([]);
  let selectedIndex = $state(0);
  let loading = $state(false);
  let selecting = $state(false);
  let errorMsg = $state<string | null>(null);
  let inputEl = $state<HTMLInputElement | undefined>();
  let listEl = $state<HTMLDivElement | undefined>();

  let editingFavId = $state<number | null>(null);
  let editingName = $state('');
  let renameCancelled = false;
  let renameSeq = 0;

  let requestSeq = 0;
  let mounted = true;

  let favoriteKeys = $derived(new Set(favorites.map((fav) => normalizePathKey(fav.path))));

  let filteredFavorites = $derived.by((): DirFavorite[] => {
    const q = query.trim().toLowerCase();
    if (!q) return favorites;
    return favorites.filter(
      (fav) => fav.name.toLowerCase().includes(q) || fav.path.toLowerCase().includes(q),
    );
  });

  let filteredRecent = $derived.by((): DirHit[] => {
    return hits.filter((hit) => !favoriteKeys.has(normalizePathKey(hit.path)));
  });

  let displayRows = $derived.by((): DisplayRow[] => {
    const rows: DisplayRow[] = [];
    for (const fav of filteredFavorites) {
      rows.push({ kind: 'favorite', key: `fav:${fav.id ?? fav.path}`, fav });
    }
    for (const hit of filteredRecent) {
      rows.push({ kind: 'recent', key: `rec:${hit.path}`, hit });
    }
    return rows;
  });

  async function fetchResults(nextQuery: string) {
    const seq = ++requestSeq;
    loading = true;
    errorMsg = null;

    try {
      const results = await dirsSearch({ query: nextQuery, limit: 50 });
      if (seq !== requestSeq || !mounted) return;
      hits = results;
    } catch (err) {
      if (seq !== requestSeq || !mounted) return;
      errorMsg = err instanceof Error ? err.message : String(err);
    } finally {
      if (seq === requestSeq && mounted) {
        loading = false;
      }
    }
  }

  $effect(() => {
    void fetchResults(query);
  });

  $effect(() => {
    const len = displayRows.length;
    if (len === 0) {
      selectedIndex = 0;
    } else if (selectedIndex >= len) {
      selectedIndex = len - 1;
    }
  });

  function scrollSelectedIntoView() {
    requestAnimationFrame(() => {
      const item = listEl?.querySelector<HTMLElement>(`[data-index="${selectedIndex}"]`);
      item?.scrollIntoView({ block: 'nearest' });
    });
  }

  function moveSelection(delta: number) {
    if (displayRows.length === 0) return;
    selectedIndex = (selectedIndex + delta + displayRows.length) % displayRows.length;
    scrollSelectedIntoView();
  }

  async function selectPath(path: string) {
    if (selecting) return;
    selecting = true;
    errorMsg = null;
    try {
      const result = await onSelectDir(path);
      if (!result.ok && mounted) {
        errorMsg = result.reason;
        selecting = false;
      }
    } catch (err) {
      if (mounted) {
        errorMsg = err instanceof Error ? err.message : String(err);
        selecting = false;
      }
    }
  }

  function focusAndSelect(node: HTMLInputElement) {
    node.focus();
    node.select();
  }

  function startRename(fav: DirFavorite) {
    if (fav.id === null) return;
    renameSeq += 1;
    renameCancelled = false;
    editingFavId = fav.id;
    editingName = fav.name;
  }

  async function commitRename(fav: DirFavorite) {
    if (fav.id === null || editingFavId !== fav.id) return;
    const seq = renameSeq;
    const shouldSave = !renameCancelled;
    const nextName = editingName.trim();
    editingFavId = null;
    editingName = '';
    renameCancelled = false;
    if (shouldSave && nextName.length > 0 && nextName !== fav.name) {
      await runFavoriteAction(() => onRenameFavorite(fav, nextName));
    }
    await tick();
    if (mounted && editingFavId === null && renameSeq === seq) {
      inputEl?.focus();
    }
  }

  function cancelRename() {
    renameSeq += 1;
    renameCancelled = true;
    editingFavId = null;
    editingName = '';
    inputEl?.focus();
  }

  export function handleEscape(): boolean {
    if (editingFavId !== null) {
      cancelRename();
      return true;
    }
    return false;
  }

  async function runFavoriteAction(fn: () => Promise<SelectResult> | SelectResult) {
    errorMsg = null;
    try {
      const result = await fn();
      if (!result.ok && mounted) {
        errorMsg = result.reason;
      }
    } catch (err) {
      if (mounted) {
        errorMsg = err instanceof Error ? err.message : String(err);
      }
    }
  }

  function handleKeyDown(e: KeyboardEvent) {
    if (editingFavId !== null) {
      return;
    }
    if (e.key === 'ArrowDown') {
      e.preventDefault();
      moveSelection(1);
    } else if (e.key === 'ArrowUp') {
      e.preventDefault();
      moveSelection(-1);
    } else if (e.key === 'Enter') {
      e.preventDefault();
      const row = displayRows[selectedIndex];
      if (row) {
        const target = row.kind === 'favorite' ? row.fav.path : row.hit.path;
        void selectPath(target);
      }
    } else if (e.key === 'Escape') {
      e.preventDefault();
      e.stopPropagation();
      onClose();
    }
  }

  onMount(() => {
    mounted = true;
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
  <div class="overlay-card" role="dialog" aria-modal="true" aria-label="目录跳转与收藏">
    <div class="overlay-header">
      <span class="overlay-badge">Ctrl+Shift+G</span>
      <input
        type="text"
        class="overlay-input"
        placeholder="搜索收藏或常用目录..."
        bind:this={inputEl}
        bind:value={query}
        oninput={() => {
          selectedIndex = 0;
        }}
        onkeydown={handleKeyDown}
        aria-label="搜索收藏或常用目录"
        autocomplete="off"
        spellcheck="false"
      />
      <button type="button" class="close-btn" aria-label="关闭目录跳转" onclick={onClose}>×</button>
    </div>

    {#if errorMsg}
      <div class="overlay-error" role="alert">{errorMsg}</div>
    {/if}

    <div class="overlay-list" role="listbox" aria-label="目录列表" bind:this={listEl}>
      {#if displayRows.length === 0}
        <div class="empty-state">{loading ? '搜索中...' : '暂无匹配的收藏或常用目录'}</div>
      {:else}
        {#if filteredFavorites.length > 0}
          <div class="section-label">★ 收藏文件夹</div>
          {#each filteredFavorites as fav, idx (fav.id ?? fav.path)}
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
                if (editingFavId !== fav.id) {
                  void selectPath(fav.path);
                }
              }}
              onkeydown={(e) => {
                if (e.target === e.currentTarget && e.key === 'Enter') {
                  void selectPath(fav.path);
                }
              }}
            >
              {#if editingFavId === fav.id}
                <input
                  type="text"
                  class="rename-input"
                  bind:value={editingName}
                  {@attach focusAndSelect}
                  aria-label="重命名收藏文件夹"
                  onclick={(e) => e.stopPropagation()}
                  onkeydown={(e) => {
                    if (e.key === 'Enter' && !e.isComposing) {
                      e.preventDefault();
                      e.stopPropagation();
                      void commitRename(fav);
                    } else if (e.key === 'Escape') {
                      e.preventDefault();
                      e.stopPropagation();
                      cancelRename();
                    }
                  }}
                  onblur={() => void commitRename(fav)}
                />
              {:else}
                <div class="fav-info">
                  <span class="fav-title">{fav.name}</span>
                  <span class="fav-path" title={fav.path}>{fav.path}</span>
                </div>
              {/if}
              <div class="result-meta">
                {#if fav.id !== null}
                  <button
                    type="button"
                    class="row-action-btn"
                    title="重命名收藏"
                    aria-label={`重命名收藏 ${fav.name}`}
                    onclick={(e) => {
                      e.stopPropagation();
                      startRename(fav);
                    }}
                  >
                    ✎
                  </button>
                  <button
                    type="button"
                    class="row-action-btn remove"
                    title="取消收藏"
                    aria-label={`取消收藏 ${fav.name}`}
                    onclick={(e) => {
                      e.stopPropagation();
                      const id = fav.id;
                      if (id !== null) void runFavoriteAction(() => onDeleteFavorite(id));
                    }}
                  >
                    ×
                  </button>
                {/if}
              </div>
            </div>
          {/each}
        {/if}

        {#if filteredRecent.length > 0}
          <div class="section-label">常用目录（自动统计）</div>
          {#each filteredRecent as hit, rIdx (hit.path)}
            <div
              class={['result-row', filteredFavorites.length + rIdx === selectedIndex && 'selected']}
              role="option"
              aria-selected={filteredFavorites.length + rIdx === selectedIndex}
              data-index={filteredFavorites.length + rIdx}
              tabindex="-1"
              onmouseenter={() => {
                selectedIndex = filteredFavorites.length + rIdx;
              }}
              onclick={() => void selectPath(hit.path)}
              onkeydown={(e) => {
                if (e.target === e.currentTarget && e.key === 'Enter') {
                  void selectPath(hit.path);
                }
              }}
            >
              <div class="result-path" title={hit.path}>{hit.path}</div>
              <div class="result-meta">
                <span class="meta-pill">×{hit.visitCount}</span>
                <span class="meta-time">{formatRelativeTime(hit.lastVisit)}</span>
                <button
                  type="button"
                  class="row-action-btn star"
                  title="收藏此目录"
                  aria-label={`收藏 ${hit.path}`}
                  onclick={(e) => {
                    e.stopPropagation();
                    void runFavoriteAction(() => onToggleFavorite(hit.path));
                  }}
                >
                  ☆
                </button>
              </div>
            </div>
          {/each}
        {/if}
      {/if}
    </div>

    <div class="overlay-footer">
      <span>↑↓ 选择</span>
      <span>Enter 跳转</span>
      <span>☆/× 收藏管理</span>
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
    width: min(660px, calc(100vw - 32px));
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

  .section-label {
    padding: 6px 10px 3px;
    font-size: 11px;
    color: var(--fg-muted);
    letter-spacing: 0.02em;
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

  .fav-info {
    flex: 1 1 auto;
    min-width: 0;
    display: flex;
    flex-direction: column;
    gap: 2px;
  }

  .fav-title {
    color: var(--fg);
    font-size: 13px;
    font-weight: 500;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  .fav-path {
    color: var(--fg-muted);
    font-family: var(--font-mono);
    font-size: 11.5px;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  .rename-input {
    flex: 1 1 auto;
    min-width: 0;
    height: 24px;
    padding: 0 6px;
    border: 1px solid var(--accent);
    border-radius: 4px;
    background-color: var(--bg);
    color: var(--fg);
    font-size: 12.5px;
    outline: none;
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
    gap: 6px;
    font-size: 11.5px;
    color: var(--fg-muted);
  }

  .meta-pill {
    color: var(--accent-alt);
    font-family: var(--font-mono);
  }

  .row-action-btn {
    display: inline-flex;
    align-items: center;
    justify-content: center;
    width: 22px;
    height: 22px;
    padding: 0;
    border: 1px solid transparent;
    border-radius: 4px;
    background: transparent;
    color: var(--fg-muted);
    font-size: 13px;
    line-height: 1;
    cursor: pointer;
  }

  .row-action-btn:hover {
    background-color: var(--bg-elevated);
    border-color: var(--border);
    color: var(--fg);
  }

  .row-action-btn.star:hover {
    color: var(--accent);
    border-color: rgba(45, 212, 191, 0.45);
  }

  .row-action-btn.remove:hover {
    color: var(--danger);
    border-color: rgba(239, 68, 68, 0.45);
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
