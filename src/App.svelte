<script lang="ts">
  import { onMount } from 'svelte';
  import { profilesList } from './ipc';
  import { TerminalPane } from './terminal/TerminalPane';

  let hostEl = $state<HTMLDivElement | undefined>();
  let warning = $state<string | null>(null);
  let errorMessage = $state<string | null>(null);

  onMount(() => {
    let pane: TerminalPane | null = null;
    let cancelled = false;

    void (async () => {
      try {
        const profiles = await profilesList();
        if (cancelled || !hostEl) return;

        const defaultProfile =
          profiles.find((profile) => profile.name === 'cmd') ?? profiles[0];
        if (!defaultProfile) {
          errorMessage = 'No shell profiles available.';
          return;
        }

        pane = new TerminalPane({
          profile: defaultProfile.name,
          onWarning: (msg) => {
            warning = msg;
          },
          onExit: () => {
            pane?.focus();
          },
        });

        await pane.mount(hostEl);
        if (cancelled) {
          pane.dispose();
          pane = null;
        }
      } catch (err) {
        pane?.dispose();
        pane = null;
        if (!cancelled) {
          errorMessage = err instanceof Error ? err.message : String(err);
        }
      }
    })();

    return () => {
      cancelled = true;
      pane?.dispose();
      pane = null;
    };
  });
</script>

<main class="terminal-shell">
  {#if warning}
    <div class="notice-bar" role="status">
      <span class="notice-text">{warning}</span>
      <button
        type="button"
        class="notice-dismiss"
        aria-label="Dismiss warning"
        onclick={() => {
          warning = null;
        }}
      >
        ×
      </button>
    </div>
  {/if}

  {#if errorMessage}
    <div class="error-state" role="alert">
      <p>{errorMessage}</p>
    </div>
  {:else}
    <div class="terminal-frame">
      <div class="terminal-host" bind:this={hostEl}></div>
    </div>
  {/if}
</main>

<style>
  .terminal-shell {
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

  .terminal-frame {
    flex: 1 1 auto;
    min-width: 0;
    min-height: 0;
    display: flex;
    padding: 4px 6px;
  }

  .terminal-host {
    flex: 1 1 auto;
    min-width: 0;
    min-height: 0;
    width: 100%;
    height: 100%;
    padding: 0;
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
</style>
