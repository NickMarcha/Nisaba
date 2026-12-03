<script lang="ts">
  // A note's history: sessions on the left (who, when, what), and on the right
  // the differences between two versions, with restore buttons when the
  // second version is the current one. Restores are new edits, so later
  // work by others stays and history keeps everything.
  import type { Frontiers, LoroDoc } from 'loro-crdt';
  import type { Vault } from '../sync/vault.ts';
  import type { LiveIndex } from '../index/live.svelte.ts';
  import { bodyAtVersion, historyGroups, propsAt, readVersions, type HistoryGroup, type NamedVersion } from '../sync/history.ts';
  import { authorOf } from '../sync/authors.ts';
  import { readPeers } from '../sync/manifest.ts';
  import { colorClassFor } from '../settings.ts';
  import type { PropValue } from '../sync/docmodel.ts';
  import DiffView from './DiffView.svelte';

  let { doc, vault, live, readOnly, onClose }: { doc: LoroDoc; vault: Vault; live: LiveIndex; readOnly: boolean; onClose: () => void } = $props();

  // svelte-ignore state_referenced_locally
  let groups = $state<HistoryGroup[]>(historyGroups(doc));
  // svelte-ignore state_referenced_locally
  let versions = $state<NamedVersion[]>(readVersions(doc));
  // svelte-ignore state_referenced_locally
  let now = $state<Frontiers>(doc.frontiers());
  let fromKey = $state('');
  let toKey = $state('now');
  let selected = $state<string | null>(null);
  let naming = $state('');
  let error = $state<string | null>(null);
  let message = $state<string | null>(null);

  $effect(() => {
    const d = doc;
    let timer: ReturnType<typeof setTimeout> | null = null;
    const off = d.subscribe(() => {
      if (timer) return;
      timer = setTimeout(() => {
        timer = null;
        groups = historyGroups(d);
        versions = readVersions(d);
        now = d.frontiers();
      }, 200);
    });
    return () => {
      off();
      if (timer) clearTimeout(timer);
    };
  });

  // Start on the latest session.
  $effect(() => {
    if (selected === null && groups.length) pick(groups[0]);
  });

  type Option = { key: string; label: string; version: Frontiers };
  const fmt = new Intl.DateTimeFormat(undefined, { day: 'numeric', month: 'short', hour: '2-digit', minute: '2-digit' });
  const time = (s: number) => fmt.format(new Date(s * 1000));
  const who = (peer: string) => authorOf(vault.manifest, doc, peer, vault.client.peer);

  const options = $derived.by((): Option[] => {
    const out: Option[] = [{ key: 'now', label: 'Now', version: now }];
    for (const v of versions) out.push({ key: `v:${v.id}`, label: `“${v.name}”`, version: v.version });
    for (const g of groups) {
      out.push({ key: `a:${g.key}`, label: `After ${who(g.peer).label}, ${time(g.end)}`, version: g.after });
      out.push({ key: `b:${g.key}`, label: `Before ${who(g.peer).label}, ${time(g.start)}`, version: g.before });
    }
    return out;
  });
  const versionOf = (key: string) => options.find((o) => o.key === key)?.version ?? now;
  const labelOf = (key: string) => options.find((o) => o.key === key)?.label ?? 'Now';

  function pick(g: HistoryGroup) {
    selected = g.key;
    fromKey = `b:${g.key}`;
    toKey = `a:${g.key}`;
    message = null;
  }

  function compareWithNow(key: string) {
    fromKey = key;
    toKey = 'now';
    message = null;
  }

  const from = $derived(versionOf(fromKey));
  const to = $derived(versionOf(toKey));
  const toNow = $derived(toKey === 'now');
  const texts = $derived({ old: bodyAtVersion(doc, from), next: toNow ? doc.getText('body').toString() : bodyAtVersion(doc, to), at: now });
  const propChanges = $derived.by(() => {
    void now;
    const a = propsAt(doc, from);
    const b = toNow ? propsAt(doc, doc.frontiers()) : propsAt(doc, to);
    const keys = [...new Set([...Object.keys(a), ...Object.keys(b)])].filter((k) => k !== 'id');
    return keys
      .filter((k) => JSON.stringify(a[k] ?? null) !== JSON.stringify(b[k] ?? null))
      .map((k) => ({ key: k, old: a[k], next: b[k] }));
  });

  function show(v: PropValue | undefined): string {
    if (v === undefined) return '(none)';
    if (v === null || v === '') return '(empty)';
    if (Array.isArray(v)) return v.map(String).join(', ');
    if (typeof v === 'object') return '(nested value)';
    return String(v);
  }

  function act(fn: () => void, done: string) {
    error = null;
    message = null;
    try {
      fn();
      message = done;
    } catch (e) {
      error = e instanceof Error ? e.message : String(e);
    }
  }

  function describe(msgs: string[]): string {
    const out = msgs.map((m) => (m.startsWith('external edit') ? 'edited on disk' : m === 'seed' ? 'added from disk' : m)).filter((m) => m !== 'register peer');
    return [...new Set(out)].slice(0, 3).join(', ');
  }
</script>

<div class="history" data-testid="history">
  <div class="list">
    <div class="list-head">
      <span>History</span>
      <button onclick={onClose} data-testid="history-close">Back to note</button>
    </div>
    {#if versions.length}
      <div class="label">Named versions</div>
      {#each versions as v (v.id)}
        <button class="row" class:selected={fromKey === `v:${v.id}`} onclick={() => compareWithNow(`v:${v.id}`)} data-testid="named-version">
          <span class="title">“{v.name}”</span>
          <span class="meta">{who(v.peer).label}, {fmt.format(new Date(v.at))}</span>
        </button>
      {/each}
      <div class="label">Sessions</div>
    {/if}
    {#each groups as g (g.key)}
      {@const a = who(g.peer)}
      {@const device = readPeers(vault.manifest)[g.peer]?.device}
      <button class="row" class:selected={selected === g.key} onclick={() => pick(g)} data-testid="history-group" data-peer={g.peer}>
        <span class="title"><span class="dot {colorClassFor(a.key)}"></span>{a.label}{#if device}<span class="device"> · {device}</span>{/if}</span>
        <span class="meta">{time(g.start)}{g.end - g.start >= 60 ? `–${fmt.format(new Date(g.end * 1000)).split(', ').pop()}` : ''} · {g.changes} change{g.changes === 1 ? '' : 's'}</span>
        {#if describe(g.messages)}<span class="meta">{describe(g.messages)}</span>{/if}
      </button>
    {/each}
  </div>

  <div class="detail">
    <div class="compare">
      <label>From <select bind:value={fromKey} data-testid="history-from">{#each options as o (o.key)}<option value={o.key}>{o.label}</option>{/each}</select></label>
      <label>to <select bind:value={toKey} data-testid="history-to">{#each options as o (o.key)}<option value={o.key}>{o.label}</option>{/each}</select></label>
      {#if !toNow}<button onclick={() => compareWithNow(toKey)}>Compare “to” with now</button>{/if}
    </div>

    {#if error}<p class="error">{error}</p>{/if}
    {#if message}<p class="ok" data-testid="history-message">{message}</p>{/if}

    <section>
      <h3>Properties</h3>
      {#if propChanges.length === 0}
        <p class="none">No property changes.</p>
      {:else}
        <table>
          <thead><tr><th>Property</th><th>{labelOf(fromKey)}</th><th>{labelOf(toKey)}</th>{#if toNow && !readOnly}<th></th>{/if}</tr></thead>
          <tbody>
            {#each propChanges as c (c.key)}
              <tr data-testid="history-prop" data-key={c.key}>
                <td>{c.key}</td>
                <td class="old">{show(c.old)}</td>
                <td class="new">{show(c.next)}</td>
                {#if toNow && !readOnly}
                  <td>
                    <button
                      onclick={() => act(() => (c.old === undefined ? vault.deleteProp(doc, c.key) : vault.setProp(doc, c.key, c.old)), `Restored ${c.key}.`)}
                      data-testid="restore-prop">Restore</button>
                  </td>
                {/if}
              </tr>
            {/each}
          </tbody>
        </table>
      {/if}
    </section>

    <section>
      <h3>Text</h3>
      {#key `${fromKey}|${toKey}|${toNow ? JSON.stringify(texts.at) : ''}`}
        <DiffView
          {live}
          old={texts.old}
          next={texts.next}
          oldLabel={labelOf(fromKey)}
          newLabel={labelOf(toKey)}
          onRestore={toNow && !readOnly ? (b) => act(() => vault.restoreLines(doc, b), 'Restored the lines.') : undefined}
        />
      {/key}
    </section>

    {#if !readOnly}
      <section class="actions">
        {#if toNow}
          <button onclick={() => act(() => vault.restoreVersion(doc, from, `restore ${labelOf(fromKey)}`), 'Restored the note. The version before is in the history.')} data-testid="restore-version">
            Restore the whole note to {labelOf(fromKey)}
          </button>
        {/if}
        <form
          onsubmit={(e) => {
            e.preventDefault();
            act(() => vault.nameVersion(doc, naming, from), `Named the version “${naming.trim()}”.`);
            naming = '';
          }}
        >
          <input bind:value={naming} placeholder="Name for “{labelOf(fromKey)}”" aria-label="Version name" data-testid="version-name" />
          <button type="submit" disabled={!naming.trim()}>Name version</button>
        </form>
      </section>
    {/if}
  </div>
</div>

<style>
  .history {
    flex: 1;
    min-height: 0;
    display: grid;
    grid-template-columns: minmax(220px, 300px) 1fr;
    font-size: 13px;
  }

  .list {
    overflow-y: auto;
    border-right: 1px solid #2a2a2a;
  }

  .list-head {
    display: flex;
    align-items: center;
    justify-content: space-between;
    padding: 8px 12px;
    border-bottom: 1px solid #2a2a2a;
    color: #f5f5f5;
    font-weight: 600;
  }

  .label {
    padding: 8px 12px 4px;
    font-size: 11px;
    color: #71717a;
  }

  .row {
    display: flex;
    flex-direction: column;
    gap: 2px;
    width: 100%;
    padding: 6px 12px;
    font: inherit;
    text-align: left;
    color: #e2e8f0;
    background: none;
    border: none;
    border-bottom: 1px solid #1f1f1f;
    cursor: pointer;
  }

  .row:hover {
    background: #1f1f1f;
  }

  .row.selected {
    background: #262626;
  }

  .title {
    display: flex;
    align-items: center;
    gap: 6px;
  }

  .device,
  .meta {
    color: #a1a1aa;
    font-size: 12px;
  }

  .dot {
    width: 8px;
    height: 8px;
    border-radius: 50%;
    background: #71717a;
  }

  .dot.peer-0 { background: #d4a72c; }
  .dot.peer-1 { background: #57ab5a; }
  .dot.peer-2 { background: #e5534b; }
  .dot.peer-3 { background: #986ee2; }
  .dot.peer-4 { background: #39c5cf; }
  .dot.peer-5 { background: #dd7c3b; }

  .detail {
    overflow-y: auto;
    padding: 12px 16px;
    display: flex;
    flex-direction: column;
    gap: 16px;
  }

  .compare {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: 12px;
    color: #a1a1aa;
  }

  select,
  input {
    margin-left: 4px;
    padding: 3px 6px;
    font: inherit;
    color: #e2e8f0;
    background: #1a1a1a;
    border: 1px solid #3f3f46;
    border-radius: 4px;
  }

  select {
    max-width: 260px;
  }

  h3 {
    margin: 0 0 6px;
    font-size: 12px;
    font-weight: 600;
    color: #a1a1aa;
  }

  table {
    width: 100%;
    border-collapse: collapse;
  }

  th,
  td {
    padding: 4px 8px;
    text-align: left;
    border-bottom: 1px solid #262626;
  }

  th {
    font-weight: 500;
    color: #a1a1aa;
  }

  td.old {
    color: #fca5a5;
  }

  td.new {
    color: #86efac;
  }

  .none {
    margin: 0;
    color: #71717a;
  }

  .actions {
    display: flex;
    flex-wrap: wrap;
    gap: 12px;
    align-items: center;
  }

  .actions form {
    display: flex;
    gap: 6px;
  }

  button {
    padding: 3px 8px;
    font: inherit;
    font-size: 12px;
    color: #e2e8f0;
    background: #262626;
    border: 1px solid #3f3f46;
    border-radius: 4px;
    cursor: pointer;
  }

  .row,
  .row:hover {
    font-size: 13px;
  }

  button:disabled {
    opacity: 0.5;
    cursor: default;
  }

  .error {
    margin: 0;
    color: #fca5a5;
  }

  .ok {
    margin: 0;
    color: #86efac;
  }
</style>
