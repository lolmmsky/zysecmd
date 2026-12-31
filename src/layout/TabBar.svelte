<script lang="ts">
  import type { ShellProfile } from '../ipc';
  import type { TabState } from './tree';

  interface Props {
    tabs: TabState[];
    activeTabId: string;
    profiles: ShellProfile[];
    onSelectTab: (tabId: string) => void;
    onCloseTab: (tabId: string) => void;
    onRenameTab: (tabId: string, title: string) => void;
    onRenameDone?: () => void;
    onNewTab: (profile?: string) => void;
    onNewWindow: () => void;
    onOpenSettings?: (tab?: 'general' | 'appearance') => void;
    onOpenSsh?: () => void;
    onReorderTab?: (fromIndex: number, toIndex: number) => void;
    onDuplicateTabCwd?: (tabId: string) => void;
    onOpenTabInExplorer?: (tabId: string) => void;
    onCopyTabCwd?: (tabId: string) => void;
    onCloseOtherTabs?: (tabId: string) => void;
    onCloseTabsToRight?: (tabId: string) => void;
    getTabCwd?: (tabId: string) => string;
    isTabWsl?: (tabId: string) => boolean;
  }

  let {
    tabs,
    activeTabId,
    profiles,
    onSelectTab,
    onCloseTab,
    onRenameTab,
    onRenameDone,
    onNewTab,
    onNewWindow,
    onOpenSettings,
    onOpenSsh,
    onReorderTab,
    onDuplicateTabCwd,
    onOpenTabInExplorer,
    onCopyTabCwd,
    onCloseOtherTabs,
    onCloseTabsToRight,
    getTabCwd,
    isTabWsl,
  }: Props = $props();

  let editingTabId = $state<string | null>(null);
  let editingValue = $state('');
  let editingCancelled = false;

  let menuOpen = $state(false);
  let menuLeft = $state(0);
  let menuTop = $state(34);
  let controlsEl = $state<HTMLDivElement | undefined>();
  let dropdownTriggerEl = $state<HTMLButtonElement | undefined>();
  let menuEl = $state<HTMLDivElement | undefined>();
  let tabsScrollEl = $state<HTMLDivElement | undefined>();

  let tabMenuTabId = $state<string | null>(null);
  let tabMenuLeft = $state(0);
  let tabMenuTop = $state(34);
  let tabMenuEl = $state<HTMLDivElement | undefined>();

  let dragFromIndex = $state<number | null>(null);
  let dragTargetIndex = $state<number | null>(null);
  let dragActive = $state(false);
  let dragStartX = 0;
  let suppressClickOnce = false;
  let dragPointerId: number | null = null;
  let cleanupDragListeners: (() => void) | null = null;

  let tabMenuTab = $derived(tabMenuTabId ? (tabs.find((t) => t.id === tabMenuTabId) ?? null) : null);
  let tabMenuIndex = $derived(tabMenuTabId ? tabs.findIndex((t) => t.id === tabMenuTabId) : -1);
  let tabMenuCwd = $derived(tabMenuTabId ? (getTabCwd?.(tabMenuTabId) ?? '').trim() : '');
  let tabMenuIsWsl = $derived(tabMenuTabId ? Boolean(isTabWsl?.(tabMenuTabId)) : false);

  function focusAndSelect(node: HTMLInputElement) {
    node.focus();
    node.select();
  }

  function commandBasename(cmd: string): string {
    const trimmed = cmd.replace(/[\\/]+$/, '');
    const parts = trimmed.split(/[\\/]/);
    return parts[parts.length - 1] || cmd;
  }

  function startRename(tab: TabState) {
    editingCancelled = false;
    editingTabId = tab.id;
    editingValue = tab.title;
  }

  function commitRename(tabId: string) {
    if (editingTabId !== tabId) return;
    const shouldCommit = !editingCancelled;
    const nextTitle = editingValue.trim();
    editingTabId = null;
    editingValue = '';
    editingCancelled = false;
    if (shouldCommit && nextTitle.length > 0) {
      onRenameTab(tabId, nextTitle);
    }
    onRenameDone?.();
  }

  function cancelRename() {
    editingCancelled = true;
    editingTabId = null;
    editingValue = '';
    onRenameDone?.();
  }

  function toggleMenu() {
    if (menuOpen) {
      menuOpen = false;
      return;
    }
    closeTabMenu();
    const rect = (dropdownTriggerEl ?? controlsEl)?.getBoundingClientRect();
    if (rect) {
      const menuWidth = 220;
      const clampedLeft = Math.max(8, Math.min(rect.left - 180, window.innerWidth - menuWidth - 8));
      menuLeft = Math.max(8, clampedLeft);
      menuTop = Math.round(rect.bottom + 4);
    }
    menuOpen = true;
  }

  function closeMenu() {
    menuOpen = false;
  }

  function openTabMenu(e: MouseEvent, tabId: string) {
    e.preventDefault();
    e.stopPropagation();
    closeMenu();
    const menuWidth = 210;
    const estHeight = 250;
    tabMenuLeft = Math.max(8, Math.min(e.clientX, window.innerWidth - menuWidth - 8));
    tabMenuTop = Math.max(8, Math.min(e.clientY, window.innerHeight - estHeight - 8));
    tabMenuTabId = tabId;
  }

  function closeTabMenu() {
    tabMenuTabId = null;
  }

  export function closeAllMenus() {
    closeMenu();
    closeTabMenu();
  }

  function stopDrag() {
    cleanupDragListeners?.();
    cleanupDragListeners = null;
    dragFromIndex = null;
    dragTargetIndex = null;
    dragActive = false;
    dragPointerId = null;
  }

  function computeDropIndex(clientX: number, fromIndex: number): number {
    if (!tabsScrollEl) return fromIndex;
    const items = Array.from(tabsScrollEl.querySelectorAll<HTMLElement>('[data-tab-index]'));
    if (items.length === 0) return fromIndex;
    // Compute insertion slot in 0..items.length, then map back to target index after removal.
    let slot = items.length;
    for (let i = 0; i < items.length; i += 1) {
      const rect = items[i].getBoundingClientRect();
      const mid = rect.left + rect.width / 2;
      if (clientX < mid) {
        slot = i;
        break;
      }
    }
    const target = fromIndex < slot ? slot - 1 : slot;
    return Math.max(0, Math.min(items.length - 1, target));
  }

  function handleTabPointerDown(e: PointerEvent, idx: number, tabId: string) {
    if (e.button !== 0 || editingTabId === tabId || !onReorderTab || tabs.length < 2) return;
    const target = e.target as HTMLElement | null;
    if (target?.closest('.tab-close') || target?.closest('.tab-rename-input')) return;

    stopDrag();
    dragFromIndex = idx;
    dragTargetIndex = idx;
    dragStartX = e.clientX;
    dragPointerId = e.pointerId;

    const onMove = (ev: PointerEvent) => {
      if (dragPointerId !== null && ev.pointerId !== dragPointerId) return;
      if (dragFromIndex === null) return;
      if (!dragActive && Math.abs(ev.clientX - dragStartX) > 6) {
        dragActive = true;
        closeMenu();
        closeTabMenu();
      }
      if (dragActive) {
        dragTargetIndex = computeDropIndex(ev.clientX, dragFromIndex);
      }
    };

    const onUp = (ev: PointerEvent) => {
      if (dragPointerId !== null && ev.pointerId !== dragPointerId) return;
      const from = dragFromIndex;
      const to = dragTargetIndex;
      const wasDragging = dragActive;
      stopDrag();
      if (wasDragging) {
        suppressClickOnce = true;
        setTimeout(() => {
          suppressClickOnce = false;
        }, 0);
        if (from !== null && to !== null && from !== to) {
          onReorderTab?.(from, to);
        }
      }
    };

    const onCancel = () => {
      stopDrag();
    };

    window.addEventListener('pointermove', onMove);
    window.addEventListener('pointerup', onUp);
    window.addEventListener('pointercancel', onCancel);
    window.addEventListener('blur', onCancel);
    cleanupDragListeners = () => {
      window.removeEventListener('pointermove', onMove);
      window.removeEventListener('pointerup', onUp);
      window.removeEventListener('pointercancel', onCancel);
      window.removeEventListener('blur', onCancel);
    };
  }

  $effect(() => {
    return () => {
      stopDrag();
    };
  });

  $effect(() => {
    if (!tabMenuTabId) return;

    function handlePointerDown(e: PointerEvent) {
      const target = e.target as Node | null;
      if (target && tabMenuEl?.contains(target)) return;
      closeTabMenu();
    }

    function handleKeyDown(e: KeyboardEvent) {
      if (e.key === 'Escape') {
        e.preventDefault();
        e.stopPropagation();
        closeTabMenu();
      }
    }

    function handleResize() {
      closeTabMenu();
    }

    window.addEventListener('pointerdown', handlePointerDown, true);
    window.addEventListener('keydown', handleKeyDown, true);
    window.addEventListener('resize', handleResize);
    window.addEventListener('blur', handleResize);
    tabsScrollEl?.addEventListener('scroll', handleResize, { passive: true });
    return () => {
      window.removeEventListener('pointerdown', handlePointerDown, true);
      window.removeEventListener('keydown', handleKeyDown, true);
      window.removeEventListener('resize', handleResize);
      window.removeEventListener('blur', handleResize);
      tabsScrollEl?.removeEventListener('scroll', handleResize);
    };
  });

  $effect(() => {
    if (!menuOpen) return;

    function handlePointerDown(e: PointerEvent) {
      const target = e.target as Node | null;
      if (!target) return;
      if (controlsEl?.contains(target) || menuEl?.contains(target)) return;
      closeMenu();
    }

    function handleKeyDown(e: KeyboardEvent) {
      if (e.key === 'Escape') {
        e.preventDefault();
        e.stopPropagation();
        closeMenu();
      }
    }

    function handleResize() {
      closeMenu();
    }

    window.addEventListener('pointerdown', handlePointerDown, true);
    window.addEventListener('keydown', handleKeyDown, true);
    window.addEventListener('resize', handleResize);
    window.addEventListener('blur', handleResize);
    tabsScrollEl?.addEventListener('scroll', handleResize, { passive: true });
    return () => {
      window.removeEventListener('pointerdown', handlePointerDown, true);
      window.removeEventListener('keydown', handleKeyDown, true);
      window.removeEventListener('resize', handleResize);
      window.removeEventListener('blur', handleResize);
      tabsScrollEl?.removeEventListener('scroll', handleResize);
    };
  });
</script>

<header class="tab-bar" aria-label="标签栏">
  <div class="tabs-scroll" role="tablist" aria-label="打开的标签页" bind:this={tabsScrollEl}>
    {#each tabs as tab, idx (tab.id)}
      <div
        role="tab"
        tabindex={tab.id === activeTabId ? 0 : -1}
        aria-selected={tab.id === activeTabId}
        data-tab-index={idx}
        class={[
          'tab-item',
          tab.id === activeTabId && 'active',
          dragActive && dragFromIndex === idx && 'dragging',
          dragActive && dragTargetIndex === idx && dragFromIndex !== null && dragFromIndex > idx && 'drop-before',
          dragActive && dragTargetIndex === idx && dragFromIndex !== null && dragFromIndex < idx && 'drop-after',
        ]}
        onpointerdown={(e) => handleTabPointerDown(e, idx, tab.id)}
        onclick={(e) => {
          if (suppressClickOnce) {
            suppressClickOnce = false;
            return;
          }
          if (editingTabId === tab.id || e.detail >= 2) {
            return;
          }
          onSelectTab(tab.id);
        }}
        oncontextmenu={(e) => openTabMenu(e, tab.id)}
        onkeydown={(e) => {
          if (editingTabId === tab.id) return;
          if (e.key === 'Enter' || e.key === ' ') {
            e.preventDefault();
            onSelectTab(tab.id);
          }
        }}
        title={tab.title}
      >
        {#if tab.badge}
          <span class="tab-badge" aria-label="后台命令已完成">●</span>
        {/if}

        {#if editingTabId === tab.id}
          <input
            type="text"
            class="tab-rename-input"
            bind:value={editingValue}
            {@attach focusAndSelect}
            onclick={(e) => e.stopPropagation()}
            ondblclick={(e) => e.stopPropagation()}
            onkeydown={(e) => {
              if (e.key === 'Enter') {
                e.preventDefault();
                e.stopPropagation();
                commitRename(tab.id);
              } else if (e.key === 'Escape') {
                e.preventDefault();
                e.stopPropagation();
                cancelRename();
              }
            }}
            onblur={() => commitRename(tab.id)}
            aria-label="重命名标签页"
          />
        {:else}
          <span
            class="tab-title"
            role="presentation"
            ondblclick={(e) => {
              e.stopPropagation();
              startRename(tab);
            }}
          >
            {tab.title}
          </span>
        {/if}

        <button
          type="button"
          class="tab-close"
          aria-label={`关闭标签页 ${tab.title}`}
          onclick={(e) => {
            e.stopPropagation();
            onCloseTab(tab.id);
          }}
        >
          ×
        </button>
      </div>
    {/each}
  </div>

  <div class="new-tab-controls" bind:this={controlsEl}>
    <button
      type="button"
      class="icon-btn new-tab-btn"
      title="新建标签页 (Ctrl+Shift+T)"
      aria-label="新建标签页"
      onclick={() => {
        closeMenu();
        onNewTab();
      }}
    >
      +
    </button>
    <button
      type="button"
      class={['icon-btn', 'dropdown-btn', menuOpen && 'open']}
      title="选择 Shell 配置或新建窗口"
      aria-label="打开配置菜单"
      aria-haspopup="menu"
      aria-expanded={menuOpen}
      bind:this={dropdownTriggerEl}
      onclick={toggleMenu}
    >
      ▾
    </button>
  </div>

  <div class="tab-bar-actions">
    {#if onOpenSsh}
      <button
        type="button"
        class="icon-btn settings-btn"
        title="SSH 主机管理 (Ctrl+Shift+S)"
        aria-label="SSH 主机管理"
        onclick={() => {
          closeMenu();
          closeTabMenu();
          onOpenSsh();
        }}
      >
        <span class="settings-label">SSH</span>
      </button>
    {/if}
    <button
      type="button"
      class="icon-btn settings-btn"
      title="设置与主题 (Ctrl+,)"
      aria-label="设置与主题"
      onclick={() => {
        closeMenu();
        onOpenSettings?.('appearance');
      }}
    >
      <span class="settings-icon" aria-hidden="true">⚙</span>
      <span class="settings-label">主题/设置</span>
    </button>
  </div>
</header>

{#if menuOpen}
  <div
    class="profile-menu"
    role="menu"
    aria-label="Shell 配置菜单"
    style:left={`${menuLeft}px`}
    style:top={`${menuTop}px`}
    bind:this={menuEl}
  >
    <div class="menu-section-label">新建标签页</div>
    {#each profiles as profile (profile.name)}
      <button
        type="button"
        role="menuitem"
        class="menu-item"
        onclick={() => {
          closeMenu();
          onNewTab(profile.name);
        }}
      >
        <span class="menu-item-name">{profile.name}</span>
        <span class="menu-item-hint">{commandBasename(profile.command)}</span>
      </button>
    {/each}

    <div class="menu-separator" role="separator"></div>

    <button
      type="button"
      role="menuitem"
      class="menu-item"
      onclick={() => {
        closeMenu();
        onNewWindow();
      }}
    >
      <span class="menu-item-name">新建窗口</span>
      <span class="menu-item-hint">Ctrl+Shift+N</span>
    </button>

    {#if onOpenSsh}
      <button
        type="button"
        role="menuitem"
        class="menu-item"
        onclick={() => {
          closeMenu();
          onOpenSsh();
        }}
      >
        <span class="menu-item-name">SSH 主机管理</span>
        <span class="menu-item-hint">Ctrl+Shift+S</span>
      </button>
    {/if}

    <div class="menu-separator" role="separator"></div>

    <button
      type="button"
      role="menuitem"
      class="menu-item"
      onclick={() => {
        closeMenu();
        onOpenSettings?.('appearance');
      }}
    >
      <span class="menu-item-name">外观与主题</span>
    </button>

    <button
      type="button"
      role="menuitem"
      class="menu-item"
      onclick={() => {
        closeMenu();
        onOpenSettings?.('general');
      }}
    >
      <span class="menu-item-name">设置</span>
      <span class="menu-item-hint">Ctrl+,</span>
    </button>
  </div>
{/if}

{#if tabMenuTab}
  <div
    class="profile-menu tab-context-menu"
    role="menu"
    aria-label="标签页操作菜单"
    style:left={`${tabMenuLeft}px`}
    style:top={`${tabMenuTop}px`}
    bind:this={tabMenuEl}
  >
    <button
      type="button"
      role="menuitem"
      class="menu-item"
      onclick={() => {
        const target = tabMenuTab;
        closeTabMenu();
        startRename(target);
      }}
    >
      <span class="menu-item-name">重命名标签页</span>
    </button>
    <button
      type="button"
      role="menuitem"
      class="menu-item"
      onclick={() => {
        const id = tabMenuTab.id;
        closeTabMenu();
        onDuplicateTabCwd?.(id);
      }}
    >
      <span class="menu-item-name">新建同目录标签页</span>
    </button>
    <button
      type="button"
      role="menuitem"
      class="menu-item"
      disabled={!tabMenuCwd || tabMenuIsWsl}
      onclick={() => {
        const id = tabMenuTab.id;
        closeTabMenu();
        onOpenTabInExplorer?.(id);
      }}
    >
      <span class="menu-item-name">在文件管理器中打开</span>
    </button>
    <button
      type="button"
      role="menuitem"
      class="menu-item"
      disabled={!tabMenuCwd}
      onclick={() => {
        const id = tabMenuTab.id;
        closeTabMenu();
        onCopyTabCwd?.(id);
      }}
    >
      <span class="menu-item-name">复制当前路径</span>
    </button>

    <div class="menu-separator" role="separator"></div>

    <button
      type="button"
      role="menuitem"
      class="menu-item"
      disabled={tabs.length <= 1}
      onclick={() => {
        const id = tabMenuTab.id;
        closeTabMenu();
        onCloseOtherTabs?.(id);
      }}
    >
      <span class="menu-item-name">关闭其他标签页</span>
    </button>
    <button
      type="button"
      role="menuitem"
      class="menu-item"
      disabled={tabMenuIndex < 0 || tabMenuIndex >= tabs.length - 1}
      onclick={() => {
        const id = tabMenuTab.id;
        closeTabMenu();
        onCloseTabsToRight?.(id);
      }}
    >
      <span class="menu-item-name">关闭右侧标签页</span>
    </button>
    <button
      type="button"
      role="menuitem"
      class="menu-item"
      onclick={() => {
        const id = tabMenuTab.id;
        closeTabMenu();
        onCloseTab(id);
      }}
    >
      <span class="menu-item-name">关闭当前标签页</span>
    </button>
  </div>
{/if}

<style>
  .tab-bar {
    display: flex;
    align-items: stretch;
    height: 34px;
    flex: 0 0 34px;
    background-color: var(--bg-chrome);
    border-bottom: 1px solid var(--border-subtle);
    user-select: none;
    overflow: hidden;
  }

  .tabs-scroll {
    display: flex;
    align-items: stretch;
    flex: 0 1 auto;
    min-width: 0;
    overflow-x: auto;
    overflow-y: hidden;
    scrollbar-width: none;
  }

  .tabs-scroll::-webkit-scrollbar {
    display: none;
  }

  .tab-item {
    display: flex;
    align-items: center;
    gap: 6px;
    min-width: 96px;
    max-width: 220px;
    padding: 0 8px 0 12px;
    background-color: transparent;
    color: var(--fg-muted);
    border-right: 1px solid var(--border-subtle);
    font-size: 12px;
    cursor: pointer;
    position: relative;
    transition: background-color 120ms ease, color 120ms ease;
    flex-shrink: 0;
  }

  .tab-item:hover {
    background-color: rgba(30, 41, 59, 0.55);
    color: var(--fg);
  }

  .tab-item:focus-visible {
    outline: 1px solid var(--accent);
    outline-offset: -1px;
  }

  .tab-item.active {
    background-color: var(--bg-elevated);
    color: var(--fg);
    box-shadow: inset 0 2px 0 var(--accent);
  }

  .tab-item.dragging {
    opacity: 0.55;
  }

  .tab-item.drop-before {
    box-shadow: inset 2px 0 0 var(--accent);
  }

  .tab-item.drop-after {
    box-shadow: inset -2px 0 0 var(--accent);
  }

  .tab-context-menu {
    z-index: 1100;
    width: 210px;
  }

  .menu-item:disabled {
    opacity: 0.42;
    cursor: default;
  }

  .menu-item:disabled:hover {
    background: transparent;
  }

  .tab-badge {
    color: var(--accent);
    font-size: 9px;
    line-height: 1;
    flex-shrink: 0;
  }

  .tab-title {
    flex: 1 1 auto;
    min-width: 0;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
    font-family: var(--font-mono);
    font-size: 12px;
  }

  .tab-rename-input {
    flex: 1 1 auto;
    min-width: 48px;
    width: 100%;
    padding: 1px 4px;
    border: 1px solid var(--accent);
    border-radius: 3px;
    background-color: var(--bg);
    color: var(--fg);
    font-family: var(--font-mono);
    font-size: 12px;
    outline: none;
  }

  .tab-close {
    display: flex;
    align-items: center;
    justify-content: center;
    width: 18px;
    height: 18px;
    padding: 0;
    border: none;
    border-radius: 4px;
    background: transparent;
    color: var(--fg-muted);
    font-size: 14px;
    line-height: 1;
    cursor: pointer;
    flex-shrink: 0;
    transition: background-color 120ms ease, color 120ms ease;
  }

  .tab-close:hover {
    background-color: rgba(148, 163, 184, 0.18);
    color: var(--fg);
  }

  .new-tab-controls {
    display: flex;
    align-items: center;
    gap: 1px;
    padding: 0 6px;
    flex: 0 0 auto;
  }

  .tab-bar-actions {
    display: flex;
    align-items: center;
    flex: 0 0 auto;
    margin-left: auto;
    padding: 0 8px;
  }

  .settings-btn {
    gap: 4px;
    padding: 0 8px;
    border-radius: 4px;
    font-size: 12px;
    white-space: nowrap;
  }

  .settings-icon {
    font-size: 13px;
    line-height: 1;
  }

  .settings-label {
    font-size: 11.5px;
    line-height: 1;
  }

  .icon-btn {
    display: flex;
    align-items: center;
    justify-content: center;
    height: 24px;
    padding: 0;
    border: none;
    background: transparent;
    color: var(--fg-muted);
    cursor: pointer;
    transition: background-color 120ms ease, color 120ms ease;
  }

  .new-tab-btn {
    width: 24px;
    border-radius: 4px 0 0 4px;
    font-size: 16px;
    line-height: 1;
  }

  .dropdown-btn {
    width: 18px;
    border-radius: 0 4px 4px 0;
    font-size: 11px;
    line-height: 1;
  }

  .icon-btn:hover,
  .dropdown-btn.open {
    background-color: var(--bg-elevated);
    color: var(--fg);
  }

  .profile-menu {
    position: fixed;
    z-index: 1000;
    width: 220px;
    max-height: calc(100vh - 48px);
    overflow-y: auto;
    padding: 4px;
    background-color: var(--bg-elevated);
    border: 1px solid var(--border);
    border-radius: 6px;
    box-shadow: 0 12px 28px rgba(2, 6, 23, 0.6);
  }

  .menu-section-label {
    padding: 4px 8px;
    font-size: 11px;
    color: var(--fg-muted);
    letter-spacing: 0.02em;
  }

  .menu-item {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 8px;
    width: 100%;
    padding: 6px 8px;
    border: none;
    border-radius: 4px;
    background: transparent;
    color: var(--fg);
    font-size: 12px;
    text-align: left;
    cursor: pointer;
    transition: background-color 100ms ease;
  }

  .menu-item:hover,
  .menu-item:focus-visible {
    background-color: rgba(45, 212, 191, 0.14);
    outline: none;
  }

  .menu-item-name {
    font-family: var(--font-mono);
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  .menu-item-hint {
    font-family: var(--font-mono);
    font-size: 11px;
    color: var(--fg-muted);
    flex-shrink: 0;
  }

  .menu-separator {
    height: 1px;
    margin: 4px 4px;
    background-color: var(--border);
  }
</style>
