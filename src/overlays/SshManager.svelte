<script lang="ts">
  import { onDestroy, onMount, tick } from 'svelte';
  import {
    onSshHostsChanged,
    sshHostDelete,
    sshHostUpsert,
    sshListAll,
    sshUploadKey,
    type SshConfigEntry,
    type SshConnectTarget,
    type SshHost,
    type SshOverview,
  } from '../ipc';
  import { formatRelativeTime } from './format';

  type ViewMode = 'list' | 'edit';

  interface Props {
    onClose: () => void;
    onConnect: (label: string, target: SshConnectTarget) => void;
  }

  let { onClose, onConnect }: Props = $props();

  let overview = $state<SshOverview>({
    saved: [],
    configHosts: [],
    sshKeys: [],
    sshAvailable: true,
    sshPath: null,
    configPath: null,
  });
  let loading = $state(false);
  let saving = $state(false);
  let errorMsg = $state<string | null>(null);
  let formError = $state<string | null>(null);

  let mode = $state<ViewMode>('list');
  let query = $state('');
  let selectedGroup = $state<string>('__all__');
  let confirmDeleteId = $state<number | null>(null);

  let formId = $state<number | null>(null);
  let formName = $state('');
  let formHost = $state('');
  let formPort = $state<number | null>(22);
  let formUser = $state('');
  let formGroupName = $state('');
  let formTags = $state('');
  let formIdentityFile = $state('');
  let formProxyJump = $state('');
  let formExtraArgs = $state('');
  let formNotes = $state('');
  let formSortOrder = $state<number | null>(0);
  let formPassword = $state('');
  let formHasPassword = $state(false);
  let formClearPassword = $state(false);
  let showPassword = $state(false);

  let uploadingKey = $state(false);
  let showExistingKeys = $state(false);
  let showPasteKey = $state(false);
  let pasteKeyFileName = $state('');
  let pasteKeyContent = $state('');
  let keyNotice = $state<{ tone: 'ok' | 'warn'; text: string } | null>(null);
  let pendingKeyConflict = $state<{
    fileName: string;
    suggestedName: string;
    content: string;
  } | null>(null);

  let searchInputEl = $state<HTMLInputElement | undefined>();
  let formNameInputEl = $state<HTMLInputElement | undefined>();
  let keyFileInputEl = $state<HTMLInputElement | undefined>();
  let destroyed = false;
  let unlistenChanged: (() => void) | null = null;
  let loadSeq = 0;
  let savedVersion = 0;

  let groupNames = $derived.by(() => {
    const set = new Set<string>();
    for (const host of overview.saved) {
      const g = host.groupName?.trim();
      if (g) set.add(g);
    }
    return Array.from(set).sort((a, b) => a.localeCompare(b));
  });

  $effect(() => {
    if (
      selectedGroup !== '__all__' &&
      selectedGroup !== '__config__' &&
      !groupNames.includes(selectedGroup)
    ) {
      selectedGroup = '__all__';
    }
  });

  function parseQuickTarget(raw: string): { host: string; port: number | null; user: string | null } | null {
    const trimmed = raw.trim();
    if (!trimmed || /\s/.test(trimmed) || trimmed.startsWith('-')) return null;

    let user: string | null = null;
    let hostPort = trimmed;
    const atIdx = trimmed.lastIndexOf('@');
    if (atIdx >= 0) {
      user = trimmed.slice(0, atIdx).trim();
      hostPort = trimmed.slice(atIdx + 1).trim();
      if (!user || user.startsWith('-') || !hostPort) return null;
    }

    let host = hostPort;
    let port: number | null = null;
    if (hostPort.startsWith('[')) {
      const endBracket = hostPort.indexOf(']');
      if (endBracket < 0) return null;
      host = hostPort.slice(1, endBracket);
      const rest = hostPort.slice(endBracket + 1);
      if (rest.startsWith(':')) {
        const portNum = Number(rest.slice(1));
        if (!Number.isInteger(portNum) || portNum < 1 || portNum > 65535) return null;
        port = portNum;
      } else if (rest.length > 0) {
        return null;
      }
    } else {
      const colonIdx = hostPort.lastIndexOf(':');
      if (colonIdx > 0 && hostPort.indexOf(':') === colonIdx) {
        host = hostPort.slice(0, colonIdx);
        const portNum = Number(hostPort.slice(colonIdx + 1));
        if (!Number.isInteger(portNum) || portNum < 1 || portNum > 65535) return null;
        port = portNum;
      }
    }

    if (
      !host ||
      host.startsWith('-') ||
      (!host.includes('.') && !host.includes(':') && !user && port === null && host !== 'localhost')
    ) {
      return null;
    }
    return { host, port, user };
  }

  let quickTarget = $derived(parseQuickTarget(query));

  let filteredSaved = $derived.by(() => {
    if (selectedGroup === '__config__') return [];
    const q = query.trim().toLowerCase();
    return overview.saved.filter((item) => {
      if (selectedGroup !== '__all__' && (item.groupName?.trim() || '') !== selectedGroup) {
        return false;
      }
      if (!q) return true;
      const hay = [
        item.name,
        item.host,
        item.user ?? '',
        item.groupName ?? '',
        item.tags ?? '',
        item.notes ?? '',
        item.proxyJump ?? '',
      ]
        .join('\n')
        .toLowerCase();
      return hay.includes(q);
    });
  });

  let filteredConfig = $derived.by(() => {
    if (selectedGroup !== '__all__' && selectedGroup !== '__config__') return [];
    const q = query.trim().toLowerCase();
    return overview.configHosts.filter((entry) => {
      if (!q) return true;
      const hay = [
        entry.alias,
        entry.hostName ?? '',
        entry.user ?? '',
        entry.proxyJump ?? '',
        entry.sourceFile,
      ]
        .join('\n')
        .toLowerCase();
      return hay.includes(q);
    });
  });

  export function handleEscape(): boolean {
    if (confirmDeleteId !== null) {
      confirmDeleteId = null;
      return true;
    }
    if (pendingKeyConflict !== null) {
      pendingKeyConflict = null;
      return true;
    }
    if (showPasteKey) {
      showPasteKey = false;
      pasteKeyContent = '';
      return true;
    }
    if (mode === 'edit') {
      void backToList();
      return true;
    }
    return false;
  }

  function resetSensitiveFormState() {
    formPassword = '';
    formClearPassword = false;
    showPassword = false;
    showExistingKeys = false;
    showPasteKey = false;
    pasteKeyFileName = '';
    pasteKeyContent = '';
    keyNotice = null;
    pendingKeyConflict = null;
    uploadingKey = false;
  }

  function addKeyToOverview(keyPath: string) {
    if (!overview.sshKeys.includes(keyPath)) {
      overview = {
        ...overview,
        sshKeys: [...overview.sshKeys, keyPath].sort((a, b) => a.localeCompare(b)),
      };
    }
  }

  function sanitizeDefaultKeyName(raw: string): string {
    const base = raw.trim().replace(/^.*[\\/]/, '');
    const cleaned = base.replace(/[^A-Za-z0-9._-]/g, '_').replace(/^[.-]+/, '');
    return cleaned || 'uploaded_key.pem';
  }

  async function submitKeyUpload(fileName: string, content: string, overwrite: boolean) {
    if (uploadingKey) return;
    formError = null;
    keyNotice = null;
    uploadingKey = true;
    try {
      const res = await sshUploadKey(fileName, content, overwrite);
      if (destroyed) return;
      if (res.status === 'exists') {
        pendingKeyConflict = {
          fileName: res.fileName,
          suggestedName: res.suggestedName ?? `${res.fileName}_2`,
          content,
        };
        return;
      }
      pendingKeyConflict = null;
      showPasteKey = false;
      pasteKeyFileName = '';
      pasteKeyContent = '';
      formIdentityFile = res.path;
      addKeyToOverview(res.path);
      if (res.permissionWarning) {
        keyNotice = {
          tone: 'warn',
          text: `已保存到 ${res.path}（${res.permissionWarning}）`,
        };
      } else {
        keyNotice = {
          tone: 'ok',
          text: `已保存到 ${res.path}（权限已自动加固），并填入私钥路径`,
        };
      }
    } catch (err) {
      if (!destroyed) {
        formError = err instanceof Error ? err.message : String(err);
      }
    } finally {
      if (!destroyed) uploadingKey = false;
    }
  }

  async function handleKeyFileSelected(e: Event) {
    const input = e.currentTarget as HTMLInputElement;
    const file = input.files?.[0];
    input.value = '';
    if (!file) return;
    formError = null;
    keyNotice = null;
    if (file.size > 128 * 1024) {
      formError = '私钥文件过大（最大支持 128 KB）';
      return;
    }
    try {
      const content = await file.text();
      if (destroyed) return;
      const name = sanitizeDefaultKeyName(file.name);
      await submitKeyUpload(name, content, false);
    } catch (err) {
      if (!destroyed) {
        formError = err instanceof Error ? err.message : String(err);
      }
    }
  }

  async function handleSavePastedKey() {
    const name = pasteKeyFileName.trim();
    if (!name) {
      formError = '请填写保存到 ~/.ssh/ 的密钥文件名（例如 prod.pem）';
      return;
    }
    if (!pasteKeyContent.trim()) {
      formError = '请粘贴私钥内容';
      return;
    }
    await submitKeyUpload(name, pasteKeyContent, false);
  }

  function formatEndpoint(user: string | null, host: string | null, port: number | null): string {
    const u = user?.trim() ? `${user.trim()}@` : '';
    const h = host?.trim() || '?';
    const p = port && port !== 22 ? `:${port}` : '';
    return `${u}${h}${p}`;
  }

  async function loadOverview() {
    const seq = ++loadSeq;
    const versionAtStart = savedVersion;
    loading = true;
    errorMsg = null;
    try {
      const next = await sshListAll();
      if (!destroyed && seq === loadSeq) {
        overview =
          savedVersion === versionAtStart
            ? next
            : { ...next, saved: overview.saved };
      }
    } catch (err) {
      if (!destroyed && seq === loadSeq) {
        errorMsg = err instanceof Error ? err.message : String(err);
      }
    } finally {
      if (!destroyed && seq === loadSeq) {
        loading = false;
      }
    }
  }

  async function backToList() {
    mode = 'list';
    formError = null;
    confirmDeleteId = null;
    resetSensitiveFormState();
    await tick();
    if (!destroyed) {
      searchInputEl?.focus();
    }
  }

  async function openNewForm(prefill?: { host?: string; port?: number | null; user?: string | null }) {
    formId = null;
    formName = prefill?.host ?? '';
    formHost = prefill?.host ?? '';
    formPort = prefill?.port ?? 22;
    formUser = prefill?.user ?? '';
    formGroupName = selectedGroup !== '__all__' && selectedGroup !== '__config__' ? selectedGroup : '';
    formTags = '';
    formIdentityFile = '';
    formProxyJump = '';
    formExtraArgs = '';
    formNotes = '';
    formSortOrder = 0;
    formHasPassword = false;
    resetSensitiveFormState();
    formError = null;
    confirmDeleteId = null;
    mode = 'edit';
    await tick();
    if (!destroyed) formNameInputEl?.focus();
  }

  async function openEditForm(item: SshHost) {
    formId = item.id;
    formName = item.name;
    formHost = item.host;
    formPort = item.port;
    formUser = item.user ?? '';
    formGroupName = item.groupName ?? '';
    formTags = item.tags ?? '';
    formIdentityFile = item.identityFile ?? '';
    formProxyJump = item.proxyJump ?? '';
    formExtraArgs = item.extraArgs ?? '';
    formNotes = item.notes ?? '';
    formSortOrder = item.sortOrder;
    formHasPassword = Boolean(item.hasPassword);
    resetSensitiveFormState();
    formError = null;
    confirmDeleteId = null;
    mode = 'edit';
    await tick();
    if (!destroyed) formNameInputEl?.focus();
  }

  async function importFromConfig(entry: SshConfigEntry) {
    formId = null;
    formName = entry.alias;
    formHost = entry.hostName || entry.alias;
    formPort = entry.port ?? 22;
    formUser = entry.user ?? '';
    formGroupName = '';
    formTags = '';
    formIdentityFile = entry.identityFile ?? '';
    formProxyJump = entry.proxyJump ?? '';
    formExtraArgs = '';
    formNotes = `从 ${entry.sourceFile} 导入`;
    formSortOrder = 0;
    formHasPassword = false;
    resetSensitiveFormState();
    formError = null;
    confirmDeleteId = null;
    mode = 'edit';
    await tick();
    if (!destroyed) formNameInputEl?.focus();
  }

  async function saveHost() {
    if (saving) return;
    formError = null;
    const name = formName.trim();
    const host = formHost.trim();
    if (!name) {
      formError = '名称不能为空';
      return;
    }
    if (!host) {
      formError = '主机地址不能为空';
      return;
    }
    const port = formPort === null ? 22 : Number(formPort);
    if (!Number.isInteger(port) || port < 1 || port > 65535) {
      formError = '端口必须在 1–65535 之间';
      return;
    }
    const sortOrder =
      formSortOrder === null || !Number.isFinite(Number(formSortOrder))
        ? 0
        : Math.trunc(Number(formSortOrder));

    saving = true;
    try {
      const saved = await sshHostUpsert(
        {
          id: formId,
          name,
          host,
          port,
          user: formUser.trim() || null,
          identityFile: formIdentityFile.trim() || null,
          proxyJump: formProxyJump.trim() || null,
          extraArgs: formExtraArgs.trim() || null,
          groupName: formGroupName.trim() || null,
          tags: formTags.trim() || null,
          notes: formNotes.trim() || null,
          lastConnectedAt: null,
          sortOrder,
          hasPassword: formHasPassword,
        },
        {
          password: !formClearPassword && formPassword.length > 0 ? formPassword : null,
          clearPassword: formClearPassword,
        },
      );
      if (!destroyed) {
        savedVersion += 1;
        const idx = overview.saved.findIndex((h) => h.id === saved.id);
        const nextSaved =
          idx >= 0
            ? overview.saved.map((h) => (h.id === saved.id ? saved : h))
            : [...overview.saved, saved];
        overview = { ...overview, saved: nextSaved };
        await backToList();
      }
    } catch (err) {
      if (!destroyed) {
        formError = err instanceof Error ? err.message : String(err);
      }
    } finally {
      if (!destroyed) saving = false;
    }
  }

  async function deleteHost(id: number) {
    errorMsg = null;
    try {
      await sshHostDelete(id);
      if (destroyed) return;
      savedVersion += 1;
      overview = {
        ...overview,
        saved: overview.saved.filter((h) => h.id !== id),
      };
      confirmDeleteId = null;
    } catch (err) {
      if (!destroyed) {
        errorMsg = err instanceof Error ? err.message : String(err);
      }
    }
  }

  function handleListKeyDown(e: KeyboardEvent) {
    if (e.key === 'Escape') {
      e.preventDefault();
      e.stopPropagation();
      if (!handleEscape()) {
        onClose();
      }
    } else if (e.key === 'Enter' && quickTarget && overview.sshAvailable) {
      e.preventDefault();
      const label = quickTarget.user ? `${quickTarget.user}@${quickTarget.host}` : quickTarget.host;
      onConnect(label, {
        kind: 'quick',
        host: quickTarget.host,
        port: quickTarget.port,
        user: quickTarget.user,
      });
    }
  }

  function handleFormKeyDown(e: KeyboardEvent) {
    if (e.key === 'Escape') {
      e.preventDefault();
      e.stopPropagation();
      if (!handleEscape()) onClose();
    } else if (e.key === 'Enter' && (e.ctrlKey || e.metaKey)) {
      e.preventDefault();
      void saveHost();
    }
  }

  onMount(() => {
    searchInputEl?.focus();
    void loadOverview();
    void onSshHostsChanged((items) => {
      if (!destroyed) {
        savedVersion += 1;
        overview = { ...overview, saved: items };
      }
    })
      .then((unlisten) => {
        if (destroyed) {
          unlisten();
        } else {
          unlistenChanged = unlisten;
        }
      })
      .catch(() => {});
  });

  onDestroy(() => {
    destroyed = true;
    resetSensitiveFormState();
    unlistenChanged?.();
    unlistenChanged = null;
  });
</script>

<div
  class="overlay-backdrop"
  role="presentation"
  onclick={(e) => {
    if (e.target === e.currentTarget) onClose();
  }}
>
  <div class="overlay-card" role="dialog" aria-modal="true" aria-label="SSH 主机管理">
    {#if mode === 'list'}
      <div class="overlay-header">
        <span class="overlay-badge">Ctrl+Shift+S</span>
        <input
          type="text"
          class="overlay-input"
          placeholder="搜索主机或输入 user@host[:port] 快速连接..."
          bind:this={searchInputEl}
          bind:value={query}
          onkeydown={handleListKeyDown}
          aria-label="搜索或快速连接 SSH 主机"
          autocomplete="off"
          spellcheck="false"
        />
        <button type="button" class="action-pill" onclick={() => void openNewForm()}>
          + 添加主机
        </button>
        <button type="button" class="close-btn" aria-label="关闭 SSH 主机管理" onclick={onClose}>
          ×
        </button>
      </div>

      {#if !overview.sshAvailable}
        <div class="overlay-warn" role="alert">
          未检测到 OpenSSH (ssh) 客户端，请先安装或将 ssh 加入 PATH。
        </div>
      {/if}

      {#if errorMsg}
        <div class="overlay-error" role="alert">{errorMsg}</div>
      {/if}

      <div class="group-strip" role="tablist" aria-label="SSH 分组筛选">
        <button
          type="button"
          class={['group-chip', selectedGroup === '__all__' && 'active']}
          onclick={() => (selectedGroup = '__all__')}
        >
          全部
        </button>
        {#each groupNames as group (group)}
          <button
            type="button"
            class={['group-chip', selectedGroup === group && 'active']}
            onclick={() => (selectedGroup = group)}
          >
            {group}
          </button>
        {/each}
        <button
          type="button"
          class={['group-chip', selectedGroup === '__config__' && 'active']}
          onclick={() => (selectedGroup = '__config__')}
        >
          SSH Config ({overview.configHosts.length})
        </button>
      </div>

      <div class="overlay-list">
        {#if quickTarget}
          <div class="quick-connect-row">
            <div class="row-main">
              <div class="row-title">
                快速连接：{formatEndpoint(quickTarget.user, quickTarget.host, quickTarget.port)}
              </div>
              <div class="row-sub">按 Enter 直接连接，或保存为常用主机</div>
            </div>
            <div class="row-actions">
              <button
                type="button"
                class="row-btn"
                onclick={() => void openNewForm(quickTarget)}
              >
                保存
              </button>
              <button
                type="button"
                class="row-btn primary"
                disabled={!overview.sshAvailable}
                onclick={() =>
                  onConnect(
                    quickTarget.user ? `${quickTarget.user}@${quickTarget.host}` : quickTarget.host,
                    {
                      kind: 'quick',
                      host: quickTarget.host,
                      port: quickTarget.port,
                      user: quickTarget.user,
                    },
                  )}
              >
                连接
              </button>
            </div>
          </div>
        {/if}

        {#if loading && overview.saved.length === 0 && overview.configHosts.length === 0}
          <div class="empty-state">加载中...</div>
        {:else if filteredSaved.length === 0 && filteredConfig.length === 0 && !quickTarget}
          <div class="empty-state">
            暂无匹配的 SSH 主机，点击右上角「+ 添加主机」或在搜索框输入 user@host 快速连接
          </div>
        {/if}

        {#if filteredSaved.length > 0}
          <div class="section-title">已保存主机 ({filteredSaved.length})</div>
          {#each filteredSaved as host (host.id ?? host.name)}
            <div class="host-row">
              <div class="row-main">
                <div class="row-title-line">
                  <span class="row-title">{host.name}</span>
                  {#if host.groupName}
                    <span class="meta-chip group-badge">{host.groupName}</span>
                  {/if}
                  {#if host.identityFile}
                    <span class="meta-chip key-badge" title={host.identityFile}>密钥</span>
                  {/if}
                  {#if host.hasPassword}
                    <span class="meta-chip pw-badge" title="已加密保存密码（系统凭据管理器）">密码</span>
                  {/if}
                  {#if host.proxyJump}
                    <span class="meta-chip jump-badge">跳板: {host.proxyJump}</span>
                  {/if}
                </div>
                <div class="row-sub mono">
                  {formatEndpoint(host.user, host.host, host.port)}
                  {#if host.lastConnectedAt}
                    <span class="row-time">· 上次 {formatRelativeTime(host.lastConnectedAt)}</span>
                  {/if}
                </div>
              </div>
              <div class="row-actions">
                <button
                  type="button"
                  class="row-btn primary"
                  disabled={!overview.sshAvailable || host.id === null}
                  onclick={() =>
                    host.id !== null &&
                    onConnect(host.name, { kind: 'saved', id: host.id })}
                >
                  连接
                </button>
                <button type="button" class="row-btn" onclick={() => void openEditForm(host)}>
                  编辑
                </button>
                {#if host.id !== null}
                  {#if confirmDeleteId === host.id}
                    <button
                      type="button"
                      class="row-btn danger"
                      onclick={() => host.id !== null && void deleteHost(host.id)}
                    >
                      确认
                    </button>
                  {:else}
                    <button
                      type="button"
                      class="row-btn"
                      onclick={() => (confirmDeleteId = host.id)}
                    >
                      删除
                    </button>
                  {/if}
                {/if}
              </div>
            </div>
          {/each}
        {/if}

        {#if filteredConfig.length > 0}
          <div class="section-title">
            来自 ~/.ssh/config ({filteredConfig.length})
          </div>
          {#each filteredConfig as entry (entry.alias)}
            <div class="host-row">
              <div class="row-main">
                <div class="row-title-line">
                  <span class="row-title">{entry.alias}</span>
                  <span class="meta-chip config-badge">{entry.sourceFile}</span>
                  {#if entry.proxyJump}
                    <span class="meta-chip jump-badge">跳板: {entry.proxyJump}</span>
                  {/if}
                </div>
                <div class="row-sub mono">
                  {formatEndpoint(entry.user, entry.hostName ?? entry.alias, entry.port)}
                </div>
              </div>
              <div class="row-actions">
                <button
                  type="button"
                  class="row-btn primary"
                  disabled={!overview.sshAvailable}
                  onclick={() =>
                    onConnect(entry.alias, { kind: 'configAlias', alias: entry.alias })}
                >
                  连接
                </button>
                <button type="button" class="row-btn" onclick={() => void importFromConfig(entry)}>
                  导入保存
                </button>
              </div>
            </div>
          {/each}
        {/if}
      </div>

      <div class="overlay-footer">
        <span>支持 ~/.ssh/config 自动识别（含 Include）</span>
        <span>私钥存于 ~/.ssh/ · 密码加密存于系统凭据管理器 · 备份不导出密码与私钥</span>
        <span>Esc 关闭</span>
      </div>
    {:else}
      <div class="overlay-header">
        <button type="button" class="row-btn" onclick={() => void backToList()}>← 返回</button>
        <span class="sub-title">{formId === null ? '添加 SSH 主机' : '编辑 SSH 主机'}</span>
        <button type="button" class="close-btn" aria-label="关闭 SSH 主机管理" onclick={onClose}>
          ×
        </button>
      </div>

      {#if formError}
        <div class="overlay-error" role="alert">{formError}</div>
      {/if}

      <form
        class="form-body"
        onsubmit={(e) => {
          e.preventDefault();
          void saveHost();
        }}
      >
        <div class="field-grid-2">
          <label class="field-group">
            <span class="field-label">名称 *</span>
            <input
              type="text"
              class="field-input"
              bind:this={formNameInputEl}
              bind:value={formName}
              placeholder="例如：生产 Web 服务器"
              onkeydown={handleFormKeyDown}
            />
          </label>
          <label class="field-group">
            <span class="field-label">分组</span>
            <input
              type="text"
              class="field-input"
              bind:value={formGroupName}
              placeholder="例如：生产 / 测试 / 跳板"
              onkeydown={handleFormKeyDown}
            />
          </label>
        </div>

        <div class="field-grid-host">
          <label class="field-group">
            <span class="field-label">主机 / IP *</span>
            <input
              type="text"
              class="field-input mono"
              bind:value={formHost}
              placeholder="example.com 或 10.0.0.10"
              onkeydown={handleFormKeyDown}
            />
          </label>
          <label class="field-group">
            <span class="field-label">端口</span>
            <input
              type="number"
              class="field-input mono"
              min="1"
              max="65535"
              bind:value={formPort}
              onkeydown={handleFormKeyDown}
            />
          </label>
          <label class="field-group">
            <span class="field-label">用户名</span>
            <input
              type="text"
              class="field-input mono"
              bind:value={formUser}
              placeholder="root / ubuntu"
              onkeydown={handleFormKeyDown}
            />
          </label>
        </div>

        <div class="auth-panel">
          <div class="field-group">
            <div class="field-label-row">
              <span class="field-label">登录密码（可选，加密存于系统凭据管理器）</span>
              <div class="inline-actions">
                {#if formHasPassword && !formClearPassword}
                  <span class="meta-chip pw-badge">已保存密码</span>
                  <button
                    type="button"
                    class="mini-btn danger"
                    onclick={() => {
                      formClearPassword = true;
                      formPassword = '';
                    }}
                  >
                    清除密码
                  </button>
                {:else if formClearPassword}
                  <span class="meta-chip jump-badge">保存后将清除</span>
                  <button
                    type="button"
                    class="mini-btn"
                    onclick={() => (formClearPassword = false)}
                  >
                    撤销
                  </button>
                {/if}
              </div>
            </div>
            <div class="input-with-actions">
              <input
                type={showPassword ? 'text' : 'password'}
                class="field-input mono flex-1"
                bind:value={formPassword}
                disabled={formClearPassword}
                placeholder={formHasPassword && !formClearPassword
                  ? '留空保持原密码，输入新密码覆盖'
                  : '可选，连接时自动填充（不写入数据库与备份）'}
                autocomplete="new-password"
                spellcheck="false"
                onkeydown={handleFormKeyDown}
              />
              <button
                type="button"
                class="row-btn"
                disabled={formClearPassword}
                onclick={() => (showPassword = !showPassword)}
              >
                {showPassword ? '隐藏' : '显示'}
              </button>
            </div>
          </div>

          <div class="field-group">
            <div class="field-label-row">
              <span class="field-label">私钥路径 (IdentityFile，上传/粘贴后保存到 ~/.ssh/)</span>
              <div class="inline-actions">
                <input
                  type="file"
                  class="hidden-file-input"
                  bind:this={keyFileInputEl}
                  onchange={(e) => void handleKeyFileSelected(e)}
                />
                <button
                  type="button"
                  class="mini-btn primary"
                  disabled={uploadingKey}
                  onclick={() => keyFileInputEl?.click()}
                >
                  {uploadingKey ? '上传中...' : '上传密钥'}
                </button>
                <button
                  type="button"
                  class="mini-btn"
                  disabled={uploadingKey}
                  onclick={() => {
                    showPasteKey = !showPasteKey;
                    if (showPasteKey && !pasteKeyFileName) {
                      const base = sanitizeDefaultKeyName(formName || formHost || 'id_custom');
                      pasteKeyFileName = base.includes('.') ? base : `${base}.pem`;
                    }
                  }}
                >
                  {showPasteKey ? '收起粘贴' : '粘贴密钥'}
                </button>
                {#if overview.sshKeys.length > 0}
                  <button
                    type="button"
                    class="mini-btn"
                    onclick={() => (showExistingKeys = !showExistingKeys)}
                  >
                    已有密钥 ({overview.sshKeys.length})
                  </button>
                {/if}
              </div>
            </div>
            <input
              type="text"
              class="field-input mono"
              bind:value={formIdentityFile}
              placeholder="~/.ssh/id_ed25519"
              onkeydown={handleFormKeyDown}
            />

            {#if showExistingKeys && overview.sshKeys.length > 0}
              <div class="key-chip-list">
                {#each overview.sshKeys as keyPath (keyPath)}
                  <button
                    type="button"
                    class={['group-chip', formIdentityFile.trim() === keyPath && 'active']}
                    onclick={() => {
                      formIdentityFile = keyPath;
                      showExistingKeys = false;
                      keyNotice = { tone: 'ok', text: `已选择 ${keyPath}` };
                    }}
                  >
                    {keyPath}
                  </button>
                {/each}
              </div>
            {/if}

            {#if showPasteKey}
              <div class="paste-key-box">
                <div class="paste-key-top">
                  <input
                    type="text"
                    class="field-input mono flex-1"
                    bind:value={pasteKeyFileName}
                    placeholder="保存到 ~/.ssh/ 的文件名，如 prod_key.pem"
                    onkeydown={handleFormKeyDown}
                  />
                  <button
                    type="button"
                    class="row-btn primary"
                    disabled={uploadingKey}
                    onclick={() => void handleSavePastedKey()}
                  >
                    {uploadingKey ? '保存中...' : '保存到 ~/.ssh/'}
                  </button>
                </div>
                <textarea
                  class="field-input mono paste-textarea"
                  rows="4"
                  bind:value={pasteKeyContent}
                  placeholder="粘贴 -----BEGIN OPENSSH PRIVATE KEY----- 或 PEM 私钥内容..."
                  spellcheck="false"
                ></textarea>
              </div>
            {/if}

            {#if pendingKeyConflict}
              <div class="key-conflict-bar" role="alert">
                <span>~/.ssh/{pendingKeyConflict.fileName} 已存在：</span>
                <div class="inline-actions">
                  <button
                    type="button"
                    class="mini-btn danger"
                    disabled={uploadingKey}
                    onclick={() =>
                      pendingKeyConflict &&
                      void submitKeyUpload(
                        pendingKeyConflict.fileName,
                        pendingKeyConflict.content,
                        true,
                      )}
                  >
                    覆盖原文件
                  </button>
                  <button
                    type="button"
                    class="mini-btn primary"
                    disabled={uploadingKey}
                    onclick={() =>
                      pendingKeyConflict &&
                      void submitKeyUpload(
                        pendingKeyConflict.suggestedName,
                        pendingKeyConflict.content,
                        false,
                      )}
                  >
                    另存为 {pendingKeyConflict.suggestedName}
                  </button>
                  <button
                    type="button"
                    class="mini-btn"
                    onclick={() => (pendingKeyConflict = null)}
                  >
                    取消
                  </button>
                </div>
              </div>
            {/if}

            {#if keyNotice}
              <div class={['key-notice', keyNotice.tone === 'warn' ? 'warn' : 'ok']}>
                {keyNotice.text}
              </div>
            {/if}
          </div>
        </div>

        <div class="field-grid-2">
          <label class="field-group">
            <span class="field-label">跳板机 (ProxyJump)</span>
            <input
              type="text"
              class="field-input mono"
              bind:value={formProxyJump}
              placeholder="bastion 或 user@jump:22"
              onkeydown={handleFormKeyDown}
            />
          </label>
          <label class="field-group">
            <span class="field-label">附加参数</span>
            <input
              type="text"
              class="field-input mono"
              bind:value={formExtraArgs}
              placeholder="-A -L 8080:127.0.0.1:80"
              onkeydown={handleFormKeyDown}
            />
          </label>
        </div>

        <div class="field-grid-notes">
          <label class="field-group">
            <span class="field-label">标签</span>
            <input
              type="text"
              class="field-input"
              bind:value={formTags}
              placeholder="逗号分隔，如 web, docker"
              onkeydown={handleFormKeyDown}
            />
          </label>
          <label class="field-group">
            <span class="field-label">排序权重</span>
            <input
              type="number"
              class="field-input mono"
              bind:value={formSortOrder}
              onkeydown={handleFormKeyDown}
            />
          </label>
        </div>

        <label class="field-group">
          <span class="field-label">备注</span>
          <textarea
            class="field-input"
            rows="2"
            bind:value={formNotes}
            placeholder="可选，记录用途或注意事项"
            onkeydown={handleFormKeyDown}
          ></textarea>
        </label>

        <div class="form-footer">
          <button type="button" class="row-btn" onclick={() => void backToList()}>取消</button>
          <button type="submit" class="row-btn primary" disabled={saving}>
            {saving ? '保存中...' : '保存 (Ctrl+Enter)'}
          </button>
        </div>
      </form>
    {/if}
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
    padding-top: min(8vh, 64px);
    background-color: rgba(2, 6, 23, 0.62);
    backdrop-filter: blur(2px);
  }

  .overlay-card {
    width: min(760px, calc(100vw - 32px));
    max-height: min(88vh, 720px);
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

  .sub-title {
    flex: 1 1 auto;
    font-size: 14px;
    font-weight: 600;
    color: var(--fg);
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

  .action-pill {
    flex-shrink: 0;
    padding: 4px 9px;
    border: 1px solid rgba(45, 212, 191, 0.45);
    border-radius: 5px;
    background-color: rgba(45, 212, 191, 0.12);
    color: var(--accent);
    font-size: 12px;
    cursor: pointer;
  }

  .action-pill:hover {
    background-color: rgba(45, 212, 191, 0.22);
  }

  .close-btn {
    flex-shrink: 0;
    width: 24px;
    height: 24px;
    border: none;
    border-radius: 4px;
    background: transparent;
    color: var(--fg-muted);
    font-size: 16px;
    cursor: pointer;
  }

  .close-btn:hover {
    background-color: rgba(148, 163, 184, 0.16);
    color: var(--fg);
  }

  .overlay-warn {
    padding: 7px 12px;
    background-color: rgba(120, 53, 15, 0.35);
    border-bottom: 1px solid rgba(250, 204, 21, 0.35);
    color: #fde68a;
    font-size: 12px;
  }

  .overlay-error {
    padding: 7px 12px;
    background-color: rgba(69, 10, 10, 0.5);
    border-bottom: 1px solid rgba(239, 68, 68, 0.4);
    color: #fca5a5;
    font-size: 12px;
  }

  .group-strip {
    display: flex;
    flex-wrap: wrap;
    gap: 6px;
    padding: 8px 12px;
    border-bottom: 1px solid var(--border-subtle);
    background-color: var(--bg-chrome);
  }

  .group-chip {
    padding: 2px 9px;
    border: 1px solid var(--border);
    border-radius: 999px;
    background: transparent;
    color: var(--fg-muted);
    font-size: 11.5px;
    cursor: pointer;
  }

  .group-chip.active {
    border-color: var(--accent);
    background-color: rgba(45, 212, 191, 0.14);
    color: var(--accent);
  }

  .overlay-list {
    flex: 1 1 auto;
    min-height: 120px;
    overflow-y: auto;
    padding: 8px;
    display: flex;
    flex-direction: column;
    gap: 4px;
  }

  .section-title {
    padding: 6px 8px 2px;
    font-size: 11px;
    color: var(--fg-muted);
    letter-spacing: 0.02em;
  }

  .host-row,
  .quick-connect-row {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 10px;
    padding: 8px 10px;
    border: 1px solid var(--border-subtle);
    border-radius: 6px;
    background-color: var(--bg);
  }

  .quick-connect-row {
    border-color: rgba(45, 212, 191, 0.45);
    background-color: rgba(45, 212, 191, 0.06);
  }

  .row-main {
    min-width: 0;
    flex: 1 1 auto;
    display: flex;
    flex-direction: column;
    gap: 2px;
  }

  .row-title-line {
    display: flex;
    align-items: center;
    gap: 6px;
    min-width: 0;
  }

  .row-title {
    font-size: 13px;
    font-weight: 500;
    color: var(--fg);
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  .row-sub {
    font-size: 11.5px;
    color: var(--fg-muted);
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  .row-time {
    opacity: 0.85;
  }

  .meta-chip {
    flex-shrink: 0;
    padding: 1px 5px;
    border-radius: 3px;
    font-size: 10.5px;
    border: 1px solid var(--border);
  }

  .group-badge {
    color: var(--accent-alt);
    border-color: rgba(56, 189, 248, 0.35);
  }

  .config-badge {
    color: #c4b5fd;
    border-color: rgba(167, 139, 250, 0.35);
  }

  .jump-badge {
    color: #fde68a;
    border-color: rgba(250, 204, 21, 0.35);
  }

  .pw-badge {
    color: #6ee7b7;
    border-color: rgba(16, 185, 129, 0.4);
  }

  .key-badge {
    color: #93c5fd;
    border-color: rgba(96, 165, 250, 0.4);
  }

  .auth-panel {
    display: flex;
    flex-direction: column;
    gap: 10px;
    padding: 10px 12px;
    border: 1px solid var(--border-subtle);
    border-radius: 7px;
    background-color: var(--bg-chrome);
  }

  .field-label-row {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 8px;
    flex-wrap: wrap;
  }

  .inline-actions {
    display: flex;
    align-items: center;
    gap: 5px;
    flex-wrap: wrap;
  }

  .input-with-actions {
    display: flex;
    align-items: center;
    gap: 6px;
  }

  .flex-1 {
    flex: 1 1 auto;
    min-width: 0;
  }

  .hidden-file-input {
    display: none;
  }

  .mini-btn {
    padding: 2px 7px;
    border: 1px solid var(--border);
    border-radius: 4px;
    background-color: var(--bg-elevated);
    color: var(--fg);
    font-size: 11px;
    cursor: pointer;
  }

  .mini-btn:hover:not(:disabled) {
    border-color: var(--fg-muted);
  }

  .mini-btn.primary {
    border-color: rgba(45, 212, 191, 0.5);
    background-color: rgba(45, 212, 191, 0.14);
    color: var(--accent);
  }

  .mini-btn.danger {
    border-color: rgba(239, 68, 68, 0.55);
    background-color: rgba(239, 68, 68, 0.16);
    color: #fca5a5;
  }

  .mini-btn:disabled {
    opacity: 0.45;
    cursor: default;
  }

  .key-chip-list {
    display: flex;
    flex-wrap: wrap;
    gap: 5px;
    padding-top: 4px;
  }

  .paste-key-box {
    display: flex;
    flex-direction: column;
    gap: 6px;
    padding: 8px;
    border: 1px dashed var(--border);
    border-radius: 6px;
    background-color: var(--bg);
  }

  .paste-key-top {
    display: flex;
    align-items: center;
    gap: 6px;
  }

  .paste-textarea {
    resize: vertical;
    font-size: 11.5px;
    line-height: 1.4;
  }

  .key-conflict-bar {
    display: flex;
    align-items: center;
    justify-content: space-between;
    flex-wrap: wrap;
    gap: 8px;
    padding: 6px 9px;
    border: 1px solid rgba(250, 204, 21, 0.4);
    border-radius: 5px;
    background-color: rgba(120, 53, 15, 0.25);
    color: #fde68a;
    font-size: 11.5px;
  }

  .key-notice {
    padding: 5px 8px;
    border-radius: 5px;
    font-size: 11.5px;
  }

  .key-notice.ok {
    border: 1px solid rgba(16, 185, 129, 0.35);
    background-color: rgba(6, 78, 59, 0.25);
    color: #6ee7b7;
  }

  .key-notice.warn {
    border: 1px solid rgba(250, 204, 21, 0.4);
    background-color: rgba(120, 53, 15, 0.25);
    color: #fde68a;
  }

  .row-actions {
    display: flex;
    align-items: center;
    gap: 5px;
    flex-shrink: 0;
  }

  .row-btn {
    padding: 3px 9px;
    border: 1px solid var(--border);
    border-radius: 4px;
    background-color: var(--bg-elevated);
    color: var(--fg);
    font-size: 11.5px;
    cursor: pointer;
  }

  .row-btn:hover:not(:disabled) {
    border-color: var(--fg-muted);
  }

  .row-btn.primary {
    border-color: rgba(45, 212, 191, 0.55);
    background-color: rgba(45, 212, 191, 0.14);
    color: var(--accent);
  }

  .row-btn.danger {
    border-color: rgba(239, 68, 68, 0.6);
    background-color: rgba(239, 68, 68, 0.2);
    color: #fca5a5;
  }

  .row-btn:disabled {
    opacity: 0.45;
    cursor: default;
  }

  .empty-state {
    padding: 28px 16px;
    text-align: center;
    color: var(--fg-muted);
    font-size: 13px;
  }

  .form-body {
    padding: 14px 16px;
    display: flex;
    flex-direction: column;
    gap: 10px;
    overflow-y: auto;
    background-color: var(--bg);
  }

  .field-grid-2 {
    display: grid;
    grid-template-columns: repeat(2, minmax(0, 1fr));
    gap: 10px;
  }

  .field-grid-host {
    display: grid;
    grid-template-columns: 2fr 0.7fr 1.2fr;
    gap: 10px;
  }

  .field-grid-notes {
    display: grid;
    grid-template-columns: 3fr 0.9fr;
    gap: 10px;
  }

  .field-group {
    display: flex;
    flex-direction: column;
    gap: 4px;
  }

  .field-label {
    font-size: 12px;
    color: var(--fg-muted);
  }

  .field-input {
    padding: 6px 8px;
    border: 1px solid var(--border);
    border-radius: 5px;
    background-color: var(--bg-elevated);
    color: var(--fg);
    font-size: 12.5px;
    outline: none;
  }

  .field-input:focus {
    border-color: var(--accent);
  }

  .mono {
    font-family: var(--font-mono);
  }

  .form-footer {
    display: flex;
    justify-content: flex-end;
    gap: 8px;
    padding-top: 6px;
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
