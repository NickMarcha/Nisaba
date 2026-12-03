<script lang="ts">
  // Records in columns by one property. Dragging a card to another column
  // sets that property on the record's doc. Each column only renders the
  // cards in view.
  import type { PropValue } from '../sync/docmodel.ts';
  import type { PropertyDef, Row } from '../index/types.ts';
  import VirtualList from './VirtualList.svelte';
  import { columnLabel, display, linkText, rowLabel } from './viewfile.ts';

  let {
    rows,
    groupBy,
    def,
    fields,
    readOnly,
    onMove,
    onOpen,
  }: {
    rows: Row[];
    groupBy: string;
    def: PropertyDef | undefined;
    /** Properties shown on each card. */
    fields: string[];
    readOnly: boolean;
    onMove: (id: string, value: PropValue) => void;
    onOpen: (id: string) => void;
  } = $props();

  const NONE = '';
  let over = $state<string | null>(null);

  const valueOf = (r: Row): string => {
    const v = r.props[groupBy];
    const first = Array.isArray(v) ? v[0] : v;
    return first === undefined || first === null || typeof first === 'object' ? NONE : String(first);
  };

  const groups = $derived.by(() => {
    const map = new Map<string, Row[]>();
    for (const opt of def?.options ?? []) map.set(opt, []);
    const extra = new Set<string>();
    for (const r of rows) {
      const v = valueOf(r);
      if (!map.has(v) && v !== NONE) extra.add(v);
      (map.get(v) ?? map.set(v, []).get(v)!).push(r);
    }
    const order = [...(def?.options ?? []), ...[...extra].sort((a, b) => a.localeCompare(b)), NONE];
    return order.map((value) => ({ value, rows: map.get(value) ?? [] }));
  });

  function drop(e: DragEvent, value: string) {
    e.preventDefault();
    over = null;
    const id = e.dataTransfer?.getData('text/plain');
    const row = rows.find((r) => r.id === id);
    if (!row || valueOf(row) === value) return;
    // A list property keeps being a list.
    const v = row.props[groupBy];
    onMove(row.id, value === NONE ? null : Array.isArray(v) ? [value] : value);
  }
</script>

<div class="board" data-testid="kanban">
  {#each groups as g (g.value)}
    <section
      class="column"
      class:over={over === g.value}
      data-testid="kanban-column"
      data-value={g.value}
      aria-label={g.value || 'No value'}
      ondragover={(e) => {
        if (readOnly) return;
        e.preventDefault();
        over = g.value;
      }}
      ondragleave={() => over === g.value && (over = null)}
      ondrop={(e) => drop(e, g.value)}
    >
      <header>
        <span class="name">{g.value || `No ${columnLabel(groupBy)}`}</span>
        <span class="count">{g.rows.length}</span>
      </header>
      <VirtualList items={g.rows} itemHeight={68} key={(r) => r.id}>
        {#snippet item(r)}
          <div
            class="card"
            role="listitem"
            data-testid="card"
            data-id={r.id}
            draggable={!readOnly}
            ondragstart={(e) => {
              e.dataTransfer?.setData('text/plain', r.id);
              if (e.dataTransfer) e.dataTransfer.effectAllowed = 'move';
            }}
          >
            <button class="title" onclick={() => onOpen(r.id)} title={r.path}>{rowLabel(r)}</button>
            <div class="fields">
              {#each fields as f (f)}
                {#if r.props[f] !== undefined && r.props[f] !== null}
                  <span>{typeof r.props[f] === 'string' ? linkText(r.props[f] as string) : display(r.props[f])}</span>
                {/if}
              {/each}
            </div>
          </div>
        {/snippet}
      </VirtualList>
    </section>
  {/each}
</div>

<style>
  .board {
    flex: 1;
    min-height: 0;
    display: flex;
    gap: 12px;
    padding: 12px 16px;
    overflow-x: auto;
  }

  .column {
    width: 260px;
    flex-shrink: 0;
    display: flex;
    flex-direction: column;
    min-height: 0;
    background: #141414;
    border: 1px solid #222;
    border-radius: 6px;
  }

  .column.over {
    border-color: #52525b;
  }

  header {
    display: flex;
    justify-content: space-between;
    padding: 8px 10px;
    font-size: 13px;
    border-bottom: 1px solid #222;
  }

  .name {
    color: #e2e8f0;
    font-weight: 500;
  }

  .count {
    color: #71717a;
  }

  .card {
    box-sizing: border-box;
    height: 60px;
    margin: 4px 8px;
    padding: 6px 8px;
    background: #1c1c1c;
    border: 1px solid #2a2a2a;
    border-radius: 6px;
    cursor: grab;
    overflow: hidden;
  }

  .card:active {
    cursor: grabbing;
  }

  .title {
    display: block;
    width: 100%;
    padding: 0;
    font: inherit;
    font-size: 13px;
    text-align: left;
    color: #f5f5f5;
    background: none;
    border: none;
    cursor: pointer;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  .title:hover {
    text-decoration: underline;
  }

  .fields {
    display: flex;
    gap: 10px;
    margin-top: 6px;
    font-size: 12px;
    color: #a1a1aa;
    white-space: nowrap;
    overflow: hidden;
  }
</style>
