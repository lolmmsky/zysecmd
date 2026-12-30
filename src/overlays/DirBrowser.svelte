<script lang="ts">
  import { onDestroy, onMount } from 'svelte';
  import { fsListDir, fsResolveDir, type DirEntryInfo, type DirListing } from '../ipc';

  interface Props {
    initialPath: string;
    isWsl?: boolean;
    onSelectDir: (
      path: string,
    ) => Promise<{ ok: true } | { ok: false; reason: string }> | { ok: true } | { ok: false; reason: string };
    onClose: () => void;
  }

  let { initialPath, isWsl = false, onSelectDir, onClose }: Props = $props();

  let listing = $state<DirListing | null>(null);
  let pathDraft = $state('');
  let filterQuery = $state('');
  let showHidden = $state(false);
  let selectedIndex = $state(0);
  let loading = $state(false);
  let selecting = $state(false);
  let errorMsg = $state<string | null>(null);

  let pathInputEl = $state<HTMLInputElement | undefined>();
  let filterInputEl = $state<HTMLInputElement | undefined>();
  let listEl = $state<HTMLDivElement | undefined>();

  let isWslLinuxPath = $derived(isWsl && initialPath.trim().startsWith('/'));

  let filteredEntries = $derived.by((): DirEntryInfo[] => {
    const entries = listing?.entries ?? [];
    const q = filterQuery.trim().toLowerCase();
    if (!q) return entries;
    return entries.filter((entry) => entry.name.toLowerCase().includes(q));
  });

  let activeDriveLabel = $derived.by((): string | null => {
    const current = listing?.currentPath ?? '';
    if (/^[a-zA-Z]:/.test(current)) {
      return current.slice(0, 2).toUpperCase();
    }
    if (current.startsWith('/')) {
      return '/';
    }
    return null;
  });

  let requestSeq = 0;
  let clickTimer: ReturnType<typeof setTimeout> | null = null;
  let mounted = true;

  function clearPendingClick() {
    if (clickTimer !== null) {
      clearTimeout(clickTimer);
      clickTimer = null;
    }
  }

  function scrollSelectedIntoView() {
    requestAnimationFrame(() => {
      const item = listEl?.querySelector<HTMLElement>(`[data-index="${selectedIndex}"]`);
      item?.scrollIntoView({ block: 'nearest' });
    });
  }

  async function loadDir(targetPath: string | null) {
    clearPendingClick();
    const seq = ++requestSeq;
    loading = true;
    errorMsg = null;
    await loadDirWithSeq(targetPath, seq);
  }

  async function loadDirWithSeq(targetPath: string | null, seq: number) {
    try {
      const next = await fsListDir(targetPath, showHidden);
      if (seq !== requestSeq || !mounted) return;
      listing = next;
      pathDraft = next.currentPath;
      filterQuery = '';
      selectedIndex = 0;
      scrollSelectedIntoView();
    } catch (err) {
      if (seq !== requestSeq || !mounted) return;
      errorMsg = err instanceof Error ? err.message : String(err);
    } finally {
      if (seq === requestSeq && mounted) {
        loading = false;
      }
    }
  }

  async function navigateTypedPath() {
    clearPendingClick();
    const raw = pathDraft.trim();
    if (!raw) {
      errorMsg = '目录路径不能为空';
      return;
    }
    const seq = ++requestSeq;
    loading = true;
    errorMsg = null;
    try {
      const resolved = await fsResolveDir(raw, listing?.currentPath ?? null);
      if (seq !== requestSeq || !mounted) return;
      await loadDirWithSeq(resolved, seq);
    } catch (err) {
      if (seq !== requestSeq || !mounted) return;
      errorMsg = err instanceof Error ? err.message : String(err);
      loading = false;
    }
  }

  async function handleSelect(path: string) {
    if (selecting) return;
    clearPendingClick();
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

  function handleEntrySingleClick(entry: DirEntryInfo) {
    clearPendingClick();
    clickTimer = setTimeout(() => {
      clickTimer = null;
      void loadDir(entry.path);
    }, 180);
  }

  function handleEntryDoubleClick(entry: DirEntryInfo) {
    clearPendingClick();
    void handleSelect(entry.path);
  }

  function moveSelection(delta: number) {
    if (filteredEntries.length === 0) return;
    selectedIndex = (selectedIndex + delta + filteredEntries.length) % filteredEntries.length;
    scrollSelectedIntoView();
  }

  function handleCardKeyDown(e: KeyboardEvent) {
    if (e.key === 'Escape') {
      e.preventDefault();
      e.stopPropagation();
      onClose();
      return;
    }

    if (e.ctrlKey && !e.altKey && !e.metaKey && e.key === 'Enter') {
      e.preventDefault();
      e.stopPropagation();
      if (listing) {
        void handleSelect(listing.currentPath);
      }
      return;
    }

    const active = document.activeElement;
    if (active === pathInputEl) {
      return;
    }

    if (e.key === 'ArrowDown') {
      e.preventDefault();
      moveSelection(1);
    } else if (e.key === 'ArrowUp') {
      e.preventDefault();
      moveSelection(-1);
    } else if (e.key === 'Enter' && (active === filterInputEl || active === listEl)) {
      const entry = filteredEntries[selectedIndex];
      if (entry) {
        e.preventDefault();
        void loadDir(entry.path);
      }
    } else if (
      e.key === 'Backspace' &&
      active === filterInputEl &&
      filterQuery.length === 0 &&
      listing?.parentPath
    ) {
      e.preventDefault();
      void loadDir(listing.parentPath);
    }
  }

  $effect(() => {
    void filterQuery;
    selectedIndex = 0;
  });

  onMount(() => {
    const startPath = isWslLinuxPath ? null : initialPath.trim() || null;
    void loadDir(startPath);
    filterInputEl?.focus();
  });

  onDestroy(() => {
    mounted = false;
    clearPendingClick();
  });
</script>

<div
  class="browser-backdrop"
  role="presentation"
  onclick={(e) => {
    if (e.target === e.currentTarget) {
      onClose();
    }
  }}
>
  <div
    class="browser-card"
    role="dialog"
    aria-modal="true"
    aria-label="浏览目录"
    tabindex="-1"
    onkeydown={handleCardKeyDown}
  >
    <div class="drives-row">
      <div class="drives-list" role="group" aria-label="盘符切换">
        {#each listing?.drives ?? [] as drive (drive.path)}
          <button
            type="button"
            class={[
              'pill-btn',
              'drive-btn',
              activeDriveLabel === drive.label.toUpperCase() && 'active',
            ]}
            title={`切换到盘符 ${drive.path}`}
            onclick={() => void loadDir(drive.path)}
          >
            {drive.label}
          </button>
        {/each}
        <button
          type="button"
          class="pill-btn"
          disabled={!listing?.homeDir}
          title={listing?.homeDir ? `主目录 ${listing.homeDir}` : '主目录不可用'}
          onclick={() => listing?.homeDir && void loadDir(listing.homeDir)}
        >
          主目录
        </button>
        <button
          type="button"
          class="pill-btn"
          disabled={!listing?.parentPath}
          title={listing?.parentPath ? `上级目录 ${listing.parentPath}` : '已是根目录'}
          onclick={() => listing?.parentPath && void loadDir(listing.parentPath)}
        >
          上级
        </button>
      </div>
      <button type="button" class="close-btn" aria-label="关闭目录浏览" onclick={onClose}>
        ×
      </button>
    </div>

    {#if isWslLinuxPath}
      <div class="wsl-hint" role="note">
        WSL Linux 路径可直接在底部地址栏编辑输入；下方为本机 Windows 盘符浏览
      </div>
    {/if}

    <div class="path-row">
      <input
        type="text"
        class="path-input"
        bind:this={pathInputEl}
        bind:value={pathDraft}
        placeholder="输入路径 (如 D:、..、~)，按 Enter 浏览"
        aria-label="浏览器路径地址"
        autocomplete="off"
        spellcheck="false"
        onkeydown={(e) => {
          if (e.key === 'Enter' && !e.ctrlKey && !e.altKey && !e.metaKey) {
            e.preventDefault();
            e.stopPropagation();
            void navigateTypedPath();
          }
        }}
      />
      <button
        type="button"
        class="go-btn"
        disabled={loading}
        onclick={() => void navigateTypedPath()}
      >
        前往
      </button>
    </div>

    <div class="filter-row">
      <input
        type="text"
        class="filter-input"
        bind:this={filterInputEl}
        bind:value={filterQuery}
        placeholder="筛选当前目录中的子文件夹..."
        aria-label="筛选子目录"
        autocomplete="off"
        spellcheck="false"
      />
      <label class="hidden-toggle">
        <input
          type="checkbox"
          bind:checked={showHidden}
          onchange={() => {
            const target = listing?.currentPath ?? (isWslLinuxPath ? null : initialPath.trim() || null);
            void loadDir(target);
          }}
        />
        <span>隐藏目录</span>
      </label>
    </div>

    {#if errorMsg}
      <div class="browser-error" role="alert">{errorMsg}</div>
    {/if}

    {#if listing?.truncated}
      <div class="browser-truncated" role="status">
        仅显示前 2000 个目录，可输入关键词筛选
      </div>
    {/if}

    <div class="entries-list" role="list" aria-label="子目录列表" bind:this={listEl}>
      {#if loading && !listing}
        <div class="empty-state">加载目录中...</div>
      {:else if filteredEntries.length === 0}
        <div class="empty-state">
          {loading
            ? '加载目录中...'
            : filterQuery.trim().length > 0
              ? '没有匹配的子目录'
              : '该目录下没有子文件夹'}
        </div>
      {:else}
        {#each filteredEntries as entry, idx (entry.path)}
          <div
            class={['entry-row', idx === selectedIndex && 'selected']}
            role="listitem"
            data-index={idx}
            onmouseenter={() => {
              selectedIndex = idx;
            }}
          >
            <button
              type="button"
              class="entry-main"
              title={`单击进入 ${entry.path}，双击直接切换`}
              onclick={(e) => {
                if (e.detail === 1) {
                  handleEntrySingleClick(entry);
                } else if (e.detail === 0) {
                  // Keyboard activation via Enter/Space on the button itself.
                  void loadDir(entry.path);
                }
              }}
              ondblclick={(e) => {
                e.stopPropagation();
                handleEntryDoubleClick(entry);
              }}
            >
              <svg
                class="entry-icon"
                viewBox="0 0 16 16"
                width="13"
                height="13"
                fill="none"
                stroke="currentColor"
                stroke-width="1.35"
                stroke-linecap="round"
                stroke-linejoin="round"
                aria-hidden="true"
              >
                <path d="M1.75 4.25a1 1 0 0 1 1-1h3l1.5 1.5h6a1 1 0 0 1 1 1v6a1 1 0 0 1-1 1h-10.5a1 1 0 0 1-1-1z" />
              </svg>
              <span class={['entry-name', entry.isHidden && 'hidden-dir']}>{entry.name}</span>
            </button>
            <button
              type="button"
              class="entry-select-btn"
              disabled={selecting}
              title={`切换到 ${entry.path}`}
              onclick={(e) => {
                e.stopPropagation();
                void handleSelect(entry.path);
              }}
              ondblclick={(e) => e.stopPropagation()}
            >
              切换
            </button>
          </div>
        {/each}
      {/if}
    </div>

    <div class="browser-footer">
      <span class="footer-path" title={listing?.currentPath ?? ''}>
        {listing?.currentPath ?? ''}
      </span>
      <button
        type="button"
        class="primary-btn"
        disabled={!listing || selecting}
        onclick={() => listing && void handleSelect(listing.currentPath)}
      >
        切换到此目录 (Ctrl+Enter)
      </button>
    </div>
  </div>
</div>

<style>
  .browser-backdrop {
    position: fixed;
    inset: 0;
    z-index: 1500;
    display: flex;
    align-items: flex-end;
    justify-content: flex-start;
    padding: 12px 12px 34px 10px;
    background-color: rgba(2, 6, 23, 0.44);
    backdrop-filter: blur(1px);
  }

  .browser-card {
    width: min(560px, calc(100vw - 24px));
    height: min(440px, calc(100vh - 84px));
    display: flex;
    flex-direction: column;
    overflow: hidden;
    background-color: var(--bg-chrome);
    border: 1px solid var(--border);
    border-radius: 10px;
    box-shadow: 0 20px 52px rgba(2, 6, 23, 0.68);
    outline: none;
  }

  .drives-row {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 8px;
    padding: 8px 10px;
    border-bottom: 1px solid var(--border-subtle);
    background-color: var(--bg);
  }

  .drives-list {
    display: flex;
    align-items: center;
    flex-wrap: wrap;
    gap: 4px;
    min-width: 0;
  }

  .pill-btn {
    height: 24px;
    padding: 0 8px;
    border: 1px solid var(--border);
    border-radius: 5px;
    background-color: var(--bg-elevated);
    color: var(--fg-muted);
    font-family: var(--font-ui);
    font-size: 11.5px;
    cursor: pointer;
    transition: background-color 100ms ease, border-color 100ms ease, color 100ms ease;
  }

  .pill-btn:hover:not(:disabled) {
    color: var(--fg);
    border-color: var(--fg-muted);
  }

  .pill-btn:disabled {
    opacity: 0.42;
    cursor: default;
  }

  .drive-btn {
    font-family: var(--font-mono);
    font-weight: 500;
  }

  .drive-btn.active {
    background-color: var(--accent);
    border-color: var(--accent);
    color: var(--accent-fg);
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
    background-color: var(--bg-elevated);
    color: var(--fg);
  }

  .wsl-hint {
    padding: 5px 10px;
    border-bottom: 1px solid var(--border-subtle);
    background-color: var(--bg-elevated);
    color: var(--accent-alt);
    font-size: 11.5px;
  }

  .path-row {
    display: flex;
    align-items: center;
    gap: 6px;
    padding: 7px 10px 4px;
  }

  .path-input,
  .filter-input {
    flex: 1 1 auto;
    min-width: 0;
    height: 28px;
    padding: 0 8px;
    border: 1px solid var(--border);
    border-radius: 5px;
    background-color: var(--bg);
    color: var(--fg);
    font-family: var(--font-mono);
    font-size: 12px;
    outline: none;
  }

  .path-input:focus,
  .filter-input:focus {
    border-color: var(--accent);
  }

  .path-input::placeholder,
  .filter-input::placeholder {
    color: var(--fg-muted);
  }

  .go-btn {
    flex: 0 0 auto;
    height: 28px;
    padding: 0 10px;
    border: 1px solid var(--border);
    border-radius: 5px;
    background-color: var(--bg-elevated);
    color: var(--fg);
    font-size: 12px;
    cursor: pointer;
  }

  .go-btn:hover:not(:disabled) {
    border-color: var(--accent);
    color: var(--accent);
  }

  .filter-row {
    display: flex;
    align-items: center;
    gap: 8px;
    padding: 4px 10px 8px;
    border-bottom: 1px solid var(--border-subtle);
  }

  .hidden-toggle {
    display: inline-flex;
    align-items: center;
    gap: 4px;
    flex: 0 0 auto;
    color: var(--fg-muted);
    font-size: 11.5px;
    cursor: pointer;
    user-select: none;
  }

  .browser-error {
    padding: 6px 10px;
    background-color: rgba(239, 68, 68, 0.14);
    border-bottom: 1px solid rgba(239, 68, 68, 0.35);
    color: var(--danger);
    font-size: 12px;
  }

  .browser-truncated {
    padding: 4px 10px;
    background-color: var(--bg-elevated);
    border-bottom: 1px solid var(--border-subtle);
    color: var(--fg-muted);
    font-size: 11.5px;
  }

  .entries-list {
    flex: 1 1 auto;
    min-height: 80px;
    overflow-y: auto;
    padding: 4px;
  }

  .empty-state {
    padding: 32px 16px;
    text-align: center;
    color: var(--fg-muted);
    font-size: 12.5px;
  }

  .entry-row {
    display: flex;
    align-items: center;
    gap: 6px;
    padding: 2px 4px;
    border-left: 2px solid transparent;
    border-radius: 5px;
    transition: background-color 80ms ease, border-color 80ms ease;
  }

  .entry-row.selected {
    background-color: var(--bg-elevated);
    border-left-color: var(--accent);
  }

  .entry-main {
    display: flex;
    align-items: center;
    gap: 7px;
    flex: 1 1 auto;
    min-width: 0;
    height: 28px;
    padding: 0 6px;
    border: none;
    background: transparent;
    color: var(--fg);
    font-family: var(--font-mono);
    font-size: 12.5px;
    text-align: left;
    cursor: pointer;
  }

  .entry-icon {
    flex-shrink: 0;
    color: var(--accent);
    opacity: 0.9;
  }

  .entry-name {
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  .entry-name.hidden-dir {
    opacity: 0.68;
  }

  .entry-select-btn {
    flex: 0 0 auto;
    height: 22px;
    padding: 0 8px;
    border: 1px solid var(--border);
    border-radius: 4px;
    background-color: var(--bg);
    color: var(--fg-muted);
    font-size: 11px;
    cursor: pointer;
    opacity: 0.85;
    transition: opacity 80ms ease, border-color 80ms ease, color 80ms ease, background-color 80ms ease;
  }

  .entry-row.selected .entry-select-btn,
  .entry-select-btn:hover {
    opacity: 1;
    border-color: var(--accent);
    color: var(--accent);
  }

  .browser-footer {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 10px;
    padding: 8px 10px;
    border-top: 1px solid var(--border);
    background-color: var(--bg);
  }

  .footer-path {
    flex: 1 1 auto;
    min-width: 0;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
    color: var(--fg-muted);
    font-family: var(--font-mono);
    font-size: 11.5px;
  }

  .primary-btn {
    flex: 0 0 auto;
    height: 28px;
    padding: 0 12px;
    border: none;
    border-radius: 5px;
    background-color: var(--accent);
    color: var(--accent-fg);
    font-family: var(--font-ui);
    font-size: 12px;
    font-weight: 600;
    cursor: pointer;
  }

  .primary-btn:hover:not(:disabled) {
    filter: brightness(1.06);
  }

  .primary-btn:disabled {
    opacity: 0.45;
    cursor: default;
  }
</style>
