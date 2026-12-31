<script lang="ts">
  import { onDestroy, onMount, tick } from 'svelte';
  import {
    favoritesDelete,
    favoritesList,
    favoritesUpsert,
    type Favorite,
  } from '../ipc';
  import {
    normalizeSortOrder,
    parseParams,
    prepareFavoriteCommand,
    renderTemplate,
    type TemplateParam,
  } from './template';

  type ViewMode = 'list' | 'params' | 'edit';

  interface Props {
    activeProfile: string;
    shellNames?: string[];
    initialParamFavorite?: Favorite | null;
    onClose: () => void;
    onSelect: (command: string, execute: boolean) => void;
  }

  let {
    activeProfile,
    shellNames = [],
    initialParamFavorite = null,
    onClose,
    onSelect,
  }: Props = $props();

  let items = $state<Favorite[]>([]);
  let loading = $state(false);
  let saving = $state(false);
  let errorMsg = $state<string | null>(null);
  let formError = $state<string | null>(null);

  let mode = $state<ViewMode>('list');
  let query = $state('');
  let shellOnly = $state(false);
  let selectedIndex = $state(0);
  let confirmDeleteId = $state<number | null>(null);
  let confirmEditDelete = $state(false);

  let activeFavorite = $state<Favorite | null>(null);
  let activeParams = $state<TemplateParam[]>([]);
  let paramValues = $state<string[]>([]);
  let pendingExecute = $state(true);

  let formId = $state<number | null>(null);
  let formName = $state('');
  let formTemplate = $state('');
  let formDescription = $state('');
  let formTags = $state('');
  let formShell = $state('');
  let formSortOrder = $state<number | null>(0);

  let viewSeq = 0;
  let destroyed = false;

  let filterInputEl = $state<HTMLInputElement | undefined>();
  let firstParamInputEl = $state<HTMLInputElement | undefined>();
  let formNameInputEl = $state<HTMLInputElement | undefined>();
  let listEl = $state<HTMLDivElement | undefined>();

  let shellOptions = $derived.by(() => {
    const seen = new Set<string>();
    const out: string[] = [];
    for (const raw of [activeProfile, ...shellNames]) {
      const trimmed = raw.trim();
      if (!trimmed) continue;
      const key = trimmed.toLowerCase();
      if (seen.has(key)) continue;
      seen.add(key);
      out.push(trimmed);
    }
    return out;
  });

  function matchesActiveShell(item: Favorite): boolean {
    if (!item.shell || !item.shell.trim()) return true;
    return item.shell.trim().toLowerCase() === activeProfile.trim().toLowerCase();
  }

  function isExactShellMatch(item: Favorite): boolean {
    if (!item.shell || !item.shell.trim()) return false;
    return item.shell.trim().toLowerCase() === activeProfile.trim().toLowerCase();
  }

  function splitTags(tags: string | null): string[] {
    if (!tags) return [];
    return tags
      .split(/[,，]/)
      .map((t) => t.trim())
      .filter((t) => t.length > 0);
  }

  interface FavoriteRow {
    item: Favorite;
    paramCount: number;
    shellMatch: boolean;
    exactShell: boolean;
    tagList: string[];
  }

  let filteredItems = $derived.by((): FavoriteRow[] => {
    const q = query.trim().toLowerCase();
    const matched = items.filter((item) => {
      if (shellOnly && !matchesActiveShell(item)) return false;
      if (!q) return true;
      const hay = [
        item.name,
        item.template,
        item.description ?? '',
        item.tags ?? '',
        item.shell ?? '',
      ]
        .join('\n')
        .toLowerCase();
      return hay.includes(q);
    });

    const preferred: FavoriteRow[] = [];
    const others: FavoriteRow[] = [];
    for (const item of matched) {
      const shellMatch = matchesActiveShell(item);
      const row: FavoriteRow = {
        item,
        paramCount: parseParams(item.template).length,
        shellMatch,
        exactShell: isExactShellMatch(item),
        tagList: splitTags(item.tags),
      };
      if (shellMatch) {
        preferred.push(row);
      } else {
        others.push(row);
      }
    }
    return [...preferred, ...others];
  });

  function buildParamValuesMap(): Record<string, string> {
    const out: Record<string, string> = Object.create(null);
    activeParams.forEach((param, idx) => {
      out[param.name] = paramValues[idx] ?? '';
    });
    return out;
  }

  let livePreview = $derived(
    activeFavorite ? renderTemplate(activeFavorite.template, buildParamValuesMap()) : '',
  );

  let formDetectedParams = $derived(parseParams(formTemplate));

  $effect(() => {
    const len = filteredItems.length;
    if (len === 0) {
      selectedIndex = 0;
    } else if (selectedIndex >= len) {
      selectedIndex = len - 1;
    }
  });

  export function handleEscape(): boolean {
    if (mode === 'edit' && confirmEditDelete) {
      confirmEditDelete = false;
      return true;
    }
    if (mode === 'params' || mode === 'edit') {
      void backToList();
      return true;
    }
    if (confirmDeleteId !== null) {
      confirmDeleteId = null;
      return true;
    }
    return false;
  }

  async function loadFavorites(selectId?: number | null): Promise<boolean> {
    loading = true;
    errorMsg = null;
    try {
      const next = await favoritesList();
      if (destroyed) return false;
      items = next;
      if (selectId !== undefined && selectId !== null) {
        const idx = filteredItems.findIndex((row) => row.item.id === selectId);
        selectedIndex = idx >= 0 ? idx : 0;
      }
      return true;
    } catch (err) {
      if (!destroyed) {
        errorMsg = err instanceof Error ? err.message : String(err);
      }
      return false;
    } finally {
      if (!destroyed) {
        loading = false;
      }
    }
  }

  function scrollSelectedIntoView() {
    requestAnimationFrame(() => {
      const item = listEl?.querySelector<HTMLElement>(`[data-index="${selectedIndex}"]`);
      item?.scrollIntoView({ block: 'nearest' });
    });
  }

  function moveSelection(delta: number) {
    if (filteredItems.length === 0) return;
    selectedIndex = (selectedIndex + delta + filteredItems.length) % filteredItems.length;
    confirmDeleteId = null;
    scrollSelectedIntoView();
  }

  async function backToList(options?: { preserveError?: boolean }) {
    viewSeq += 1;
    mode = 'list';
    activeFavorite = null;
    activeParams = [];
    paramValues = [];
    formError = null;
    if (!options?.preserveError) {
      errorMsg = null;
    }
    confirmDeleteId = null;
    confirmEditDelete = false;
    await tick();
    if (destroyed) return;
    filterInputEl?.focus();
    scrollSelectedIntoView();
  }

  async function chooseFavorite(item: Favorite, execute: boolean) {
    confirmDeleteId = null;
    const params = parseParams(item.template);
    if (params.length === 0) {
      const prepared = prepareFavoriteCommand(item.template, execute);
      if (!prepared.ok) {
        errorMsg = prepared.reason;
        return;
      }
      errorMsg = null;
      onSelect(prepared.command, execute);
      return;
    }

    const initial = params.map((param) => param.defaultValue);
    viewSeq += 1;
    errorMsg = null;
    activeFavorite = item;
    activeParams = params;
    paramValues = initial;
    pendingExecute = execute;
    mode = 'params';
    await tick();
    if (destroyed) return;
    firstParamInputEl?.focus();
    firstParamInputEl?.select();
  }

  function submitParams(execute: boolean) {
    if (!activeFavorite) return;
    const rendered = renderTemplate(activeFavorite.template, buildParamValuesMap());
    const prepared = prepareFavoriteCommand(rendered, execute);
    if (!prepared.ok) {
      errorMsg = prepared.reason;
      return;
    }
    errorMsg = null;
    onSelect(prepared.command, execute);
  }

  async function openNewForm() {
    viewSeq += 1;
    formId = null;
    formName = '';
    formTemplate = '';
    formDescription = '';
    formTags = '';
    formShell = '';
    formSortOrder = 0;
    formError = null;
    errorMsg = null;
    confirmDeleteId = null;
    confirmEditDelete = false;
    mode = 'edit';
    await tick();
    if (destroyed) return;
    formNameInputEl?.focus();
  }

  async function openEditForm(item: Favorite) {
    viewSeq += 1;
    formId = item.id;
    formName = item.name;
    formTemplate = item.template;
    formDescription = item.description ?? '';
    formTags = item.tags ?? '';
    formShell = item.shell ?? '';
    formSortOrder = item.sortOrder;
    formError = null;
    errorMsg = null;
    confirmDeleteId = null;
    confirmEditDelete = false;
    mode = 'edit';
    await tick();
    if (destroyed) return;
    formNameInputEl?.focus();
  }

  async function saveFavorite() {
    if (saving) return;
    const trimmedName = formName.trim();
    if (!trimmedName) {
      formError = '名称不能为空';
      return;
    }
    if (!formTemplate.trim()) {
      formError = '命令模板不能为空';
      return;
    }

    const sortOrder = normalizeSortOrder(formSortOrder);
    const saveSeq = viewSeq;

    saving = true;
    formError = null;
    try {
      const saved = await favoritesUpsert({
        id: formId,
        name: trimmedName,
        template: formTemplate,
        description: formDescription.trim() || null,
        tags: formTags.trim() || null,
        shell: formShell.trim() || null,
        sortOrder,
      });
      if (destroyed) return;
      await loadFavorites(viewSeq === saveSeq ? saved.id : null);
      if (destroyed || viewSeq !== saveSeq || mode !== 'edit') return;
      await backToList({ preserveError: true });
      if (destroyed) return;
      if (saved.id !== null) {
        const idx = filteredItems.findIndex((row) => row.item.id === saved.id);
        if (idx >= 0) {
          selectedIndex = idx;
          scrollSelectedIntoView();
        }
      }
    } catch (err) {
      if (!destroyed && viewSeq === saveSeq) {
        formError = err instanceof Error ? err.message : String(err);
      }
    } finally {
      if (!destroyed) {
        saving = false;
      }
    }
  }

  async function deleteFavoriteById(id: number) {
    errorMsg = null;
    formError = null;
    try {
      await favoritesDelete(id);
      if (destroyed) return;
      items = items.filter((item) => item.id !== id);
      confirmDeleteId = null;
      confirmEditDelete = false;
      if (mode === 'edit') {
        await backToList();
      } else {
        filterInputEl?.focus();
      }
    } catch (err) {
      if (destroyed) return;
      const msg = err instanceof Error ? err.message : String(err);
      if (mode === 'edit') {
        formError = msg;
      } else {
        errorMsg = msg;
      }
    }
  }

  function handleListKeyDown(e: KeyboardEvent) {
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
        void chooseFavorite(selected.item, true);
      }
    } else if (e.key === 'Tab' && !e.shiftKey) {
      const selected = filteredItems[selectedIndex];
      if (selected) {
        e.preventDefault();
        void chooseFavorite(selected.item, false);
      }
    } else if (e.key === 'Escape') {
      e.preventDefault();
      e.stopPropagation();
      if (!handleEscape()) {
        onClose();
      }
    }
  }

  function handleParamKeyDown(e: KeyboardEvent) {
    if (e.key === 'Enter') {
      e.preventDefault();
      const execute = e.shiftKey ? !pendingExecute : pendingExecute;
      submitParams(execute);
    } else if (e.key === 'Escape') {
      e.preventDefault();
      e.stopPropagation();
      void backToList();
    }
  }

  function handleFormKeyDown(e: KeyboardEvent) {
    if (e.key === 'Escape') {
      e.preventDefault();
      e.stopPropagation();
      if (!handleEscape()) {
        onClose();
      }
    } else if (e.key === 'Enter' && (e.ctrlKey || e.metaKey)) {
      e.preventDefault();
      void saveFavorite();
    }
  }

  onMount(() => {
    filterInputEl?.focus();
    void loadFavorites();
    if (initialParamFavorite && parseParams(initialParamFavorite.template).length > 0) {
      void chooseFavorite(initialParamFavorite, true);
    }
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
  <div class="overlay-card" role="dialog" aria-modal="true" aria-label="收藏命令与工作流">
    {#if mode === 'list'}
      <div class="overlay-header">
        <span class="overlay-badge">Ctrl+Shift+R</span>
        <input
          type="text"
          class="overlay-input"
          placeholder="搜索收藏（名称 / 命令 / 说明 / 标签 / Shell）..."
          bind:this={filterInputEl}
          bind:value={query}
          oninput={() => {
            selectedIndex = 0;
            confirmDeleteId = null;
          }}
          onkeydown={handleListKeyDown}
          aria-label="筛选收藏命令"
          autocomplete="off"
          spellcheck="false"
        />
        <button
          type="button"
          class={['toggle-pill', shellOnly && 'active']}
          title={`仅显示适用于 ${activeProfile} 或通用的收藏`}
          aria-pressed={shellOnly}
          onclick={() => {
            shellOnly = !shellOnly;
            selectedIndex = 0;
            filterInputEl?.focus();
          }}
        >
          仅 {activeProfile}
        </button>
        <button type="button" class="action-pill" onclick={() => void openNewForm()}>
          + 新建
        </button>
        <button type="button" class="close-btn" aria-label="关闭收藏命令" onclick={onClose}>
          ×
        </button>
      </div>

      {#if errorMsg}
        <div class="overlay-error" role="alert">{errorMsg}</div>
      {/if}

      <div class="overlay-list" role="listbox" aria-label="收藏命令列表" bind:this={listEl}>
        {#if filteredItems.length === 0}
          <div class="empty-state">
            {#if loading}
              加载中...
            {:else if items.length === 0}
              还没有收藏命令，点击右上角「+ 新建」添加常用命令或带参数工作流
            {:else}
              暂无匹配的收藏命令
            {/if}
          </div>
        {:else}
          {#each filteredItems as row, idx (row.item.id ?? `${row.item.name}-${idx}`)}
            <div
              class={[
                'result-row',
                idx === selectedIndex && 'selected',
                !row.shellMatch && 'other-shell',
              ]}
              role="option"
              aria-selected={idx === selectedIndex}
              data-index={idx}
              tabindex="-1"
              onmouseenter={() => {
                selectedIndex = idx;
              }}
              onclick={() => void chooseFavorite(row.item, true)}
              onkeydown={(e) => {
                if (e.key === 'Enter') void chooseFavorite(row.item, true);
              }}
            >
              <div class="result-main">
                <div class="result-title-line">
                  <span class="result-name">{row.item.name}</span>
                  {#if row.paramCount > 0}
                    <span class="meta-chip param-chip">{row.paramCount} 参数</span>
                  {/if}
                  {#if row.item.shell}
                    <span class={['meta-chip shell-chip', row.exactShell && 'matched']}>
                      {row.item.shell}
                    </span>
                  {/if}
                </div>
                <div class="result-cmd" title={row.item.template}>{row.item.template}</div>
                {#if row.item.description || row.tagList.length > 0}
                  <div class="result-meta">
                    {#if row.item.description}
                      <span class="meta-desc" title={row.item.description}>
                        {row.item.description}
                      </span>
                    {/if}
                    {#each row.tagList as tag, tagIdx (`${tagIdx}-${tag}`)}
                      <span class="meta-tag">#{tag}</span>
                    {/each}
                  </div>
                {/if}
              </div>

              <div class="row-actions">
                <button
                  type="button"
                  class="row-action-btn"
                  title="编辑收藏"
                  aria-label={`编辑收藏 ${row.item.name}`}
                  onclick={(e) => {
                    e.stopPropagation();
                    void openEditForm(row.item);
                  }}
                >
                  编辑
                </button>
                {#if row.item.id !== null}
                  {#if confirmDeleteId === row.item.id}
                    <button
                      type="button"
                      class="row-action-btn danger-confirm"
                      aria-label={`确认删除收藏 ${row.item.name}`}
                      onclick={(e) => {
                        e.stopPropagation();
                        if (row.item.id !== null) void deleteFavoriteById(row.item.id);
                      }}
                    >
                      确认删除
                    </button>
                  {:else}
                    <button
                      type="button"
                      class="row-action-btn delete-btn"
                      title="删除收藏"
                      aria-label={`删除收藏 ${row.item.name}`}
                      onclick={(e) => {
                        e.stopPropagation();
                        confirmDeleteId = row.item.id;
                      }}
                    >
                      删除
                    </button>
                  {/if}
                {/if}
              </div>
            </div>
          {/each}
        {/if}
      </div>

      <div class="overlay-footer">
        <span>↑↓ 选择</span>
        <span>Enter 执行</span>
        <span>Tab 填入</span>
        <span>支持 &#123;&#123;参数:默认值&#125;&#125;</span>
        <span>Esc 关闭</span>
      </div>
    {:else if mode === 'params' && activeFavorite}
      <div class="overlay-header sub-header">
        <button type="button" class="back-btn" onclick={() => void backToList()}>← 返回</button>
        <div class="sub-title-wrap">
          <span class="sub-title">{activeFavorite.name}</span>
          {#if activeFavorite.shell}
            <span class={['meta-chip shell-chip', isExactShellMatch(activeFavorite) && 'matched']}>
              {activeFavorite.shell}
            </span>
          {/if}
        </div>
        <button type="button" class="close-btn" aria-label="关闭收藏命令" onclick={onClose}>
          ×
        </button>
      </div>

      {#if errorMsg}
        <div class="overlay-error" role="alert">{errorMsg}</div>
      {/if}

      <div class="sub-body">
        {#if activeFavorite.description}
          <p class="param-desc">{activeFavorite.description}</p>
        {/if}

        <div class="param-fields">
          {#each activeParams as param, idx (param.name)}
            <label class="field-group">
              <span class="field-label">
                {param.name}
                {#if param.defaultValue}
                  <span class="field-hint">默认: {param.defaultValue}</span>
                {/if}
              </span>
              {#if idx === 0}
                <input
                  type="text"
                  class="field-input mono"
                  bind:this={firstParamInputEl}
                  bind:value={paramValues[idx]}
                  placeholder={param.defaultValue || `输入 ${param.name}`}
                  onkeydown={handleParamKeyDown}
                  autocomplete="off"
                  spellcheck="false"
                />
              {:else}
                <input
                  type="text"
                  class="field-input mono"
                  bind:value={paramValues[idx]}
                  placeholder={param.defaultValue || `输入 ${param.name}`}
                  onkeydown={handleParamKeyDown}
                  autocomplete="off"
                  spellcheck="false"
                />
              {/if}
            </label>
          {/each}
        </div>

        <div class="preview-box">
          <div class="preview-label">命令预览</div>
          <pre class="preview-code">{livePreview}</pre>
        </div>

        <div class="sub-actions">
          <button type="button" class="btn btn-ghost" onclick={() => void backToList()}>
            取消 (Esc)
          </button>
          <div class="sub-actions-right">
            <button
              type="button"
              class={['btn', pendingExecute ? 'btn-secondary' : 'btn-primary']}
              onclick={() => submitParams(false)}
            >
              填入不执行{pendingExecute ? ' (Shift+Enter)' : ' (Enter)'}
            </button>
            <button
              type="button"
              class={['btn', pendingExecute ? 'btn-primary' : 'btn-secondary']}
              onclick={() => submitParams(true)}
            >
              执行{pendingExecute ? ' (Enter)' : ' (Shift+Enter)'}
            </button>
          </div>
        </div>
      </div>
    {:else if mode === 'edit'}
      <div class="overlay-header sub-header">
        <button type="button" class="back-btn" onclick={() => void backToList()}>← 返回</button>
        <div class="sub-title-wrap">
          <span class="sub-title">{formId === null ? '新建收藏命令' : '编辑收藏命令'}</span>
        </div>
        <button type="button" class="close-btn" aria-label="关闭收藏命令" onclick={onClose}>
          ×
        </button>
      </div>

      {#if formError}
        <div class="overlay-error" role="alert">{formError}</div>
      {/if}

      <form
        class="sub-body"
        onsubmit={(e) => {
          e.preventDefault();
          void saveFavorite();
        }}
      >
        <label class="field-group">
          <span class="field-label">名称 *</span>
          <input
            type="text"
            class="field-input"
            bind:this={formNameInputEl}
            bind:value={formName}
            placeholder="例如：新建功能分支"
            onkeydown={handleFormKeyDown}
            autocomplete="off"
          />
        </label>

        <label class="field-group">
          <span class="field-label">
            命令模板 *
            <span class="field-hint">支持 &#123;&#123;参数名:默认值&#125;&#125;</span>
          </span>
          <textarea
            class="field-input field-textarea mono"
            rows="3"
            bind:value={formTemplate}
            placeholder="例如：git checkout -b &#123;&#123;branch:feat/demo&#125;&#125;"
            onkeydown={handleFormKeyDown}
            spellcheck="false"
          ></textarea>
          {#if formDetectedParams.length > 0}
            <div class="detected-params">
              <span class="detected-label">已识别参数：</span>
              {#each formDetectedParams as param (param.name)}
                <span class="meta-chip param-chip">
                  {param.name}{param.defaultValue ? `=${param.defaultValue}` : ''}
                </span>
              {/each}
            </div>
          {/if}
        </label>

        <label class="field-group">
          <span class="field-label">说明</span>
          <input
            type="text"
            class="field-input"
            bind:value={formDescription}
            placeholder="可选，简短描述用途"
            onkeydown={handleFormKeyDown}
          />
        </label>

        <div class="field-row">
          <label class="field-group">
            <span class="field-label">标签</span>
            <input
              type="text"
              class="field-input"
              bind:value={formTags}
              placeholder="逗号分隔，如 git, deploy"
              onkeydown={handleFormKeyDown}
            />
          </label>

          <label class="field-group">
            <span class="field-label">适用 Shell</span>
            <input
              type="text"
              class="field-input mono"
              list="fav-shell-options"
              bind:value={formShell}
              placeholder="留空 = 全部 Shell"
              onkeydown={handleFormKeyDown}
            />
            <datalist id="fav-shell-options">
              {#each shellOptions as name (name)}
                <option value={name}></option>
              {/each}
            </datalist>
          </label>

          <label class="field-group field-sort">
            <span class="field-label">排序</span>
            <input
              type="number"
              step="1"
              class="field-input mono"
              bind:value={formSortOrder}
              onkeydown={handleFormKeyDown}
            />
          </label>
        </div>

        <div class="sub-actions">
          <div class="sub-actions-left">
            {#if formId !== null}
              {#if confirmEditDelete}
                <button
                  type="button"
                  class="btn btn-danger"
                  onclick={() => {
                    if (formId !== null) void deleteFavoriteById(formId);
                  }}
                >
                  确认删除
                </button>
              {:else}
                <button
                  type="button"
                  class="btn btn-danger-outline"
                  onclick={() => {
                    confirmEditDelete = true;
                  }}
                >
                  删除
                </button>
              {/if}
            {/if}
          </div>
          <div class="sub-actions-right">
            <button type="button" class="btn btn-ghost" onclick={() => void backToList()}>
              取消 (Esc)
            </button>
            <button type="submit" class="btn btn-primary" disabled={saving}>
              {saving ? '保存中...' : '保存 (Ctrl+Enter)'}
            </button>
          </div>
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
    padding-top: min(11vh, 84px);
    background-color: rgba(2, 6, 23, 0.62);
    backdrop-filter: blur(2px);
  }

  .overlay-card {
    width: min(720px, calc(100vw - 32px));
    max-height: min(76vh, 600px);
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

  .sub-header {
    justify-content: space-between;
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

  .toggle-pill,
  .action-pill,
  .back-btn {
    flex-shrink: 0;
    padding: 4px 8px;
    border: 1px solid var(--border);
    border-radius: 5px;
    background-color: var(--bg-elevated);
    color: var(--fg-muted);
    font-size: 11.5px;
    cursor: pointer;
    transition: border-color 100ms ease, color 100ms ease, background-color 100ms ease;
  }

  .toggle-pill:hover,
  .action-pill:hover,
  .back-btn:hover {
    color: var(--fg);
    border-color: var(--fg-muted);
  }

  .toggle-pill.active {
    border-color: var(--accent);
    color: var(--accent);
    background-color: rgba(45, 212, 191, 0.12);
  }

  .action-pill {
    border-color: rgba(45, 212, 191, 0.45);
    color: var(--accent);
  }

  .action-pill:hover {
    border-color: var(--accent);
    background-color: rgba(45, 212, 191, 0.14);
    color: var(--accent);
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
    padding: 8px 10px;
    border-left: 2px solid transparent;
    border-radius: 6px;
    cursor: pointer;
    transition: background-color 90ms ease, border-color 90ms ease, opacity 90ms ease;
  }

  .result-row.other-shell {
    opacity: 0.72;
  }

  .result-row.selected {
    opacity: 1;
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

  .result-title-line {
    display: flex;
    align-items: center;
    gap: 6px;
    min-width: 0;
  }

  .result-name {
    font-size: 13px;
    font-weight: 600;
    color: var(--fg);
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  .meta-chip {
    flex-shrink: 0;
    padding: 1px 6px;
    border-radius: 4px;
    font-family: var(--font-mono);
    font-size: 10.5px;
    border: 1px solid var(--border);
  }

  .param-chip {
    color: var(--accent-alt);
    border-color: rgba(56, 189, 248, 0.35);
    background-color: rgba(56, 189, 248, 0.08);
  }

  .shell-chip {
    color: var(--fg-muted);
    background-color: var(--bg-elevated);
  }

  .shell-chip.matched {
    color: var(--accent);
    border-color: rgba(45, 212, 191, 0.45);
    background-color: rgba(45, 212, 191, 0.1);
  }

  .result-cmd {
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
    color: var(--fg-muted);
    font-family: var(--font-mono);
    font-size: 12px;
  }

  .result-row.selected .result-cmd {
    color: var(--fg);
  }

  .result-meta {
    display: flex;
    align-items: center;
    flex-wrap: wrap;
    gap: 6px;
    font-size: 11px;
    color: var(--fg-muted);
  }

  .meta-desc {
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
    max-width: 340px;
  }

  .meta-tag {
    color: var(--fg-muted);
    font-family: var(--font-mono);
  }

  .row-actions {
    flex-shrink: 0;
    display: flex;
    align-items: center;
    gap: 4px;
    opacity: 0.65;
    transition: opacity 90ms ease;
  }

  .result-row.selected .row-actions,
  .row-actions:hover {
    opacity: 1;
  }

  .row-action-btn {
    padding: 3px 7px;
    border: 1px solid transparent;
    border-radius: 4px;
    background: transparent;
    color: var(--fg-muted);
    font-size: 11.5px;
    cursor: pointer;
  }

  .row-action-btn:hover {
    background-color: rgba(148, 163, 184, 0.16);
    color: var(--fg);
  }

  .row-action-btn.delete-btn:hover,
  .row-action-btn.danger-confirm {
    background-color: rgba(239, 68, 68, 0.18);
    border-color: rgba(239, 68, 68, 0.45);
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

  .sub-title-wrap {
    flex: 1 1 auto;
    min-width: 0;
    display: flex;
    align-items: center;
    gap: 8px;
  }

  .sub-title {
    font-size: 13.5px;
    font-weight: 600;
    color: var(--fg);
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  .sub-body {
    display: flex;
    flex-direction: column;
    gap: 12px;
    padding: 14px 16px;
    overflow-y: auto;
  }

  .param-desc {
    margin: 0;
    font-size: 12.5px;
    color: var(--fg-muted);
  }

  .param-fields {
    display: flex;
    flex-direction: column;
    gap: 10px;
  }

  .field-row {
    display: grid;
    grid-template-columns: 1fr 1fr 90px;
    gap: 10px;
  }

  .field-group {
    display: flex;
    flex-direction: column;
    gap: 5px;
    min-width: 0;
  }

  .field-label {
    display: flex;
    align-items: baseline;
    justify-content: space-between;
    gap: 8px;
    font-size: 12px;
    color: var(--fg);
  }

  .field-hint {
    font-size: 11px;
    color: var(--fg-muted);
    font-family: var(--font-mono);
  }

  .field-input {
    width: 100%;
    padding: 7px 9px;
    border: 1px solid var(--border);
    border-radius: 6px;
    background-color: var(--bg);
    color: var(--fg);
    font-size: 13px;
    outline: none;
    transition: border-color 110ms ease;
  }

  .field-input:focus {
    border-color: var(--accent);
  }

  .field-input.mono {
    font-family: var(--font-mono);
  }

  .field-textarea {
    resize: vertical;
    min-height: 68px;
    line-height: 1.45;
  }

  .detected-params {
    display: flex;
    align-items: center;
    flex-wrap: wrap;
    gap: 6px;
  }

  .detected-label {
    font-size: 11px;
    color: var(--fg-muted);
  }

  .preview-box {
    padding: 9px 11px;
    border: 1px solid var(--border);
    border-radius: 6px;
    background-color: var(--bg);
  }

  .preview-label {
    margin-bottom: 4px;
    font-size: 11px;
    color: var(--fg-muted);
  }

  .preview-code {
    margin: 0;
    white-space: pre-wrap;
    word-break: break-all;
    font-family: var(--font-mono);
    font-size: 12.5px;
    color: var(--accent);
  }

  .sub-actions {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 8px;
    padding-top: 4px;
  }

  .sub-actions-left,
  .sub-actions-right {
    display: flex;
    align-items: center;
    gap: 8px;
  }

  .btn {
    padding: 6px 12px;
    border: 1px solid transparent;
    border-radius: 6px;
    font-size: 12.5px;
    font-weight: 500;
    cursor: pointer;
    transition: background-color 100ms ease, border-color 100ms ease, color 100ms ease;
  }

  .btn:disabled {
    opacity: 0.55;
    cursor: not-allowed;
  }

  .btn-ghost {
    background: transparent;
    border-color: var(--border);
    color: var(--fg-muted);
  }

  .btn-ghost:hover {
    color: var(--fg);
    background-color: rgba(148, 163, 184, 0.14);
  }

  .btn-secondary {
    background-color: var(--bg-elevated);
    border-color: var(--border);
    color: var(--fg);
  }

  .btn-secondary:hover {
    border-color: var(--accent);
  }

  .btn-primary {
    background-color: var(--accent);
    color: #0b1220;
  }

  .btn-primary:hover {
    background-color: #5eead4;
  }

  .btn-danger-outline {
    background: transparent;
    border-color: rgba(239, 68, 68, 0.45);
    color: #fca5a5;
  }

  .btn-danger-outline:hover {
    background-color: rgba(239, 68, 68, 0.14);
  }

  .btn-danger {
    background-color: var(--danger);
    color: #fff;
  }

  .btn-danger:hover {
    background-color: #dc2626;
  }

  @media (max-width: 560px) {
    .field-row {
      grid-template-columns: 1fr;
    }
  }
</style>
