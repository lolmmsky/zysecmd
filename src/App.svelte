<main class="shell-placeholder">
  <h1 class="brand">
    <span class="prompt">&gt;</span> zysecmd<span class="cursor">_</span>
  </h1>
  <p class="subtitle">Multi-window Windows terminal scaffold ready.</p>
</main>

<style>
  .shell-placeholder {
    width: 100%;
    height: 100%;
    display: flex;
    flex-direction: column;
    align-items: center;
    justify-content: center;
    gap: 0.75rem;
    background: linear-gradient(145deg, #0f172a 0%, #1e293b 100%);
    user-select: none;
  }

  .brand {
    margin: 0;
    font-family: var(--font-mono);
    font-size: 2.25rem;
    font-weight: 600;
    letter-spacing: 0.04em;
    color: var(--fg);
  }

  .prompt {
    color: var(--accent);
  }

  .cursor {
    color: var(--accent-alt);
  }

  .subtitle {
    margin: 0;
    font-size: 0.9rem;
    color: var(--fg-muted);
  }
</style>
