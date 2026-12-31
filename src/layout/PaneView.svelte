<script lang="ts">
  import PaneView from './PaneView.svelte';
  import type { PaneNode } from './tree';

  export type AttachPaneFn = (
    leafId: string,
  ) => (slot: HTMLElement) => void | (() => void);

  interface Props {
    node: PaneNode;
    activePaneId: string;
    attachPane: AttachPaneFn;
    onFocusPane: (leafId: string) => void;
    onResizeRatio: (splitId: string, ratio: number) => void;
  }

  let { node, activePaneId, attachPane, onFocusPane, onResizeRatio }: Props = $props();

  let containerEl = $state<HTMLDivElement | undefined>();
  let dragging = $state(false);
  let dragRect: DOMRect | null = null;
  let activePointerId: number | null = null;
  let capturedEl: HTMLDivElement | null = null;

  function resetDrag() {
    dragging = false;
    dragRect = null;
    if (capturedEl && activePointerId !== null) {
      try {
        if (capturedEl.hasPointerCapture(activePointerId)) {
          capturedEl.releasePointerCapture(activePointerId);
        }
      } catch {
        // Ignore if element was already detached.
      }
    }
    capturedEl = null;
    activePointerId = null;
  }

  $effect(() => {
    if (node.kind !== 'split' && dragging) {
      resetDrag();
    }
    return () => {
      resetDrag();
    };
  });

  function handlePointerDown(e: PointerEvent, splitId: string, dir: 'h' | 'v') {
    if (e.button !== 0 || !containerEl) return;
    e.preventDefault();
    const target = e.currentTarget as HTMLDivElement;
    dragRect = containerEl.getBoundingClientRect();
    dragging = true;
    activePointerId = e.pointerId;
    capturedEl = target;
    target.setPointerCapture(e.pointerId);
    updateRatioFromPointer(e, splitId, dir);
  }

  function updateRatioFromPointer(e: PointerEvent, splitId: string, dir: 'h' | 'v') {
    if (!dragRect) return;
    const span = dir === 'h' ? dragRect.width : dragRect.height;
    if (span <= 0) return;
    const offset = dir === 'h' ? e.clientX - dragRect.left : e.clientY - dragRect.top;
    const ratio = Math.min(0.85, Math.max(0.15, offset / span));
    onResizeRatio(splitId, ratio);
  }

  function handlePointerMove(e: PointerEvent, splitId: string, dir: 'h' | 'v') {
    if (!dragging) return;
    updateRatioFromPointer(e, splitId, dir);
  }

  function handlePointerUp() {
    if (!dragging) return;
    resetDrag();
  }
</script>

{#if node.kind === 'split'}
  <div
    class={['split-container', node.dir === 'h' ? 'dir-h' : 'dir-v']}
    bind:this={containerEl}
  >
    <div class="split-child" style:flex={`${node.ratio} 1 0%`}>
      <PaneView
        node={node.a}
        {activePaneId}
        {attachPane}
        {onFocusPane}
        {onResizeRatio}
      />
    </div>

    <div
      class={[
        'split-divider',
        dragging && 'dragging',
        node.dir === 'h' ? 'divider-h' : 'divider-v',
      ]}
      role="separator"
      aria-orientation={node.dir === 'h' ? 'vertical' : 'horizontal'}
      aria-valuenow={Math.round(node.ratio * 100)}
      aria-valuemin={15}
      aria-valuemax={85}
      onpointerdown={(e) => handlePointerDown(e, node.id, node.dir)}
      onpointermove={(e) => handlePointerMove(e, node.id, node.dir)}
      onpointerup={handlePointerUp}
      onpointercancel={handlePointerUp}
      onlostpointercapture={handlePointerUp}
    ></div>

    <div class="split-child" style:flex={`${1 - node.ratio} 1 0%`}>
      <PaneView
        node={node.b}
        {activePaneId}
        {attachPane}
        {onFocusPane}
        {onResizeRatio}
      />
    </div>
  </div>
{:else}
  <div
    class={['leaf-container', node.id === activePaneId && 'focused']}
    role="region"
    aria-label={node.title || node.profile}
    onpointerdown={() => onFocusPane(node.id)}
  >
    <div class="pane-slot" {@attach attachPane(node.id)}></div>
  </div>
{/if}

<style>
  .split-container {
    display: flex;
    width: 100%;
    height: 100%;
    min-width: 0;
    min-height: 0;
    overflow: hidden;
  }

  .split-container.dir-h {
    flex-direction: row;
  }

  .split-container.dir-v {
    flex-direction: column;
  }

  .split-child {
    display: flex;
    min-width: 0;
    min-height: 0;
    overflow: hidden;
  }

  .split-divider {
    flex: 0 0 4px;
    background-color: var(--border-subtle);
    transition: background-color 120ms ease;
    touch-action: none;
    z-index: 2;
  }

  .split-divider.divider-h {
    cursor: col-resize;
  }

  .split-divider.divider-v {
    cursor: row-resize;
  }

  .split-divider:hover,
  .split-divider.dragging {
    background-color: var(--accent);
  }

  .leaf-container {
    display: flex;
    width: 100%;
    height: 100%;
    min-width: 0;
    min-height: 0;
    overflow: hidden;
    padding: 0;
    border: 1px solid var(--border-subtle);
    background-color: var(--bg);
    transition: border-color 120ms ease, box-shadow 120ms ease;
  }

  .leaf-container.focused {
    border-color: rgba(45, 212, 191, 0.7);
    box-shadow: inset 0 0 0 1px rgba(45, 212, 191, 0.16);
  }

  .pane-slot {
    flex: 1 1 auto;
    width: 100%;
    height: 100%;
    min-width: 0;
    min-height: 0;
    overflow: hidden;
    padding: 0;
  }
</style>
