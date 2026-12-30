<script lang="ts">
  import { getCurrentWindow } from '@tauri-apps/api/window';
  import {
    isPermissionGranted,
    requestPermission,
    sendNotification,
  } from '@tauri-apps/plugin-notification';
  import { onDestroy, onMount, tick, untrack } from 'svelte';
  import {
    historyRecordBestEffort,
    profilesList,
    ptyHasChildProcess,
    windowNew,
    type ShellProfile,
  } from './ipc';
  import { resolveAction } from './keymap';
  import PaneView from './layout/PaneView.svelte';
  import StatusBar from './layout/StatusBar.svelte';
  import TabBar from './layout/TabBar.svelte';
  import DirJump from './overlays/DirJump.svelte';
  import Favorites from './overlays/Favorites.svelte';
  import { resolveCdShell, type CdShellKind } from './overlays/format';
  import HistorySearch from './overlays/HistorySearch.svelte';
  import {
    adjustActiveSplit,
    closeLeaf,
    findLeaf,
    listLeaves,
    moveFocus,
    setSplitRatio,
    splitLeaf,
    type FocusDir,
    type LeafNode,
    type PaneNode,
    type SplitDir,
    type TabState,
  } from './layout/tree';
  import { formatDuration, shouldNotify } from './terminal/blocks';
  import { TerminalPane, type CommandFinishedInfo } from './terminal/TerminalPane';

  type PendingClose =
    | { kind: 'pane'; tabId: string; leafId: string }
    | { kind: 'tab'; tabId: string };

  const HANDLED_ACTIONS = new Set([
    'new_tab',
    'new_window',
    'close_pane',
    'split_right',
    'split_down',
    'focus_left',
    'focus_right',
    'focus_up',
    'focus_down',
    'resize_left',
    'resize_right',
    'resize_up',
    'resize_down',
    'toggle_zoom',
    'next_tab',
    'prev_tab',
    'tab_1',
    'tab_2',
    'tab_3',
    'tab_4',
    'tab_5',
    'tab_6',
    'tab_7',
    'tab_8',
    'tab_9',
    'prev_block',
    'next_block',
    'copy_or_copy_block',
    'paste',
    'find',
    'history_search',
    'dir_jump',
    'favorites',
  ]);

  let profiles = $state<ShellProfile[]>([]);
  let tabs = $state<TabState[]>([]);
  let activeTabId = $state('');
  let showStatusBar = $state(true);
  let notifyAfterSecs = $state(10);
  let warning = $state<string | null>(null);
  let errorMessage = $state<string | null>(null);
  let statusMessage = $state<string | null>(null);

  let searchOpen = $state(false);
  let searchQuery = $state('');
  let searchMatchFound = $state<boolean | null>(null);
  let searchInputEl = $state<HTMLInputElement | undefined>();

  let historyOpen = $state(false);
  let dirJumpOpen = $state(false);
  let favoritesOpen = $state(false);
  let favoritesRef = $state<ReturnType<typeof Favorites> | undefined>();

  let pendingClose = $state<PendingClose | null>(null);

  const paneMap = new Map<string, TerminalPane>();
  const customTitles = new Set<string>();
  const closingTabs = new Set<string>();
  const closingPanes = new Set<string>();

  let nextIdCounter = 0;
  let windowFocused = true;
  let notificationPermissionAsked = false;
  let statusTimer: ReturnType<typeof setTimeout> | null = null;

  let activeTab = $derived(tabs.find((t) => t.id === activeTabId) ?? null);
  let activeLeaf = $derived(
    activeTab ? findLeaf(activeTab.root, activeTab.activePaneId) : null,
  );
  let displayNode = $derived.by((): PaneNode | null => {
    if (!activeTab) return null;
    if (activeTab.zoomedPaneId) {
      return findLeaf(activeTab.root, activeTab.zoomedPaneId) ?? activeTab.root;
    }
    return activeTab.root;
  });

  function makeId(prefix: string): string {
    nextIdCounter += 1;
    return `${prefix}-${nextIdCounter}`;
  }

  function getDefaultProfile(): string {
    return profiles.find((p) => p.name === 'cmd')?.name ?? profiles[0]?.name ?? 'cmd';
  }

  function resolveProfileShellKind(profileName: string): CdShellKind {
    const profile = profiles.find((p) => p.name === profileName);
    return resolveCdShell(profile ? profile.command : profileName);
  }

  function isCmdProfile(profileName: string): boolean {
    return resolveProfileShellKind(profileName) === 'cmd';
  }

  function cwdBasename(cwd: string): string {
    const trimmed = cwd.trim().replace(/[\\/]+$/, '');
    if (!trimmed) return cwd.trim();
    if (/^[a-zA-Z]:$/.test(trimmed)) return `${trimmed}\\`;
    const parts = trimmed.split(/[\\/]/);
    return parts[parts.length - 1] || trimmed;
  }

  function updateLeafCwd(node: PaneNode, leafId: string, cwd: string): PaneNode {
    if (node.kind === 'leaf') {
      if (node.id !== leafId || node.cwd === cwd) return node;
      return { ...node, cwd };
    }
    const nextA = updateLeafCwd(node.a, leafId, cwd);
    if (nextA !== node.a) return { ...node, a: nextA };
    const nextB = updateLeafCwd(node.b, leafId, cwd);
    if (nextB !== node.b) return { ...node, b: nextB };
    return node;
  }

  function handleLeafCwd(leafId: string, cwd: string) {
    const syncedCwd = paneMap.get(leafId)?.getCwd() ?? cwd;
    for (let i = 0; i < tabs.length; i += 1) {
      const tab = tabs[i];
      const leaf = findLeaf(tab.root, leafId);
      if (!leaf) continue;

      const nextRoot = updateLeafCwd(tab.root, leafId, syncedCwd);
      const shouldUpdateTitle =
        tab.activePaneId === leafId && !customTitles.has(tab.id);
      const nextTitle = shouldUpdateTitle
        ? cwdBasename(syncedCwd) || leaf.profile
        : tab.title;

      if (nextRoot !== tab.root || nextTitle !== tab.title) {
        tabs[i] = { ...tab, root: nextRoot, title: nextTitle };
      }
      break;
    }
  }

  function showTransientStatus(message: string) {
    if (statusTimer !== null) {
      clearTimeout(statusTimer);
    }
    statusMessage = message;
    statusTimer = setTimeout(() => {
      statusMessage = null;
      statusTimer = null;
    }, 2000);
  }

  async function sendLongCommandNotification(tabTitle: string, info: CommandFinishedInfo) {
    try {
      let granted = await isPermissionGranted();
      if (!granted && !notificationPermissionAsked) {
        const canAsk =
          typeof Notification === 'undefined' || Notification.permission === 'default';
        if (canAsk) {
          notificationPermissionAsked = true;
          const permission = await requestPermission();
          granted = permission === 'granted';
        }
      }
      if (!granted) return;

      const status =
        info.exitCode === null
          ? '已完成'
          : info.exitCode === 0
            ? '已成功'
            : `失败 (退出码 ${info.exitCode})`;
      const duration = formatDuration(info.durationMs);
      const label = info.command?.trim() || tabTitle;
      const body = duration ? `${label} · ${status} · ${duration}` : `${label} · ${status}`;
      sendNotification({
        title: 'zysecmd 命令完成',
        body,
      });
    } catch {
      // Never let notification plugin errors disrupt active terminals.
    }
  }

  function handleCommandFinished(leafId: string, info: CommandFinishedInfo) {
    const tabIdx = tabs.findIndex((t) => findLeaf(t.root, leafId) !== null);
    if (tabIdx < 0) return;
    const tab = tabs[tabIdx];
    const isActiveTab = tab.id === activeTabId;
    if (!shouldNotify(info.durationMs, notifyAfterSecs, isActiveTab, windowFocused)) {
      return;
    }
    if (!isActiveTab && !tab.badge) {
      tabs[tabIdx] = { ...tab, badge: true };
    }
    void sendLongCommandNotification(tab.title, info);
  }

  function createLeaf(profile: string, cwd = ''): LeafNode {
    const leafId = makeId('leaf');
    const pane = new TerminalPane({
      profile,
      isCmdShell: isCmdProfile(profile),
      cwd: cwd || null,
      autoFocus: false,
      onWarning: (msg) => {
        warning = msg;
      },
      onCwd: (nextCwd) => {
        handleLeafCwd(leafId, nextCwd);
      },
      onCommandFinished: (info) => {
        handleCommandFinished(leafId, info);
      },
      onExit: () => {
        if (activeTab?.activePaneId === leafId) {
          pane.focus();
        }
      },
      shouldClaimKey: (e) => {
        const action = resolveAction(e, {}, true);
        return action !== null && HANDLED_ACTIONS.has(action);
      },
    });
    paneMap.set(leafId, pane);
    return {
      kind: 'leaf',
      id: leafId,
      paneId: '',
      profile,
      cwd,
      title: profile,
    };
  }

  function setTabPanesActive(tab: TabState | null | undefined, active: boolean) {
    if (!tab) return;
    for (const leaf of listLeaves(tab.root)) {
      const isVisible = active && (!tab.zoomedPaneId || leaf.id === tab.zoomedPaneId);
      paneMap.get(leaf.id)?.setActive(isVisible);
    }
  }

  function focusLeaf(leafId: string) {
    const pane = paneMap.get(leafId);
    if (!pane) return;
    requestAnimationFrame(() => {
      if (activeTab?.activePaneId === leafId) {
        pane.focus();
      }
    });
  }

  function getActivePane(): TerminalPane | null {
    return activeTab ? (paneMap.get(activeTab.activePaneId) ?? null) : null;
  }

  function disposePane(leafId: string) {
    const pane = paneMap.get(leafId);
    if (pane) {
      paneMap.delete(leafId);
      pane.dispose();
    }
  }

  function attachPane(leafId: string): (slot: HTMLElement) => void | (() => void) {
    return (slot) => {
      return untrack(() => {
        const pane = paneMap.get(leafId) ?? null;
        if (!pane) return;

        if (pane.hostEl.parentElement !== slot) {
          if (pane.hostEl.parentElement !== null) {
            pane.notifyDetached();
          }
          slot.appendChild(pane.hostEl);
        }

        const isInActiveTab =
          activeTab !== null &&
          findLeaf(activeTab.root, leafId) !== null &&
          (!activeTab.zoomedPaneId || activeTab.zoomedPaneId === leafId);
        pane.setActive(isInActiveTab);

        if (!pane.isMounted()) {
          void pane.mount().catch((err) => {
            errorMessage = err instanceof Error ? err.message : String(err);
          });
        } else {
          pane.notifyAttached();
        }

        if (
          activeTab &&
          activeTab.activePaneId === leafId &&
          !searchOpen &&
          !historyOpen &&
          !dirJumpOpen &&
          !pendingClose
        ) {
          focusLeaf(leafId);
        }

        return () => {
          if (pane.hostEl.parentElement === slot) {
            pane.notifyDetached();
            slot.removeChild(pane.hostEl);
          }
        };
      });
    };
  }

  function onActiveLeafChanged(prevLeafId: string | null) {
    if (!searchOpen) return;
    if (prevLeafId) {
      paneMap.get(prevLeafId)?.clearSearch();
    }
    if (searchQuery.length > 0) {
      runSearch('next');
    } else {
      searchMatchFound = null;
    }
  }

  function closeSearch(refocus = true) {
    if (searchOpen) {
      getActivePane()?.clearSearch();
      searchOpen = false;
      searchMatchFound = null;
    }
    if (refocus && activeTab) {
      focusLeaf(activeTab.activePaneId);
    }
  }

  async function openSearch() {
    closeOverlays(false);
    searchOpen = true;
    await tick();
    searchInputEl?.focus();
    searchInputEl?.select();
  }

  function closeOverlays(refocus = true) {
    historyOpen = false;
    dirJumpOpen = false;
    favoritesOpen = false;
    if (refocus && activeTab) {
      focusLeaf(activeTab.activePaneId);
    }
  }

  function toggleHistorySearch() {
    if (historyOpen) {
      closeOverlays(true);
      return;
    }
    closeSearch(false);
    dirJumpOpen = false;
    favoritesOpen = false;
    historyOpen = true;
  }

  function toggleDirJump() {
    if (dirJumpOpen) {
      closeOverlays(true);
      return;
    }
    closeSearch(false);
    historyOpen = false;
    favoritesOpen = false;
    dirJumpOpen = true;
  }

  function toggleFavorites() {
    if (favoritesOpen) {
      closeOverlays(true);
      return;
    }
    closeSearch(false);
    historyOpen = false;
    dirJumpOpen = false;
    favoritesOpen = true;
  }

  function handleHistorySelect(command: string, execute: boolean) {
    const pane = getActivePane();
    closeOverlays(true);
    if (!pane) return;
    const text = execute ? `${command}\r` : command;
    const sent = pane.sendInput(text);
    if (sent && execute && pane.isCmd()) {
      void historyRecordBestEffort({
        command,
        cwd: pane.getCwd(),
        shell: pane.getProfileName(),
      }).catch(() => {});
    }
  }

  function handleFavoriteSelect(command: string, execute: boolean) {
    const pane = getActivePane();
    closeOverlays(true);
    if (!pane) return;
    const text = execute ? `${command}\r` : command;
    const sent = pane.sendInput(text);
    if (sent && execute && pane.isCmd()) {
      void historyRecordBestEffort({
        command,
        cwd: pane.getCwd(),
        shell: pane.getProfileName(),
      }).catch(() => {});
    }
  }

  function handleDirSelect(cdCommand: string) {
    const pane = getActivePane();
    closeOverlays(true);
    if (!pane) return;
    pane.sendInput(cdCommand);
  }

  function runSearch(direction: 'next' | 'prev', incremental = false) {
    const pane = getActivePane();
    if (!pane || !searchQuery) {
      pane?.clearSearch();
      searchMatchFound = null;
      return;
    }
    searchMatchFound =
      direction === 'next'
        ? pane.findNext(searchQuery, incremental ? { incremental: true } : undefined)
        : pane.findPrevious(searchQuery);
  }

  function selectTab(tabId: string) {
    if (tabId === activeTabId) {
      if (activeTab) {
        if (activeTab.badge) {
          const idx = tabs.findIndex((t) => t.id === tabId);
          if (idx >= 0) tabs[idx] = { ...tabs[idx], badge: false };
        }
        focusLeaf(activeTab.activePaneId);
      }
      return;
    }

    const nextIdx = tabs.findIndex((t) => t.id === tabId);
    if (nextIdx < 0) return;

    closeSearch(false);
    setTabPanesActive(activeTab, false);

    const nextTab = tabs[nextIdx];
    if (nextTab.badge) {
      tabs[nextIdx] = { ...nextTab, badge: false };
    }
    activeTabId = tabId;
    setTabPanesActive(tabs[nextIdx], true);
    focusLeaf(tabs[nextIdx].activePaneId);
  }

  function createTab(profileName?: string) {
    const profile = profileName ?? getDefaultProfile();
    const leaf = createLeaf(profile);
    const tab: TabState = {
      id: makeId('tab'),
      title: profile,
      root: leaf,
      activePaneId: leaf.id,
      zoomedPaneId: null,
      badge: false,
    };

    closeSearch(false);
    setTabPanesActive(activeTab, false);
    tabs.push(tab);
    activeTabId = tab.id;
    focusLeaf(leaf.id);
  }

  function renameTab(tabId: string, title: string) {
    const idx = tabs.findIndex((t) => t.id === tabId);
    if (idx < 0) return;
    customTitles.add(tabId);
    tabs[idx] = { ...tabs[idx], title };
  }

  function splitActive(dir: SplitDir) {
    if (!activeTab) return;
    const currentLeaf = findLeaf(activeTab.root, activeTab.activePaneId);
    if (!currentLeaf) return;

    const newLeaf = createLeaf(currentLeaf.profile, currentLeaf.cwd);
    const nextRoot = splitLeaf(activeTab.root, currentLeaf.id, dir, newLeaf, () =>
      makeId('split'),
    );
    const idx = tabs.findIndex((t) => t.id === activeTab.id);
    if (idx < 0) {
      disposePane(newLeaf.id);
      return;
    }

    const prevLeafId = activeTab.activePaneId;
    tabs[idx] = {
      ...activeTab,
      root: nextRoot,
      activePaneId: newLeaf.id,
      zoomedPaneId: null,
    };
    setTabPanesActive(tabs[idx], true);
    onActiveLeafChanged(prevLeafId);
    focusLeaf(newLeaf.id);
  }

  function handleFocusPane(leafId: string) {
    if (!activeTab || activeTab.activePaneId === leafId) return;
    const idx = tabs.findIndex((t) => t.id === activeTab.id);
    if (idx < 0) return;
    const prevLeafId = activeTab.activePaneId;
    tabs[idx] = { ...activeTab, activePaneId: leafId };
    onActiveLeafChanged(prevLeafId);
    focusLeaf(leafId);
  }

  function handleResizeRatio(splitId: string, ratio: number) {
    if (!activeTab) return;
    const nextRoot = setSplitRatio(activeTab.root, splitId, ratio);
    if (nextRoot === activeTab.root) return;
    const idx = tabs.findIndex((t) => t.id === activeTab.id);
    if (idx >= 0) {
      tabs[idx] = { ...activeTab, root: nextRoot };
    }
  }

  function focusDirection(dir: FocusDir) {
    if (!activeTab) return;
    const nextId = moveFocus(activeTab.root, activeTab.activePaneId, dir);
    if (nextId === activeTab.activePaneId) return;
    const idx = tabs.findIndex((t) => t.id === activeTab.id);
    if (idx < 0) return;
    const prevLeafId = activeTab.activePaneId;
    const clearedZoom = activeTab.zoomedPaneId !== null;
    tabs[idx] = { ...activeTab, activePaneId: nextId, zoomedPaneId: null };
    if (clearedZoom) {
      setTabPanesActive(tabs[idx], true);
    }
    onActiveLeafChanged(prevLeafId);
    focusLeaf(nextId);
  }

  function resizeDirection(dir: FocusDir) {
    if (!activeTab || activeTab.zoomedPaneId) return;
    const nextRoot = adjustActiveSplit(activeTab.root, activeTab.activePaneId, dir, 0.05);
    if (nextRoot === activeTab.root) return;
    const idx = tabs.findIndex((t) => t.id === activeTab.id);
    if (idx >= 0) {
      tabs[idx] = { ...activeTab, root: nextRoot };
    }
  }

  function toggleZoom() {
    if (!activeTab || activeTab.root.kind !== 'split') return;
    const idx = tabs.findIndex((t) => t.id === activeTab.id);
    if (idx < 0) return;
    const nextZoom =
      activeTab.zoomedPaneId === activeTab.activePaneId ? null : activeTab.activePaneId;
    tabs[idx] = { ...activeTab, zoomedPaneId: nextZoom };
    setTabPanesActive(tabs[idx], true);
    focusLeaf(activeTab.activePaneId);
  }

  async function hasRunningProcess(leafId: string): Promise<boolean> {
    const ptyId = paneMap.get(leafId)?.getPaneId();
    if (!ptyId) return false;
    try {
      return await ptyHasChildProcess(ptyId);
    } catch {
      return false;
    }
  }

  async function requestClosePane(tabId: string, leafId: string) {
    if (closingPanes.has(leafId) || closingTabs.has(tabId)) return;
    closingPanes.add(leafId);
    try {
      const running = await hasRunningProcess(leafId);
      if (closingTabs.has(tabId)) return;
      const tab = tabs.find((t) => t.id === tabId);
      if (!tab || !findLeaf(tab.root, leafId)) return;
      if (running) {
        pendingClose = { kind: 'pane', tabId, leafId };
      } else {
        performClosePane(tabId, leafId);
      }
    } finally {
      closingPanes.delete(leafId);
    }
  }

  async function requestCloseTab(tabId: string) {
    if (closingTabs.has(tabId)) return;
    const tab = tabs.find((t) => t.id === tabId);
    if (!tab) return;
    closingTabs.add(tabId);
    try {
      const checks = await Promise.all(
        listLeaves(tab.root).map((leaf) => hasRunningProcess(leaf.id)),
      );
      if (!tabs.some((t) => t.id === tabId)) return;
      if (checks.some(Boolean)) {
        pendingClose = { kind: 'tab', tabId };
      } else {
        performCloseTab(tabId);
      }
    } finally {
      closingTabs.delete(tabId);
    }
  }

  function performClosePane(tabId: string, leafId: string) {
    const idx = tabs.findIndex((t) => t.id === tabId);
    if (idx < 0) return;
    const tab = tabs[idx];
    const nextRoot = closeLeaf(tab.root, leafId);
    if (nextRoot === null) {
      performCloseTab(tabId);
      return;
    }

    const activeChanged = tab.activePaneId === leafId;
    disposePane(leafId);
    const nextActivePaneId = activeChanged ? listLeaves(nextRoot)[0].id : tab.activePaneId;
    const nextZoomedPaneId =
      nextRoot.kind !== 'split' || tab.zoomedPaneId === leafId ? null : tab.zoomedPaneId;

    tabs[idx] = {
      ...tab,
      root: nextRoot,
      activePaneId: nextActivePaneId,
      zoomedPaneId: nextZoomedPaneId,
    };

    if (activeTabId === tabId) {
      setTabPanesActive(tabs[idx], true);
      if (activeChanged) {
        onActiveLeafChanged(null);
      }
      focusLeaf(nextActivePaneId);
    }
  }

  function performCloseTab(tabId: string) {
    const idx = tabs.findIndex((t) => t.id === tabId);
    if (idx < 0) return;
    const tab = tabs[idx];

    if (activeTabId === tabId) {
      closeSearch(false);
    }

    for (const leaf of listLeaves(tab.root)) {
      disposePane(leaf.id);
    }
    customTitles.delete(tabId);
    tabs.splice(idx, 1);

    if (tabs.length === 0) {
      activeTabId = '';
      void getCurrentWindow()
        .close()
        .catch((err) => {
          errorMessage = err instanceof Error ? err.message : String(err);
        });
      return;
    }

    if (activeTabId === tabId) {
      const nextIdx = Math.min(idx, tabs.length - 1);
      const nextTab = tabs[nextIdx];
      if (nextTab.badge) {
        tabs[nextIdx] = { ...nextTab, badge: false };
      }
      activeTabId = nextTab.id;
      setTabPanesActive(tabs[nextIdx], true);
      focusLeaf(nextTab.activePaneId);
    }
  }

  function confirmPendingClose() {
    const pending = pendingClose;
    pendingClose = null;
    if (!pending) return;
    if (pending.kind === 'pane') {
      performClosePane(pending.tabId, pending.leafId);
    } else {
      performCloseTab(pending.tabId);
    }
  }

  function cancelPendingClose() {
    pendingClose = null;
    if (activeTab) {
      focusLeaf(activeTab.activePaneId);
    }
  }

  function focusModalCancel(node: HTMLButtonElement) {
    node.focus();
  }

  function isUiEditable(target: EventTarget | null): boolean {
    if (!(target instanceof HTMLElement)) return false;
    if (target.classList.contains('xterm-helper-textarea')) return false;
    return (
      target instanceof HTMLInputElement ||
      target instanceof HTMLTextAreaElement ||
      target.isContentEditable
    );
  }

  function dispatchAction(action: string): boolean {
    if (action === 'new_tab') {
      createTab();
      return true;
    }
    if (action === 'new_window') {
      void windowNew().catch((err) => {
        errorMessage = err instanceof Error ? err.message : String(err);
      });
      return true;
    }
    if (action === 'close_pane') {
      if (activeTab) void requestClosePane(activeTab.id, activeTab.activePaneId);
      return true;
    }
    if (action === 'split_right') {
      splitActive('h');
      return true;
    }
    if (action === 'split_down') {
      splitActive('v');
      return true;
    }
    if (action === 'focus_left') {
      focusDirection('left');
      return true;
    }
    if (action === 'focus_right') {
      focusDirection('right');
      return true;
    }
    if (action === 'focus_up') {
      focusDirection('up');
      return true;
    }
    if (action === 'focus_down') {
      focusDirection('down');
      return true;
    }
    if (action === 'resize_left') {
      resizeDirection('left');
      return true;
    }
    if (action === 'resize_right') {
      resizeDirection('right');
      return true;
    }
    if (action === 'resize_up') {
      resizeDirection('up');
      return true;
    }
    if (action === 'resize_down') {
      resizeDirection('down');
      return true;
    }
    if (action === 'toggle_zoom') {
      toggleZoom();
      return true;
    }
    if (action === 'next_tab') {
      if (tabs.length > 1) {
        const idx = tabs.findIndex((t) => t.id === activeTabId);
        selectTab(tabs[(idx + 1) % tabs.length].id);
      }
      return true;
    }
    if (action === 'prev_tab') {
      if (tabs.length > 1) {
        const idx = tabs.findIndex((t) => t.id === activeTabId);
        selectTab(tabs[(idx - 1 + tabs.length) % tabs.length].id);
      }
      return true;
    }
    if (action.startsWith('tab_')) {
      const index = Number(action.slice(4)) - 1;
      if (index >= 0 && index < tabs.length) {
        selectTab(tabs[index].id);
      }
      return true;
    }
    if (action === 'prev_block') {
      getActivePane()?.jumpPrevBlock();
      return true;
    }
    if (action === 'next_block') {
      getActivePane()?.jumpNextBlock();
      return true;
    }
    if (action === 'copy_or_copy_block') {
      const pane = getActivePane();
      if (!pane) return true;
      if (pane.hasSelection()) {
        void navigator.clipboard.writeText(pane.getSelection()).catch(() => {});
        return true;
      }
      const output = pane.getLastBlockOutput();
      if (output === null) {
        showTransientStatus('暂无可复制的命令输出');
      } else if (output.length === 0) {
        showTransientStatus('上一条命令无输出');
      } else {
        void navigator.clipboard
          .writeText(output)
          .then(() => showTransientStatus('已复制上一条命令输出'))
          .catch(() => {});
      }
      return true;
    }
    if (action === 'paste') {
      const pane = getActivePane();
      if (pane) {
        void navigator.clipboard
          .readText()
          .then((text) => {
            if (text) pane.paste(text);
          })
          .catch(() => {});
      }
      return true;
    }
    if (action === 'find') {
      void openSearch();
      return true;
    }
    if (action === 'history_search') {
      toggleHistorySearch();
      return true;
    }
    if (action === 'dir_jump') {
      toggleDirJump();
      return true;
    }
    if (action === 'favorites') {
      toggleFavorites();
      return true;
    }
    return false;
  }

  function onKeyDown(e: KeyboardEvent) {
    const keyLower = e.key.toLowerCase();
    if (
      e.key === 'F5' ||
      (e.ctrlKey && !e.altKey && !e.metaKey && keyLower === 'r')
    ) {
      // Prevent WebView2 from reloading the page and destroying live terminals.
      e.preventDefault();
    }

    if (pendingClose !== null) {
      if (e.key === 'Escape') {
        e.preventDefault();
        e.stopPropagation();
        cancelPendingClose();
      }
      return;
    }

    if (favoritesOpen && e.key === 'Escape') {
      e.preventDefault();
      e.stopPropagation();
      if (!favoritesRef?.handleEscape()) {
        closeOverlays(true);
      }
      return;
    }

    if ((historyOpen || dirJumpOpen) && e.key === 'Escape') {
      e.preventDefault();
      e.stopPropagation();
      closeOverlays(true);
      return;
    }

    const action = resolveAction(e, {}, true);
    if (!action || !HANDLED_ACTIONS.has(action)) return;

    if (isUiEditable(e.target)) {
      if (
        (action === 'find' && searchOpen) ||
        ((action === 'history_search' || action === 'dir_jump' || action === 'favorites') &&
          (historyOpen || dirJumpOpen || favoritesOpen))
      ) {
        e.preventDefault();
        e.stopPropagation();
        if (action === 'find') {
          searchInputEl?.focus();
          searchInputEl?.select();
        } else {
          dispatchAction(action);
        }
      }
      return;
    }

    if (dispatchAction(action)) {
      e.preventDefault();
      e.stopPropagation();
    }
  }

  onMount(() => {
    window.addEventListener('keydown', onKeyDown, true);
    let cancelled = false;
    let unlistenFocus: (() => void) | null = null;

    const onWinFocus = () => {
      windowFocused = true;
    };
    const onWinBlur = () => {
      windowFocused = false;
    };
    window.addEventListener('focus', onWinFocus);
    window.addEventListener('blur', onWinBlur);

    const currentWin = getCurrentWindow();
    void currentWin
      .isFocused()
      .then((focused) => {
        if (!cancelled) {
          windowFocused = focused;
        }
      })
      .catch(() => {});

    void currentWin
      .onFocusChanged(({ payload }) => {
        windowFocused = payload;
      })
      .then((unlisten) => {
        if (cancelled) {
          unlisten();
        } else {
          unlistenFocus = unlisten;
        }
      })
      .catch(() => {});

    void (async () => {
      try {
        const detected = await profilesList();
        if (cancelled) return;
        if (detected.length === 0) {
          errorMessage = '未检测到可用的 Shell 配置。';
          return;
        }
        profiles = detected;
        createTab(getDefaultProfile());
      } catch (err) {
        if (!cancelled) {
          errorMessage = err instanceof Error ? err.message : String(err);
        }
      }
    })();

    return () => {
      cancelled = true;
      window.removeEventListener('keydown', onKeyDown, true);
      window.removeEventListener('focus', onWinFocus);
      window.removeEventListener('blur', onWinBlur);
      unlistenFocus?.();
      unlistenFocus = null;
    };
  });

  onDestroy(() => {
    if (statusTimer !== null) {
      clearTimeout(statusTimer);
      statusTimer = null;
    }
    for (const pane of paneMap.values()) {
      pane.dispose();
    }
    paneMap.clear();
  });
</script>

<main class="app-shell">
  {#if tabs.length > 0}
    <TabBar
      {tabs}
      {activeTabId}
      {profiles}
      onSelectTab={selectTab}
      onCloseTab={(tabId) => void requestCloseTab(tabId)}
      onRenameTab={renameTab}
      onRenameDone={() => {
        if (activeTab) {
          focusLeaf(activeTab.activePaneId);
        }
      }}
      onNewTab={createTab}
      onNewWindow={() => {
        void windowNew().catch((err) => {
          errorMessage = err instanceof Error ? err.message : String(err);
        });
      }}
    />
  {/if}

  {#if errorMessage && tabs.length > 0}
    <div class="notice-bar error-bar" role="alert">
      <span class="notice-text">{errorMessage}</span>
      <button
        type="button"
        class="notice-dismiss"
        aria-label="关闭错误提示"
        onclick={() => {
          errorMessage = null;
        }}
      >
        ×
      </button>
    </div>
  {/if}

  {#if warning}
    <div class="notice-bar" role="status">
      <span class="notice-text">{warning}</span>
      <button
        type="button"
        class="notice-dismiss"
        aria-label="关闭提示"
        onclick={() => {
          warning = null;
        }}
      >
        ×
      </button>
    </div>
  {/if}

  <section class="workspace-area">
    {#if errorMessage && tabs.length === 0}
      <div class="error-state" role="alert">
        <p>{errorMessage}</p>
      </div>
    {:else if activeTab && displayNode}
      <PaneView
        node={displayNode}
        activePaneId={activeTab.activePaneId}
        {attachPane}
        onFocusPane={handleFocusPane}
        onResizeRatio={handleResizeRatio}
      />
    {/if}

    {#if searchOpen}
      <div class="search-bar" role="search" aria-label="终端输出搜索">
        <input
          type="text"
          class={['search-input', searchMatchFound === false && searchQuery.length > 0 && 'no-match']}
          placeholder="搜索输出..."
          bind:this={searchInputEl}
          bind:value={searchQuery}
          oninput={() => runSearch('next', true)}
          onkeydown={(e) => {
            if (e.key === 'Enter') {
              e.preventDefault();
              runSearch(e.shiftKey ? 'prev' : 'next');
            } else if (e.key === 'Escape') {
              e.preventDefault();
              e.stopPropagation();
              closeSearch(true);
            }
          }}
        />
        <button
          type="button"
          class="search-btn"
          title="上一个匹配 (Shift+Enter)"
          aria-label="上一个匹配"
          onclick={() => runSearch('prev')}
        >
          ↑
        </button>
        <button
          type="button"
          class="search-btn"
          title="下一个匹配 (Enter)"
          aria-label="下一个匹配"
          onclick={() => runSearch('next')}
        >
          ↓
        </button>
        <button
          type="button"
          class="search-btn"
          title="关闭搜索 (Esc)"
          aria-label="关闭搜索"
          onclick={() => closeSearch(true)}
        >
          ×
        </button>
      </div>
    {/if}

    {#if statusMessage}
      <div class="status-toast" role="status" aria-live="polite">
        {statusMessage}
      </div>
    {/if}
  </section>

  {#if activeLeaf}
    <StatusBar
      cwd={activeLeaf.cwd}
      profile={activeLeaf.profile}
      visible={showStatusBar}
      zoomed={activeTab?.zoomedPaneId !== null && activeTab?.zoomedPaneId !== undefined}
    />
  {/if}

  {#if historyOpen && activeLeaf}
    <HistorySearch
      cwd={activeLeaf.cwd || null}
      onClose={() => closeOverlays(true)}
      onSelect={handleHistorySelect}
    />
  {/if}

  {#if dirJumpOpen && activeLeaf}
    <DirJump
      shellKind={resolveProfileShellKind(activeLeaf.profile)}
      onClose={() => closeOverlays(true)}
      onSelect={handleDirSelect}
    />
  {/if}

  {#if favoritesOpen && activeLeaf}
    <Favorites
      bind:this={favoritesRef}
      activeProfile={activeLeaf.profile}
      shellNames={profiles.map((p) => p.name)}
      onClose={() => closeOverlays(true)}
      onSelect={handleFavoriteSelect}
    />
  {/if}

  {#if pendingClose}
    <div class="modal-backdrop" role="presentation">
      <div class="modal-card" role="dialog" aria-modal="true" aria-labelledby="close-modal-title">
        <h2 id="close-modal-title" class="modal-title">确认关闭</h2>
        <p class="modal-message">
          {pendingClose.kind === 'pane'
            ? '该窗格仍有命令正在运行，确认关闭？'
            : '该标签页仍有命令正在运行，确认关闭？'}
        </p>
        <div class="modal-actions">
          <button
            type="button"
            class="btn btn-secondary"
            {@attach focusModalCancel}
            onclick={cancelPendingClose}
          >
            取消
          </button>
          <button type="button" class="btn btn-danger" onclick={confirmPendingClose}>
            关闭
          </button>
        </div>
      </div>
    </div>
  {/if}
</main>

<style>
  .app-shell {
    position: relative;
    width: 100%;
    height: 100%;
    display: flex;
    flex-direction: column;
    overflow: hidden;
    background-color: var(--bg);
  }

  .notice-bar {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 0.75rem;
    padding: 0.35rem 0.75rem;
    background-color: rgba(30, 41, 59, 0.95);
    border-bottom: 1px solid var(--border);
    color: #fde68a;
    font-size: 0.8rem;
    flex-shrink: 0;
  }

  .notice-bar.error-bar {
    background-color: rgba(69, 10, 10, 0.55);
    border-bottom-color: rgba(239, 68, 68, 0.45);
    color: #fca5a5;
  }

  .notice-text {
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  .notice-dismiss {
    border: none;
    background: transparent;
    color: var(--fg-muted);
    font-size: 1rem;
    line-height: 1;
    padding: 0.1rem 0.3rem;
    cursor: pointer;
    border-radius: 4px;
  }

  .notice-dismiss:hover {
    color: var(--fg);
    background-color: rgba(148, 163, 184, 0.15);
  }

  .workspace-area {
    position: relative;
    flex: 1 1 auto;
    min-width: 0;
    min-height: 0;
    display: flex;
    overflow: hidden;
  }

  .error-state {
    flex: 1 1 auto;
    display: flex;
    align-items: center;
    justify-content: center;
    padding: 1rem;
    color: #fca5a5;
    font-family: var(--font-mono);
    font-size: 0.9rem;
  }

  .search-bar {
    position: absolute;
    top: 8px;
    right: 12px;
    z-index: 20;
    display: flex;
    align-items: center;
    gap: 4px;
    padding: 4px 6px;
    background-color: var(--bg-elevated);
    border: 1px solid var(--border);
    border-radius: 6px;
    box-shadow: 0 8px 24px rgba(2, 6, 23, 0.55);
  }

  .search-input {
    width: 190px;
    padding: 3px 6px;
    border: 1px solid var(--border);
    border-radius: 4px;
    background-color: var(--bg);
    color: var(--fg);
    font-family: var(--font-mono);
    font-size: 12px;
    outline: none;
    transition: border-color 120ms ease;
  }

  .search-input:focus {
    border-color: var(--accent);
  }

  .search-input.no-match {
    border-color: rgba(239, 68, 68, 0.8);
  }

  .search-btn {
    display: flex;
    align-items: center;
    justify-content: center;
    width: 24px;
    height: 24px;
    padding: 0;
    border: none;
    border-radius: 4px;
    background: transparent;
    color: var(--fg-muted);
    font-size: 13px;
    cursor: pointer;
    transition: background-color 100ms ease, color 100ms ease;
  }

  .search-btn:hover {
    background-color: rgba(148, 163, 184, 0.16);
    color: var(--fg);
  }

  .status-toast {
    position: absolute;
    right: 12px;
    bottom: 10px;
    z-index: 25;
    padding: 5px 10px;
    border: 1px solid rgba(45, 212, 191, 0.35);
    border-radius: 5px;
    background-color: rgba(15, 23, 42, 0.94);
    color: var(--fg);
    font-size: 12px;
    pointer-events: none;
    box-shadow: 0 6px 18px rgba(2, 6, 23, 0.55);
  }

  .modal-backdrop {
    position: fixed;
    inset: 0;
    z-index: 2000;
    display: flex;
    align-items: center;
    justify-content: center;
    background-color: rgba(2, 6, 23, 0.65);
    backdrop-filter: blur(2px);
  }

  .modal-card {
    width: min(380px, calc(100vw - 32px));
    padding: 18px 20px;
    background-color: var(--bg-elevated);
    border: 1px solid var(--border);
    border-radius: 8px;
    box-shadow: 0 20px 44px rgba(2, 6, 23, 0.65);
  }

  .modal-title {
    margin: 0 0 8px;
    font-size: 15px;
    font-weight: 600;
    color: var(--fg);
  }

  .modal-message {
    margin: 0 0 18px;
    font-size: 13px;
    line-height: 1.5;
    color: var(--fg-muted);
  }

  .modal-actions {
    display: flex;
    justify-content: flex-end;
    gap: 8px;
  }

  .btn {
    padding: 6px 14px;
    border-radius: 5px;
    font-size: 12.5px;
    font-weight: 500;
    cursor: pointer;
    border: 1px solid transparent;
    transition: background-color 120ms ease, border-color 120ms ease;
  }

  .btn-secondary {
    background-color: transparent;
    border-color: var(--border);
    color: var(--fg);
  }

  .btn-secondary:hover {
    background-color: rgba(148, 163, 184, 0.14);
  }

  .btn-danger {
    background-color: var(--danger);
    color: #fff;
  }

  .btn-danger:hover {
    background-color: #dc2626;
  }
</style>
