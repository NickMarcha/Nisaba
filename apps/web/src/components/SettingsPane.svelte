<script lang="ts">
  // Vault, files on disk, sync with a remote server, and app updates.
  // In the desktop app every section shows. In a browser only what the
  // server reports: the vault folder in vault mode, the link with an upstream.
  import { desktop, restartServer, type DesktopState, type UpdateInfo } from '../desktop.ts';
  import type { ServerStatus } from '../serverStatus.svelte.ts';

  let { status, app }: { status: ServerStatus; app: DesktopState | null } = $props();

  let busy = $state(false);
  let error = $state<string | null>(null);
  let message = $state<string | null>(null);
  // svelte-ignore state_referenced_locally
  let upstreamUrl = $state(app?.upstream?.url ?? '');
  let upstreamToken = $state('');
  let update = $state<UpdateInfo | null | undefined>(undefined);
  // svelte-ignore state_referenced_locally
  let recent = $state((app?.recent ?? []).filter((r) => r.path !== app?.vault));

  const SHOWN = 20;
  const paused = $derived(status.vault?.paused_deletes ?? null);
  const errors = $derived(Object.entries(status.vault?.errors ?? {}));

  async function run(fn: () => Promise<void>) {
    busy = true;
    error = null;
    message = null;
    try {
      await fn();
    } catch (e) {
      error = e instanceof Error ? e.message : String(e);
    } finally {
      busy = false;
    }
  }

  const openOther = () =>
    run(async () => {
      const path = await desktop.chooseFolder();
      if (path) await restartServer(() => desktop.openVault(path));
    });

  const openRecent = (path: string) => run(() => restartServer(() => desktop.openVault(path)));

  const forget = (path: string) =>
    run(async () => {
      recent = (await desktop.forget(path)).recent.filter((r) => r.path !== app?.vault);
    });

  const resolve = (action: 'confirm' | 'restore') =>
    run(async () => {
      const n = await status.resolveDeletes(action);
      message = action === 'confirm' ? `Deleted ${n} notes.` : `Put back ${n} files.`;
    });

  const saveUpstream = () =>
    run(async () => {
      // Checked here first, so a typo does not restart the server.
      const url = upstreamUrl.trim();
      if (url && !/^(https?|wss?):\/\/[^/]/.test(url)) throw new Error('Enter an address such as https://notes.example.com');
      await restartServer(() => desktop.setUpstream(url, upstreamToken ? upstreamToken : null));
    });

  const stopSync = () => run(() => restartServer(() => desktop.setUpstream('', null)));

  const checkUpdate = () =>
    run(async () => {
      update = await desktop.checkUpdate();
    });

  const installUpdate = () =>
    run(async () => {
      message = 'Downloading the update. Nisaba restarts when it is installed.';
      await desktop.installUpdate();
    });

  function when(iso: string | null): string {
    return iso ? new Date(iso).toLocaleString() : '';
  }
</script>

<div class="settings" data-testid="settings">
  <h1>Settings</h1>

  {#if error}<p class="error" role="alert">{error}</p>{/if}
  {#if message}<p class="message" data-testid="settings-message">{message}</p>{/if}

  {#if app || status.vault}
    <section data-testid="settings-vault">
      <h2>Vault</h2>
      {#if app?.vault ?? status.vault?.vault}
        <p class="path" data-testid="vault-path">{app?.vault ?? status.vault?.vault}</p>
      {/if}
      {#if status.vault?.missing}
        <p class="warn" data-testid="vault-missing">
          This folder cannot be found. Notes stay as they are, and changes are written to the folder when it is back.
        </p>
      {/if}
      {#if app}
        <div class="row">
          <button onclick={openOther} disabled={busy}>Open another folder</button>
        </div>
        {#if recent.length}
          <h3>Recent</h3>
          <ul class="list">
            {#each recent as r (r.path)}
              <li>
                <span class="name">{r.name}</span>
                <span class="sub" title={r.path}>{r.available ? r.path : `${r.path} (not found)`}</span>
                <button onclick={() => openRecent(r.path)} disabled={busy || !r.available}>Open</button>
                <button onclick={() => forget(r.path)} disabled={busy}>Remove</button>
              </li>
            {/each}
          </ul>
        {/if}
      {/if}
    </section>
  {/if}

  {#if paused && paused.count > 0}
    <section data-testid="held-deletes">
      <h2>Deleted files waiting</h2>
      <p>
        {paused.count} files disappeared from the vault folder at once{paused.since ? ` (${when(paused.since)})` : ''}.
        They are still in your notes and on other devices. Delete them everywhere, or put the files back.
      </p>
      <ul class="files">
        {#each paused.files.slice(0, SHOWN) as f (f)}<li>{f}</li>{/each}
        {#if paused.files.length > SHOWN}<li class="sub">and {paused.files.length - SHOWN} more</li>{/if}
      </ul>
      <div class="row">
        <button onclick={() => resolve('restore')} disabled={busy} data-testid="restore-deletes">Put the files back</button>
        <button class="danger" onclick={() => resolve('confirm')} disabled={busy} data-testid="confirm-deletes">Delete {paused.count} notes</button>
      </div>
    </section>
  {/if}

  {#if errors.length}
    <section data-testid="vault-errors">
      <h2>Files that could not be read</h2>
      <p>Fix these files in an editor. Until then they are not synced, and Nisaba does not overwrite them.</p>
      <ul class="files">
        {#each errors as [path, why] (path)}<li><span>{path}</span> <span class="sub">{why}</span></li>{/each}
      </ul>
    </section>
  {/if}

  {#if app || status.upstream}
    <section data-testid="settings-sync">
      <h2>Sync with a server</h2>
      {#if status.upstream}
        <p data-testid="upstream-state">
          {#if status.upstream.connected}
            Connected to {status.upstream.url} since {when(status.upstream.connected_since)}.
          {:else}
            Not connected to {status.upstream.url}. Notes are kept here and sent when it can be reached.
          {/if}
          {#if status.upstream.pending}{status.upstream.pending} notes not sent yet.{/if}
        </p>
        {#if status.upstream.last_error}
          <p class="sub">Last error, {when(status.upstream.last_error.at)}: {status.upstream.last_error.msg}</p>
        {/if}
      {:else if app}
        <p>Notes stay on this computer. To share them with other devices, enter the address and token of a Nisaba server.</p>
      {/if}
      {#if app}
        <form onsubmit={(e) => { e.preventDefault(); saveUpstream(); }}>
          <label>
            <span>Server address</span>
            <input type="text" bind:value={upstreamUrl} placeholder="https://notes.example.com" autocomplete="off" spellcheck="false" />
          </label>
          <label>
            <span>Token</span>
            <input type="password" bind:value={upstreamToken} placeholder={app.upstream?.hasToken ? 'Saved. Type to replace it.' : 'The server’s NISABA_TOKEN'} autocomplete="off" />
          </label>
          <div class="row">
            <button type="submit" disabled={busy}>Save and connect</button>
            {#if app.upstream}<button type="button" onclick={stopSync} disabled={busy}>Stop syncing</button>{/if}
          </div>
        </form>
        <p class="sub">
          {app.portable ? 'The token is stored in the data folder next to Nisaba.exe.' : 'The token is stored in this app’s data folder, which only your user account can read.'}
        </p>
      {/if}
    </section>
  {/if}

  {#if app}
    <section>
      <h2>App</h2>
      <p>Nisaba {app.version}{app.portable ? ', portable' : ''}.</p>
      <div class="row">
        <button onclick={checkUpdate} disabled={busy}>Check for updates</button>
        {#if update}
          <button onclick={installUpdate} disabled={busy}>Install {update.version} and restart</button>
        {:else if update === null}
          <span class="sub">{app.portable ? 'The portable build does not update itself. Download new versions from GitHub Releases.' : 'No update available, or this copy is updated by its package manager.'}</span>
        {/if}
      </div>
    </section>
  {/if}
</div>

<style>
  .settings {
    flex: 1;
    overflow-y: auto;
    padding: 24px 32px;
    max-width: 720px;
    color: #e2e8f0;
    font-size: 14px;
  }

  h1 {
    margin: 0 0 16px;
    font-size: 20px;
    font-weight: 600;
  }

  h2 {
    margin: 0 0 8px;
    font-size: 15px;
    font-weight: 600;
  }

  h3 {
    margin: 16px 0 6px;
    font-size: 13px;
    font-weight: 600;
    color: #a1a1aa;
  }

  section {
    padding: 16px 0;
    border-top: 1px solid #2a2a2a;
  }

  p {
    margin: 0 0 8px;
    line-height: 1.5;
  }

  .path {
    font-family: ui-monospace, monospace;
    font-size: 13px;
    color: #a1a1aa;
    word-break: break-all;
  }

  .sub {
    color: #71717a;
    font-size: 12px;
  }

  .warn {
    color: #e0b84c;
  }

  .error {
    color: #f87171;
  }

  .message {
    color: #57ab5a;
  }

  .row {
    display: flex;
    align-items: center;
    gap: 8px;
    margin-top: 8px;
  }

  .list,
  .files {
    margin: 0;
    padding: 0;
    list-style: none;
  }

  .list li {
    display: grid;
    grid-template-columns: minmax(0, 1fr) auto auto;
    grid-template-rows: auto auto;
    column-gap: 8px;
    align-items: center;
    padding: 6px 0;
    border-bottom: 1px solid #222;
  }

  .list .name {
    grid-column: 1;
  }

  .list .sub {
    grid-column: 1;
    grid-row: 2;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  .list button {
    grid-row: 1 / span 2;
  }

  .files {
    max-height: 240px;
    overflow-y: auto;
    padding: 6px 10px;
    background: #161616;
    border: 1px solid #2a2a2a;
    border-radius: 6px;
    font-family: ui-monospace, monospace;
    font-size: 12px;
  }

  .files li {
    padding: 2px 0;
  }

  form {
    display: flex;
    flex-direction: column;
    gap: 10px;
    margin-top: 8px;
  }

  label {
    display: flex;
    flex-direction: column;
    gap: 4px;
    font-size: 13px;
    color: #a1a1aa;
  }

  input {
    padding: 6px 8px;
    font: inherit;
    font-size: 13px;
    color: #e2e8f0;
    background: #252525;
    border: 1px solid #3a3a3a;
    border-radius: 4px;
  }

  input:focus {
    outline: none;
    border-color: #52525b;
  }

  button {
    padding: 5px 10px;
    font: inherit;
    font-size: 12px;
    color: #e2e8f0;
    background: #2a2a2a;
    border: 1px solid #3a3a3a;
    border-radius: 6px;
    cursor: pointer;
  }

  button:hover:not(:disabled) {
    background: #333;
  }

  button:disabled {
    opacity: 0.5;
    cursor: default;
  }

  button.danger {
    color: #f87171;
    border-color: #5a2a2a;
  }
</style>
