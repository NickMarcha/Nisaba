<script lang="ts">
  // A table of records. Only the rows in view are in the DOM, so a few
  // thousand rows cost the same as forty. Clicking a cell edits it; the edit
  // is a property change on the record's doc, like any other.
  import { tick } from 'svelte';
  import type { PropValue } from '../sync/docmodel.ts';
  import type { PropertyDef, PropertyType, Row } from '../index/types.ts';
  import { columnLabel, display, linkText, parseInput, prefs, rowLabel } from './viewfile.ts';

  let {
    rows,
    columns,
    defOf,
    readOnly,
    viewKey,
    sortKey,
    onEdit,
    onOpen,
    onSort,
  }: {
    rows: Row[];
    columns: string[];
    defOf: (key: string) => { type: PropertyType; def?: PropertyDef };
    readOnly: boolean;
    viewKey: string;
    sortKey: { property: string; descending: boolean } | null;
    onEdit: (id: string, key: string, value: PropValue) => void;
    onOpen: (id: string) => void;
    onSort: (key: string) => void;
  } = $props();

  const ROW = 32;
  const OVERSCAN = 10;

  let scrollTop = $state(0);
  let height = $state(800);
  // svelte-ignore state_referenced_locally
  let widths = $state<Record<string, number>>(prefs.get(`widths:${viewKey}`, {}));
  let editing = $state<{ id: string; key: string } | null>(null);

  const widthOf = (key: string) => widths[key] ?? (key === 'file.name' ? 260 : 160);
  const template = $derived(columns.map((c) => `${widthOf(c)}px`).join(' '));
  const total = $derived(columns.reduce((n, c) => n + widthOf(c), 0));
  const start = $derived(Math.max(0, Math.floor(scrollTop / ROW) - OVERSCAN));
  const end = $derived(Math.min(rows.length, Math.ceil((scrollTop + height) / ROW) + OVERSCAN));
  const visible = $derived(rows.slice(start, end));

  function resize(e: PointerEvent, key: string) {
    e.preventDefault();
    e.stopPropagation();
    const x0 = e.clientX;
    const w0 = widthOf(key);
    const el = e.currentTarget as HTMLElement;
    el.setPointerCapture(e.pointerId);
    const move = (ev: PointerEvent) => (widths = { ...widths, [key]: Math.max(60, w0 + ev.clientX - x0) });
    const up = () => {
      el.removeEventListener('pointermove', move);
      el.removeEventListener('pointerup', up);
      prefs.set(`widths:${viewKey}`, widths);
    };
    el.addEventListener('pointermove', move);
    el.addEventListener('pointerup', up);
  }

  async function startEdit(id: string, key: string) {
    if (readOnly || key.startsWith('file.')) return;
    editing = { id, key };
    await tick();
    const el = document.querySelector<HTMLInputElement | HTMLSelectElement>('[data-testid=cell-editor]');
    el?.focus();
    if (el instanceof HTMLInputElement && el.type === 'text') el.select();
  }

  function commit(row: Row, key: string, raw: string, type: PropertyType) {
    editing = null;
    const value = type === 'select' ? (raw === '' ? null : raw) : parseInput(raw, type);
    const before = row.props[key];
    if (JSON.stringify(value) === JSON.stringify(before ?? null)) return;
    onEdit(row.id, key, value);
  }

  function keydown(e: KeyboardEvent, row: Row, key: string, type: PropertyType) {
    if (e.key === 'Enter') commit(row, key, (e.currentTarget as HTMLInputElement).value, type);
    else if (e.key === 'Escape') editing = null;
  }

  const editValue = (v: PropValue | undefined, type: PropertyType) =>
    type === 'relation' && typeof v === 'string' ? linkText(v) : type === 'date' ? (typeof v === 'string' ? v.slice(0, 10) : '') : display(v);
</script>

<div class="scroller" bind:clientHeight={height} onscroll={(e) => (scrollTop = e.currentTarget.scrollTop)} data-testid="table">
  <div class="head" style="grid-template-columns: {template}; width: {total}px">
    {#each columns as key (key)}
      <div class="th" role="columnheader" data-key={key}>
        <button class="label" onclick={() => onSort(key)} title="Sort by {columnLabel(key)}">
          {columnLabel(key)}
          {#if sortKey?.property === key}<span class="dir">{sortKey.descending ? '↓' : '↑'}</span>{/if}
        </button>
        <span class="grip" role="separator" aria-orientation="vertical" onpointerdown={(e) => resize(e, key)}></span>
      </div>
    {/each}
  </div>
  <div class="body" style="height: {rows.length * ROW}px; width: {total}px">
    {#each visible as row, i (row.id)}
      <div class="tr" data-testid="row" data-id={row.id} style="top: {(start + i) * ROW}px; grid-template-columns: {template}">
        {#each columns as key (key)}
          {@const info = defOf(key)}
          {@const v = row.props[key]}
          <div class="td" data-key={key}>
            {#if key === 'file.name'}
              <button class="open" onclick={() => onOpen(row.id)} title={row.path}>{rowLabel(row)}</button>
            {:else if key === 'file.path'}
              <span class="ro">{row.path}</span>
            {:else if key === 'file.folder'}
              <span class="ro">{row.path.includes('/') ? row.path.slice(0, row.path.lastIndexOf('/')) : ''}</span>
            {:else if info.type === 'checkbox'}
              <input type="checkbox" checked={v === true} disabled={readOnly} onchange={(e) => onEdit(row.id, key, e.currentTarget.checked)} aria-label={key} />
            {:else if editing?.id === row.id && editing.key === key}
              {#if info.type === 'select'}
                <select data-testid="cell-editor" value={typeof v === 'string' ? v : ''} onchange={(e) => commit(row, key, e.currentTarget.value, 'select')} onblur={() => (editing = null)} onkeydown={(e) => e.key === 'Escape' && (editing = null)}>
                  <option value=""></option>
                  {#each info.def?.options ?? [] as opt (opt)}<option value={opt}>{opt}</option>{/each}
                  {#if typeof v === 'string' && v && !info.def?.options.includes(v)}<option value={v}>{v}</option>{/if}
                </select>
              {:else}
                <input
                  data-testid="cell-editor"
                  type={info.type === 'date' ? 'date' : info.type === 'number' ? 'number' : 'text'}
                  value={editValue(v, info.type)}
                  onkeydown={(e) => keydown(e, row, key, info.type)}
                  onblur={(e) => editing && commit(row, key, e.currentTarget.value, info.type)}
                  onchange={(e) => info.type === 'date' && commit(row, key, e.currentTarget.value, 'date')}
                />
              {/if}
            {:else}
              <button class="cell" class:muted={v === undefined || v === null} onclick={() => startEdit(row.id, key)} disabled={readOnly}>
                {info.type === 'relation' && typeof v === 'string' ? linkText(v) : display(v)}
              </button>
            {/if}
          </div>
        {/each}
      </div>
    {/each}
  </div>
  {#if rows.length === 0}
    <p class="empty">No notes match this view.</p>
  {/if}
</div>

<style>
  .scroller {
    flex: 1;
    min-height: 0;
    overflow: auto;
    font-size: 13px;
  }

  .head {
    position: sticky;
    top: 0;
    z-index: 2;
    display: grid;
    background: #161616;
    border-bottom: 1px solid #2a2a2a;
  }

  .th {
    position: relative;
    display: flex;
    align-items: center;
    height: 32px;
    border-right: 1px solid #222;
  }

  .label {
    flex: 1;
    min-width: 0;
    height: 100%;
    padding: 0 10px;
    font: inherit;
    font-weight: 500;
    text-align: left;
    color: #a1a1aa;
    background: none;
    border: none;
    cursor: pointer;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  .label:hover {
    color: #f5f5f5;
  }

  .dir {
    margin-left: 4px;
  }

  .grip {
    position: absolute;
    right: -3px;
    top: 0;
    bottom: 0;
    width: 6px;
    cursor: col-resize;
    z-index: 1;
  }

  .body {
    position: relative;
  }

  .tr {
    position: absolute;
    left: 0;
    right: 0;
    height: 32px;
    display: grid;
    border-bottom: 1px solid #1f1f1f;
  }

  .tr:hover {
    background: #161616;
  }

  .td {
    display: flex;
    align-items: center;
    min-width: 0;
    padding: 0 2px;
    border-right: 1px solid #1f1f1f;
  }

  .cell,
  .open,
  .ro {
    width: 100%;
    height: 28px;
    padding: 0 8px;
    font: inherit;
    text-align: left;
    color: #e2e8f0;
    background: none;
    border: 1px solid transparent;
    border-radius: 4px;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
    line-height: 26px;
  }

  .cell {
    cursor: text;
  }

  .cell:hover:not(:disabled) {
    border-color: #2a2a2a;
  }

  .cell:disabled {
    cursor: default;
  }

  .open {
    cursor: pointer;
    color: #f5f5f5;
  }

  .open:hover {
    text-decoration: underline;
  }

  .ro {
    color: #a1a1aa;
  }

  .td input[type='checkbox'] {
    margin-left: 10px;
  }

  .td input:not([type='checkbox']),
  .td select {
    width: 100%;
    height: 28px;
    box-sizing: border-box;
    padding: 0 7px;
    font: inherit;
    color: #f5f5f5;
    background: #1a1a1a;
    border: 1px solid #52525b;
    border-radius: 4px;
    outline: none;
    color-scheme: dark;
  }

  .empty {
    padding: 16px;
    margin: 0;
    color: #71717a;
  }
</style>
