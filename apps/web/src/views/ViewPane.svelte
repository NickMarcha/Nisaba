<script lang="ts">
  // One view: a toolbar for its settings and the table, kanban or calendar.
  // A saved view's settings are properties of its file in .nisaba/views/, so
  // changing them is a property edit like any other. "All notes" is not a
  // file; its settings stay on this page until saved as a view.
  import { tick } from 'svelte';
  import { readProps, type PropValue } from '../sync/docmodel.ts';
  import type { Vault } from '../sync/vault.ts';
  import type { LiveIndex, ViewEntry } from '../index/live.svelte.ts';
  import type { Filter, FilterNode, FilterOp, Layout, PropertyType, Row, View } from '../index/types.ts';
  import TableView from './TableView.svelte';
  import KanbanView from './KanbanView.svelte';
  import CalendarView from './CalendarView.svelte';
  import { FILTER_OPS, PSEUDO, VIEWS_DIR, columnLabel, defFor, emptyView, guessType, makeGroup, nodeText, takesValue, topGroup } from './viewfile.ts';

  /** Settings a view file can hold, for converting a file in the provisional format. */
  const VIEW_KEYS = ['name', 'layout', 'filter', 'columns', 'sort', 'group_by', 'date_property'];

  let {
    live,
    vault,
    readOnly,
    entry,
    onOpen,
    onSelectView,
  }: {
    live: LiveIndex;
    vault: Vault;
    readOnly: boolean;
    entry: ViewEntry | null;
    onOpen: (id: string) => void;
    onSelectView: (id: string | null) => void;
  } = $props();

  let draft = $state<View>(emptyView('All notes'));
  // Changes made here show at once; the index catches up a moment later.
  let pending = $state<{ at: number; patch: Partial<View> } | null>(null);
  const view = $derived<View>(entry ? (pending ? { ...entry.view, ...pending.patch } : entry.view) : draft);
  $effect(() => {
    const e = entry;
    const p = pending;
    if (!e || !p) return;
    const caughtUp = Object.entries(p.patch).every(([k, v]) => JSON.stringify(e.view[k as keyof View]) === JSON.stringify(v));
    if (caughtUp) pending = null;
    else {
      const t = setTimeout(() => (pending = null), Math.max(0, 3000 - (Date.now() - p.at)));
      return () => clearTimeout(t);
    }
  });
  const viewKey = $derived(entry?.id ?? 'all');
  const editable = $derived(!readOnly);

  let rows = $state.raw<Row[]>([]);
  let loaded = $state(false);
  let queryMs = $state(0);
  let renderMs = $state(0);
  let keys = $state<string[]>([]);
  let error = $state<string | null>(null);
  let showColumns = $state(false);
  let newFilter = $state<{ property: string; op: FilterOp; value: string }>({ property: '', op: 'eq', value: '' });

  // Run the view's query again whenever the view or the index changes.
  $effect(() => {
    const v = $state.snapshot(view) as View;
    void live.version;
    const key = viewKey;
    let cancelled = false;
    const t0 = performance.now();
    live.call('runView', { view: v }).then(
      async (res) => {
        if (cancelled) return;
        const first = !loaded;
        rows = res.rows;
        queryMs = res.ms;
        loaded = true;
        await tick();
        requestAnimationFrame(() => {
          if (cancelled) return;
          if (first) renderMs = performance.now() - t0;
          (window as unknown as { __nisabaView: unknown }).__nisabaView = { key, layout: v.layout, rows: rows.length, queryMs, renderMs };
        });
      },
      (e) => (error = String(e)),
    );
    return () => {
      cancelled = true;
    };
  });

  // A new view starts counting its first render again.
  $effect(() => {
    void viewKey;
    loaded = false;
    renderMs = 0;
  });

  $effect(() => {
    void live.version;
    live.call('keys', null).then((k) => (keys = k), () => {});
  });

  const schemaFor = (t: unknown) => live.schemaFor(t);

  function typeOf(key: string): { type: PropertyType; def?: ReturnType<typeof defFor> } {
    const def = defFor(key, rows, schemaFor);
    return { type: def?.type ?? guessType(key, rows), def };
  }

  const columns = $derived.by(() => {
    const order = view.columns.length ? view.columns : keys.filter((k) => k !== 'type').slice(0, 6);
    return ['file.name', ...order.filter((k) => k !== 'file.name')];
  });

  const groupBy = $derived(
    view.group_by ?? keys.find((k) => typeOf(k).type === 'select') ?? (keys.includes('status') ? 'status' : null),
  );
  const dateKey = $derived(view.date_property ?? keys.find((k) => typeOf(k).type === 'date') ?? null);

  /** Change the view: the file's properties for a saved view, the page's copy for "All notes". */
  async function update(patch: Partial<View>) {
    error = null;
    const next = { ...view, ...patch } as View;
    if (!entry) {
      draft = next;
      return;
    }
    pending = { at: Date.now(), patch: { ...(pending?.patch ?? {}), ...patch } };
    try {
      const doc = await vault.open(entry.id);
      // The core writes the frontmatter, so nested values are in the same style the file is read back in.
      const { props: want, remove: oldKeys } = await live.call('viewProps', { view: $state.snapshot(next) as View });
      const have = readProps(doc);
      const set: Record<string, PropValue> = {};
      const remove: string[] = [];
      // A file in the provisional format is written whole in the current one.
      // Otherwise only the fields this change is about: the rest of `view` may be older than the file.
      const converting = entry.view.version === 0;
      const keys = converting ? [...new Set([...Object.keys(want), ...VIEW_KEYS, ...oldKeys])] : Object.keys(patch);
      for (const k of keys) {
        if (want[k] === undefined) {
          if (have[k] !== undefined) remove.push(k);
        } else if (JSON.stringify(want[k]) !== JSON.stringify(have[k])) set[k] = want[k];
      }
      // Settings go in the order the core gives them, so view files read the same everywhere.
      if (Object.keys(set).length || remove.length) vault.updateProps(doc, set, remove, converting ? 'edit view (new format)' : 'edit view', Object.keys(want));
    } catch (e) {
      error = e instanceof Error ? e.message : String(e);
    }
  }

  async function saveAs() {
    try {
      const name = view.name && view.name !== 'All notes' ? view.name : 'New view';
      const { props } = await live.call('viewProps', { view: { ...($state.snapshot(view) as View), name } });
      const made = vault.create(`${VIEWS_DIR}${name}.md`, '', props);
      draft = emptyView('All notes');
      onSelectView(made.id);
    } catch (e) {
      error = e instanceof Error ? e.message : String(e);
    }
  }

  async function removeView() {
    if (!entry || !confirm(`Delete the view ${view.name ?? entry.path}? Its file moves to .trash.`)) return;
    await vault.remove(entry.id);
    onSelectView(null);
  }

  async function edit(id: string, key: string, value: PropValue) {
    error = null;
    try {
      const doc = await vault.open(id);
      if (value === null) vault.deleteProp(doc, key);
      else vault.setProp(doc, key, value);
    } catch (e) {
      error = e instanceof Error ? e.message : String(e);
    }
  }

  // The toolbar edits the top group of the filter: whether all or any of its
  // items must match, and its items. Nested groups written in the file show
  // as one item each and can be removed.
  const top = $derived(topGroup(view.filter));

  function setFilterItems(items: FilterNode[], kind = top.kind) {
    void update({ filter: makeGroup(kind, items) });
  }

  function addFilter(e: SubmitEvent) {
    e.preventDefault();
    const f: Filter = { property: newFilter.property.trim(), op: newFilter.op, value: takesValue(newFilter.op) ? newFilter.value.trim() : null };
    if (!f.property) return;
    if (takesValue(f.op) && !f.value) {
      error = 'The filter needs a value.';
      return;
    }
    setFilterItems([...top.items, { cond: f }]);
    newFilter = { ...newFilter, value: '' };
  }

  function toggleColumn(key: string) {
    const cols = columns.filter((c) => c !== 'file.name');
    void update({ columns: cols.includes(key) ? cols.filter((c) => c !== key) : [...cols, key] });
  }

  function sortBy(key: string) {
    const cur = view.sort[0];
    const descending = cur?.property === key ? !cur.descending : false;
    void update({ sort: [{ property: key, descending }, ...view.sort.slice(1).filter((s) => s.property !== key)] });
  }

  const layouts: [Layout, string][] = [
    ['table', 'Table'],
    ['kanban', 'Kanban'],
    ['calendar', 'Calendar'],
  ];
  const allKeys = $derived([...Object.keys(PSEUDO), ...keys]);
</script>

<div class="pane" data-testid="view" data-view={viewKey} data-layout={view.layout}>
  <div class="bar">
    {#if entry}
      <input
        class="name"
        value={view.name ?? ''}
        placeholder="Untitled view"
        readonly={!editable}
        aria-label="View name"
        data-testid="view-name"
        onchange={(e) => update({ name: e.currentTarget.value.trim() || null })}
        onkeydown={(e) => e.key === 'Enter' && e.currentTarget.blur()}
      />
    {:else}
      <span class="name static">All notes</span>
    {/if}
    <div class="modes" role="group" aria-label="Layout">
      {#each layouts as [l, label] (l)}
        <button class:active={view.layout === l} aria-pressed={view.layout === l} data-testid="layout-{l}" onclick={() => update({ layout: l })} disabled={!editable && !!entry}>{label}</button>
      {/each}
    </div>
    {#if view.layout === 'kanban'}
      <label class="field">
        <span>Group by</span>
        <select value={groupBy ?? ''} onchange={(e) => update({ group_by: e.currentTarget.value || null })} data-testid="group-by" disabled={!editable && !!entry}>
          {#if !groupBy}<option value="">Pick a property</option>{/if}
          {#each keys as k (k)}<option value={k}>{k}</option>{/each}
        </select>
      </label>
    {:else if view.layout === 'calendar'}
      <label class="field">
        <span>Date</span>
        <select value={dateKey ?? ''} onchange={(e) => update({ date_property: e.currentTarget.value || null })} data-testid="date-property" disabled={!editable && !!entry}>
          {#if !dateKey}<option value="">Pick a property</option>{/if}
          {#each keys as k (k)}<option value={k}>{k}</option>{/each}
        </select>
      </label>
    {:else}
      <div class="columns">
        <button onclick={() => (showColumns = !showColumns)} aria-expanded={showColumns} data-testid="columns-button">Properties</button>
        {#if showColumns}
          <div class="menu" role="menu">
            {#each allKeys.filter((k) => k !== 'file.name') as k (k)}
              <label><input type="checkbox" checked={columns.includes(k)} onchange={() => toggleColumn(k)} disabled={!editable && !!entry} /> {columnLabel(k)}</label>
            {/each}
          </div>
        {/if}
      </div>
    {/if}
    <span class="count" data-testid="view-count">{rows.length === 1 ? '1 note' : `${rows.length.toLocaleString()} notes`}</span>
    {#if entry}
      {#if editable}<button class="quiet" onclick={removeView}>Delete view</button>{/if}
    {:else if editable}
      <button onclick={saveAs} data-testid="save-view">Save as view</button>
    {/if}
  </div>

  <div class="filters" data-testid="filters">
    {#if top.items.length > 1}
      <select
        class="match"
        value={top.kind}
        aria-label="Match"
        data-testid="filter-match"
        disabled={!editable && !!entry}
        onchange={(e) => setFilterItems(top.items, e.currentTarget.value as 'all' | 'any')}
      >
        <option value="all">Match all</option>
        <option value="any">Match any</option>
      </select>
    {/if}
    {#each top.items as f, i (i + nodeText(f))}
      <span class="filter" data-testid="filter">
        <code>{nodeText(f)}</code>
        {#if editable || !entry}
          <button class="x" aria-label="Remove filter" onclick={() => setFilterItems(top.items.filter((_, j) => j !== i))}>×</button>
        {/if}
      </span>
    {/each}
    {#if editable || !entry}
      <form class="add" onsubmit={addFilter}>
        <input list="view-keys" placeholder="Property" bind:value={newFilter.property} aria-label="Filter property" data-testid="filter-property" />
        <datalist id="view-keys">{#each allKeys as k (k)}<option value={k}></option>{/each}</datalist>
        <select bind:value={newFilter.op} aria-label="Operator" data-testid="filter-op">
          {#each FILTER_OPS as o (o.op)}<option value={o.op}>{o.label}</option>{/each}
        </select>
        {#if takesValue(newFilter.op)}
          <input placeholder="Value" bind:value={newFilter.value} aria-label="Filter value" data-testid="filter-value" />
        {/if}
        <button type="submit" data-testid="filter-add">Add filter</button>
      </form>
    {/if}
    {#each view.errors as e (e)}<span class="err">{e}</span>{/each}
  </div>

  {#if error}<div class="err line">{error}</div>{/if}

  {#if !loaded}
    <p class="note">Loading…</p>
  {:else if view.layout === 'kanban'}
    {#if groupBy}
      <KanbanView {rows} {groupBy} def={typeOf(groupBy).def} fields={columns.filter((c) => c !== 'file.name' && c !== groupBy).slice(0, 2)} readOnly={readOnly} onMove={(id, v) => edit(id, groupBy, v)} {onOpen} />
    {:else}
      <p class="note">Pick a property to group by.</p>
    {/if}
  {:else if view.layout === 'calendar'}
    {#if dateKey}
      <CalendarView {rows} {dateKey} {readOnly} {viewKey} onMove={(id, day) => edit(id, dateKey, day)} {onOpen} />
    {:else}
      <p class="note">Pick a date property.</p>
    {/if}
  {:else}
    {#key viewKey}
      <TableView {rows} {columns} defOf={typeOf} {readOnly} {viewKey} sortKey={view.sort[0] ?? null} onEdit={edit} {onOpen} onSort={sortBy} />
    {/key}
  {/if}
</div>

<style>
  .pane {
    flex: 1;
    min-height: 0;
    display: flex;
    flex-direction: column;
    font-size: 13px;
  }

  .bar {
    display: flex;
    align-items: center;
    gap: 10px;
    padding: 8px 16px;
    border-bottom: 1px solid #2a2a2a;
  }

  .name {
    width: 220px;
    padding: 4px 6px;
    font: inherit;
    font-size: 14px;
    font-weight: 500;
    color: #f5f5f5;
    background: none;
    border: 1px solid transparent;
    border-radius: 4px;
  }

  .name:hover:not([readonly]),
  .name:focus {
    border-color: #2a2a2a;
    outline: none;
  }

  .name.static {
    width: auto;
  }

  button,
  select,
  input {
    padding: 4px 8px;
    font: inherit;
    color: #e2e8f0;
    background: #1a1a1a;
    border: 1px solid #2a2a2a;
    border-radius: 4px;
  }

  button {
    cursor: pointer;
  }

  button:hover:not(:disabled) {
    background: #252525;
  }

  button:disabled {
    opacity: 0.5;
    cursor: default;
  }

  .modes {
    display: flex;
    gap: 4px;
  }

  .modes button {
    color: #a1a1aa;
  }

  .modes button.active {
    color: #f5f5f5;
    background: #2a2a2a;
  }

  .field {
    display: flex;
    align-items: center;
    gap: 6px;
    color: #a1a1aa;
  }

  .columns {
    position: relative;
  }

  .menu {
    position: absolute;
    top: 30px;
    left: 0;
    z-index: 5;
    display: flex;
    flex-direction: column;
    gap: 2px;
    min-width: 180px;
    max-height: 320px;
    overflow-y: auto;
    padding: 6px;
    background: #1a1a1a;
    border: 1px solid #2a2a2a;
    border-radius: 6px;
    box-shadow: 0 2px 8px rgba(0, 0, 0, 0.4);
  }

  .menu label {
    display: flex;
    align-items: center;
    gap: 6px;
    padding: 3px 4px;
    color: #e2e8f0;
  }

  .count {
    margin-left: auto;
    color: #71717a;
  }

  .quiet {
    color: #a1a1aa;
    background: none;
    border-color: transparent;
  }

  .filters {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: 6px;
    padding: 6px 16px;
    border-bottom: 1px solid #2a2a2a;
  }

  .filter {
    display: inline-flex;
    align-items: center;
    gap: 2px;
    padding: 1px 2px 1px 8px;
    background: #1a1a1a;
    border: 1px solid #2a2a2a;
    border-radius: 4px;
  }

  .filter code {
    font-size: 12px;
    color: #e2e8f0;
  }

  .x {
    padding: 0 6px;
    color: #71717a;
    background: none;
    border: none;
  }

  .x:hover {
    color: #f87171;
    background: none;
  }

  .add {
    display: flex;
    gap: 4px;
  }

  .add input {
    width: 120px;
  }

  .err {
    color: #f87171;
  }

  .line {
    padding: 6px 16px;
  }

  .note {
    padding: 16px;
    margin: 0;
    color: #71717a;
  }
</style>
