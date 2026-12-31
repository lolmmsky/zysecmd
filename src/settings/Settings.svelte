<script lang="ts">
  import { onMount } from 'svelte';
  import {
    autostartSet,
    autostartStatus,
    backupExport,
    backupImport,
    clinkStatus,
    configGet,
    configOpenFile,
    configUpdate,
    contextMenuSet,
    contextMenuStatus,
    historyClear,
    type AppConfig,
    type AutostartStatus,
    type BackupImportMode,
    type ContextMenuStatus,
    type CursorStyle,
    type RestoreSessionMode,
    type ShellProfile,
  } from '../ipc';
  import { applyActionOverride, DEFAULT_KEYBINDINGS, normalizeComboString } from '../keymap';
  import { configsEqual, mergeConfigChanges } from './configMerge';
  import {
    BUILTIN_THEMES,
    importItermColors,
    importWindowsTerminalTheme,
    resolveTheme,
    slugifyThemeId,
    themeToCustomTheme,
    type TerminalTheme,
  } from './themes';

  type SettingsTab = 'general' | 'appearance' | 'history' | 'keybindings';
  type ImportFormat = 'wt' | 'iterm';

  interface Props {
    config: AppConfig;
    profiles: ShellProfile[];
    initialTab?: SettingsTab;
    onClose: () => void;
    onSaved?: (saved: AppConfig) => void;
    onHistoryCleared?: () => void;
  }

  let { config, profiles, initialTab = 'general', onClose, onSaved, onHistoryCleared }: Props =
    $props();

  function cloneConfig(src: AppConfig): AppConfig {
    return {
      general: { ...src.general },
      appearance: { ...src.appearance },
      history: {
        ...src.history,
        ignore_patterns: [...src.history.ignore_patterns],
      },
      profiles: src.profiles.map((p) => ({ ...p, args: [...p.args] })),
      keybindings: { ...src.keybindings },
      custom_themes: Object.fromEntries(
        Object.entries(src.custom_themes ?? {}).map(([k, v]) => [k, { ...v }]),
      ),
    };
  }

  function makeInitialDraft(): AppConfig {
    return cloneConfig(config);
  }

  function makeInitialIgnorePatterns(): string {
    return config.history.ignore_patterns.join('\n');
  }

  function makeInitialTab(): SettingsTab {
    return initialTab;
  }

  let activeTab = $state<SettingsTab>(makeInitialTab());
  let baseConfig = $state.raw<AppConfig>(makeInitialDraft());
  let draft = $state<AppConfig>(makeInitialDraft());
  let ignorePatternsText = $state(makeInitialIgnorePatterns());
  let externalChanged = $state(false);
  let saving = $state(false);
  let errorMsg = $state<string | null>(null);
  let infoMsg = $state<string | null>(null);

  let contextMenu = $state<ContextMenuStatus | null>(null);
  let contextMenuLoading = $state(false);
  let contextMenuBusy = $state(false);
  let contextMenuError = $state<string | null>(null);
  let contextMenuSuccess = $state<string | null>(null);

  let autostart = $state<AutostartStatus | null>(null);
  let autostartLoading = $state(false);
  let autostartBusy = $state(false);
  let autostartError = $state<string | null>(null);
  let autostartSuccess = $state<string | null>(null);
  let clinkDetected = $state<boolean | null>(null);
  let mounted = true;

  let confirmClearHistory = $state(false);
  let clearingHistory = $state(false);

  let importFormat = $state<ImportFormat>('wt');
  let importText = $state('');
  let importName = $state('');
  let importError = $state<string | null>(null);
  let importSuccess = $state<string | null>(null);
  let fileInputEl = $state<HTMLInputElement | undefined>();

  let newBindCombo = $state('');
  let newBindAction = $state('');
  let backupMode = $state<BackupImportMode>('merge');
  let backupBusy = $state(false);
  let backupError = $state<string | null>(null);
  let backupSuccess = $state<string | null>(null);
  let backupFileInputEl = $state<HTMLInputElement | undefined>();
  let pendingReplaceJson = $state<string | null>(null);
  let pendingReplaceFileName = $state('');
  let modalEl = $state<HTMLDivElement | undefined>();

  let allProfiles = $derived.by(() => {
    const names = new Set<string>();
    const out: ShellProfile[] = [];
    for (const p of [...draft.profiles, ...profiles]) {
      if (!names.has(p.name)) {
        names.add(p.name);
        out.push(p);
      }
    }
    return out;
  });

  let themeOptions = $derived.by((): Array<{ theme: TerminalTheme; isCustom: boolean }> => {
    const list: Array<{ theme: TerminalTheme; isCustom: boolean }> = Object.values(
      BUILTIN_THEMES,
    ).map((theme) => ({ theme, isCustom: false }));
    for (const id of Object.keys(draft.custom_themes)) {
      list.push({
        theme: resolveTheme(id, draft.custom_themes),
        isCustom: true,
      });
    }
    return list;
  });

  const actionRows = $derived.by(() => {
    const byAction = new Map<string, string>();
    for (const [combo, action] of Object.entries(DEFAULT_KEYBINDINGS)) {
      if (!byAction.has(action)) {
        byAction.set(action, combo);
      }
    }
    const overriddenByAction = new Map<string, string>();
    let defaultUnboundSet = new Set<string>();
    for (const [rawCombo, action] of Object.entries(draft.keybindings)) {
      const combo = normalizeComboString(rawCombo) || rawCombo.trim().toLowerCase();
      if (action === '') {
        defaultUnboundSet.add(combo);
      } else if (!overriddenByAction.has(action)) {
        overriddenByAction.set(action, combo);
      }
    }
    for (const combo of overriddenByAction.values()) {
      defaultUnboundSet.delete(combo);
    }
    return Array.from(byAction.entries()).map(([action, defaultCombo]) => ({
      action,
      defaultCombo,
      overrideCombo: overriddenByAction.get(action) ?? '',
      unbound: defaultUnboundSet.has(defaultCombo),
    }));
  });

  const overrideEntries = $derived(Object.entries(draft.keybindings));

  function buildDraftSnapshot(): AppConfig {
    const patterns = ignorePatternsText
      .split(/\r?\n/)
      .map((line) => line.trim())
      .filter((line) => line.length > 0);
    return {
      general: { ...draft.general },
      appearance: { ...draft.appearance },
      history: { ...draft.history, ignore_patterns: patterns },
      profiles: draft.profiles.map((p) => ({ ...p, args: [...p.args] })),
      keybindings: { ...draft.keybindings },
      custom_themes: Object.fromEntries(
        Object.entries(draft.custom_themes).map(([k, v]) => [k, { ...v }]),
      ),
    };
  }

  function reloadExternalConfig() {
    baseConfig = cloneConfig(config);
    draft = cloneConfig(config);
    ignorePatternsText = config.history.ignore_patterns.join('\n');
    externalChanged = false;
    clearFeedback();
    infoMsg = '已重新加载最新配置';
  }

  $effect(() => {
    const incoming = config;
    if (configsEqual(incoming, baseConfig)) {
      return;
    }
    if (!configsEqual(buildDraftSnapshot(), baseConfig)) {
      externalChanged = true;
      return;
    }
    baseConfig = cloneConfig(incoming);
    draft = cloneConfig(incoming);
    ignorePatternsText = incoming.history.ignore_patterns.join('\n');
    externalChanged = false;
  });

  export function handleEscape(): boolean {
    if (pendingReplaceJson !== null) {
      pendingReplaceJson = null;
      pendingReplaceFileName = '';
      return true;
    }
    if (confirmClearHistory) {
      confirmClearHistory = false;
      return true;
    }
    return false;
  }

  onMount(() => {
    mounted = true;
    modalEl?.focus();
    void loadContextMenuStatus();
    void loadAutostartStatus();
    void clinkStatus()
      .then((detected) => {
        if (mounted) clinkDetected = detected;
      })
      .catch(() => {
        if (mounted) clinkDetected = false;
      });
    return () => {
      mounted = false;
    };
  });

  async function loadAutostartStatus() {
    autostartLoading = true;
    autostartError = null;
    try {
      const next = await autostartStatus();
      if (!mounted) return;
      autostart = next;
    } catch (err) {
      if (!mounted) return;
      autostartError = err instanceof Error ? err.message : String(err);
    } finally {
      if (mounted) {
        autostartLoading = false;
      }
    }
  }

  async function handleToggleAutostart(e: Event) {
    const input = e.currentTarget as HTMLInputElement;
    const desired = input.checked;
    autostartBusy = true;
    autostartError = null;
    autostartSuccess = null;
    try {
      const updated = await autostartSet(desired);
      if (!mounted) return;
      autostart = updated;
      autostartSuccess = updated.enabled
        ? `已开启开机自启动（${updated.platform}，无需管理员权限）`
        : `已关闭开机自启动（${updated.platform}）`;
    } catch (err) {
      if (!mounted) return;
      input.checked = autostart?.enabled ?? false;
      autostartError = err instanceof Error ? err.message : String(err);
    } finally {
      if (mounted) {
        autostartBusy = false;
      }
    }
  }

  async function loadContextMenuStatus() {
    contextMenuLoading = true;
    contextMenuError = null;
    try {
      const next = await contextMenuStatus();
      if (!mounted) return;
      contextMenu = next;
    } catch (err) {
      if (!mounted) return;
      contextMenuError = err instanceof Error ? err.message : String(err);
    } finally {
      if (mounted) {
        contextMenuLoading = false;
      }
    }
  }

  async function handleToggleContextMenu(e: Event) {
    const input = e.currentTarget as HTMLInputElement;
    const desired = input.checked;
    contextMenuBusy = true;
    contextMenuError = null;
    contextMenuSuccess = null;
    try {
      const updated = await contextMenuSet(desired);
      if (!mounted) return;
      contextMenu = updated;
      contextMenuSuccess = updated.registered
        ? '已注册「在此处打开 zysecmd」右键菜单（仅当前用户，无需管理员权限）'
        : '已移除「在此处打开 zysecmd」右键菜单';
    } catch (err) {
      if (!mounted) return;
      input.checked = contextMenu?.registered ?? false;
      contextMenuError = err instanceof Error ? err.message : String(err);
    } finally {
      if (mounted) {
        contextMenuBusy = false;
      }
    }
  }

  function clearFeedback() {
    errorMsg = null;
    infoMsg = null;
  }

  function uniqueThemeId(rawName: string): string {
    const base = slugifyThemeId(rawName);
    if (!BUILTIN_THEMES[base] && !draft.custom_themes[base]) {
      return base;
    }
    let idx = 2;
    while (BUILTIN_THEMES[`${base}-${idx}`] || draft.custom_themes[`${base}-${idx}`]) {
      idx += 1;
    }
    return `${base}-${idx}`;
  }

  const MAX_THEME_FILE_BYTES = 1024 * 1024;

  function applyImportedTheme(fallbackName?: string) {
    importError = null;
    importSuccess = null;
    const raw = importText.trim();
    if (!raw) {
      importError = '请先粘贴配色内容或选择文件';
      return;
    }
    try {
      const resolvedName = importName.trim() || fallbackName || 'Imported iTerm Theme';
      const parsed =
        importFormat === 'wt'
          ? importWindowsTerminalTheme(raw)
          : importItermColors(raw, resolvedName);
      const id = uniqueThemeId(parsed.name);
      draft.custom_themes = {
        ...draft.custom_themes,
        [id]: themeToCustomTheme(parsed),
      };
      draft.appearance.theme = id;
      importText = '';
      importName = '';
      importSuccess = `已导入主题 "${parsed.name}"，点击保存并应用后生效`;
    } catch (err) {
      importError = err instanceof Error ? err.message : String(err);
    }
  }

  async function handleThemeFile(e: Event) {
    const input = e.currentTarget as HTMLInputElement;
    const file = input.files?.[0];
    if (!file) return;
    importError = null;
    importSuccess = null;
    if (file.size > MAX_THEME_FILE_BYTES) {
      importError = '主题文件过大（最大支持 1 MB）';
      input.value = '';
      return;
    }
    try {
      const text = await file.text();
      importText = text;
      const lowerName = file.name.toLowerCase();
      let derivedName: string | undefined;
      if (lowerName.endsWith('.itermcolors') || lowerName.endsWith('.plist') || lowerName.endsWith('.xml')) {
        importFormat = 'iterm';
        derivedName = file.name.replace(/\.(itermcolors|plist|xml)$/i, '');
      } else {
        importFormat = 'wt';
      }
      applyImportedTheme(derivedName);
    } catch (err) {
      importError = err instanceof Error ? err.message : String(err);
    } finally {
      input.value = '';
    }
  }

  function removeCustomTheme(id: string) {
    const next = { ...draft.custom_themes };
    delete next[id];
    draft.custom_themes = next;
    if (draft.appearance.theme === id) {
      draft.appearance.theme = 'zyse-dark';
    }
  }

  function setActionOverride(action: string, defaultCombo: string, rawNewCombo: string) {
    clearFeedback();
    const res = applyActionOverride(draft.keybindings, action, defaultCombo, rawNewCombo);
    if (!res.ok) {
      errorMsg = res.error;
      return;
    }
    draft.keybindings = res.keybindings;
  }

  function addCustomOverride() {
    clearFeedback();
    const combo = normalizeComboString(newBindCombo);
    const action = newBindAction.trim();
    if (!combo) {
      if (newBindCombo.trim()) {
        errorMsg = `无效的快捷键格式：${newBindCombo.trim()}`;
      }
      return;
    }
    draft.keybindings = {
      ...draft.keybindings,
      [combo]: action,
    };
    newBindCombo = '';
    newBindAction = '';
  }

  function removeOverride(combo: string) {
    const next = { ...draft.keybindings };
    delete next[combo];
    draft.keybindings = next;
  }

  function parseRequiredNumber(value: unknown, label: string): number {
    if (value === null || value === undefined || value === '') {
      throw new Error(`"${label}" 不能为空`);
    }
    const num = Number(value);
    if (!Number.isFinite(num)) {
      throw new Error(`"${label}" 必须是有效数字`);
    }
    return num;
  }

  async function handleSave() {
    clearFeedback();
    saving = true;
    try {
      const notifyAfterSecs = parseRequiredNumber(
        draft.general.notify_after_secs,
        '后台命令通知阈值',
      );
      const fontSize = parseRequiredNumber(draft.appearance.font_size, '字号');
      const lineHeight = parseRequiredNumber(draft.appearance.line_height, '行高');
      const opacity = parseRequiredNumber(draft.appearance.opacity, '背景不透明度');
      const retentionDays = parseRequiredNumber(
        draft.history.retention_days,
        '命令流水保留天数',
      );
      const patterns = ignorePatternsText
        .split(/\r?\n/)
        .map((line) => line.trim())
        .filter((line) => line.length > 0);
      const payload: AppConfig = {
        general: {
          ...draft.general,
          notify_after_secs: notifyAfterSecs,
        },
        appearance: {
          ...draft.appearance,
          font_size: fontSize,
          line_height: lineHeight,
          opacity,
        },
        history: {
          ...draft.history,
          retention_days: retentionDays,
          ignore_patterns: patterns,
        },
        profiles: draft.profiles.map((p) => ({ ...p, args: [...p.args] })),
        keybindings: { ...draft.keybindings },
        custom_themes: Object.fromEntries(
          Object.entries(draft.custom_themes).map(([k, v]) => [k, { ...v }]),
        ),
      };
      const latest = await configGet();
      if (!mounted) return;
      const merged = mergeConfigChanges(baseConfig, payload, latest);
      const saved = await configUpdate(merged);
      if (!mounted) {
        onSaved?.(saved);
        return;
      }
      baseConfig = cloneConfig(saved);
      draft = cloneConfig(saved);
      ignorePatternsText = saved.history.ignore_patterns.join('\n');
      externalChanged = false;
      infoMsg = '配置已保存并生效';
      onSaved?.(saved);
    } catch (err) {
      if (mounted) {
        errorMsg = err instanceof Error ? err.message : String(err);
      }
    } finally {
      if (mounted) {
        saving = false;
      }
    }
  }

  async function handleClearHistoryClick() {
    clearFeedback();
    if (!confirmClearHistory) {
      confirmClearHistory = true;
      return;
    }
    clearingHistory = true;
    try {
      await historyClear();
      if (mounted) {
        confirmClearHistory = false;
        infoMsg = '已清空全部命令历史';
      }
      onHistoryCleared?.();
    } catch (err) {
      if (mounted) {
        errorMsg = err instanceof Error ? err.message : String(err);
      }
    } finally {
      if (mounted) {
        clearingHistory = false;
      }
    }
  }

  async function handleOpenConfigFile() {
    clearFeedback();
    try {
      await configOpenFile();
    } catch (err) {
      errorMsg = err instanceof Error ? err.message : String(err);
    }
  }

  const MAX_BACKUP_FILE_BYTES = 5 * 1024 * 1024;

  function formatBackupDateStamp(): string {
    const now = new Date();
    const y = now.getFullYear();
    const m = String(now.getMonth() + 1).padStart(2, '0');
    const d = String(now.getDate()).padStart(2, '0');
    return `${y}${m}${d}`;
  }

  async function handleExportBackup() {
    backupError = null;
    backupSuccess = null;
    backupBusy = true;
    try {
      const json = await backupExport();
      if (!mounted) return;
      const blob = new Blob([json], { type: 'application/json;charset=utf-8' });
      const url = URL.createObjectURL(blob);
      const a = document.createElement('a');
      a.href = url;
      a.download = `zysecmd-backup-${formatBackupDateStamp()}.json`;
      document.body.appendChild(a);
      a.click();
      document.body.removeChild(a);
      setTimeout(() => URL.revokeObjectURL(url), 1000);
      backupSuccess = `已导出备份文件：${a.download}`;
    } catch (err) {
      if (mounted) {
        backupError = err instanceof Error ? err.message : String(err);
      }
    } finally {
      if (mounted) {
        backupBusy = false;
      }
    }
  }

  async function executeBackupImport(json: string, mode: BackupImportMode) {
    backupError = null;
    backupSuccess = null;
    backupBusy = true;
    try {
      const report = await backupImport(json, mode);
      const refreshed = await configGet();
      if (mounted) {
        baseConfig = cloneConfig(refreshed);
        draft = cloneConfig(refreshed);
        ignorePatternsText = refreshed.history.ignore_patterns.join('\n');
        externalChanged = false;
        pendingReplaceJson = null;
        pendingReplaceFileName = '';
        const modeLabel = mode === 'replace' ? '覆盖导入' : '合并导入';
        const baseMsg = `已${modeLabel}：收藏命令 ${report.favoritesCount}、收藏目录 ${report.dirFavoritesCount}、启动配置 ${report.layoutsCount}、SSH 主机 ${report.sshHostsCount}`;
        backupSuccess = report.hotkeyWarning ? `${baseMsg}（${report.hotkeyWarning}）` : baseMsg;
      }
      onSaved?.(refreshed);
    } catch (err) {
      if (mounted) {
        backupError = err instanceof Error ? err.message : String(err);
      }
    } finally {
      if (mounted) {
        backupBusy = false;
      }
    }
  }

  async function handleBackupFile(e: Event) {
    const input = e.currentTarget as HTMLInputElement;
    const file = input.files?.[0];
    if (!file) return;
    backupError = null;
    backupSuccess = null;
    pendingReplaceJson = null;
    pendingReplaceFileName = '';
    if (file.size > MAX_BACKUP_FILE_BYTES) {
      backupError = '备份文件过大（最大支持 5 MB）';
      input.value = '';
      return;
    }
    try {
      const text = await file.text();
      if (!mounted) return;
      if (backupMode === 'replace') {
        pendingReplaceJson = text;
        pendingReplaceFileName = file.name;
      } else {
        await executeBackupImport(text, 'merge');
      }
    } catch (err) {
      if (mounted) {
        backupError = err instanceof Error ? err.message : String(err);
      }
    } finally {
      input.value = '';
    }
  }

  function handleBackdropClick(e: MouseEvent) {
    if (e.target === e.currentTarget) {
      onClose();
    }
  }
</script>

<div class="settings-backdrop" role="presentation" onclick={handleBackdropClick}>
  <div
    class="settings-modal"
    role="dialog"
    aria-modal="true"
    aria-labelledby="settings-title"
    tabindex="-1"
    bind:this={modalEl}
  >
    <header class="settings-header">
      <div class="header-left">
        <h2 id="settings-title" class="settings-title">设置</h2>
        <span class="header-hint">Ctrl+,</span>
      </div>
      <button type="button" class="close-btn" aria-label="关闭设置" onclick={onClose}>
        ×
      </button>
    </header>

    <div class="settings-body">
      <nav class="settings-nav" aria-label="设置分类">
        <button
          type="button"
          class={['nav-item', activeTab === 'general' && 'active']}
          onclick={() => (activeTab = 'general')}
        >
          常规
        </button>
        <button
          type="button"
          class={['nav-item', activeTab === 'appearance' && 'active']}
          onclick={() => (activeTab = 'appearance')}
        >
          外观
        </button>
        <button
          type="button"
          class={['nav-item', activeTab === 'history' && 'active']}
          onclick={() => (activeTab = 'history')}
        >
          历史与隐私
        </button>
        <button
          type="button"
          class={['nav-item', activeTab === 'keybindings' && 'active']}
          onclick={() => (activeTab = 'keybindings')}
        >
          快捷键与配置
        </button>
      </nav>

      <div class="settings-panel">
        {#if activeTab === 'general'}
          <div class="section-group">
            <label class="field">
              <span class="field-label">默认 Shell 配置</span>
              <select class="control" bind:value={draft.general.default_profile}>
                {#each allProfiles as profile (profile.name)}
                  <option value={profile.name}>{profile.name} ({profile.command})</option>
                {/each}
              </select>
            </label>

            <label class="field">
              <span class="field-label">启动时会话恢复</span>
              <select
                class="control"
                value={draft.general.restore_session}
                onchange={(e) => {
                  draft.general.restore_session = (e.currentTarget as HTMLSelectElement)
                    .value as RestoreSessionMode;
                }}
              >
                <option value="always">总是自动恢复 (always)</option>
                <option value="ask">每次询问 (ask)</option>
                <option value="never">不恢复 (never)</option>
              </select>
            </label>

            <label class="toggle-field">
              <input type="checkbox" bind:checked={draft.general.confirm_close_running} />
              <span>关闭仍有子进程运行的窗格或标签页前确认</span>
            </label>

            <label class="toggle-field">
              <input type="checkbox" bind:checked={draft.general.show_status_bar} />
              <span>显示底部状态栏</span>
            </label>

            <label class="toggle-field">
              <input type="checkbox" bind:checked={draft.general.minimize_to_tray} />
              <span>关闭主窗口时常驻系统托盘（秒开）</span>
            </label>

            <div class="context-menu-card">
              <div class="context-menu-header">
                <span class="field-label">全局呼出快捷键（Quake 模式）</span>
                <span class="muted small-text">留空表示关闭</span>
              </div>
              <input
                type="text"
                class="control mono"
                bind:value={draft.general.global_hotkey}
                placeholder="例如 Alt+Space、Ctrl+Alt+Space、Ctrl+Shift+Space"
                autocomplete="off"
                spellcheck="false"
              />
              <div class="preset-row">
                {#each ['', 'Alt+Space', 'Ctrl+Alt+Space', 'Ctrl+Shift+Space', 'Alt+`'] as preset (preset || 'off')}
                  <button
                    type="button"
                    class={['btn', 'btn-compact', draft.general.global_hotkey === preset ? 'btn-primary' : 'btn-secondary']}
                    onclick={() => {
                      draft.general.global_hotkey = preset;
                    }}
                  >
                    {preset || '关闭'}
                  </button>
                {/each}
              </div>
              <div class="muted small-text">
                在任意应用中按下即可唤出或隐藏 zysecmd 到系统托盘（保存并应用后立即生效）
              </div>
            </div>

            <label class="field">
              <span class="field-label">后台命令通知阈值（秒，0 表示关闭通知）</span>
              <input
                type="number"
                class="control narrow"
                min="0"
                max="86400"
                step="1"
                bind:value={draft.general.notify_after_secs}
              />
            </label>

            <div class="context-menu-card">
              <div class="context-menu-header">
                <span class="field-label">开机自启动</span>
                {#if autostartLoading}
                  <span class="muted small-text">检查中...</span>
                {:else if autostart && !autostart.supported}
                  <span class="muted small-text">当前平台不支持</span>
                {:else if autostart?.platform}
                  <span class="muted small-text">{autostart.platform}</span>
                {/if}
              </div>
              <label class="toggle-field">
                <input
                  type="checkbox"
                  checked={autostart?.enabled ?? false}
                  disabled={autostartLoading || autostartBusy || !autostart?.supported}
                  onchange={(e) => void handleToggleAutostart(e)}
                />
                <span>开机时自动启动 zysecmd（无需管理员权限）</span>
              </label>
              <div class="muted small-text">
                开启「常驻系统托盘」时，开机自启动会静默驻留托盘
              </div>
              {#if autostart?.supported && autostart.location}
                <div class="context-menu-path muted mono" title={autostart.location}>
                  注册位置：{autostart.location}
                </div>
              {/if}
              {#if autostart?.supported && autostart.exePath}
                <div class="context-menu-path muted mono" title={autostart.exePath}>
                  程序路径：{autostart.exePath}
                </div>
              {/if}
              {#if autostartError}
                <div class="inline-error">{autostartError}</div>
              {:else if autostartSuccess}
                <div class="inline-success">{autostartSuccess}</div>
              {/if}
            </div>

            <div class="context-menu-card">
              <div class="context-menu-header">
                <span class="field-label">资源管理器右键菜单</span>
                {#if contextMenuLoading}
                  <span class="muted small-text">检查中...</span>
                {:else if contextMenu && !contextMenu.supported}
                  <span class="muted small-text">仅 Windows 支持</span>
                {/if}
              </div>
              <label class="toggle-field">
                <input
                  type="checkbox"
                  checked={contextMenu?.registered ?? false}
                  disabled={contextMenuLoading || contextMenuBusy || !contextMenu?.supported}
                  onchange={(e) => void handleToggleContextMenu(e)}
                />
                <span>在文件夹和背景右键菜单中添加「在此处打开 zysecmd」（无需管理员权限）</span>
              </label>
              {#if contextMenu?.supported && contextMenu.exePath}
                <div class="context-menu-path muted mono" title={contextMenu.exePath}>
                  程序路径：{contextMenu.exePath}
                </div>
              {/if}
              {#if contextMenuError}
                <div class="inline-error">{contextMenuError}</div>
              {:else if contextMenuSuccess}
                <div class="inline-success">{contextMenuSuccess}</div>
              {/if}
            </div>

            <div class="context-menu-card">
              <div class="context-menu-header">
                <span class="field-label">Clink 增强（cmd.exe）</span>
                <span class={['small-text', clinkDetected ? 'inline-success' : 'muted']}>
                  {#if clinkDetected === null}
                    检测中...
                  {:else if clinkDetected}
                    已检测到（自动启用精确退出码与命令捕获）
                  {:else}
                    未安装 Clink（内置兼容模式）
                  {/if}
                </span>
              </div>
              <div class="muted small-text">
                通过 CLINK_PATH 自动注入集成脚本，不会修改用户原有的 %LOCALAPPDATA%\clink 目录
              </div>
            </div>
          </div>
        {:else if activeTab === 'appearance'}
          <div class="section-group">
            <div class="field">
              <span class="field-label">主题配色</span>
              <div class="theme-grid">
                {#each themeOptions as entry (entry.theme.id)}
                  <div
                    class={['theme-card', draft.appearance.theme === entry.theme.id && 'selected']}
                  >
                    <button
                      type="button"
                      class="theme-select-btn"
                      onclick={() => {
                        draft.appearance.theme = entry.theme.id;
                      }}
                    >
                      <span
                        class="theme-swatch"
                        style="background: {entry.theme.background}; color: {entry.theme.foreground}; border-color: {entry.theme.cursor};"
                      >
                        <span style="color: {entry.theme.cursor}">&gt;</span>
                        <span style="color: {entry.theme.blue}">_</span>
                      </span>
                      <span class="theme-meta">
                        <span class="theme-name">{entry.theme.name}</span>
                        <span class="theme-sub">
                          {entry.isCustom ? '自定义' : entry.theme.isDark ? '深色' : '浅色'}
                        </span>
                      </span>
                    </button>
                    {#if entry.isCustom}
                      <button
                        type="button"
                        class="theme-delete-btn"
                        title="删除自定义主题"
                        aria-label="删除主题 {entry.theme.name}"
                        onclick={() => removeCustomTheme(entry.theme.id)}
                      >
                        ×
                      </button>
                    {/if}
                  </div>
                {/each}
              </div>
            </div>

            <div class="import-box">
              <div class="import-header">
                <span class="field-label">导入主题（Windows Terminal JSON / iTerm .itermcolors）</span>
                <div class="import-actions">
                  <select class="control compact" bind:value={importFormat}>
                    <option value="wt">Windows Terminal JSON</option>
                    <option value="iterm">iTerm plist XML</option>
                  </select>
                  <button
                    type="button"
                    class="btn btn-secondary btn-compact"
                    onclick={() => fileInputEl?.click()}
                  >
                    选择文件
                  </button>
                  <input
                    bind:this={fileInputEl}
                    type="file"
                    accept=".json,.itermcolors,.plist,.xml"
                    class="sr-file"
                    onchange={handleThemeFile}
                  />
                </div>
              </div>
              {#if importFormat === 'iterm'}
                <input
                  type="text"
                  class="control"
                  placeholder="主题名称（可选，默认 Imported iTerm Theme）"
                  bind:value={importName}
                />
              {/if}
              <textarea
                class="control mono-area"
                rows="3"
                placeholder={importFormat === 'wt'
                  ? '粘贴 Windows Terminal 配色 JSON...'
                  : '粘贴 .itermcolors plist XML 内容...'}
                bind:value={importText}
              ></textarea>
              <div class="import-footer">
                <button type="button" class="btn btn-secondary btn-compact" onclick={() => applyImportedTheme()}>
                  解析并导入
                </button>
                {#if importError}
                  <span class="inline-error">{importError}</span>
                {:else if importSuccess}
                  <span class="inline-success">{importSuccess}</span>
                {/if}
              </div>
            </div>

            <label class="field">
              <span class="field-label">字体族</span>
              <input type="text" class="control mono" bind:value={draft.appearance.font_family} />
            </label>

            <div class="field-row">
              <label class="field">
                <span class="field-label">字号 (8–36)</span>
                <input
                  type="number"
                  class="control"
                  min="8"
                  max="36"
                  step="0.5"
                  bind:value={draft.appearance.font_size}
                />
              </label>

              <label class="field">
                <span class="field-label">行高 (0.9–2.2)</span>
                <input
                  type="number"
                  class="control"
                  min="0.9"
                  max="2.2"
                  step="0.05"
                  bind:value={draft.appearance.line_height}
                />
              </label>

              <label class="field">
                <span class="field-label">光标样式</span>
                <select
                  class="control"
                  value={draft.appearance.cursor}
                  onchange={(e) => {
                    draft.appearance.cursor = (e.currentTarget as HTMLSelectElement)
                      .value as CursorStyle;
                  }}
                >
                  <option value="bar">竖线 (bar)</option>
                  <option value="block">方块 (block)</option>
                  <option value="underline">下划线 (underline)</option>
                </select>
              </label>
            </div>

            <label class="field">
              <span class="field-label">
                背景不透明度：{Math.round(draft.appearance.opacity * 100)}%
              </span>
              <input
                type="range"
                class="range-control"
                min="0.3"
                max="1.0"
                step="0.02"
                bind:value={draft.appearance.opacity}
              />
            </label>
          </div>
        {:else if activeTab === 'history'}
          <div class="section-group">
            <label class="toggle-field">
              <input type="checkbox" bind:checked={draft.history.capture_from_shell} />
              <span>记录来自 Shell 的命令历史</span>
            </label>

            <label class="toggle-field">
              <input type="checkbox" bind:checked={draft.history.ctrl_r_takeover} />
              <span>接管 Ctrl+R（关闭后交还给 Shell 原生历史搜索）</span>
            </label>

            <label class="toggle-field">
              <input type="checkbox" bind:checked={draft.history.ignore_leading_space} />
              <span>忽略以空格开头的命令</span>
            </label>

            <label class="field">
              <span class="field-label">隐私忽略正则（每行一条）</span>
              <textarea
                class="control mono-area"
                rows="4"
                bind:value={ignorePatternsText}
                placeholder="(?i)password="
              ></textarea>
            </label>

            <label class="field">
              <span class="field-label">命令流水保留天数 (1–3650)</span>
              <input
                type="number"
                class="control narrow"
                min="1"
                max="3650"
                step="1"
                bind:value={draft.history.retention_days}
              />
            </label>

            <div class="danger-zone">
              <span class="danger-hint">清空历史将删除全部命令记录与聚合频率数据，且无法恢复。</span>
              <div class="danger-actions">
                {#if confirmClearHistory}
                  <button
                    type="button"
                    class="btn btn-secondary btn-compact"
                    onclick={() => (confirmClearHistory = false)}
                  >
                    取消
                  </button>
                {/if}
                <button
                  type="button"
                  class={['btn', 'btn-compact', confirmClearHistory ? 'btn-danger' : 'btn-danger-outline']}
                  disabled={clearingHistory}
                  onclick={() => void handleClearHistoryClick()}
                >
                  {clearingHistory
                    ? '清空中...'
                    : confirmClearHistory
                      ? '确认清空全部历史'
                      : '清空全部历史'}
                </button>
              </div>
            </div>
          </div>
        {:else if activeTab === 'keybindings'}
          <div class="section-group">
            <div class="config-file-row">
              <span class="config-file-desc">可直接编辑本地 TOML 配置文件，保存后自动热重载。</span>
              <button
                type="button"
                class="btn btn-secondary btn-compact"
                onclick={() => void handleOpenConfigFile()}
              >
                打开 config.toml
              </button>
            </div>

            <div class="context-menu-card">
              <div class="context-menu-header">
                <span class="field-label">配置与数据备份（JSON）</span>
                <button
                  type="button"
                  class="btn btn-secondary btn-compact"
                  disabled={backupBusy}
                  onclick={() => void handleExportBackup()}
                >
                  导出备份 JSON
                </button>
              </div>
              <div class="muted small-text">
                包含：配置、主题、快捷键、收藏命令、收藏目录、启动布局、SSH 主机元数据。不包含命令历史与 SSH 私钥文件内容；导入时保留本机 Shell 路径。
              </div>
              <div class="backup-import-row">
                <select
                  class="control compact"
                  bind:value={backupMode}
                  disabled={backupBusy}
                  onchange={() => {
                    pendingReplaceJson = null;
                    pendingReplaceFileName = '';
                  }}
                >
                  <option value="merge">合并导入（保留现有项）</option>
                  <option value="replace">覆盖替换（保留上次会话）</option>
                </select>
                <button
                  type="button"
                  class="btn btn-secondary btn-compact"
                  disabled={backupBusy}
                  onclick={() => backupFileInputEl?.click()}
                >
                  选择备份文件导入
                </button>
                <input
                  bind:this={backupFileInputEl}
                  type="file"
                  accept=".json"
                  class="sr-file"
                  onchange={(e) => void handleBackupFile(e)}
                />
              </div>
              {#if pendingReplaceJson !== null}
                <div class="danger-zone">
                  <span class="danger-hint">
                    将使用「{pendingReplaceFileName}」覆盖当前收藏、布局与 SSH 主机列表（确认继续？）
                  </span>
                  <div class="danger-actions">
                    <button
                      type="button"
                      class="btn btn-secondary btn-compact"
                      disabled={backupBusy}
                      onclick={() => {
                        pendingReplaceJson = null;
                        pendingReplaceFileName = '';
                      }}
                    >
                      取消
                    </button>
                    <button
                      type="button"
                      class="btn btn-danger btn-compact"
                      disabled={backupBusy}
                      onclick={() =>
                        pendingReplaceJson !== null &&
                        void executeBackupImport(pendingReplaceJson, 'replace')}
                    >
                      确认覆盖导入
                    </button>
                  </div>
                </div>
              {/if}
              {#if backupError}
                <div class="inline-error">{backupError}</div>
              {:else if backupSuccess}
                <div class="inline-success">{backupSuccess}</div>
              {/if}
            </div>

            <div class="kv-editor">
              <span class="field-label">新增 / 覆盖快捷键绑定</span>
              <div class="kv-add-row">
                <input
                  type="text"
                  class="control mono"
                  placeholder="快捷键，如 ctrl+shift+k"
                  bind:value={newBindCombo}
                />
                <input
                  type="text"
                  class="control mono"
                  placeholder="动作 ID，留空表示解绑"
                  bind:value={newBindAction}
                />
                <button type="button" class="btn btn-secondary btn-compact" onclick={addCustomOverride}>
                  添加
                </button>
              </div>
              {#if overrideEntries.length > 0}
                <div class="override-list">
                  {#each overrideEntries as [combo, action] (combo)}
                    <div class="override-chip">
                      <span class="mono">{combo}</span>
                      <span class="chip-arrow">→</span>
                      <span class="mono muted">{action || '(解绑)'}</span>
                      <button
                        type="button"
                        class="chip-del"
                        aria-label="删除覆盖 {combo}"
                        onclick={() => removeOverride(combo)}
                      >
                        ×
                      </button>
                    </div>
                  {/each}
                </div>
              {/if}
            </div>

            <div class="bindings-table">
              <div class="bindings-head">
                <span>动作 ID</span>
                <span>默认快捷键</span>
                <span>自定义覆盖</span>
              </div>
              {#each actionRows as row (row.action)}
                <div class="bindings-row">
                  <span class="mono action-cell">{row.action}</span>
                  <span class={['mono', 'default-cell', row.unbound && 'unbound']}>
                    {row.defaultCombo}
                  </span>
                  <input
                    type="text"
                    class="control mono compact"
                    value={row.overrideCombo}
                    placeholder="保持默认"
                    onchange={(e) =>
                      setActionOverride(
                        row.action,
                        row.defaultCombo,
                        (e.currentTarget as HTMLInputElement).value,
                      )}
                  />
                </div>
              {/each}
            </div>
          </div>
        {/if}
      </div>
    </div>

    <footer class="settings-footer">
      <div class="footer-status">
        {#if errorMsg}
          <span class="inline-error">{errorMsg}</span>
        {:else if externalChanged}
          <span class="inline-error">检测到外部 config.toml 已变更，保存时将自动合并</span>
          <button
            type="button"
            class="btn btn-secondary btn-compact"
            onclick={reloadExternalConfig}
          >
            重新加载外部配置
          </button>
        {:else if infoMsg}
          <span class="inline-success">{infoMsg}</span>
        {/if}
      </div>
      <div class="footer-actions">
        <button type="button" class="btn btn-secondary" onclick={onClose}>
          关闭
        </button>
        <button
          type="button"
          class="btn btn-primary"
          disabled={saving}
          onclick={() => void handleSave()}
        >
          {saving ? '保存中...' : '保存并应用'}
        </button>
      </div>
    </footer>
  </div>
</div>

<style>
  .settings-backdrop {
    position: fixed;
    inset: 0;
    z-index: 1800;
    display: flex;
    align-items: center;
    justify-content: center;
    background-color: rgba(2, 6, 23, 0.65);
    backdrop-filter: blur(2px);
  }

  .settings-modal {
    width: min(760px, calc(100vw - 32px));
    height: min(600px, calc(100vh - 48px));
    display: flex;
    flex-direction: column;
    overflow: hidden;
    background-color: var(--bg-elevated);
    border: 1px solid var(--border);
    border-radius: 10px;
    box-shadow: 0 24px 60px rgba(2, 6, 23, 0.62);
    outline: none;
  }

  .settings-header {
    display: flex;
    align-items: center;
    justify-content: space-between;
    padding: 12px 16px;
    background-color: var(--bg-chrome);
    border-bottom: 1px solid var(--border);
    flex-shrink: 0;
  }

  .header-left {
    display: flex;
    align-items: baseline;
    gap: 10px;
  }

  .settings-title {
    margin: 0;
    font-size: 15px;
    font-weight: 600;
    color: var(--fg);
  }

  .header-hint {
    font-family: var(--font-mono);
    font-size: 11px;
    color: var(--fg-muted);
  }

  .close-btn {
    width: 28px;
    height: 28px;
    border: none;
    border-radius: 5px;
    background: transparent;
    color: var(--fg-muted);
    font-size: 18px;
    line-height: 1;
    cursor: pointer;
  }

  .close-btn:hover {
    background-color: rgba(148, 163, 184, 0.16);
    color: var(--fg);
  }

  .settings-body {
    flex: 1 1 auto;
    min-height: 0;
    display: flex;
    overflow: hidden;
  }

  .settings-nav {
    width: 148px;
    flex: 0 0 148px;
    display: flex;
    flex-direction: column;
    gap: 4px;
    padding: 12px 8px;
    background-color: var(--bg-chrome);
    border-right: 1px solid var(--border-subtle);
  }

  .nav-item {
    width: 100%;
    text-align: left;
    padding: 8px 10px;
    border: 1px solid transparent;
    border-radius: 6px;
    background: transparent;
    color: var(--fg-muted);
    font-size: 13px;
    cursor: pointer;
    transition: background-color 100ms ease, color 100ms ease;
  }

  .nav-item:hover {
    background-color: rgba(148, 163, 184, 0.12);
    color: var(--fg);
  }

  .nav-item.active {
    background-color: rgba(45, 212, 191, 0.14);
    border-color: rgba(45, 212, 191, 0.35);
    color: var(--accent);
    font-weight: 500;
  }

  .settings-panel {
    flex: 1 1 auto;
    min-width: 0;
    overflow-y: auto;
    padding: 16px 20px;
    background-color: var(--bg);
  }

  .section-group {
    display: flex;
    flex-direction: column;
    gap: 14px;
  }

  .field {
    display: flex;
    flex-direction: column;
    gap: 6px;
  }

  .field-row {
    display: grid;
    grid-template-columns: repeat(3, minmax(0, 1fr));
    gap: 10px;
  }

  .field-label {
    font-size: 12.5px;
    color: var(--fg-muted);
  }

  .toggle-field {
    display: flex;
    align-items: center;
    gap: 8px;
    font-size: 13px;
    color: var(--fg);
    cursor: pointer;
  }

  .control {
    padding: 6px 9px;
    border: 1px solid var(--border);
    border-radius: 5px;
    background-color: var(--bg-elevated);
    color: var(--fg);
    font-size: 13px;
    outline: none;
  }

  .control:focus {
    border-color: var(--accent);
  }

  .control.narrow {
    max-width: 180px;
  }

  .control.compact {
    padding: 4px 7px;
    font-size: 12px;
  }

  .mono {
    font-family: var(--font-mono);
  }

  .mono-area {
    font-family: var(--font-mono);
    font-size: 12px;
    resize: vertical;
  }

  .range-control {
    accent-color: var(--accent);
    cursor: pointer;
  }

  .theme-grid {
    display: grid;
    grid-template-columns: repeat(2, minmax(0, 1fr));
    gap: 8px;
  }

  .theme-card {
    position: relative;
    display: flex;
    align-items: stretch;
    border: 1px solid var(--border);
    border-radius: 6px;
    background-color: var(--bg-elevated);
    overflow: hidden;
  }

  .theme-card.selected {
    border-color: var(--accent);
    box-shadow: 0 0 0 1px var(--accent);
  }

  .theme-select-btn {
    flex: 1 1 auto;
    display: flex;
    align-items: center;
    gap: 10px;
    padding: 8px 10px;
    border: none;
    background: transparent;
    color: var(--fg);
    text-align: left;
    cursor: pointer;
  }

  .theme-swatch {
    width: 36px;
    height: 28px;
    flex: 0 0 36px;
    display: inline-flex;
    align-items: center;
    justify-content: center;
    border: 1px solid;
    border-radius: 4px;
    font-family: var(--font-mono);
    font-size: 12px;
    font-weight: 700;
  }

  .theme-meta {
    display: flex;
    flex-direction: column;
    min-width: 0;
  }

  .theme-name {
    font-size: 12.5px;
    font-weight: 500;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  .theme-sub {
    font-size: 11px;
    color: var(--fg-muted);
  }

  .theme-delete-btn {
    width: 26px;
    border: none;
    border-left: 1px solid var(--border-subtle);
    background: transparent;
    color: var(--fg-muted);
    cursor: pointer;
  }

  .theme-delete-btn:hover {
    color: var(--danger);
    background-color: rgba(239, 68, 68, 0.12);
  }

  .import-box {
    display: flex;
    flex-direction: column;
    gap: 8px;
    padding: 10px;
    border: 1px dashed var(--border);
    border-radius: 6px;
    background-color: var(--bg-chrome);
  }

  .import-header,
  .import-actions,
  .import-footer {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 8px;
    flex-wrap: wrap;
  }

  .import-footer {
    justify-content: flex-start;
  }

  .sr-file {
    display: none;
  }

  .danger-zone {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 12px;
    padding: 10px 12px;
    border: 1px solid rgba(239, 68, 68, 0.35);
    border-radius: 6px;
    background-color: rgba(239, 68, 68, 0.08);
  }

  .danger-hint {
    font-size: 12px;
    color: var(--fg-muted);
  }

  .danger-actions {
    display: flex;
    gap: 6px;
    flex-shrink: 0;
  }

  .config-file-row {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 12px;
    padding: 10px 12px;
    border: 1px solid var(--border);
    border-radius: 6px;
    background-color: var(--bg-chrome);
  }

  .config-file-desc {
    font-size: 12.5px;
    color: var(--fg-muted);
  }

  .context-menu-card {
    display: flex;
    flex-direction: column;
    gap: 8px;
    padding: 10px 12px;
    border: 1px solid var(--border);
    border-radius: 6px;
    background-color: var(--bg-chrome);
  }

  .context-menu-header {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 8px;
  }

  .preset-row {
    display: flex;
    flex-wrap: wrap;
    gap: 6px;
  }

  .backup-import-row {
    display: flex;
    align-items: center;
    flex-wrap: wrap;
    gap: 8px;
  }

  .small-text {
    font-size: 11.5px;
  }

  .context-menu-path {
    font-size: 11.5px;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  .kv-editor {
    display: flex;
    flex-direction: column;
    gap: 8px;
  }

  .kv-add-row {
    display: grid;
    grid-template-columns: 1fr 1fr auto;
    gap: 6px;
  }

  .override-list {
    display: flex;
    flex-wrap: wrap;
    gap: 6px;
  }

  .override-chip {
    display: inline-flex;
    align-items: center;
    gap: 5px;
    padding: 2px 7px;
    border: 1px solid var(--border);
    border-radius: 999px;
    background-color: var(--bg-elevated);
    font-size: 11.5px;
  }

  .chip-arrow,
  .muted {
    color: var(--fg-muted);
  }

  .chip-del {
    border: none;
    background: transparent;
    color: var(--fg-muted);
    cursor: pointer;
    padding: 0 2px;
  }

  .chip-del:hover {
    color: var(--danger);
  }

  .bindings-table {
    border: 1px solid var(--border);
    border-radius: 6px;
    overflow: hidden;
  }

  .bindings-head,
  .bindings-row {
    display: grid;
    grid-template-columns: 1.2fr 1fr 1.1fr;
    gap: 8px;
    align-items: center;
    padding: 6px 10px;
  }

  .bindings-head {
    background-color: var(--bg-chrome);
    border-bottom: 1px solid var(--border);
    font-size: 11.5px;
    color: var(--fg-muted);
  }

  .bindings-row {
    border-bottom: 1px solid var(--border-subtle);
    font-size: 12px;
  }

  .bindings-row:last-child {
    border-bottom: none;
  }

  .action-cell {
    color: var(--fg);
  }

  .default-cell {
    color: var(--fg-muted);
  }

  .default-cell.unbound {
    text-decoration: line-through;
    opacity: 0.6;
  }

  .settings-footer {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 12px;
    padding: 10px 16px;
    background-color: var(--bg-chrome);
    border-top: 1px solid var(--border);
    flex-shrink: 0;
  }

  .footer-status {
    min-width: 0;
    font-size: 12px;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  .footer-actions {
    display: flex;
    align-items: center;
    gap: 8px;
    flex-shrink: 0;
  }

  .inline-error {
    font-size: 12px;
    color: var(--danger);
  }

  .inline-success {
    font-size: 12px;
    color: var(--accent);
  }

  .btn {
    padding: 6px 14px;
    border: 1px solid transparent;
    border-radius: 5px;
    font-size: 12.5px;
    font-weight: 500;
    cursor: pointer;
    transition: background-color 120ms ease, border-color 120ms ease;
  }

  .btn:disabled {
    opacity: 0.6;
    cursor: default;
  }

  .btn-compact {
    padding: 4px 10px;
    font-size: 12px;
  }

  .btn-secondary {
    background-color: transparent;
    border-color: var(--border);
    color: var(--fg);
  }

  .btn-secondary:hover:not(:disabled) {
    background-color: rgba(148, 163, 184, 0.14);
  }

  .btn-primary {
    background-color: var(--accent);
    color: var(--accent-fg, #0b1220);
  }

  .btn-primary:hover:not(:disabled) {
    filter: brightness(1.08);
  }

  .btn-danger {
    background-color: var(--danger);
    color: #fff;
  }

  .btn-danger-outline {
    background-color: transparent;
    border-color: rgba(239, 68, 68, 0.6);
    color: var(--danger);
  }

  .btn-danger-outline:hover:not(:disabled) {
    background-color: rgba(239, 68, 68, 0.14);
  }
</style>
