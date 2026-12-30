<script lang="ts">
  import { onDestroy, onMount } from 'svelte';
  import {
    dirFavoritesList,
    favoritesList,
    layoutList,
    sshListAll,
    type DirFavorite,
    type Favorite,
    type LayoutSummary,
    type ShellProfile,
    type SshConfigEntry,
    type SshConnectTarget,
    type SshHost,
  } from '../ipc';
  import { buildEffectiveShortcuts } from '../keymap';
  import { parseParams } from './template';

  type PaletteCategory = 'action' | 'profile' | 'ssh' | 'favorite' | 'dir' | 'layout';

  interface PaletteItem {
    id: string;
    category: PaletteCategory;
    label: string;
    subtitle?: string;
    shortcut?: string;
    keywords: string;
    run: () => void;
  }

  interface Props {
    profiles: ShellProfile[];
    keybindings?: Record<string, string>;
    ctrlRTakeover?: boolean;
    onClose: () => void;
    onRunAction: (actionId: string) => void;
    onNewTabProfile: (profileName: string) => void;
    onOpenFavorite: (fav: Favorite) => void;
    onOpenLaunchConfig: (layoutName: string) => void;
    onSelectDir?: (path: string) => void;
    onConnectSsh?: (label: string, target: SshConnectTarget) => void;
  }

  let {
    profiles,
    keybindings = {},
    ctrlRTakeover = true,
    onClose,
    onRunAction,
    onNewTabProfile,
    onOpenFavorite,
    onOpenLaunchConfig,
    onSelectDir,
    onConnectSsh,
  }: Props = $props();

  const ACTION_DEFS: ReadonlyArray<{ id: string; label: string; keywords: string }> = [
    { id: 'new_tab', label: '新建标签页', keywords: 'new tab' },
    { id: 'new_window', label: '新建窗口', keywords: 'new window' },
    { id: 'split_right', label: '左右分屏', keywords: 'split right horizontal' },
    { id: 'split_down', label: '上下分屏', keywords: 'split down vertical' },
    { id: 'close_pane', label: '关闭当前窗格', keywords: 'close pane tab' },
    { id: 'toggle_zoom', label: '最大化/还原当前窗格', keywords: 'toggle zoom maximize' },
    { id: 'next_tab', label: '切换到下一个标签页', keywords: 'next tab' },
    { id: 'prev_tab', label: '切换到上一个标签页', keywords: 'prev previous tab' },
    { id: 'history_search', label: '历史搜索', keywords: 'history search ctrl+r' },
    { id: 'favorites', label: '收藏命令 / 工作流', keywords: 'favorites workflows' },
    { id: 'dir_jump', label: '常用目录跳转', keywords: 'dir jump directory cd' },
    { id: 'ssh_manager', label: 'SSH 主机管理', keywords: 'ssh remote host server connect' },
    { id: 'launch_configs', label: '启动配置', keywords: 'launch configs layout template' },
    { id: 'find', label: '在当前窗格输出中查找', keywords: 'find search output' },
    { id: 'prev_block', label: '跳转到上一条命令', keywords: 'prev previous block' },
    { id: 'next_block', label: '跳转到下一条命令', keywords: 'next block' },
    { id: 'copy_or_copy_block', label: '复制选区或上一条命令输出', keywords: 'copy block output' },
    { id: 'paste', label: '粘贴', keywords: 'paste clipboard' },
    { id: 'open_settings', label: '打开设置', keywords: 'settings config preferences' },
  ];

  const CATEGORY_LABELS: Record<PaletteCategory, string> = {
    action: '动作',
    profile: '配置',
    ssh: 'SSH',
    favorite: '收藏',
    dir: '目录',
    layout: '布局',
  };

  function formatShortcut(combo: string): string {
    return combo
      .split('+')
      .map((part) => {
        if (part === 'ctrl') return 'Ctrl';
        if (part === 'shift') return 'Shift';
        if (part === 'alt') return 'Alt';
        if (part === 'meta') return 'Meta';
        if (part === 'arrowup') return '↑';
        if (part === 'arrowdown') return '↓';
        if (part === 'arrowleft') return '←';
        if (part === 'arrowright') return '→';
        if (part === 'enter') return 'Enter';
        if (part === 'tab') return 'Tab';
        if (part === 'space') return 'Space';
        return part.length === 1 ? part.toUpperCase() : part;
      })
      .join('+');
  }

  let shortcutByAction = $derived.by(() => {
    const raw = buildEffectiveShortcuts(keybindings, ctrlRTakeover);
    const formatted = new Map<string, string>();
    for (const [actionId, combo] of raw.entries()) {
      formatted.set(actionId, formatShortcut(combo));
    }
    return formatted;
  });

  let query = $state('');
  let favorites = $state<Favorite[]>([]);
  let dirFavorites = $state<DirFavorite[]>([]);
  let layouts = $state<LayoutSummary[]>([]);
  let sshSaved = $state<SshHost[]>([]);
  let sshConfigHosts = $state<SshConfigEntry[]>([]);
  let selectedIndex = $state(0);
  let inputEl = $state<HTMLInputElement | undefined>();
  let listEl = $state<HTMLDivElement | undefined>();
  let destroyed = false;

  function scoreMatch(item: PaletteItem, rawQuery: string): number {
    const q = rawQuery.trim().toLowerCase();
    if (!q) return 1;

    const label = item.label.toLowerCase();
    const hay = `${item.label}\n${item.subtitle ?? ''}\n${item.keywords}`.toLowerCase();

    if (label === q) return 1000;
    if (label.startsWith(q)) return 800 - Math.min(label.length, 200);

    const labelIdx = label.indexOf(q);
    if (labelIdx >= 0) {
      const boundaryBonus =
        labelIdx === 0 || /[\s:/\\\-_]/.test(label[labelIdx - 1]) ? 80 : 0;
      return 600 + boundaryBonus - Math.min(labelIdx, 200);
    }

    const hayIdx = hay.indexOf(q);
    if (hayIdx >= 0) {
      return 420 - Math.min(hayIdx, 200);
    }

    // Subsequence fuzzy match over label first, then combined haystack.
    const subScore = (target: string, base: number): number => {
      let qi = 0;
      let streak = 0;
      let bonus = 0;
      let firstPos = -1;
      for (let ti = 0; ti < target.length && qi < q.length; ti += 1) {
        if (target[ti] === q[qi]) {
          if (firstPos < 0) firstPos = ti;
          streak += 1;
          bonus += streak > 1 ? 12 : 4;
          if (ti === 0 || /[\s:/\\\-_]/.test(target[ti - 1])) {
            bonus += 10;
          }
          qi += 1;
        } else {
          streak = 0;
        }
      }
      if (qi !== q.length) return 0;
      return base + bonus - Math.min(Math.max(firstPos, 0), 100);
    };

    const labelSub = subScore(label, 220);
    if (labelSub > 0) return labelSub;
    return subScore(hay, 100);
  }

  let allItems = $derived.by((): PaletteItem[] => {
    const out: PaletteItem[] = [];

    for (const def of ACTION_DEFS) {
      out.push({
        id: `action:${def.id}`,
        category: 'action',
        label: def.label,
        shortcut: shortcutByAction.get(def.id),
        keywords: `${def.id} ${def.keywords}`,
        run: () => onRunAction(def.id),
      });
    }

    for (const profile of profiles) {
      out.push({
        id: `profile:${profile.name}`,
        category: 'profile',
        label: `新建标签: ${profile.name}`,
        subtitle: profile.command,
        keywords: `profile shell ${profile.name} ${profile.command}`,
        run: () => onNewTabProfile(profile.name),
      });
    }

    for (const host of sshSaved) {
      if (host.id === null) continue;
      const endpoint = `${host.user ? `${host.user}@` : ''}${host.host}${host.port !== 22 ? `:${host.port}` : ''}`;
      const id = host.id;
      out.push({
        id: `ssh-saved:${id}`,
        category: 'ssh',
        label: `SSH: ${host.name}`,
        subtitle: endpoint,
        shortcut: host.groupName ?? undefined,
        keywords: `ssh connect ${host.name} ${host.host} ${host.user ?? ''} ${host.groupName ?? ''} ${host.tags ?? ''}`,
        run: () => onConnectSsh?.(host.name, { kind: 'saved', id }),
      });
    }

    for (const entry of sshConfigHosts) {
      const endpoint = `${entry.user ? `${entry.user}@` : ''}${entry.hostName ?? entry.alias}${entry.port && entry.port !== 22 ? `:${entry.port}` : ''}`;
      out.push({
        id: `ssh-cfg:${entry.alias}`,
        category: 'ssh',
        label: `SSH: ${entry.alias}`,
        subtitle: endpoint,
        shortcut: entry.sourceFile,
        keywords: `ssh config alias ${entry.alias} ${entry.hostName ?? ''} ${entry.user ?? ''}`,
        run: () => onConnectSsh?.(entry.alias, { kind: 'configAlias', alias: entry.alias }),
      });
    }

    for (const fav of favorites) {
      const paramCount = parseParams(fav.template).length;
      out.push({
        id: `favorite:${fav.id ?? fav.name}`,
        category: 'favorite',
        label: `收藏: ${fav.name}`,
        subtitle: fav.template,
        shortcut: paramCount > 0 ? `${paramCount} 参数` : undefined,
        keywords: `favorite workflow ${fav.name} ${fav.template} ${fav.description ?? ''} ${fav.tags ?? ''}`,
        run: () => onOpenFavorite(fav),
      });
    }

    for (const dirFav of dirFavorites) {
      out.push({
        id: `dir:${dirFav.id ?? dirFav.path}`,
        category: 'dir',
        label: `目录: ${dirFav.name}`,
        subtitle: dirFav.path,
        keywords: `dir folder favorite bookmark cd ${dirFav.name} ${dirFav.path}`,
        run: () => onSelectDir?.(dirFav.path),
      });
    }

    for (const layout of layouts) {
      out.push({
        id: `layout:${layout.name}`,
        category: 'layout',
        label: `启动配置: ${layout.name}`,
        subtitle: '在新窗口打开布局',
        keywords: `layout launch config ${layout.name}`,
        run: () => onOpenLaunchConfig(layout.name),
      });
    }

    return out;
  });

  let filteredItems = $derived.by((): PaletteItem[] => {
    const q = query.trim();
    if (!q) return allItems;
    return allItems
      .map((item, idx) => ({ item, idx, score: scoreMatch(item, q) }))
      .filter((entry) => entry.score > 0)
      .sort((a, b) => b.score - a.score || a.idx - b.idx)
      .map((entry) => entry.item);
  });

  $effect(() => {
    const len = filteredItems.length;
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
    if (filteredItems.length === 0) return;
    selectedIndex = (selectedIndex + delta + filteredItems.length) % filteredItems.length;
    scrollSelectedIntoView();
  }

  function runItem(item: PaletteItem) {
    item.run();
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
      const selected = filteredItems[selectedIndex];
      if (selected) {
        runItem(selected);
      }
    } else if (e.key === 'Escape') {
      e.preventDefault();
      e.stopPropagation();
      onClose();
    }
  }

  onMount(() => {
    inputEl?.focus();
    void Promise.allSettled([
      favoritesList(),
      dirFavoritesList(),
      layoutList(),
      sshListAll(),
    ]).then(([favRes, dirFavRes, layoutRes, sshRes]) => {
      if (destroyed) return;
      if (favRes.status === 'fulfilled') {
        favorites = favRes.value;
      }
      if (dirFavRes.status === 'fulfilled') {
        dirFavorites = dirFavRes.value;
      }
      if (layoutRes.status === 'fulfilled') {
        layouts = layoutRes.value;
      }
      if (sshRes.status === 'fulfilled') {
        sshSaved = sshRes.value.saved;
        sshConfigHosts = sshRes.value.configHosts;
      }
    });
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
  <div class="overlay-card" role="dialog" aria-modal="true" aria-label="命令面板">
    <div class="overlay-header">
      <span class="overlay-badge">Ctrl+Shift+P</span>
      <input
        type="text"
        class="overlay-input"
        placeholder="输入命令、Shell 配置、目录、收藏或启动配置..."
        bind:this={inputEl}
        bind:value={query}
        oninput={() => {
          selectedIndex = 0;
        }}
        onkeydown={handleKeyDown}
        aria-label="搜索命令面板"
        autocomplete="off"
        spellcheck="false"
      />
      <button type="button" class="close-btn" aria-label="关闭命令面板" onclick={onClose}>
        ×
      </button>
    </div>

    <div class="overlay-list" role="listbox" aria-label="命令列表" bind:this={listEl}>
      {#if filteredItems.length === 0}
        <div class="empty-state">无匹配命令</div>
      {:else}
        {#each filteredItems as item, idx (item.id)}
          <div
            class={['result-row', idx === selectedIndex && 'selected']}
            role="option"
            aria-selected={idx === selectedIndex}
            data-index={idx}
            tabindex="-1"
            onmouseenter={() => {
              selectedIndex = idx;
            }}
            onclick={() => runItem(item)}
            onkeydown={(e) => {
              if (e.key === 'Enter') runItem(item);
            }}
          >
            <span class={['category-chip', `cat-${item.category}`]}>
              {CATEGORY_LABELS[item.category]}
            </span>
            <div class="result-main">
              <div class="result-label">{item.label}</div>
              {#if item.subtitle}
                <div class="result-sub" title={item.subtitle}>{item.subtitle}</div>
              {/if}
            </div>
            {#if item.shortcut}
              <span class="shortcut-badge">{item.shortcut}</span>
            {/if}
          </div>
        {/each}
      {/if}
    </div>

    <div class="overlay-footer">
      <span>↑↓ 选择</span>
      <span>Enter 执行</span>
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
    font-family: var(--font-ui);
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

  .overlay-list {
    flex: 1 1 auto;
    min-height: 100px;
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

  .category-chip {
    flex-shrink: 0;
    padding: 2px 6px;
    border-radius: 4px;
    font-size: 10.5px;
    border: 1px solid var(--border);
    background-color: var(--bg-elevated);
    color: var(--fg-muted);
  }

  .category-chip.cat-action {
    color: var(--accent);
    border-color: rgba(45, 212, 191, 0.35);
    background-color: rgba(45, 212, 191, 0.08);
  }

  .category-chip.cat-profile {
    color: var(--accent-alt);
    border-color: rgba(56, 189, 248, 0.35);
    background-color: rgba(56, 189, 248, 0.08);
  }

  .category-chip.cat-ssh {
    color: #f9a8d4;
    border-color: rgba(244, 114, 182, 0.35);
    background-color: rgba(244, 114, 182, 0.08);
  }

  .category-chip.cat-favorite {
    color: #fde68a;
    border-color: rgba(250, 204, 21, 0.32);
    background-color: rgba(250, 204, 21, 0.08);
  }

  .category-chip.cat-dir {
    color: #86efac;
    border-color: rgba(74, 222, 128, 0.35);
    background-color: rgba(74, 222, 128, 0.08);
  }

  .category-chip.cat-layout {
    color: #c4b5fd;
    border-color: rgba(167, 139, 250, 0.35);
    background-color: rgba(167, 139, 250, 0.08);
  }

  .result-main {
    flex: 1 1 auto;
    min-width: 0;
    display: flex;
    flex-direction: column;
    gap: 2px;
  }

  .result-label {
    font-size: 13px;
    color: var(--fg);
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  .result-sub {
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
    color: var(--fg-muted);
    font-family: var(--font-mono);
    font-size: 11.5px;
  }

  .shortcut-badge {
    flex-shrink: 0;
    padding: 2px 6px;
    border: 1px solid var(--border);
    border-radius: 4px;
    background-color: var(--bg);
    color: var(--fg-muted);
    font-family: var(--font-mono);
    font-size: 10.5px;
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
