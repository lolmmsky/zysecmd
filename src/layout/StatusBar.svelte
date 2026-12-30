<script lang="ts">
  import { tick } from 'svelte';
  import type { GitInfo } from '../ipc';
  import { splitPathSegments, type PathSegment } from './pathUtils';

  interface Props {
    cwd: string;
    profile: string;
    gitInfo?: GitInfo | null;
    visible?: boolean;
    zoomed?: boolean;
    isFavorite?: boolean;
    onNavigateDir?: (path: string) => Promise<boolean> | boolean | void;
    onOpenBrowser?: () => void;
    onToggleFavorite?: () => void;
    onEditDone?: () => void;
  }

  let {
    cwd,
    profile,
    gitInfo = null,
    visible = true,
    zoomed = false,
    isFavorite = false,
    onNavigateDir,
    onOpenBrowser,
    onToggleFavorite,
    onEditDone,
  }: Props = $props();

  let segments = $derived(splitPathSegments(cwd));
  let editing = $state(false);
  let draftPath = $state('');
  let breadcrumbScrollEl = $state<HTMLDivElement | undefined>();
  let editInputEl = $state<HTMLInputElement | undefined>();

  let submitting = false;
  let cancelled = false;

  function focusAndSelect(node: HTMLInputElement) {
    node.focus();
    node.select();
  }

  $effect(() => {
    void cwd;
    if (!editing && breadcrumbScrollEl) {
      requestAnimationFrame(() => {
        if (breadcrumbScrollEl) {
          breadcrumbScrollEl.scrollLeft = breadcrumbScrollEl.scrollWidth;
        }
      });
    }
  });

  function startEdit() {
    cancelled = false;
    submitting = false;
    draftPath = cwd;
    editing = true;
  }

  function cancelEdit(notifyDone: boolean) {
    if (!editing) return;
    cancelled = true;
    submitting = false;
    editing = false;
    if (notifyDone) {
      onEditDone?.();
    }
  }

  async function commitEdit() {
    if (!editing || submitting || cancelled) return;
    submitting = true;
    try {
      const result = await onNavigateDir?.(draftPath);
      if (cancelled) {
        submitting = false;
        return;
      }
      if (result === false) {
        submitting = false;
        await tick();
        editInputEl?.focus();
        editInputEl?.select();
        return;
      }
      submitting = false;
      editing = false;
      onEditDone?.();
    } catch {
      if (cancelled) {
        submitting = false;
        return;
      }
      submitting = false;
      await tick();
      editInputEl?.focus();
    }
  }

  function handleSegmentClick(seg: PathSegment, isLast: boolean) {
    if (isLast) {
      onOpenBrowser?.();
    } else {
      void onNavigateDir?.(seg.fullPath);
    }
  }
</script>

{#if visible}
  <footer class="status-bar" aria-label="状态栏">
    <div class="status-left">
      <button
        type="button"
        class="addr-action-btn browse-btn"
        title="浏览并选择目录"
        aria-label="浏览并选择目录"
        onclick={() => onOpenBrowser?.()}
      >
        <svg
          class="folder-icon"
          viewBox="0 0 16 16"
          width="12"
          height="12"
          fill="none"
          stroke="currentColor"
          stroke-width="1.4"
          stroke-linecap="round"
          stroke-linejoin="round"
          aria-hidden="true"
        >
          <path d="M1.75 4.25a1 1 0 0 1 1-1h3l1.5 1.5h6a1 1 0 0 1 1 1v6a1 1 0 0 1-1 1h-10.5a1 1 0 0 1-1-1z" />
        </svg>
        <span>浏览</span>
      </button>

      {#if editing}
        <input
          type="text"
          class="cwd-edit-input"
          bind:this={editInputEl}
          bind:value={draftPath}
          {@attach focusAndSelect}
          placeholder="输入目录路径，按 Enter 跳转，Esc 取消"
          aria-label="编辑当前目录路径"
          autocomplete="off"
          spellcheck="false"
          onkeydown={(e) => {
            if (e.key === 'Enter') {
              e.preventDefault();
              e.stopPropagation();
              void commitEdit();
            } else if (e.key === 'Escape') {
              e.preventDefault();
              e.stopPropagation();
              cancelEdit(true);
            }
          }}
          onblur={() => {
            if (!submitting && !cancelled) {
              cancelEdit(false);
            }
          }}
        />
      {:else}
        <div
          class="breadcrumb-bar"
          role="presentation"
          bind:this={breadcrumbScrollEl}
          ondblclick={(e) => {
            if (e.target === e.currentTarget) {
              startEdit();
            }
          }}
        >
          {#if segments.length === 0}
            <button
              type="button"
              class="crumb-btn active"
              title="点击浏览目录"
              onclick={(e) => {
                e.stopPropagation();
                onOpenBrowser?.();
              }}
              ondblclick={(e) => e.stopPropagation()}
            >
              {cwd || '~'}
            </button>
          {:else}
            {#each segments as seg, idx (`${seg.fullPath}:${idx}`)}
              {#if idx > 0}
                <span class="crumb-sep" aria-hidden="true">›</span>
              {/if}
              <button
                type="button"
                class={['crumb-btn', idx === segments.length - 1 && 'active']}
                title={idx === segments.length - 1 ? `${seg.fullPath} (点击浏览)` : `切换到 ${seg.fullPath}`}
                onclick={(e) => {
                  e.stopPropagation();
                  handleSegmentClick(seg, idx === segments.length - 1);
                }}
                ondblclick={(e) => e.stopPropagation()}
              >
                {seg.label}
              </button>
            {/each}
          {/if}
        </div>

        <button
          type="button"
          class="addr-action-btn edit-btn"
          title="编辑目录路径"
          aria-label="编辑目录路径"
          onclick={startEdit}
        >
          ✎
        </button>

        <button
          type="button"
          class={['addr-action-btn', 'fav-btn', isFavorite && 'favorited']}
          disabled={!cwd.trim()}
          title={isFavorite ? '取消收藏当前目录' : '收藏当前目录'}
          aria-label={isFavorite ? '取消收藏当前目录' : '收藏当前目录'}
          onclick={() => onToggleFavorite?.()}
        >
          {isFavorite ? '★' : '☆'}
        </button>
      {/if}
    </div>

    <div class="status-right">
      {#if gitInfo}
        <span
          class={['status-git', gitInfo.dirty && 'dirty', gitInfo.detached && 'detached']}
          title={gitInfo.detached
            ? `分离头指针 ${gitInfo.branch}${gitInfo.dirty ? '（有未提交修改）' : ''}`
            : `分支 ${gitInfo.branch}${gitInfo.dirty ? '（有未提交修改）' : ''}`}
        >
          ⎇ {gitInfo.branch}{gitInfo.dirty ? ' *' : ''}
        </span>
      {/if}
      {#if zoomed}
        <span class="status-zoom">ZOOM</span>
      {/if}
      <span class="status-profile">{profile}</span>
      <span class="status-brand">zysecmd</span>
    </div>
  </footer>
{/if}

<style>
  .status-bar {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 10px;
    height: 26px;
    flex: 0 0 26px;
    padding: 0 8px;
    background-color: var(--bg-chrome);
    border-top: 1px solid var(--border-subtle);
    color: var(--fg-muted);
    font-family: var(--font-mono);
    font-size: 11.5px;
    user-select: none;
    overflow: hidden;
  }

  .status-left {
    display: flex;
    align-items: center;
    gap: 4px;
    min-width: 0;
    flex: 1 1 auto;
    height: 100%;
  }

  .addr-action-btn {
    display: inline-flex;
    align-items: center;
    justify-content: center;
    gap: 3px;
    height: 20px;
    padding: 0 6px;
    flex: 0 0 auto;
    border: 1px solid transparent;
    border-radius: 4px;
    background: transparent;
    color: var(--fg-muted);
    font-family: var(--font-ui);
    font-size: 11px;
    line-height: 1;
    cursor: pointer;
    transition: background-color 100ms ease, color 100ms ease, border-color 100ms ease;
  }

  .addr-action-btn:hover {
    background-color: var(--bg-elevated);
    border-color: var(--border);
    color: var(--fg);
  }

  .browse-btn {
    color: var(--accent);
  }

  .browse-btn:hover {
    background-color: var(--bg-elevated);
    border-color: var(--accent);
    color: var(--accent);
  }

  .folder-icon {
    flex-shrink: 0;
  }

  .edit-btn,
  .fav-btn {
    width: 22px;
    padding: 0;
    font-size: 12px;
  }

  .fav-btn.favorited {
    color: var(--accent);
  }

  .addr-action-btn:disabled {
    opacity: 0.4;
    cursor: default;
  }

  .breadcrumb-bar {
    display: flex;
    align-items: center;
    gap: 1px;
    min-width: 0;
    flex: 1 1 auto;
    height: 20px;
    overflow-x: auto;
    overflow-y: hidden;
    scrollbar-width: none;
    cursor: text;
    border-radius: 4px;
    padding: 0 2px;
  }

  .breadcrumb-bar::-webkit-scrollbar {
    display: none;
  }

  .crumb-btn {
    flex: 0 0 auto;
    height: 18px;
    padding: 0 4px;
    border: none;
    border-radius: 3px;
    background: transparent;
    color: var(--fg-muted);
    font-family: var(--font-mono);
    font-size: 11.5px;
    line-height: 18px;
    white-space: nowrap;
    cursor: pointer;
    transition: background-color 90ms ease, color 90ms ease;
  }

  .crumb-btn:hover {
    background-color: var(--bg-elevated);
    color: var(--fg);
  }

  .crumb-btn.active {
    color: var(--fg);
    font-weight: 500;
  }

  .crumb-sep {
    flex: 0 0 auto;
    color: var(--fg-muted);
    opacity: 0.55;
    font-size: 11px;
    line-height: 1;
    padding: 0 1px;
  }

  .cwd-edit-input {
    flex: 1 1 auto;
    min-width: 80px;
    height: 20px;
    padding: 0 6px;
    border: 1px solid var(--accent);
    border-radius: 4px;
    background-color: var(--bg);
    color: var(--fg);
    font-family: var(--font-mono);
    font-size: 11.5px;
    outline: none;
    user-select: text;
  }

  .status-right {
    display: flex;
    align-items: center;
    gap: 10px;
    flex: 0 0 auto;
  }

  .status-git {
    max-width: 180px;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
    padding: 1px 6px;
    border-radius: 3px;
    background-color: rgba(45, 212, 191, 0.12);
    color: var(--accent);
    font-size: 11px;
    line-height: 1.4;
  }

  .status-git.dirty {
    background-color: rgba(250, 204, 21, 0.14);
    color: #fde68a;
  }

  .status-git.detached {
    border: 1px dashed rgba(148, 163, 184, 0.45);
  }

  .status-zoom {
    padding: 1px 5px;
    border-radius: 3px;
    background-color: rgba(45, 212, 191, 0.14);
    color: var(--accent);
    font-size: 10px;
    letter-spacing: 0.04em;
  }

  .status-profile {
    color: var(--fg);
  }

  .status-brand {
    color: var(--fg-muted);
    opacity: 0.85;
  }
</style>
