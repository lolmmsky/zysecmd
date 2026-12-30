<script lang="ts">
  interface Props {
    cwd: string;
    profile: string;
    visible?: boolean;
    zoomed?: boolean;
  }

  let { cwd, profile, visible = true, zoomed = false }: Props = $props();
</script>

{#if visible}
  <footer class="status-bar" aria-label="状态栏">
    <div class="status-left">
      <span class="status-cwd" title={cwd || '~'}>{cwd || '~'}</span>
    </div>

    <div class="status-right">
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
    gap: 12px;
    height: 24px;
    flex: 0 0 24px;
    padding: 0 10px;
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
    min-width: 0;
    flex: 1 1 auto;
  }

  .status-cwd {
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  .status-right {
    display: flex;
    align-items: center;
    gap: 10px;
    flex: 0 0 auto;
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
