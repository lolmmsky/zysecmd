<script lang="ts">
  import { getCurrentWebview } from '@tauri-apps/api/webview';
  import { getCurrentWindow } from '@tauri-apps/api/window';
  import {
    isPermissionGranted,
    requestPermission,
    sendNotification,
  } from '@tauri-apps/plugin-notification';
  import { onDestroy, onMount, tick, untrack } from 'svelte';
  import {
    appBootstrap,
    appQuitNow,
    dirFavoritesDelete,
    dirFavoritesToggle,
    dirFavoritesUpsert,
    fsInspectPaths,
    fsResolveDir,
    gitInfo,
    historyRecordBestEffort,
    layoutSave,
    onConfigChanged,
    onDirFavoritesChanged,
    onOpenCwd,
    onPrimaryChanged,
    onQuitRequested,
    onWindowHidden,
    onWindowShown,
    openExternal,
    ptyHasChildProcess,
    windowHideToTray,
    windowNew,
    type AppConfig,
    type DirFavorite,
    type Favorite,
    type GitInfo,
    type RestoreSessionMode,
    type ShellProfile,
    type SshConnectTarget,
  } from './ipc';
  import { resolveAction } from './keymap';
  import PaneView from './layout/PaneView.svelte';
  import { formatDroppedPaths, normalizePathKey, windowsPathToWsl } from './layout/pathUtils';
  import StatusBar from './layout/StatusBar.svelte';
  import TabBar from './layout/TabBar.svelte';
  import type CommandPaletteType from './overlays/CommandPalette.svelte';
  import type DirBrowserType from './overlays/DirBrowser.svelte';
  import type DirJumpType from './overlays/DirJump.svelte';
  import type FavoritesType from './overlays/Favorites.svelte';
  import { buildCdCommand, isCmdShellName, resolveCdShell, type CdShellKind } from './overlays/format';
  import type HistorySearchType from './overlays/HistorySearch.svelte';
  import type LaunchConfigsType from './overlays/LaunchConfigs.svelte';
  import type SshManagerType from './overlays/SshManager.svelte';
  import { parseParams, prepareFavoriteCommand } from './overlays/template';
  import {
    adjustActiveSplit,
    closeLeaf,
    findLeaf,
    hydrateTab,
    listLeaves,
    moveFocus,
    reorderTabs,
    serializeTab,
    setSplitRatio,
    splitLeaf,
    type FocusDir,
    type LeafNode,
    type PaneNode,
    type SerializedPaneNode,
    type SerializedTab,
    type SplitDir,
    type TabState,
  } from './layout/tree';
  import type SettingsType from './settings/Settings.svelte';
  import {
    applyThemeCssVars,
    BUILTIN_THEMES,
    resolveTheme,
    type TerminalTheme,
  } from './settings/themes';
  import { formatDuration, shouldNotify } from './terminal/blocks';
  import {
    TerminalPane,
    type AppearanceOptions,
    type CommandFinishedInfo,
  } from './terminal/TerminalPane';

  type PendingClose =
    | { kind: 'pane'; tabId: string; leafId: string }
    | { kind: 'tab'; tabId: string }
    | { kind: 'tabs'; tabIds: string[]; message: string };

  interface SerializedWindowLayout {
    version: 1;
    tabs: SerializedTab[];
    activeTabIndex: number;
  }

  const LAST_SESSION_KEY = '__last_session__';
  const AUTOSAVE_DEBOUNCE_MS = 2000;
  const MAX_LAYOUT_DEPTH = 32;

  const OVERLAY_TOGGLE_ACTIONS = new Set([
    'command_palette',
    'history_search',
    'dir_jump',
    'favorites',
    'ssh_manager',
    'open_settings',
  ]);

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
    'command_palette',
    'history_search',
    'dir_jump',
    'favorites',
    'ssh_manager',
    'open_settings',
  ]);

  let appConfig = $state<AppConfig | null>(null);
  let detectedProfiles: ShellProfile[] = [];
  let currentTheme = $state<TerminalTheme>(BUILTIN_THEMES['zyse-dark']);
  let profiles = $state<ShellProfile[]>([]);
  let tabs = $state<TabState[]>([]);
  let activeTabId = $state('');
  let showStatusBar = $state(true);
  let notifyAfterSecs = $state(10);
  let restoreSessionMode = $state<RestoreSessionMode>('always');
  let confirmCloseRunning = $state(true);
  let pendingRestoreLayout = $state<SerializedWindowLayout | null>(null);
  let bootComplete = $state(false);
  let warning = $state<string | null>(null);
  let errorMessage = $state<string | null>(null);
  let statusMessage = $state<string | null>(null);

  let searchOpen = $state(false);
  let searchQuery = $state('');
  let searchMatchFound = $state<boolean | null>(null);
  let searchInputEl = $state<HTMLInputElement | undefined>();

  type OverlayKind =
    | 'commandPalette'
    | 'launchConfigs'
    | 'history'
    | 'dirJump'
    | 'dirBrowser'
    | 'favorites'
    | 'sshManager'
    | 'settings';

  let CommandPaletteComp = $state.raw<typeof CommandPaletteType | null>(null);
  let LaunchConfigsComp = $state.raw<typeof LaunchConfigsType | null>(null);
  let HistorySearchComp = $state.raw<typeof HistorySearchType | null>(null);
  let DirJumpComp = $state.raw<typeof DirJumpType | null>(null);
  let DirBrowserComp = $state.raw<typeof DirBrowserType | null>(null);
  let FavoritesComp = $state.raw<typeof FavoritesType | null>(null);
  let SshManagerComp = $state.raw<typeof SshManagerType | null>(null);
  let SettingsComp = $state.raw<typeof SettingsType | null>(null);

  let commandPaletteOpen = $state(false);
  let launchConfigsOpen = $state(false);
  let launchConfigsRef = $state<ReturnType<typeof LaunchConfigsType> | undefined>();
  let historyOpen = $state(false);
  let dirJumpOpen = $state(false);
  let dirJumpRef = $state<ReturnType<typeof DirJumpType> | undefined>();
  let dirBrowserOpen = $state(false);
  let favoritesOpen = $state(false);
  let favoritesRef = $state<ReturnType<typeof FavoritesType> | undefined>();
  let pendingFavoriteForParams = $state<Favorite | null>(null);
  let sshManagerOpen = $state(false);
  let sshManagerRef = $state<ReturnType<typeof SshManagerType> | undefined>();
  let settingsOpen = $state(false);
  let settingsInitialTab = $state<'general' | 'appearance'>('general');
  let settingsRef = $state<ReturnType<typeof SettingsType> | undefined>();
  let tabBarRef = $state<ReturnType<typeof TabBar> | undefined>();
  let loadingOverlay = $state<OverlayKind | null>(null);

  let pendingClose = $state<PendingClose | null>(null);
  let closeCheckInFlight = false;
  let dirFavorites = $state<DirFavorite[]>([]);
  let activeGitInfo = $state<GitInfo | null>(null);
  let gitRefreshTick = $state(0);
  let dragHovering = $state(false);
  let pendingDroppedDir = $state<string | null>(null);

  const paneMap = new Map<string, TerminalPane>();
  const sshLeafTargets = new Map<string, { label: string; target: SshConnectTarget }>();
  const customTitles = new Set<string>();
  const closingTabs = new Set<string>();
  const closingPanes = new Set<string>();

  let nextIdCounter = 0;
  let overlayLoadToken = 0;
  let windowLabel = 'main';
  let isPrimaryWindow = $state(false);
  let windowFocused = true;
  let windowHidden = $state(false);
  let sawWindowVisibilityEvent = false;
  const queuedOpenCwds: string[] = [];
  let notificationPermissionAsked = false;
  let statusTimer: ReturnType<typeof setTimeout> | null = null;
  let autosaveTimer: ReturnType<typeof setTimeout> | null = null;
  let gitRefreshTimer: ReturnType<typeof setTimeout> | null = null;
  let gitRefreshSeq = 0;
  let lastSavedLayoutJson = '';
  let allowClose = false;
  let closingInProgress = false;
  let quittingInProgress = false;
  let skipSessionAutosave = false;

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

  let activeCwdIsFavorite = $derived.by(() => {
    const cwd = activeLeaf?.cwd.trim();
    if (!cwd) return false;
    const key = normalizePathKey(cwd);
    return dirFavorites.some((fav) => normalizePathKey(fav.path) === key);
  });

  function makeId(prefix: string): string {
    nextIdCounter += 1;
    return `${prefix}-${nextIdCounter}`;
  }

  function getCurrentAppearance(): AppearanceOptions {
    const ap = appConfig?.appearance;
    return {
      theme: currentTheme,
      fontFamily: ap?.font_family ?? 'Cascadia Mono, Sarasa Mono SC, Consolas, monospace',
      fontSize: ap?.font_size ?? 14,
      lineHeight: ap?.line_height ?? 1.2,
      cursorStyle: ap?.cursor ?? 'bar',
    };
  }

  function applyConfig(cfg: AppConfig) {
    appConfig = cfg;
    showStatusBar = cfg.general.show_status_bar;
    notifyAfterSecs = cfg.general.notify_after_secs;
    restoreSessionMode = cfg.general.restore_session;
    confirmCloseRunning = cfg.general.confirm_close_running;
    if (cfg.profiles.length > 0) {
      profiles = cfg.profiles;
    } else if (detectedProfiles.length > 0) {
      profiles = detectedProfiles;
    }
    const theme = resolveTheme(cfg.appearance.theme, cfg.custom_themes);
    currentTheme = theme;
    applyThemeCssVars(theme, cfg.appearance.opacity);
    const appearance = getCurrentAppearance();
    for (const pane of paneMap.values()) {
      pane.applyAppearance(appearance);
    }
  }

  function getDefaultProfile(): string {
    const configured = appConfig?.general.default_profile;
    if (configured && profiles.some((p) => p.name === configured)) {
      return configured;
    }
    return profiles.find((p) => p.name === 'cmd')?.name ?? profiles[0]?.name ?? 'cmd';
  }

  function resolveProfileShellKind(profileName: string): CdShellKind {
    const profile = profiles.find((p) => p.name === profileName);
    return resolveCdShell(profile ? profile.command : profileName);
  }

  function isCmdProfile(profileName: string): boolean {
    const profile = profiles.find((p) => p.name === profileName);
    return isCmdShellName(profile ? profile.command : profileName);
  }

  function isWslProfile(profileName: string): boolean {
    const profile = profiles.find((p) => p.name === profileName);
    const cmdBase =
      profile?.command.trim().split(/[\\/]/).pop()?.toLowerCase() ?? '';
    const nameLower = profileName.trim().toLowerCase();
    return cmdBase === 'wsl' || cmdBase === 'wsl.exe' || nameLower.startsWith('wsl:');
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
    if (isActiveTab) {
      gitRefreshTick += 1;
    }
    if (!shouldNotify(info.durationMs, notifyAfterSecs, isActiveTab, windowFocused)) {
      return;
    }
    if (!isActiveTab && !tab.badge) {
      tabs[tabIdx] = { ...tab, badge: true };
    }
    void sendLongCommandNotification(tab.title, info);
  }

  function registerLeafPane(leafId: string, profile: string, cwd = ''): TerminalPane {
    const pane = new TerminalPane({
      profile,
      isCmdShell: isCmdProfile(profile),
      cwd: cwd || null,
      autoFocus: false,
      appearance: getCurrentAppearance(),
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
        const action = resolveAction(
          e,
          appConfig?.keybindings ?? {},
          appConfig?.history.ctrl_r_takeover ?? true,
        );
        return action !== null && HANDLED_ACTIONS.has(action);
      },
    });
    paneMap.set(leafId, pane);
    return pane;
  }

  function createLeaf(profile: string, cwd = ''): LeafNode {
    const leafId = makeId('leaf');
    registerLeafPane(leafId, profile, cwd);
    return {
      kind: 'leaf',
      id: leafId,
      paneId: '',
      profile,
      cwd,
      title: profile,
    };
  }

  function isPlainObject(value: unknown): value is Record<string, unknown> {
    return typeof value === 'object' && value !== null && !Array.isArray(value);
  }

  function isValidSerializedPaneNode(node: unknown, depth = 0): node is SerializedPaneNode {
    if (depth > MAX_LAYOUT_DEPTH || !isPlainObject(node)) return false;
    if (node.kind === 'leaf') {
      return (
        typeof node.profile === 'string' &&
        node.profile.trim().length > 0 &&
        typeof node.cwd === 'string' &&
        typeof node.title === 'string'
      );
    }
    if (node.kind === 'split') {
      return (
        (node.dir === 'h' || node.dir === 'v') &&
        typeof node.ratio === 'number' &&
        Number.isFinite(node.ratio) &&
        isValidSerializedPaneNode(node.a, depth + 1) &&
        isValidSerializedPaneNode(node.b, depth + 1)
      );
    }
    return false;
  }

  function parseWindowLayout(raw: string | null): SerializedWindowLayout | null {
    if (!raw) return null;
    let parsed: unknown;
    try {
      parsed = JSON.parse(raw);
    } catch {
      return null;
    }
    if (!isPlainObject(parsed)) return null;
    if (parsed.version !== 1) return null;
    if (!Array.isArray(parsed.tabs) || parsed.tabs.length === 0) return null;
    if (typeof parsed.activeTabIndex !== 'number' || !Number.isInteger(parsed.activeTabIndex)) {
      return null;
    }
    for (const tab of parsed.tabs) {
      if (!isPlainObject(tab)) return null;
      if (typeof tab.title !== 'string') return null;
      if (!isValidSerializedPaneNode(tab.root)) return null;
    }
    return {
      version: 1,
      tabs: parsed.tabs as SerializedTab[],
      activeTabIndex: parsed.activeTabIndex,
    };
  }

  function sanitizeSerializedNode(
    liveNode: PaneNode,
    sNode: SerializedPaneNode,
    fallbackProfile: string,
  ): SerializedPaneNode {
    if (liveNode.kind === 'leaf' && sNode.kind === 'leaf') {
      if (sshLeafTargets.has(liveNode.id)) {
        return {
          kind: 'leaf',
          profile: fallbackProfile,
          cwd: '',
          title: fallbackProfile,
        };
      }
      return sNode;
    }
    if (liveNode.kind === 'split' && sNode.kind === 'split') {
      return {
        ...sNode,
        a: sanitizeSerializedNode(liveNode.a, sNode.a, fallbackProfile),
        b: sanitizeSerializedNode(liveNode.b, sNode.b, fallbackProfile),
      };
    }
    return sNode;
  }

  function serializeCurrentLayout(): SerializedWindowLayout {
    const activeIdx = tabs.findIndex((t) => t.id === activeTabId);
    const fallbackProfile = getDefaultProfile();
    return {
      version: 1,
      tabs: tabs.map((t) => {
        const sTab = serializeTab(t);
        return {
          ...sTab,
          root: sanitizeSerializedNode(t.root, sTab.root, fallbackProfile),
        };
      }),
      activeTabIndex: activeIdx >= 0 ? activeIdx : 0,
    };
  }

  function getCurrentLayoutJson(): string {
    return JSON.stringify(serializeCurrentLayout());
  }

  function hydrateSingleTab(sTab: SerializedTab, missingProfiles: Set<string>): TabState {
    const tab = hydrateTab(sTab, () => makeId('node'));
    const firstLeaf = findLeaf(tab.root, tab.activePaneId);
    const originalFirstLeafProfile = firstLeaf?.profile ?? null;
    const defaultProfile = getDefaultProfile();
    for (const leaf of listLeaves(tab.root)) {
      const exists = profiles.some((p) => p.name === leaf.profile);
      if (!exists) {
        missingProfiles.add(leaf.profile);
        leaf.profile = defaultProfile;
      }
      registerLeafPane(leaf.id, leaf.profile, leaf.cwd);
    }
    if (
      tab.title.trim().length > 0 &&
      firstLeaf &&
      tab.title !== originalFirstLeafProfile &&
      tab.title !== cwdBasename(firstLeaf.cwd)
    ) {
      customTitles.add(tab.id);
    }
    return tab;
  }

  function hydrateWindowLayout(layout: SerializedWindowLayout, append: boolean) {
    closeSearch(false);
    const missingProfiles = new Set<string>();
    if (!append) {
      for (const pane of paneMap.values()) {
        pane.dispose();
      }
      paneMap.clear();
      customTitles.clear();
    }

    const newTabs = layout.tabs.map((sTab) => hydrateSingleTab(sTab, missingProfiles));
    const clampedIdx = Math.max(0, Math.min(layout.activeTabIndex, newTabs.length - 1));
    const targetTab = newTabs[clampedIdx];

    if (append) {
      setTabPanesActive(activeTab, false);
      tabs.push(...newTabs);
    } else {
      tabs = newTabs;
    }

    activeTabId = targetTab.id;
    for (const tab of tabs) {
      setTabPanesActive(tab, tab.id === targetTab.id);
    }
    focusLeaf(targetTab.activePaneId);

    if (missingProfiles.size > 0) {
      const names = [...missingProfiles].join('、');
      warning = `找不到配置 "${names}"，已回退到 "${getDefaultProfile()}"`;
    }
  }

  function handleAppendLayout(_name: string, json: string): string | null {
    const layout = parseWindowLayout(json);
    if (!layout) {
      return '启动配置数据无效，无法追加';
    }
    hydrateWindowLayout(layout, true);
    return null;
  }

  function handleRestoreLastSession() {
    const layout = pendingRestoreLayout;
    pendingRestoreLayout = null;
    if (!layout) return;
    hydrateWindowLayout(layout, false);
    lastSavedLayoutJson = getCurrentLayoutJson();
  }

  function handleDismissRestore() {
    pendingRestoreLayout = null;
    if (activeTab) {
      focusLeaf(activeTab.activePaneId);
    }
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
      if (
        activeTab?.activePaneId === leafId &&
        !windowHidden &&
        !searchOpen &&
        !isAnyOverlayOpen() &&
        !pendingClose &&
        !isUiEditable(document.activeElement)
      ) {
        pane.focus();
      }
    });
  }

  function getActivePane(): TerminalPane | null {
    return activeTab ? (paneMap.get(activeTab.activePaneId) ?? null) : null;
  }

  function disposePane(leafId: string) {
    sshLeafTargets.delete(leafId);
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
        pane.setActive(!windowHidden && isInActiveTab);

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
          !windowHidden &&
          !searchOpen &&
          !isAnyOverlayOpen() &&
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
    tabBarRef?.closeAllMenus();
    closeOverlays(false);
    searchOpen = true;
    await tick();
    searchInputEl?.focus();
    searchInputEl?.select();
  }

  function isAnyOverlayOpen(): boolean {
    return (
      loadingOverlay !== null ||
      commandPaletteOpen ||
      launchConfigsOpen ||
      historyOpen ||
      dirJumpOpen ||
      dirBrowserOpen ||
      favoritesOpen ||
      sshManagerOpen ||
      settingsOpen
    );
  }

  function closeOverlays(refocus = true) {
    overlayLoadToken += 1;
    loadingOverlay = null;
    commandPaletteOpen = false;
    launchConfigsOpen = false;
    historyOpen = false;
    dirJumpOpen = false;
    dirBrowserOpen = false;
    favoritesOpen = false;
    sshManagerOpen = false;
    pendingFavoriteForParams = null;
    pendingDroppedDir = null;
    settingsOpen = false;
    if (refocus && activeTab) {
      focusLeaf(activeTab.activePaneId);
    }
  }

  async function openOverlayLazy(kind: OverlayKind, settingsTab?: 'general' | 'appearance') {
    tabBarRef?.closeAllMenus();
    pendingDroppedDir = null;
    if (kind !== 'favorites') {
      pendingFavoriteForParams = null;
    }
    const token = ++overlayLoadToken;
    loadingOverlay = kind;
    try {
      switch (kind) {
        case 'commandPalette':
          if (!CommandPaletteComp) {
            CommandPaletteComp = (await import('./overlays/CommandPalette.svelte')).default;
          }
          break;
        case 'launchConfigs':
          if (!LaunchConfigsComp) {
            LaunchConfigsComp = (await import('./overlays/LaunchConfigs.svelte')).default;
          }
          break;
        case 'history':
          if (!HistorySearchComp) {
            HistorySearchComp = (await import('./overlays/HistorySearch.svelte')).default;
          }
          break;
        case 'dirJump':
          if (!DirJumpComp) {
            DirJumpComp = (await import('./overlays/DirJump.svelte')).default;
          }
          break;
        case 'dirBrowser':
          if (!DirBrowserComp) {
            DirBrowserComp = (await import('./overlays/DirBrowser.svelte')).default;
          }
          break;
        case 'favorites':
          if (!FavoritesComp) {
            FavoritesComp = (await import('./overlays/Favorites.svelte')).default;
          }
          break;
        case 'sshManager':
          if (!SshManagerComp) {
            SshManagerComp = (await import('./overlays/SshManager.svelte')).default;
          }
          break;
        case 'settings':
          if (!SettingsComp) {
            SettingsComp = (await import('./settings/Settings.svelte')).default;
          }
          break;
      }
    } catch (err) {
      if (token === overlayLoadToken) {
        errorMessage = err instanceof Error ? err.message : String(err);
      }
      return;
    } finally {
      if (token === overlayLoadToken) {
        loadingOverlay = null;
      }
    }

    if (token !== overlayLoadToken) return;

    closeSearch(false);
    commandPaletteOpen = kind === 'commandPalette';
    launchConfigsOpen = kind === 'launchConfigs';
    historyOpen = kind === 'history';
    dirJumpOpen = kind === 'dirJump';
    dirBrowserOpen = kind === 'dirBrowser';
    favoritesOpen = kind === 'favorites';
    sshManagerOpen = kind === 'sshManager';
    if (kind === 'settings' && settingsTab) {
      settingsInitialTab = settingsTab;
    }
    settingsOpen = kind === 'settings';
  }

  function toggleCommandPalette() {
    if (commandPaletteOpen || loadingOverlay === 'commandPalette') {
      closeOverlays(true);
      return;
    }
    void openOverlayLazy('commandPalette');
  }

  function openLaunchConfigs() {
    void openOverlayLazy('launchConfigs');
  }

  function toggleHistorySearch() {
    if (historyOpen || loadingOverlay === 'history') {
      closeOverlays(true);
      return;
    }
    void openOverlayLazy('history');
  }

  function toggleDirJump() {
    if (dirJumpOpen || loadingOverlay === 'dirJump') {
      closeOverlays(true);
      return;
    }
    void openOverlayLazy('dirJump');
  }

  function toggleDirBrowser() {
    if (dirBrowserOpen || loadingOverlay === 'dirBrowser') {
      closeOverlays(true);
      return;
    }
    void openOverlayLazy('dirBrowser');
  }

  function toggleFavorites() {
    if (favoritesOpen || loadingOverlay === 'favorites') {
      closeOverlays(true);
      return;
    }
    pendingFavoriteForParams = null;
    void openOverlayLazy('favorites');
  }

  function toggleSshManager() {
    if (sshManagerOpen || loadingOverlay === 'sshManager') {
      closeOverlays(true);
      return;
    }
    void openOverlayLazy('sshManager');
  }

  function openSettings(tab: 'general' | 'appearance' = 'general') {
    if (!appConfig) {
      showTransientStatus('配置尚未加载，请稍后再试');
      return;
    }
    void openOverlayLazy('settings', tab);
  }

  function toggleSettings() {
    if (settingsOpen || loadingOverlay === 'settings') {
      closeOverlays(true);
      return;
    }
    openSettings('general');
  }

  function handlePaletteAction(actionId: string) {
    closeOverlays(false);
    if (actionId === 'launch_configs') {
      openLaunchConfigs();
      return;
    }
    const opensOverlay =
      actionId === 'history_search' ||
      actionId === 'favorites' ||
      actionId === 'ssh_manager' ||
      actionId === 'dir_jump' ||
      actionId === 'find' ||
      actionId === 'command_palette' ||
      actionId === 'open_settings';
    dispatchAction(actionId);
    if (!opensOverlay && activeTab) {
      focusLeaf(activeTab.activePaneId);
    }
  }

  function handlePaletteNewTabProfile(profileName: string) {
    closeOverlays(false);
    createTab(profileName);
  }

  function handlePaletteOpenFavorite(fav: Favorite) {
    closeOverlays(false);
    if (parseParams(fav.template).length > 0) {
      pendingFavoriteForParams = fav;
      void openOverlayLazy('favorites');
      return;
    }
    const prepared = prepareFavoriteCommand(fav.template, true);
    if (!prepared.ok) {
      errorMessage = prepared.reason;
      if (activeTab) focusLeaf(activeTab.activePaneId);
      return;
    }
    sendCommandToActivePane(prepared.command, true);
  }

  function handlePaletteOpenLaunchConfig(layoutName: string) {
    closeOverlays(true);
    void windowNew({ layoutName }).catch((err) => {
      errorMessage = err instanceof Error ? err.message : String(err);
    });
  }

  function sendCommandToActivePane(command: string, execute: boolean) {
    const pane = getActivePane();
    closeOverlays(true);
    if (!pane) return;
    const cleaned = command.replace(/[\r\n]+$/, '');
    if (cleaned.trim().length === 0) return;
    const text = execute ? `${cleaned}\r` : cleaned;
    const sent = pane.sendInput(text);
    if (!sent) {
      showTransientStatus('当前窗格已退出');
      return;
    }
    if (execute && pane.usesSyntheticCmdHistory()) {
      void historyRecordBestEffort({
        command: cleaned,
        cwd: pane.getCwd(),
        shell: pane.getProfileName(),
      }).catch(() => {});
    }
  }

  function handleHistorySelect(command: string, execute: boolean) {
    sendCommandToActivePane(command, execute);
  }

  function handleFavoriteSelect(command: string, execute: boolean) {
    sendCommandToActivePane(command, execute);
  }

  type DirActionResult = { ok: true } | { ok: false; reason: string };

  async function handleToggleDirFavorite(
    path: string,
    name?: string,
  ): Promise<DirActionResult> {
    const trimmed = path.trim();
    if (!trimmed) {
      return { ok: false, reason: '目录路径为空' };
    }
    try {
      const result = await dirFavoritesToggle(trimmed, name ?? null);
      if (result) {
        const key = normalizePathKey(result.path);
        const filtered = dirFavorites.filter((f) => normalizePathKey(f.path) !== key);
        dirFavorites = [...filtered, result].sort(
          (a, b) => a.sortOrder - b.sortOrder || (a.id ?? 0) - (b.id ?? 0),
        );
        showTransientStatus(`已收藏目录：${result.name}`);
      } else {
        const key = normalizePathKey(trimmed);
        dirFavorites = dirFavorites.filter((f) => normalizePathKey(f.path) !== key);
        showTransientStatus('已取消收藏目录');
      }
      return { ok: true };
    } catch (err) {
      const reason = err instanceof Error ? err.message : String(err);
      showTransientStatus(reason);
      return { ok: false, reason };
    }
  }

  async function handleRenameDirFavorite(
    item: DirFavorite,
    newName: string,
  ): Promise<DirActionResult> {
    const trimmed = newName.trim();
    if (!trimmed || item.id === null) {
      return { ok: false, reason: '收藏名称不能为空' };
    }
    try {
      const updated = await dirFavoritesUpsert({ ...item, name: trimmed });
      dirFavorites = dirFavorites
        .map((f) => (f.id === updated.id ? updated : f))
        .sort((a, b) => a.sortOrder - b.sortOrder || (a.id ?? 0) - (b.id ?? 0));
      showTransientStatus(`已重命名收藏：${updated.name}`);
      return { ok: true };
    } catch (err) {
      const reason = err instanceof Error ? err.message : String(err);
      showTransientStatus(reason);
      return { ok: false, reason };
    }
  }

  async function handleDeleteDirFavorite(id: number): Promise<DirActionResult> {
    try {
      await dirFavoritesDelete(id);
      dirFavorites = dirFavorites.filter((f) => f.id !== id);
      showTransientStatus('已取消收藏目录');
      return { ok: true };
    } catch (err) {
      const reason = err instanceof Error ? err.message : String(err);
      showTransientStatus(reason);
      return { ok: false, reason };
    }
  }

  function handlePaletteSelectDir(path: string) {
    closeOverlays(true);
    void navigateActivePaneToDir(path);
  }

  async function navigateActivePaneToDirDetailed(
    targetPath: string,
  ): Promise<{ ok: true } | { ok: false; reason: string }> {
    const leaf = activeLeaf;
    const tab = activeTab;
    if (!leaf || !tab) {
      return { ok: false, reason: '当前没有活动窗格' };
    }
    const tabId = tab.id;
    const leafId = leaf.id;
    if (sshLeafTargets.has(leafId)) {
      return { ok: false, reason: 'SSH 会话不支持本地目录栏跳转' };
    }
    const profile = leaf.profile;
    const leafCwd = leaf.cwd;
    const pane = paneMap.get(leafId);
    const ptyId = pane?.getPaneId();
    if (!pane || !ptyId) {
      return { ok: false, reason: '当前窗格已退出' };
    }

    const isStillCurrent = () =>
      activeTabId === tabId &&
      activeLeaf?.id === leafId &&
      paneMap.get(leafId) === pane &&
      pane.getPaneId() === ptyId;

    let running = false;
    try {
      running = await ptyHasChildProcess(ptyId);
    } catch {
      running = false;
    }
    if (!isStillCurrent()) {
      return { ok: false, reason: '当前窗格已切换或关闭' };
    }
    if (running) {
      return { ok: false, reason: '当前窗格正在运行命令，请等待结束或先按 Ctrl+C' };
    }

    let resolvedPath: string;
    if (isWslProfile(profile)) {
      const trimmed = targetPath.trim();
      if (!trimmed) {
        return { ok: false, reason: '目录路径为空' };
      }
      const normalizedTilde =
        trimmed === '~' || trimmed.startsWith('~\\')
          ? trimmed.replace(/\\/g, '/')
          : trimmed;
      resolvedPath = windowsPathToWsl(normalizedTilde) ?? normalizedTilde;
    } else {
      try {
        resolvedPath = await fsResolveDir(targetPath, leafCwd || null);
      } catch (err) {
        return { ok: false, reason: err instanceof Error ? err.message : String(err) };
      }
      if (!isStillCurrent()) {
        return { ok: false, reason: '当前窗格已切换或关闭' };
      }
    }

    const cdResult = buildCdCommand(resolvedPath, resolveProfileShellKind(profile));
    if (!cdResult.ok) {
      return cdResult;
    }

    const sent = pane.sendInput(cdResult.command);
    if (!sent) {
      return { ok: false, reason: '当前窗格已退出' };
    }

    focusLeaf(leafId);
    return { ok: true };
  }

  async function navigateActivePaneToDir(targetPath: string): Promise<boolean> {
    const result = await navigateActivePaneToDirDetailed(targetPath);
    if (!result.ok) {
      showTransientStatus(result.reason);
      return false;
    }
    return true;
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

  function pastePathsToActivePane(paths: string[]) {
    const leaf = activeLeaf;
    const pane = leaf ? paneMap.get(leaf.id) : null;
    if (!leaf || !pane) return;
    const isSsh = sshLeafTargets.has(leaf.id);
    const formatted = formatDroppedPaths(
      paths,
      isSsh ? 'bash' : resolveProfileShellKind(leaf.profile),
      !isSsh && isWslProfile(leaf.profile),
    );
    if (!formatted) {
      showTransientStatus('已拦截不安全的路径');
      return;
    }
    if (pane.sendInput(formatted)) {
      focusLeaf(leaf.id);
      showTransientStatus(paths.length === 1 ? '已粘贴路径' : `已粘贴 ${paths.length} 个路径`);
    }
  }

  function selectTab(tabId: string) {
    pendingDroppedDir = null;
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

  function createTab(profileName?: string, initialCwd = '') {
    pendingDroppedDir = null;
    const profile = profileName ?? getDefaultProfile();
    const leaf = createLeaf(profile, initialCwd);
    const tabTitle = initialCwd ? (cwdBasename(initialCwd) || profile) : profile;
    const tab: TabState = {
      id: makeId('tab'),
      title: tabTitle,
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

  function createSshTab(label: string, target: SshConnectTarget) {
    pendingDroppedDir = null;
    const leafId = makeId('leaf');
    const title = label.trim() || 'ssh';
    const pane = new TerminalPane({
      profile: 'ssh',
      isCmdShell: false,
      sshTarget: target,
      cwd: null,
      autoFocus: false,
      appearance: getCurrentAppearance(),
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
        const action = resolveAction(
          e,
          appConfig?.keybindings ?? {},
          appConfig?.history.ctrl_r_takeover ?? true,
        );
        return action !== null && HANDLED_ACTIONS.has(action);
      },
    });
    paneMap.set(leafId, pane);
    sshLeafTargets.set(leafId, { label: title, target });

    const leaf: LeafNode = {
      kind: 'leaf',
      id: leafId,
      paneId: '',
      profile: 'ssh',
      cwd: '',
      title,
    };
    const tab: TabState = {
      id: makeId('tab'),
      title,
      root: leaf,
      activePaneId: leafId,
      zoomedPaneId: null,
      badge: false,
    };
    customTitles.add(tab.id);
    closeOverlays(false);
    closeSearch(false);
    setTabPanesActive(activeTab, false);
    tabs.push(tab);
    activeTabId = tab.id;
    focusLeaf(leafId);
  }

  function renameTab(tabId: string, title: string) {
    const idx = tabs.findIndex((t) => t.id === tabId);
    if (idx < 0) return;
    customTitles.add(tabId);
    tabs[idx] = { ...tabs[idx], title };
  }

  function reorderTab(fromIndex: number, toIndex: number) {
    const next = reorderTabs(tabs, fromIndex, toIndex);
    if (next.length !== tabs.length) return;
    if (next.some((tab, i) => tab.id !== tabs[i].id)) {
      tabs = next;
    }
  }

  function getTabActiveLeaf(tabId: string): LeafNode | null {
    const tab = tabs.find((t) => t.id === tabId);
    return tab ? findLeaf(tab.root, tab.activePaneId) : null;
  }

  function getTabCwd(tabId: string): string {
    return getTabActiveLeaf(tabId)?.cwd ?? '';
  }

  function isTabWsl(tabId: string): boolean {
    const leaf = getTabActiveLeaf(tabId);
    return leaf ? isWslProfile(leaf.profile) : false;
  }

  function duplicateTabCwd(tabId: string) {
    const leaf = getTabActiveLeaf(tabId);
    if (leaf) {
      const sshInfo = sshLeafTargets.get(leaf.id);
      if (sshInfo) {
        createSshTab(sshInfo.label, sshInfo.target);
        return;
      }
      createTab(leaf.profile, leaf.cwd);
    } else {
      createTab();
    }
  }

  function openTabInExplorer(tabId: string) {
    const leaf = getTabActiveLeaf(tabId);
    const cwd = leaf?.cwd.trim();
    if (!leaf || !cwd || isWslProfile(leaf.profile)) return;
    void openExternal(cwd).catch((err) => {
      showTransientStatus(err instanceof Error ? err.message : String(err));
    });
  }

  function copyTabCwd(tabId: string) {
    const cwd = getTabCwd(tabId).trim();
    if (!cwd) return;
    void navigator.clipboard
      .writeText(cwd)
      .then(() => showTransientStatus('已复制当前路径'))
      .catch((err) => {
        showTransientStatus(err instanceof Error ? err.message : String(err));
      });
  }

  async function requestCloseMultipleTabs(tabIds: string[], message: string) {
    if (pendingClose !== null || closeCheckInFlight) return;
    const targets = tabIds.filter((id) => tabs.some((t) => t.id === id) && !closingTabs.has(id));
    if (targets.length === 0) return;
    if (!confirmCloseRunning) {
      for (const id of targets) {
        performCloseTab(id);
      }
      return;
    }
    closeCheckInFlight = true;
    for (const id of targets) {
      closingTabs.add(id);
    }
    try {
      const checks = await Promise.all(
        targets.flatMap((id) => {
          const tab = tabs.find((t) => t.id === id);
          return tab ? listLeaves(tab.root).map((leaf) => hasRunningProcess(leaf.id)) : [];
        }),
      );
      if (pendingClose !== null) return;
      const stillOpen = targets.filter((id) => tabs.some((t) => t.id === id));
      if (stillOpen.length === 0) return;
      if (checks.some(Boolean)) {
        pendingClose = { kind: 'tabs', tabIds: stillOpen, message };
      } else {
        for (const id of stillOpen) {
          performCloseTab(id);
        }
      }
    } finally {
      closeCheckInFlight = false;
      for (const id of targets) {
        closingTabs.delete(id);
      }
    }
  }

  function requestCloseOtherTabs(tabId: string) {
    const others = tabs.filter((t) => t.id !== tabId).map((t) => t.id);
    if (others.length === 0) return;
    void requestCloseMultipleTabs(
      others,
      `其他 ${others.length} 个标签页中仍有命令正在运行，确认全部关闭？`,
    );
  }

  function requestCloseTabsToRight(tabId: string) {
    const idx = tabs.findIndex((t) => t.id === tabId);
    if (idx < 0 || idx >= tabs.length - 1) return;
    const rightIds = tabs.slice(idx + 1).map((t) => t.id);
    void requestCloseMultipleTabs(
      rightIds,
      `右侧 ${rightIds.length} 个标签页中仍有命令正在运行，确认全部关闭？`,
    );
  }

  function splitActive(dir: SplitDir) {
    pendingDroppedDir = null;
    if (!activeTab) return;
    const currentLeaf = findLeaf(activeTab.root, activeTab.activePaneId);
    if (!currentLeaf) return;

    const newLeaf = sshLeafTargets.has(currentLeaf.id)
      ? createLeaf(getDefaultProfile(), '')
      : createLeaf(currentLeaf.profile, currentLeaf.cwd);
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
    pendingDroppedDir = null;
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
    pendingDroppedDir = null;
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
    if (pendingClose !== null || closeCheckInFlight) return;
    if (closingPanes.has(leafId) || closingTabs.has(tabId)) return;
    if (!confirmCloseRunning) {
      performClosePane(tabId, leafId);
      return;
    }
    closeCheckInFlight = true;
    closingPanes.add(leafId);
    try {
      const running = await hasRunningProcess(leafId);
      if (pendingClose !== null || closingTabs.has(tabId)) return;
      const tab = tabs.find((t) => t.id === tabId);
      if (!tab || !findLeaf(tab.root, leafId)) return;
      if (running) {
        pendingClose = { kind: 'pane', tabId, leafId };
      } else {
        performClosePane(tabId, leafId);
      }
    } finally {
      closeCheckInFlight = false;
      closingPanes.delete(leafId);
    }
  }

  async function requestCloseTab(tabId: string) {
    if (pendingClose !== null || closeCheckInFlight) return;
    if (closingTabs.has(tabId)) return;
    const tab = tabs.find((t) => t.id === tabId);
    if (!tab) return;
    if (!confirmCloseRunning) {
      performCloseTab(tabId);
      return;
    }
    closeCheckInFlight = true;
    closingTabs.add(tabId);
    try {
      const checks = await Promise.all(
        listLeaves(tab.root).map((leaf) => hasRunningProcess(leaf.id)),
      );
      if (pendingClose !== null || !tabs.some((t) => t.id === tabId)) return;
      if (checks.some(Boolean)) {
        pendingClose = { kind: 'tab', tabId };
      } else {
        performCloseTab(tabId);
      }
    } finally {
      closeCheckInFlight = false;
      closingTabs.delete(tabId);
    }
  }

  function performClosePane(tabId: string, leafId: string) {
    pendingDroppedDir = null;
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

  function shouldMinimizeToTray(): boolean {
    return isPrimaryWindow && (appConfig?.general.minimize_to_tray ?? true);
  }

  async function flushLastSession() {
    if (autosaveTimer !== null) {
      clearTimeout(autosaveTimer);
      autosaveTimer = null;
    }
    if (gitRefreshTimer !== null) {
      clearTimeout(gitRefreshTimer);
      gitRefreshTimer = null;
    }
    if (
      bootComplete &&
      isPrimaryWindow &&
      !skipSessionAutosave &&
      pendingRestoreLayout === null &&
      tabs.length > 0
    ) {
      const json = JSON.stringify(serializeCurrentLayout());
      if (json === lastSavedLayoutJson) return;
      try {
        await layoutSave(LAST_SESSION_KEY, json);
        lastSavedLayoutJson = json;
      } catch (err) {
        console.error('failed to save session:', err);
      }
    }
  }

  function performCloseTab(tabId: string) {
    pendingDroppedDir = null;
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
      if (shouldMinimizeToTray()) {
        windowHidden = true;
        void windowHideToTray().catch((err) => {
          windowHidden = false;
          if (tabs.length === 0) {
            createTab(getDefaultProfile());
          } else {
            setTabPanesActive(activeTab, true);
          }
          errorMessage = err instanceof Error ? err.message : String(err);
        });
        return;
      }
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
    } else if (pending.kind === 'tab') {
      performCloseTab(pending.tabId);
    } else {
      for (const id of pending.tabIds) {
        performCloseTab(id);
      }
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
    if (action === 'command_palette') {
      toggleCommandPalette();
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
    if (action === 'ssh_manager') {
      toggleSshManager();
      return true;
    }
    if (action === 'open_settings') {
      toggleSettings();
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

    if (pendingDroppedDir !== null && e.key === 'Escape' && !isAnyOverlayOpen()) {
      e.preventDefault();
      e.stopPropagation();
      pendingDroppedDir = null;
      if (activeTab) focusLeaf(activeTab.activePaneId);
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

    if (sshManagerOpen && e.key === 'Escape') {
      e.preventDefault();
      e.stopPropagation();
      if (!sshManagerRef?.handleEscape()) {
        closeOverlays(true);
      }
      return;
    }

    if (launchConfigsOpen && e.key === 'Escape') {
      e.preventDefault();
      e.stopPropagation();
      if (!launchConfigsRef?.handleEscape()) {
        closeOverlays(true);
      }
      return;
    }

    if (settingsOpen && e.key === 'Escape') {
      e.preventDefault();
      e.stopPropagation();
      if (!settingsRef?.handleEscape()) {
        closeOverlays(true);
      }
      return;
    }

    if (dirJumpOpen && e.key === 'Escape') {
      e.preventDefault();
      e.stopPropagation();
      if (!dirJumpRef?.handleEscape()) {
        closeOverlays(true);
      }
      return;
    }

    if (
      (commandPaletteOpen || historyOpen || dirBrowserOpen || loadingOverlay !== null) &&
      e.key === 'Escape'
    ) {
      e.preventDefault();
      e.stopPropagation();
      closeOverlays(true);
      return;
    }

    if (searchOpen && e.key === 'Escape') {
      e.preventDefault();
      e.stopPropagation();
      closeSearch(true);
      return;
    }

    const action = resolveAction(
      e,
      appConfig?.keybindings ?? {},
      appConfig?.history.ctrl_r_takeover ?? true,
    );
    if (!action || !HANDLED_ACTIONS.has(action)) return;

    const anyOverlayOpen =
      loadingOverlay !== null ||
      commandPaletteOpen ||
      launchConfigsOpen ||
      historyOpen ||
      dirJumpOpen ||
      dirBrowserOpen ||
      favoritesOpen ||
      sshManagerOpen ||
      settingsOpen;

    if (isUiEditable(e.target)) {
      if (action === 'find' && searchOpen) {
        e.preventDefault();
        e.stopPropagation();
        searchInputEl?.focus();
        searchInputEl?.select();
      } else if (anyOverlayOpen && OVERLAY_TOGGLE_ACTIONS.has(action)) {
        e.preventDefault();
        e.stopPropagation();
        dispatchAction(action);
      }
      return;
    }

    if (anyOverlayOpen) {
      e.preventDefault();
      e.stopPropagation();
      if (OVERLAY_TOGGLE_ACTIONS.has(action)) {
        dispatchAction(action);
      }
      return;
    }

    if (dispatchAction(action)) {
      e.preventDefault();
      e.stopPropagation();
    }
  }

  $effect(() => {
    const cwd = activeLeaf?.cwd.trim() ?? '';
    const profile = activeLeaf?.profile ?? '';
    const isSsh = activeLeaf ? sshLeafTargets.has(activeLeaf.id) : false;
    void gitRefreshTick;
    if (windowHidden) {
      return;
    }
    if (!cwd || isSsh || isWslProfile(profile)) {
      gitRefreshSeq += 1;
      activeGitInfo = null;
      if (gitRefreshTimer !== null) {
        clearTimeout(gitRefreshTimer);
        gitRefreshTimer = null;
      }
      return;
    }
    const seq = ++gitRefreshSeq;
    if (gitRefreshTimer !== null) {
      clearTimeout(gitRefreshTimer);
    }
    gitRefreshTimer = setTimeout(() => {
      gitRefreshTimer = null;
      void gitInfo(cwd)
        .then((info) => {
          if (seq === gitRefreshSeq) {
            activeGitInfo = info;
          }
        })
        .catch(() => {
          if (seq === gitRefreshSeq) {
            activeGitInfo = null;
          }
        });
    }, 200);
    return () => {
      if (gitRefreshTimer !== null) {
        clearTimeout(gitRefreshTimer);
        gitRefreshTimer = null;
      }
    };
  });

  $effect(() => {
    if (
      !bootComplete ||
      !isPrimaryWindow ||
      skipSessionAutosave ||
      pendingRestoreLayout !== null ||
      tabs.length === 0
    ) {
      return;
    }
    const snapshotJson = JSON.stringify(serializeCurrentLayout());
    if (snapshotJson === lastSavedLayoutJson) {
      return;
    }
    if (autosaveTimer !== null) {
      clearTimeout(autosaveTimer);
    }
    autosaveTimer = setTimeout(() => {
      autosaveTimer = null;
      if (
        !isPrimaryWindow ||
        skipSessionAutosave ||
        pendingRestoreLayout !== null ||
        tabs.length === 0
      ) {
        return;
      }
      const latestJson = JSON.stringify(serializeCurrentLayout());
      if (latestJson === lastSavedLayoutJson) return;
      void layoutSave(LAST_SESSION_KEY, latestJson)
        .then(() => {
          lastSavedLayoutJson = latestJson;
        })
        .catch((err) => {
          console.warn('failed to autosave session:', err);
        });
    }, AUTOSAVE_DEBOUNCE_MS);

    return () => {
      if (autosaveTimer !== null) {
        clearTimeout(autosaveTimer);
        autosaveTimer = null;
      }
    };
  });

  onMount(() => {
    window.addEventListener('keydown', onKeyDown, true);
    let cancelled = false;
    let unlistenFocus: (() => void) | null = null;
    let unlistenClose: (() => void) | null = null;
    let unlistenConfig: (() => void) | null = null;
    let unlistenDirFavorites: (() => void) | null = null;
    let unlistenHidden: (() => void) | null = null;
    let unlistenShown: (() => void) | null = null;
    let unlistenOpenCwd: (() => void) | null = null;
    let unlistenPrimary: (() => void) | null = null;
    let unlistenQuitRequested: (() => void) | null = null;
    let unlistenDragDrop: (() => void) | null = null;

    const onWinFocus = () => {
      windowFocused = true;
    };
    const onWinBlur = () => {
      windowFocused = false;
    };
    window.addEventListener('focus', onWinFocus);
    window.addEventListener('blur', onWinBlur);

    const currentWin = getCurrentWindow();
    windowLabel = currentWin.label;
    isPrimaryWindow = windowLabel === 'main';

    void currentWin
      .onCloseRequested(async (event) => {
        if (!isPrimaryWindow || allowClose) return;
        event.preventDefault();
        if (closingInProgress || quittingInProgress) return;
        closingInProgress = true;
        try {
          await flushLastSession();
          if (shouldMinimizeToTray()) {
            await windowHideToTray();
            closingInProgress = false;
            return;
          }
          allowClose = true;
          await currentWin.close();
        } catch (err) {
          allowClose = false;
          closingInProgress = false;
          console.error('failed to handle primary window close:', err);
          errorMessage = err instanceof Error ? err.message : String(err);
        }
      })
      .then((unlisten) => {
        if (cancelled) {
          unlisten();
        } else {
          unlistenClose = unlisten;
        }
      })
      .catch((err) => {
        console.error('failed to register onCloseRequested handler:', err);
      });

    void onQuitRequested(() => {
      if (cancelled || quittingInProgress) return;
      quittingInProgress = true;
      void flushLastSession().finally(() => {
        void appQuitNow();
      });
    })
      .then((unlisten) => {
        if (cancelled) {
          unlisten();
        } else {
          unlistenQuitRequested = unlisten;
        }
      })
      .catch((err) => {
        console.error('failed to register app://quit-requested listener:', err);
      });

    const primaryPromise = onPrimaryChanged((event) => {
      if (cancelled) return;
      isPrimaryWindow = event.isPrimary;
    })
      .then((unlisten) => {
        if (cancelled) {
          unlisten();
        } else {
          unlistenPrimary = unlisten;
        }
      })
      .catch((err) => {
        console.error('failed to register app://primary-changed listener:', err);
      });

    const hiddenPromise = onWindowHidden(() => {
      if (cancelled) return;
      sawWindowVisibilityEvent = true;
      windowHidden = true;
      windowFocused = false;
      for (const pane of paneMap.values()) {
        pane.setActive(false);
      }
    })
      .then((unlisten) => {
        if (cancelled) {
          unlisten();
        } else {
          unlistenHidden = unlisten;
        }
      })
      .catch((err) => {
        console.error('failed to register app://window-hidden listener:', err);
      });

    const shownPromise = onWindowShown((event) => {
      if (cancelled) return;
      sawWindowVisibilityEvent = true;
      windowHidden = false;
      if (!bootComplete) {
        return;
      }
      if (tabs.length === 0) {
        if (!event.suppressDefaultTab) {
          createTab(getDefaultProfile());
        }
      } else if (activeTab) {
        setTabPanesActive(activeTab, true);
        focusLeaf(activeTab.activePaneId);
      }
    })
      .then((unlisten) => {
        if (cancelled) {
          unlisten();
        } else {
          unlistenShown = unlisten;
        }
      })
      .catch((err) => {
        console.error('failed to register app://window-shown listener:', err);
      });

    const openCwdPromise = onOpenCwd(({ cwd }) => {
      if (cancelled) return;
      sawWindowVisibilityEvent = true;
      windowHidden = false;
      if (!bootComplete) {
        queuedOpenCwds.push(cwd);
        return;
      }
      closeOverlays(false);
      createTab(getDefaultProfile(), cwd);
      setTabPanesActive(activeTab, true);
    })
      .then((unlisten) => {
        if (cancelled) {
          unlisten();
        } else {
          unlistenOpenCwd = unlisten;
        }
      })
      .catch((err) => {
        console.error('failed to register app://open-cwd listener:', err);
      });

    void currentWin
      .isFocused()
      .then((focused) => {
        if (!cancelled && !windowHidden) {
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

    void onConfigChanged((nextCfg) => {
      if (!cancelled) {
        applyConfig(nextCfg);
      }
    })
      .then((unlisten) => {
        if (cancelled) {
          unlisten();
        } else {
          unlistenConfig = unlisten;
        }
      })
      .catch((err) => {
        console.error('failed to register config://changed listener:', err);
      });

    void onDirFavoritesChanged((items) => {
      if (!cancelled) {
        dirFavorites = items;
      }
    })
      .then((unlisten) => {
        if (cancelled) {
          unlisten();
        } else {
          unlistenDirFavorites = unlisten;
        }
      })
      .catch((err) => {
        console.error('failed to register dir-favorites://changed listener:', err);
      });

    void getCurrentWebview()
      .onDragDropEvent((event) => {
        if (cancelled) return;
        const payload = event.payload;
        if (payload.type === 'enter' || payload.type === 'over') {
          dragHovering = !isAnyOverlayOpen() && pendingClose === null && tabs.length > 0;
        } else if (payload.type === 'leave') {
          dragHovering = false;
        } else if (payload.type === 'drop') {
          dragHovering = false;
          if (!activeLeaf || isAnyOverlayOpen() || pendingClose !== null) return;
          const dropLeafId = activeLeaf.id;
          void fsInspectPaths(payload.paths)
            .then((items) => {
              if (
                cancelled ||
                !activeLeaf ||
                activeLeaf.id !== dropLeafId ||
                isAnyOverlayOpen() ||
                pendingClose !== null
              ) {
                return;
              }
              if (items.length === 0) {
                showTransientStatus('已拦截不安全的路径');
                return;
              }
              if (items.length === 1 && items[0].isDir && !sshLeafTargets.has(dropLeafId)) {
                pendingDroppedDir = items[0].path;
              } else {
                pendingDroppedDir = null;
                pastePathsToActivePane(items.map((item) => item.path));
              }
            })
            .catch(() => {
              if (!cancelled) showTransientStatus('无法读取拖入的路径');
            });
        }
      })
      .then((unlisten) => {
        if (cancelled) {
          unlisten();
        } else {
          unlistenDragDrop = unlisten;
        }
      })
      .catch((err) => {
        console.error('failed to register drag-drop listener:', err);
      });

    void (async () => {
      try {
        await Promise.all([primaryPromise, hiddenPromise, shownPromise, openCwdPromise]);
        if (cancelled) return;
        const boot = await appBootstrap();
        if (cancelled) return;
        isPrimaryWindow = boot.isPrimary ?? (windowLabel === 'main');
        if (isPrimaryWindow && boot.startHidden && !sawWindowVisibilityEvent) {
          const currentlyVisible = await currentWin.isVisible().catch(() => false);
          if (!currentlyVisible && !sawWindowVisibilityEvent) {
            windowHidden = true;
            windowFocused = false;
          }
        }
        detectedProfiles = boot.profiles;
        dirFavorites = boot.dirFavorites ?? [];
        if (!appConfig) {
          applyConfig(boot.config);
        }
        const effectiveConfig = appConfig ?? boot.config;
        const availableProfiles =
          effectiveConfig.profiles.length > 0 ? effectiveConfig.profiles : boot.profiles;
        if (availableProfiles.length === 0) {
          errorMessage = '未检测到可用的 Shell 配置。';
          return;
        }
        profiles = availableProfiles;

        const bootstrap = boot.bootstrap;

        if (bootstrap?.layoutName) {
          const layout = parseWindowLayout(boot.layoutJson);
          if (layout) {
            hydrateWindowLayout(layout, false);
          } else {
            console.warn(`invalid or missing bootstrap layout: ${bootstrap.layoutName}`);
            warning = `无法加载启动配置 "${bootstrap.layoutName}"，已打开默认终端`;
            createTab(getDefaultProfile());
          }
        } else if (bootstrap?.initialCwd) {
          if (isPrimaryWindow) {
            skipSessionAutosave = true;
          }
          createTab(getDefaultProfile(), bootstrap.initialCwd);
        } else if (isPrimaryWindow) {
          if (restoreSessionMode === 'never') {
            createTab(getDefaultProfile());
          } else {
            const raw = boot.layoutJson;
            if (raw === null) {
              createTab(getDefaultProfile());
            } else {
              const layout = parseWindowLayout(raw);
              if (!layout) {
                console.warn('corrupt __last_session__ layout; opening default tab');
                warning = '上次会话布局无效，已打开默认终端';
                createTab(getDefaultProfile());
              } else if (restoreSessionMode === 'ask') {
                createTab(getDefaultProfile());
                pendingRestoreLayout = layout;
              } else {
                hydrateWindowLayout(layout, false);
                lastSavedLayoutJson = getCurrentLayoutJson();
              }
            }
          }
        } else {
          createTab(getDefaultProfile());
        }
        bootComplete = true;

        const pendingCwds = [...(boot.pendingCwds ?? []), ...queuedOpenCwds.splice(0)];
        if (pendingCwds.length > 0) {
          windowHidden = false;
          for (const cwd of pendingCwds) {
            createTab(getDefaultProfile(), cwd);
          }
          setTabPanesActive(activeTab, true);
        }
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
      unlistenClose?.();
      unlistenClose = null;
      unlistenConfig?.();
      unlistenConfig = null;
      unlistenDirFavorites?.();
      unlistenDirFavorites = null;
      unlistenHidden?.();
      unlistenHidden = null;
      unlistenShown?.();
      unlistenShown = null;
      unlistenOpenCwd?.();
      unlistenOpenCwd = null;
      unlistenPrimary?.();
      unlistenPrimary = null;
      unlistenQuitRequested?.();
      unlistenQuitRequested = null;
      unlistenDragDrop?.();
      unlistenDragDrop = null;
    };
  });

  onDestroy(() => {
    if (statusTimer !== null) {
      clearTimeout(statusTimer);
      statusTimer = null;
    }
    if (autosaveTimer !== null) {
      clearTimeout(autosaveTimer);
      autosaveTimer = null;
    }
    if (gitRefreshTimer !== null) {
      clearTimeout(gitRefreshTimer);
      gitRefreshTimer = null;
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
      bind:this={tabBarRef}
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
      onOpenSettings={(tab) => openSettings(tab ?? 'general')}
      onOpenSsh={toggleSshManager}
      onReorderTab={reorderTab}
      onDuplicateTabCwd={duplicateTabCwd}
      onOpenTabInExplorer={openTabInExplorer}
      onCopyTabCwd={copyTabCwd}
      onCloseOtherTabs={requestCloseOtherTabs}
      onCloseTabsToRight={requestCloseTabsToRight}
      {getTabCwd}
      {isTabWsl}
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

  {#if pendingRestoreLayout}
    <div class="notice-bar restore-bar" role="region" aria-label="会话恢复提示">
      <span class="notice-text">检测到上次会话（{pendingRestoreLayout.tabs.length} 个标签页），是否恢复布局与目录？</span>
      <div class="restore-actions">
        <button type="button" class="restore-btn primary" onclick={handleRestoreLastSession}>
          恢复上次会话
        </button>
        <button type="button" class="restore-btn" onclick={handleDismissRestore}>
          忽略
        </button>
      </div>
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

    {#if dragHovering}
      <div class="drop-overlay" aria-hidden="true">
        <div class="drop-overlay-card">松开以粘贴路径或切换目录</div>
      </div>
    {/if}

    {#if pendingDroppedDir}
      <div class="dropped-dir-bar" role="region" aria-label="拖入目录操作">
        <span class="dropped-dir-label" title={pendingDroppedDir}>
          目录：{pendingDroppedDir}
        </span>
        <div class="dropped-dir-actions">
          <button
            type="button"
            class="restore-btn primary"
            onclick={() => {
              const target = pendingDroppedDir;
              pendingDroppedDir = null;
              if (target) void navigateActivePaneToDir(target);
            }}
          >
            切换到此目录
          </button>
          <button
            type="button"
            class="restore-btn"
            onclick={() => {
              const target = pendingDroppedDir;
              pendingDroppedDir = null;
              if (target) pastePathsToActivePane([target]);
            }}
          >
            粘贴路径
          </button>
          <button
            type="button"
            class="restore-btn"
            onclick={() => {
              pendingDroppedDir = null;
              if (activeTab) focusLeaf(activeTab.activePaneId);
            }}
          >
            取消
          </button>
        </div>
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
      gitInfo={activeGitInfo}
      visible={showStatusBar}
      zoomed={activeTab?.zoomedPaneId !== null && activeTab?.zoomedPaneId !== undefined}
      isFavorite={activeCwdIsFavorite}
      onNavigateDir={navigateActivePaneToDir}
      onOpenBrowser={() => toggleDirBrowser()}
      onToggleFavorite={() => activeLeaf && void handleToggleDirFavorite(activeLeaf.cwd)}
      onEditDone={() => activeTab && focusLeaf(activeTab.activePaneId)}
    />
  {/if}

  {#if commandPaletteOpen && CommandPaletteComp}
    <CommandPaletteComp
      {profiles}
      keybindings={appConfig?.keybindings ?? {}}
      ctrlRTakeover={appConfig?.history.ctrl_r_takeover ?? true}
      onClose={() => closeOverlays(true)}
      onRunAction={handlePaletteAction}
      onNewTabProfile={handlePaletteNewTabProfile}
      onOpenFavorite={handlePaletteOpenFavorite}
      onOpenLaunchConfig={handlePaletteOpenLaunchConfig}
      onSelectDir={handlePaletteSelectDir}
      onConnectSsh={createSshTab}
    />
  {/if}

  {#if launchConfigsOpen && LaunchConfigsComp}
    <LaunchConfigsComp
      bind:this={launchConfigsRef}
      canSave={tabs.length > 0}
      {getCurrentLayoutJson}
      onAppendLayout={handleAppendLayout}
      onClose={() => closeOverlays(true)}
    />
  {/if}

  {#if historyOpen && activeLeaf && HistorySearchComp}
    <HistorySearchComp
      cwd={activeLeaf.cwd || null}
      onClose={() => closeOverlays(true)}
      onSelect={handleHistorySelect}
    />
  {/if}

  {#if dirJumpOpen && activeLeaf && DirJumpComp}
    <DirJumpComp
      bind:this={dirJumpRef}
      favorites={dirFavorites}
      onClose={() => closeOverlays(true)}
      onSelectDir={async (path) => {
        const result = await navigateActivePaneToDirDetailed(path);
        if (result.ok) closeOverlays(true);
        return result;
      }}
      onToggleFavorite={handleToggleDirFavorite}
      onRenameFavorite={handleRenameDirFavorite}
      onDeleteFavorite={handleDeleteDirFavorite}
    />
  {/if}

  {#if dirBrowserOpen && activeLeaf && DirBrowserComp}
    <DirBrowserComp
      initialPath={activeLeaf.cwd}
      isWsl={isWslProfile(activeLeaf.profile)}
      favorites={dirFavorites}
      onSelectDir={async (path) => {
        const result = await navigateActivePaneToDirDetailed(path);
        if (result.ok) closeOverlays(true);
        return result;
      }}
      onToggleFavorite={handleToggleDirFavorite}
      onDeleteFavorite={handleDeleteDirFavorite}
      onClose={() => closeOverlays(true)}
    />
  {/if}

  {#if favoritesOpen && activeLeaf && FavoritesComp}
    <FavoritesComp
      bind:this={favoritesRef}
      activeProfile={activeLeaf.profile}
      shellNames={profiles.map((p) => p.name)}
      initialParamFavorite={pendingFavoriteForParams}
      onClose={() => closeOverlays(true)}
      onSelect={handleFavoriteSelect}
    />
  {/if}

  {#if sshManagerOpen && SshManagerComp}
    <SshManagerComp
      bind:this={sshManagerRef}
      onClose={() => closeOverlays(true)}
      onConnect={createSshTab}
    />
  {/if}

  {#if settingsOpen && appConfig && SettingsComp}
    <SettingsComp
      bind:this={settingsRef}
      config={appConfig}
      {profiles}
      initialTab={settingsInitialTab}
      onClose={() => closeOverlays(true)}
      onSaved={(saved) => applyConfig(saved)}
      onHistoryCleared={() => showTransientStatus('已清空全部历史')}
    />
  {/if}

  {#if pendingClose}
    <div class="modal-backdrop" role="presentation">
      <div class="modal-card" role="dialog" aria-modal="true" aria-labelledby="close-modal-title">
        <h2 id="close-modal-title" class="modal-title">确认关闭</h2>
        <p class="modal-message">
          {pendingClose.kind === 'pane'
            ? '该窗格仍有命令正在运行，确认关闭？'
            : pendingClose.kind === 'tab'
              ? '该标签页仍有命令正在运行，确认关闭？'
              : pendingClose.message}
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

  .notice-bar.restore-bar {
    background-color: rgba(15, 23, 42, 0.96);
    border-bottom-color: rgba(45, 212, 191, 0.38);
    color: var(--fg);
  }

  .restore-actions {
    display: flex;
    align-items: center;
    gap: 6px;
    flex-shrink: 0;
  }

  .restore-btn {
    padding: 3px 9px;
    border: 1px solid var(--border);
    border-radius: 4px;
    background-color: var(--bg-elevated);
    color: var(--fg-muted);
    font-size: 11.5px;
    cursor: pointer;
    transition: background-color 100ms ease, border-color 100ms ease, color 100ms ease;
  }

  .restore-btn:hover {
    color: var(--fg);
    border-color: var(--fg-muted);
  }

  .restore-btn.primary {
    border-color: rgba(45, 212, 191, 0.5);
    background-color: rgba(45, 212, 191, 0.14);
    color: var(--accent);
  }

  .restore-btn.primary:hover {
    border-color: var(--accent);
    background-color: rgba(45, 212, 191, 0.24);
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

  .drop-overlay {
    position: absolute;
    inset: 6px;
    z-index: 30;
    display: flex;
    align-items: center;
    justify-content: center;
    border: 2px dashed var(--accent);
    border-radius: 8px;
    background-color: rgba(15, 23, 42, 0.58);
    pointer-events: none;
  }

  .drop-overlay-card {
    padding: 10px 18px;
    border: 1px solid var(--accent);
    border-radius: 6px;
    background-color: var(--bg-elevated);
    color: var(--accent);
    font-size: 13px;
    font-weight: 500;
    box-shadow: 0 12px 32px rgba(2, 6, 23, 0.6);
  }

  .dropped-dir-bar {
    position: absolute;
    left: 12px;
    right: 12px;
    bottom: 10px;
    z-index: 28;
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 10px;
    padding: 6px 10px;
    border: 1px solid rgba(45, 212, 191, 0.45);
    border-radius: 6px;
    background-color: rgba(15, 23, 42, 0.96);
    box-shadow: 0 8px 24px rgba(2, 6, 23, 0.62);
  }

  .dropped-dir-label {
    min-width: 0;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
    font-family: var(--font-mono);
    font-size: 12px;
    color: var(--fg);
  }

  .dropped-dir-actions {
    display: flex;
    align-items: center;
    gap: 6px;
    flex-shrink: 0;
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
