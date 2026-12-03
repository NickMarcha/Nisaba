<script lang="ts">
  // One line per merge notice above the note: a property both sides set, lines
  // both sides edited, or a note the server brought back or renamed. Notices
  // live in the doc (or the manifest), so dismissing one dismisses it for
  // everyone.
  import type { LoroDoc } from 'loro-crdt';
  import type { Vault } from '../sync/vault.ts';
  import type { LiveIndex } from '../index/live.svelte.ts';
  import { readNotices, bodyAt, type Notice } from '../sync/notices.ts';
  import { authorOf, joinNames } from '../sync/authors.ts';
  import { readProps, type PropValue } from '../sync/docmodel.ts';
  import { entryOf } from '../sync/manifest.ts';
  import DiffView from './DiffView.svelte';
  import type { Unseen } from '../sync/recent.svelte.ts';

  let {
    doc,
    id,
    vault,
    live,
    readOnly,
    arrived = null,
    onHideArrived = () => {},
  }: {
    doc: LoroDoc;
    id: string;
    vault: Vault;
    live: LiveIndex;
    readOnly: boolean;
    /** Opened from the changes list: what others changed since you were last here. */
    arrived?: Unseen | null;
    onHideArrived?: () => void;
  } = $props();
  let showArrived = $state(false);

  // svelte-ignore state_referenced_locally
  let notices = $state<Notice[]>(readNotices(doc));
  let fileNotes = $state<{ restored: boolean; collision: { wanted: string } | null }>({ restored: false, collision: null });
  let open = $state<string | null>(null);
  let error = $state<string | null>(null);

  $effect(() => {
    const d = doc;
    notices = readNotices(d);
    return d.subscribe(() => (notices = readNotices(d)));
  });

  $effect(() => {
    const read = () => {
      const e = entryOf(vault.manifest, id);
      const c = e?.get('collision') as { wanted?: unknown } | undefined;
      fileNotes = {
        restored: e?.get('restoredAfterDelete') !== undefined,
        collision: c && typeof c.wanted === 'string' ? { wanted: c.wanted } : null,
      };
    };
    read();
    return vault.onFilesChange(read);
  });

  const self = $derived(vault.client.peer);
  const names = (peers: string[]) => joinNames(peers.map((p) => authorOf(vault.manifest, doc, p, self)));
  const whose = (name: string) => (name === 'you' ? 'your' : `${name}’s`);

  function show(v: PropValue): string {
    if (v === null || v === undefined || v === '') return 'empty';
    if (Array.isArray(v)) return v.map(String).join(', ');
    if (typeof v === 'object') return 'a nested value';
    return `“${String(v)}”`;
  }

  function act(fn: () => void) {
    error = null;
    try {
      fn();
    } catch (e) {
      error = e instanceof Error ? e.message : String(e);
    }
  }

  const current = (key: string) => readProps(doc)[key] ?? null;
  const same = (a: unknown, b: unknown) => JSON.stringify(a ?? null) === JSON.stringify(b ?? null);
</script>

{#if notices.length || fileNotes.restored || fileNotes.collision || arrived}
  <div class="notices" data-testid="notices">
    {#if arrived}
      <div class="notice recent" data-testid="notice" data-kind="recent">
        <span class="text">{names(arrived.peers)} changed this note since you were last here ({arrived.count} change{arrived.count === 1 ? '' : 's'}).</span>
        <button aria-expanded={showArrived} onclick={() => (showArrived = !showArrived)}>{showArrived ? 'Hide changes' : 'Show changes'}</button>
        <button onclick={onHideArrived}>Dismiss</button>
      </div>
      {#if showArrived}
        <div class="changes">
          <DiffView {live} old={bodyAt(doc, arrived.from)} next={doc.getText('body').toString()} oldLabel="before" newLabel="now" />
        </div>
      {/if}
    {/if}
    {#if fileNotes.restored}
      <div class="notice" data-testid="notice" data-kind="restored">
        <span class="text">This note was deleted on another device while it was being edited, so it was brought back.</span>
        {#if !readOnly}
          <button onclick={() => act(() => void vault.remove(id))}>Delete it</button>
          <button onclick={() => act(() => vault.dismissFileNotice(id, 'restoredAfterDelete'))}>Dismiss</button>
        {/if}
      </div>
    {/if}
    {#if fileNotes.collision}
      <div class="notice" data-testid="notice" data-kind="collision">
        <span class="text">Another note was already called {fileNotes.collision.wanted}, so this one got a different name.</span>
        {#if !readOnly}
          <button onclick={() => act(() => vault.dismissFileNotice(id, 'collision'))}>Dismiss</button>
        {/if}
      </div>
    {/if}
    {#each notices as n (n.id)}
      {@const mine = names(n.mineBy)}
      {@const theirs = names(n.theirsBy)}
      <div class="notice" data-testid="notice" data-kind={n.kind}>
        {#if n.kind === 'property'}
          {@const now = current(n.key)}
          <span class="text">
            {theirs} set <b>{n.key}</b> to {show(n.theirsValue)} and {mine} set it to {show(n.mineValue)} while apart. It is now {show(now)}.
          </span>
          {#if !readOnly}
            {#each [n.mineValue, n.theirsValue] as v, i (i)}
              {#if !same(v, now)}
                <button onclick={() => act(() => (v === null ? vault.deleteProp(doc, n.key) : vault.setProp(doc, n.key, v)))}>Use {show(v)}</button>
              {/if}
            {/each}
          {/if}
        {:else}
          <span class="text">
            {theirs} and {mine} both edited {#if n.excerpt}“{n.excerpt}”{:else}the same lines{/if}{n.count > 1 ? ` and ${n.count - 1} more line${n.count > 2 ? 's' : ''} nearby` : ''} while apart. Both edits were kept.
          </span>
          <button aria-expanded={open === n.id} onclick={() => (open = open === n.id ? null : n.id)}>{open === n.id ? 'Hide changes' : 'Show changes'}</button>
          {#if !readOnly}
            <button title="Make the text and properties what they were in {whose(mine)} version before the merge. History keeps everything." onclick={() => act(() => vault.restoreVersion(doc, n.mine, `use ${whose(mine)} version`))}>Use {whose(mine)} version</button>
            <button title="Make the text and properties what they were in {whose(theirs)} version before the merge. History keeps everything." onclick={() => act(() => vault.restoreVersion(doc, n.theirs, `use ${whose(theirs)} version`))}>Use {whose(theirs)} version</button>
          {/if}
        {/if}
        {#if !readOnly}
          <button onclick={() => act(() => vault.dismissNotice(doc, n.id))}>Dismiss</button>
        {/if}
      </div>
      {#if n.kind === 'lines' && open === n.id}
        <div class="changes">
          <DiffView {live} old={bodyAt(doc, n.theirs)} next={bodyAt(doc, n.mine)} oldLabel="{whose(theirs)} version" newLabel="{whose(mine)} version" />
        </div>
      {/if}
    {/each}
    {#if error}<p class="error">{error}</p>{/if}
  </div>
{/if}

<style>
  .notices {
    flex-shrink: 0;
    border-bottom: 1px solid #2a2a2a;
    font-size: 13px;
  }

  .notice {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: 8px;
    padding: 6px 16px;
    background: #1f1a0e;
    border-left: 3px solid #d4a72c;
  }

  .notice.recent {
    background: #16181d;
    border-left-color: #60a5fa;
  }

  .notice + .notice {
    border-top: 1px solid #2a2a2a;
  }

  .text {
    flex: 1;
    min-width: 240px;
    color: #e2e8f0;
  }

  button {
    padding: 2px 8px;
    font: inherit;
    font-size: 12px;
    color: #e2e8f0;
    background: #262626;
    border: 1px solid #3f3f46;
    border-radius: 4px;
    cursor: pointer;
  }

  button:hover {
    background: #303030;
  }

  .changes {
    padding: 8px 16px;
  }

  .error {
    margin: 0;
    padding: 4px 16px;
    color: #fca5a5;
  }
</style>
