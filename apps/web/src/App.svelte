<script lang="ts">
  import type { LoroDoc } from 'loro-crdt';
  import Placeholder from './components/Placeholder.svelte';
  import logo from './lib/nisaba-logo.svg?url';
  import NoteList from './components/NoteList.svelte';
  import NoteEditor from './components/NoteEditor.svelte';
  import PropertiesPanel from './components/PropertiesPanel.svelte';
  import NoticeBar from './components/NoticeBar.svelte';
  import ChangesList from './components/ChangesList.svelte';
  import HistoryPane from './components/HistoryPane.svelte';
  import { RecentChanges, type Unseen } from './sync/recent.svelte.ts';
  import LinksPanel from './components/LinksPanel.svelte';
  import SearchResults from './components/SearchResults.svelte';
  import SettingsPane from './components/SettingsPane.svelte';
  import { ServerStatus } from './serverStatus.svelte.ts';
  import { desktop, type DesktopState, type UpdateInfo } from './desktop.ts';
  import ViewPane from './views/ViewPane.svelte';
  import { LiveIndex } from './index/live.svelte.ts';
  import { VIEWS_DIR, emptyView, prefs } from './views/viewfile.ts';
  import { storeName, type Session } from './session.ts';
  import type { Mode } from './types.ts';
  import { colorClassFor, getName, getServerUrl, setName, setServerUrl, type ServerSettings } from './settings.ts';

  let { session, server, app, onRequestWrite }: { session: Session; server: ServerSettings; app: DesktopState | null; onRequestWrite: () => void } = $props();

  // main.ts mounts a new App for every session, so these never change.
  // svelte-ignore state_referenced_locally
  const client = session.client;
  // svelte-ignore state_referenced_locally
  const vault = session.vault;
  // svelte-ignore state_referenced_locally
  const live = new LiveIndex(session.indexer);
  // svelte-ignore state_referenced_locally
  const serverStatus = new ServerStatus(server);
  // svelte-ignore state_referenced_locally
  const recent = new RecentChanges(client, storeName(server), getName);
  /** The changes entry the open note was opened from, to show what changed. */
  let arrived = $state<Unseen | null>(null);
  let historyOpen = $state(false);
  const readOnly = client.readOnly;
  const MODE_KEY = 'nisaba-web-editor-mode';

  let files = $state(vault.files());
  let status = $state(client.status);
  let statusDetail = $state(client.statusDetail);
  let pending = $state(client.pending);
  let online = $state(navigator.onLine);
  let selectedId = $state<string | null>(idFromHash());
  let viewId = $state<string | null>(viewFromHash());
  let query = $state('');
  let doc = $state.raw<LoroDoc | null>(null);
  let docId = $state<string | null>(null);
  let mode = $state<Mode>((localStorage.getItem(MODE_KEY) as Mode) || 'edit');
  // svelte-ignore state_referenced_locally
  let section = $state<'notes' | 'views' | 'changes' | 'settings'>(viewId !== null ? 'views' : 'notes');
  let update = $state<UpdateInfo | null>(null);
  let error = $state<string | null>(null);
  let serverInput = $state(getServerUrl());
  let nameInput = $state(getName());
  let seenListed = $state(false);
  const user = { name: getName(), colorClassName: colorClassFor(getName()) };

  function idFromHash(): string | null {
    const m = location.hash.match(/note=([^&]+)/);
    return m ? decodeURIComponent(m[1]) : null;
  }

  /** `null` for no view, `''` for "All notes". */
  function viewFromHash(): string | null {
    const m = location.hash.match(/view=([^&]*)/);
    return m ? (m[1] === 'all' ? '' : decodeURIComponent(m[1])) : null;
  }

  function select(id: string | null) {
    if (id !== arrived?.id) arrived = null;
    if (id !== selectedId) historyOpen = false;
    selectedId = id;
    seenListed = false;
    section = 'notes';
    history.replaceState(null, '', id ? `#note=${encodeURIComponent(id)}` : location.pathname + location.search);
  }

  function showView(id: string | null) {
    viewId = id ?? '';
    section = 'views';
    prefs.set('last', viewId);
    history.replaceState(null, '', `#view=${viewId ? encodeURIComponent(viewId) : 'all'}`);
  }

  function showSection(s: 'notes' | 'views' | 'changes' | 'settings') {
    if (s === 'settings' || s === 'changes') section = s;
    else if (s === 'views') showView(viewId ?? prefs.get<string>('last', ''));
    else if (selectedId) select(selectedId);
    else section = 'notes';
  }

  async function newView() {
    // The index worker has the core, which writes a view file's frontmatter.
    const props = await live.call('viewProps', { view: emptyView('New view') }).then(
      (r) => r.props,
      (e) => {
        error = e instanceof Error ? e.message : String(e);
        return null;
      },
    );
    if (!props) return;
    const made = attempt(() => vault.create(`${VIEWS_DIR}New view.md`, '', props));
    if (made) showView(made.id);
  }

  const viewEntry = $derived(viewId ? (live.views.find((v) => v.id === viewId) ?? null) : null);
  const indexNote = $derived.by(() => {
    if (live.state === 'failed') return `Search and views are not available: ${session.indexer.error ?? 'the index did not start'}`;
    const info = live.info;
    if (!readOnly && info?.storage === 'memory') {
      const why = info.fallback === 'missing' ? `this ${app ? 'webview' : 'browser'} has no OPFS` : 'OPFS could not be opened';
      return `Search index in memory: ${why}, so it is rebuilt at each ${app ? 'launch' : 'visit'}.`;
    }
    return null;
  });

  $effect(() => {
    const offs = [
      () => live.destroy(),
      () => recent.destroy(),
      () => serverStatus.stop(),
      vault.onFilesChange(() => (files = vault.files())),
      client.onStatus(() => {
        status = client.status;
        statusDetail = client.statusDetail;
      }),
      client.onPending(() => (pending = client.pending)),
      client.onReplaced((from, to) => {
        if (selectedId === from) select(to);
      }),
    ];
    const net = () => (online = navigator.onLine);
    addEventListener('online', net);
    addEventListener('offline', net);
    return () => {
      offs.forEach((off) => off());
      removeEventListener('online', net);
      removeEventListener('offline', net);
    };
  });

  // Open the selected note's doc.
  $effect(() => {
    const id = selectedId;
    if (!id) {
      doc = null;
      docId = null;
      return;
    }
    let cancelled = false;
    vault.open(id).then(
      (d) => {
        if (cancelled) return;
        doc = d;
        docId = id;
      },
      (e) => (error = String(e)),
    );
    return () => {
      cancelled = true;
    };
  });

  // The open note gets no "changed" marker; leaving it counts as having seen it.
  $effect(() => {
    const id = docId;
    if (!id) return;
    recent.open = id;
    recent.seen(id);
    return () => {
      recent.seen(id);
      if (recent.open === id) recent.open = null;
    };
  });
  const unseenCount = $derived(Object.keys(recent.unseen).length);
  const unseenIds = $derived(new Set(Object.keys(recent.unseen)));

  const selectedPath = $derived(files.find((f) => f.id === selectedId)?.path ?? null);
  const paths = $derived(files.map((f) => f.path));

  // A note deleted elsewhere closes here.
  $effect(() => {
    if (selectedPath) seenListed = true;
    else if (seenListed && selectedId) select(null);
  });

  $effect(() => {
    localStorage.setItem(MODE_KEY, mode);
  });

  function attempt<T>(fn: () => T): T | undefined {
    try {
      const r = fn();
      error = null;
      return r;
    } catch (e) {
      error = e instanceof Error ? e.message : String(e);
      return undefined;
    }
  }

  function createNote() {
    const made = attempt(() => vault.create());
    if (made) select(made.id);
  }

  function rename(id: string, path: string): string | null {
    try {
      vault.rename(id, path);
      return null;
    } catch (e) {
      return e instanceof Error ? e.message : String(e);
    }
  }

  async function remove(id: string) {
    try {
      await vault.remove(id);
      if (selectedId === id) select(null);
    } catch (e) {
      error = String(e);
    }
  }

  function connect() {
    setServerUrl(serverInput);
    location.reload();
  }

  // The desktop app looks for a new release once, a little after start.
  $effect(() => {
    if (!app) return;
    const t = setTimeout(() => {
      desktop.checkUpdate().then(
        (u) => (update = u),
        () => {},
      );
    }, 5000);
    return () => clearTimeout(t);
  });

  const vaultName = $derived(app?.vault ? app.vault.split(/[\\/]/).filter(Boolean).pop() ?? app.vault : null);
  const showSettings = $derived(!!app || !!serverStatus.vault || !!serverStatus.upstream || !!serverStatus.agentTokens);
  const heldDeletes = $derived(serverStatus.vault?.paused_deletes.count ?? 0);

  const statusText = $derived.by(() => {
    if (status === 'unauthorized') return 'Wrong or missing token';
    if (status === 'failed') return statusDetail || 'The server refused the connection';
    const unsent = pending === 1 ? '1 note not sent yet' : `${pending} notes not sent yet`;
    if (status === 'online') return pending && !readOnly ? `Online, ${unsent}` : 'Online';
    if (status === 'connecting') return 'Connecting';
    const base = online ? 'Cannot reach the server' : 'Offline';
    return pending && !readOnly ? `${base}, ${unsent}` : base;
  });
</script>

<div class="app">
  <aside class="sidebar">
    <div class="brand">
      <img src={logo} alt="" />
      <span>Nisaba</span>
    </div>
    {#if app}
      <div class="vault-row">
        <span class="vault-name" title={app.vault ?? ''} data-testid="vault-name">{vaultName}</span>
        <button onclick={() => showSection('settings')} data-testid="switch-vault">Switch</button>
      </div>
    {:else}
      <form class="server" onsubmit={(e) => { e.preventDefault(); connect(); }}>
        <input type="text" bind:value={serverInput} placeholder="Server, e.g. https://host#token=..." aria-label="Server address" />
        <button type="submit">Connect</button>
      </form>
    {/if}
    <div class="actions">
      <button class="new" onclick={createNote} disabled={readOnly} data-testid="new-note">New note</button>
    </div>
    <div class="tabs" role="tablist">
      <button role="tab" aria-selected={section === 'notes'} class:active={section === 'notes'} onclick={() => showSection('notes')} data-testid="tab-notes">Notes</button>
      <button role="tab" aria-selected={section === 'views'} class:active={section === 'views'} onclick={() => showSection('views')} data-testid="tab-views">Views</button>
      <button role="tab" aria-selected={section === 'changes'} class:active={section === 'changes'} onclick={() => showSection('changes')} data-testid="tab-changes" title="Notes others changed since you were last here">
        Changes{#if unseenCount}<span class="count" data-testid="changes-count">{unseenCount}</span>{/if}
      </button>
    </div>
    {#if section === 'changes'}
      <ChangesList {recent} {vault} {files} onOpen={(u) => { select(u.id); arrived = u; }} />
    {:else if section === 'views'}
      <div class="views" data-testid="view-list">
        <button class="row" class:selected={viewId === ''} onclick={() => showView(null)} data-testid="view-all">All notes</button>
        {#each live.views as v (v.id)}
          <button class="row" class:selected={viewId === v.id} onclick={() => showView(v.id)} data-testid="view-item" data-id={v.id} title={v.path}>
            {v.view.name || v.path.slice(VIEWS_DIR.length).replace(/\.md$/i, '')}
            <span class="layout">{v.view.layout}</span>
          </button>
        {/each}
        {#if !readOnly}<button class="add" onclick={newView} data-testid="new-view">New view</button>{/if}
      </div>
    {:else}
      <div class="search">
        <input type="search" placeholder="Search notes" bind:value={query} aria-label="Search notes" data-testid="search" onkeydown={(e) => e.key === 'Escape' && (query = '')} />
      </div>
      {#if query.trim()}
        <SearchResults {live} {query} {selectedId} onSelect={select} />
      {:else}
        <NoteList {files} {selectedId} {readOnly} unseen={unseenIds} onSelect={select} onRename={rename} onDelete={remove} />
      {/if}
    {/if}
    <footer>
      <div class="status" data-testid="status" data-status={status}>{statusText}</div>
      {#if indexNote}<div class="index-note" data-testid="index-note" title={live.info?.reason ?? ''}>{indexNote}</div>{/if}
      <label class="name">
        <span>Your name</span>
        <input bind:value={nameInput} onchange={() => setName(nameInput)} title="Shown next to your cursor. Applies after a reload." />
      </label>
      {#if showSettings}
        <button class="settings-link" class:active={section === 'settings'} onclick={() => showSection('settings')} data-testid="open-settings">Settings</button>
      {/if}
    </footer>
  </aside>

  <main>
    {#if readOnly}
      <div class="notice" data-testid="readonly-notice">
        <span>Nisaba is open in another tab of this browser, which does the editing. This tab is read-only and shows changes as they arrive.</span>
        <button onclick={onRequestWrite} data-testid="edit-here">Edit in this tab</button>
      </div>
    {/if}
    {#if serverStatus.vault?.missing}
      <div class="notice error" data-testid="vault-missing-notice">
        <span>The vault folder {serverStatus.vault.vault} cannot be found. If it is on a removable drive, connect it again. Notes are kept, and changes are written to the folder when it is back.</span>
      </div>
    {/if}
    {#if heldDeletes > 0 && section !== 'settings'}
      <div class="notice" data-testid="held-deletes-notice">
        <span>{heldDeletes} files disappeared from the vault folder at once. Nisaba has not deleted them from your notes yet.</span>
        <button onclick={() => showSection('settings')}>Review</button>
      </div>
    {/if}
    {#if update}
      <div class="notice" data-testid="update-notice">
        <span>Nisaba {update.version} is available (you have {update.current}).</span>
        <span class="notice-actions">
          <button onclick={() => desktop.installUpdate().catch((e) => (error = String(e)))}>Install and restart</button>
          <button onclick={() => (update = null)}>Later</button>
        </span>
      </div>
    {/if}
    {#if error}
      <div class="notice error">
        <span>{error}</span>
        <button onclick={() => (error = null)}>Dismiss</button>
      </div>
    {/if}

    {#if section === 'settings'}
      <SettingsPane status={serverStatus} {app} {server} />
    {:else if section === 'views'}
      {#if viewId && !viewEntry}
        <Placeholder message={live.state === 'ready' ? 'This view no longer exists.' : 'Loading the index'} />
      {:else}
        <ViewPane {live} {vault} {readOnly} entry={viewEntry} onOpen={select} onSelectView={(id) => showView(id)} />
      {/if}
    {:else if status === 'unauthorized' && files.length === 0}
      <Placeholder message="The server refused the token. Open the page with #token=... or enter the address with its token in the sidebar." />
    {:else if doc && docId && selectedId === docId}
      <div class="toolbar">
        <span class="path" data-testid="note-path">{selectedPath ?? 'Not in the file list yet'}</span>
        <div class="modes" role="group" aria-label="View">
          {#each [['edit', 'Edit'], ['source', 'Source'], ['split', 'Split'], ['read', 'Read']] as [m, label] (m)}
            <button class:active={mode === m && !historyOpen} aria-pressed={mode === m && !historyOpen} onclick={() => { mode = m as Mode; historyOpen = false; }}>{label}</button>
          {/each}
          <button class:active={historyOpen} aria-pressed={historyOpen} onclick={() => (historyOpen = !historyOpen)} data-testid="open-history">History</button>
        </div>
      </div>
      {#key docId}
        {#if historyOpen}
          <HistoryPane {doc} {vault} {live} {readOnly} onClose={() => (historyOpen = false)} />
        {:else}
          <NoticeBar {doc} id={docId} {vault} {live} {readOnly} arrived={arrived?.id === docId ? arrived : null} onHideArrived={() => (arrived = null)} />
          <PropertiesPanel {doc} {vault} {readOnly} {live} />
          <NoteEditor {doc} id={docId} {client} {readOnly} {mode} {user} files={paths} />
          <LinksPanel {live} id={docId} onOpen={select} />
        {/if}
      {/key}
    {:else}
      <Placeholder message={files.length ? 'Select a note or create one' : readOnly ? 'No notes yet' : 'No notes yet. Create one with New note.'} />
    {/if}
  </main>
</div>

<style>
  :global(body) {
    margin: 0;
    background: #0f0f0f;
    color: #e2e8f0;
  }

  .app {
    display: flex;
    height: 100vh;
    font-family: system-ui, sans-serif;
    font-size: 14px;
  }

  .sidebar {
    width: 248px;
    flex-shrink: 0;
    display: flex;
    flex-direction: column;
    background: #1a1a1a;
    border-right: 1px solid #2a2a2a;
  }

  .brand {
    display: flex;
    align-items: center;
    gap: 8px;
    padding: 12px 16px;
    font-weight: 600;
    color: #f5f5f5;
    border-bottom: 1px solid #2a2a2a;
  }

  .brand img {
    width: 24px;
    height: 24px;
  }

  .server {
    display: flex;
    gap: 6px;
    padding: 8px 12px;
    border-bottom: 1px solid #2a2a2a;
  }

  .vault-row {
    display: flex;
    align-items: center;
    gap: 6px;
    padding: 8px 12px;
    border-bottom: 1px solid #2a2a2a;
  }

  .vault-name {
    flex: 1;
    min-width: 0;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
    color: #a1a1aa;
    font-size: 13px;
  }

  .settings-link {
    align-self: flex-start;
    padding: 0;
    color: #a1a1aa;
    background: none;
    border: none;
  }

  .settings-link:hover:not(:disabled),
  .settings-link.active {
    color: #f5f5f5;
    background: none;
  }

  .notice-actions {
    display: flex;
    gap: 6px;
  }

  .server input,
  .name input {
    flex: 1;
    min-width: 0;
    padding: 5px 8px;
    font: inherit;
    font-size: 12px;
    color: #a1a1aa;
    background: #252525;
    border: 1px solid #3a3a3a;
    border-radius: 4px;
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

  .actions {
    padding: 8px 12px 0;
  }

  .actions .new {
    width: 100%;
    font-size: 13px;
  }

  .tabs {
    display: flex;
    gap: 16px;
    padding: 0 12px;
    margin-top: 8px;
    border-bottom: 1px solid #2a2a2a;
  }

  .tabs button {
    padding: 6px 0;
    font-size: 13px;
    color: #a1a1aa;
    background: none;
    border: none;
    border-bottom: 2px solid transparent;
    border-radius: 0;
  }

  .tabs button:hover {
    background: none;
    color: #f5f5f5;
  }

  .tabs .count {
    margin-left: 6px;
    padding: 0 5px;
    font-size: 11px;
    color: #0a0a0a;
    background: #d4a72c;
    border-radius: 8px;
  }

  .tabs button.active {
    color: #f5f5f5;
    border-bottom-color: #a1a1aa;
  }

  footer {
    padding: 8px 12px;
    border-top: 1px solid #2a2a2a;
    display: flex;
    flex-direction: column;
    gap: 6px;
    font-size: 12px;
  }

  .status {
    color: #a1a1aa;
  }

  .index-note {
    color: #71717a;
  }

  .search {
    padding: 8px 12px 4px;
  }

  .search input {
    width: 100%;
    box-sizing: border-box;
    padding: 5px 8px;
    font: inherit;
    font-size: 13px;
    color: #e2e8f0;
    background: #252525;
    border: 1px solid #3a3a3a;
    border-radius: 4px;
  }

  .search input:focus {
    outline: none;
    border-color: #52525b;
  }

  .views {
    flex: 1;
    overflow-y: auto;
    display: flex;
    flex-direction: column;
    padding: 4px 0 8px;
  }

  .views .row {
    display: flex;
    justify-content: space-between;
    width: 100%;
    padding: 5px 12px 5px 16px;
    font-size: 13px;
    text-align: left;
    color: #a1a1aa;
    background: none;
    border: none;
    border-radius: 0;
  }

  .views .row:hover {
    background: #252525;
    color: #f5f5f5;
  }

  .views .row.selected {
    background: #2a2a2a;
    color: #f5f5f5;
  }

  .layout {
    color: #71717a;
    font-size: 12px;
  }

  .views .add {
    margin: 8px 12px 0;
  }

  .status[data-status='online'] {
    color: #57ab5a;
  }

  .status[data-status='unauthorized'],
  .status[data-status='failed'] {
    color: #f87171;
  }

  .name {
    display: flex;
    align-items: center;
    gap: 8px;
    color: #71717a;
  }

  main {
    flex: 1;
    min-width: 0;
    display: flex;
    flex-direction: column;
    overflow: hidden;
  }

  .notice {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 12px;
    padding: 8px 16px;
    font-size: 13px;
    color: #e2e8f0;
    background: #1f1d16;
    border-bottom: 1px solid #3a3424;
  }

  .notice.error {
    color: #f87171;
    background: #2a1515;
    border-bottom-color: #3f1f1f;
  }

  .toolbar {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 12px;
    padding: 8px 16px;
    border-bottom: 1px solid #2a2a2a;
  }

  .path {
    color: #a1a1aa;
    font-size: 13px;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  .modes {
    display: flex;
    gap: 4px;
  }

  .modes button {
    color: #a1a1aa;
    background: #1a1a1a;
    border-color: #2a2a2a;
    border-radius: 4px;
  }

  .modes button.active {
    color: #f5f5f5;
    background: #2a2a2a;
  }

  /* Remote cursors (loro-codemirror sets .loro-cursor and the colour class). */
  :global(.loro-cursor.peer-0), :global(.loro-cursor.peer-0::before) { background-color: #d4a72c; }
  :global(.loro-cursor.peer-1), :global(.loro-cursor.peer-1::before) { background-color: #57ab5a; }
  :global(.loro-cursor.peer-2), :global(.loro-cursor.peer-2::before) { background-color: #e5534b; }
  :global(.loro-cursor.peer-3), :global(.loro-cursor.peer-3::before) { background-color: #986ee2; }
  :global(.loro-cursor.peer-4), :global(.loro-cursor.peer-4::before) { background-color: #39c5cf; }
  :global(.loro-cursor.peer-5), :global(.loro-cursor.peer-5::before) { background-color: #dd7c3b; }
  :global(.loro-cursor::before) { color: #0f0f0f; }
  :global(.loro-selection.peer-0) { background-color: #d4a72c55; }
  :global(.loro-selection.peer-1) { background-color: #57ab5a55; }
  :global(.loro-selection.peer-2) { background-color: #e5534b55; }
  :global(.loro-selection.peer-3) { background-color: #986ee255; }
  :global(.loro-selection.peer-4) { background-color: #39c5cf55; }
  :global(.loro-selection.peer-5) { background-color: #dd7c3b55; }
</style>
