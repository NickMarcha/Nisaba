<script lang="ts">
  // The desktop app with no vault open: first launch, or the last vault
  // could not be opened (an unplugged drive, a folder that moved).
  import logo from '../lib/nisaba-logo.svg?url';
  import { desktop, type DesktopState } from '../desktop.ts';

  let { state: initial }: { state: DesktopState } = $props();

  // svelte-ignore state_referenced_locally
  let current = $state(initial);
  let busy = $state(false);
  let error = $state<string | null>(null);

  async function act(fn: () => Promise<DesktopState | null>) {
    busy = true;
    error = null;
    try {
      const next = await fn();
      if (next) {
        current = next;
        // Opened: start the client on it.
        if (next.server) location.reload();
      }
    } catch (e) {
      error = e instanceof Error ? e.message : String(e);
    } finally {
      busy = false;
    }
  }

  const choose = () =>
    act(async () => {
      const path = await desktop.chooseFolder();
      return path ? desktop.openVault(path) : null;
    });
  const retry = () => act(() => desktop.retry());
  const open = (path: string) => act(() => desktop.openVault(path));
  const forget = (path: string) => act(() => desktop.forget(path));
</script>

<div class="start" data-testid="desktop-start">
  <div class="box">
    <div class="brand"><img src={logo} alt="" /> Nisaba</div>
    {#if current.problem}
      <p class="problem" role="alert" data-testid="start-problem">{current.problem.message}</p>
      <div class="row">
        <button onclick={retry} disabled={busy}>Try again</button>
        <button onclick={choose} disabled={busy}>Choose another folder</button>
      </div>
    {:else}
      <p>Choose the folder that holds your notes. Any folder of Markdown files works, and an empty folder starts a new vault.</p>
      <div class="row">
        <button class="primary" onclick={choose} disabled={busy} data-testid="choose-folder">Choose folder</button>
      </div>
    {/if}
    {#if error}<p class="problem" role="alert">{error}</p>{/if}

    {#if current.recent.length}
      <h2>Recent</h2>
      <ul>
        {#each current.recent as r (r.path)}
          <li>
            <div class="what">
              <span>{r.name}</span>
              <span class="sub" title={r.path}>{r.available ? r.path : `${r.path} (not found)`}</span>
            </div>
            <button onclick={() => open(r.path)} disabled={busy || !r.available}>Open</button>
            <button onclick={() => forget(r.path)} disabled={busy}>Remove</button>
          </li>
        {/each}
      </ul>
    {/if}
  </div>
</div>

<style>
  .start {
    display: flex;
    justify-content: center;
    height: 100vh;
    overflow-y: auto;
    font-family: system-ui, sans-serif;
    font-size: 14px;
    color: #e2e8f0;
    background: #0f0f0f;
  }

  .box {
    width: 100%;
    max-width: 560px;
    padding: 64px 24px 24px;
  }

  .brand {
    display: flex;
    align-items: center;
    gap: 10px;
    margin-bottom: 20px;
    font-size: 18px;
    font-weight: 600;
  }

  .brand img {
    width: 28px;
    height: 28px;
  }

  p {
    margin: 0 0 12px;
    line-height: 1.5;
    color: #a1a1aa;
  }

  .problem {
    color: #f0b4b4;
  }

  h2 {
    margin: 28px 0 8px;
    font-size: 13px;
    font-weight: 600;
    color: #a1a1aa;
  }

  ul {
    margin: 0;
    padding: 0;
    list-style: none;
    border-top: 1px solid #2a2a2a;
  }

  li {
    display: flex;
    align-items: center;
    gap: 8px;
    padding: 8px 0;
    border-bottom: 1px solid #2a2a2a;
  }

  .what {
    flex: 1;
    min-width: 0;
    display: flex;
    flex-direction: column;
  }

  .sub {
    color: #71717a;
    font-size: 12px;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  .row {
    display: flex;
    gap: 8px;
  }

  button {
    padding: 6px 12px;
    font: inherit;
    font-size: 13px;
    color: #e2e8f0;
    background: #2a2a2a;
    border: 1px solid #3a3a3a;
    border-radius: 6px;
    cursor: pointer;
  }

  button.primary {
    background: #3a3a3a;
    border-color: #52525b;
  }

  button:hover:not(:disabled) {
    background: #333;
  }

  button:disabled {
    opacity: 0.5;
    cursor: default;
  }
</style>
