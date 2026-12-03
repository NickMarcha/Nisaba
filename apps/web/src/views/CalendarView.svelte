<script lang="ts">
  // A month of records by a date property. Dragging a record to another day
  // sets the date on its doc.
  import type { Row } from '../index/types.ts';
  import { dayOf, prefs, rowLabel } from './viewfile.ts';

  let {
    rows,
    dateKey,
    readOnly,
    viewKey,
    onMove,
    onOpen,
  }: {
    rows: Row[];
    dateKey: string;
    readOnly: boolean;
    viewKey: string;
    onMove: (id: string, day: string) => void;
    onOpen: (id: string) => void;
  } = $props();

  const SHOWN = 4;
  const pad = (n: number) => String(n).padStart(2, '0');
  const iso = (d: Date) => `${d.getFullYear()}-${pad(d.getMonth() + 1)}-${pad(d.getDate())}`;
  const today = iso(new Date());

  // svelte-ignore state_referenced_locally
  let month = $state<string>(prefs.get(`month:${viewKey}`, today.slice(0, 7)));
  let expanded = $state<Set<string>>(new Set());
  let over = $state<string | null>(null);

  $effect(() => prefs.set(`month:${viewKey}`, month));

  function shift(n: number) {
    const [y, m] = month.split('-').map(Number);
    const d = new Date(y, m - 1 + n, 1);
    month = `${d.getFullYear()}-${pad(d.getMonth() + 1)}`;
    expanded = new Set();
  }

  const label = $derived.by(() => {
    const [y, m] = month.split('-').map(Number);
    return new Date(y, m - 1, 1).toLocaleDateString(undefined, { month: 'long', year: 'numeric' });
  });

  /** Six weeks from the Monday on or before the 1st. */
  const days = $derived.by(() => {
    const [y, m] = month.split('-').map(Number);
    const first = new Date(y, m - 1, 1);
    const back = (first.getDay() + 6) % 7;
    return Array.from({ length: 42 }, (_, i) => {
      const d = new Date(y, m - 1, 1 - back + i);
      return { day: iso(d), date: d.getDate(), inMonth: d.getMonth() === m - 1 };
    });
  });

  const byDay = $derived.by(() => {
    const from = days[0].day;
    const to = days[days.length - 1].day;
    const map = new Map<string, Row[]>();
    for (const r of rows) {
      const d = dayOf(r.props[dateKey]);
      if (!d || d < from || d > to) continue;
      (map.get(d) ?? map.set(d, []).get(d)!).push(r);
    }
    return map;
  });

  const undated = $derived(rows.filter((r) => !dayOf(r.props[dateKey])).length);
  const weekdays = Array.from({ length: 7 }, (_, i) => new Date(2024, 0, 1 + i).toLocaleDateString(undefined, { weekday: 'short' }));

  function drop(e: DragEvent, day: string) {
    e.preventDefault();
    over = null;
    const id = e.dataTransfer?.getData('text/plain');
    const row = rows.find((r) => r.id === id);
    if (row && dayOf(row.props[dateKey]) !== day) onMove(row.id, day);
  }
</script>

<div class="calendar" data-testid="calendar">
  <div class="nav">
    <button onclick={() => shift(-1)} aria-label="Previous month">‹</button>
    <button onclick={() => { month = today.slice(0, 7); expanded = new Set(); }}>Today</button>
    <button onclick={() => shift(1)} aria-label="Next month">›</button>
    <span class="month" data-testid="calendar-month" data-month={month}>{label}</span>
    {#if undated}<span class="undated">{undated} without {dateKey}</span>{/if}
  </div>
  <div class="grid">
    {#each weekdays as w (w)}<div class="wd">{w}</div>{/each}
    {#each days as d (d.day)}
      {@const items = byDay.get(d.day) ?? []}
      {@const open = expanded.has(d.day)}
      <div
        class="day"
        class:out={!d.inMonth}
        class:today={d.day === today}
        class:over={over === d.day}
        role="gridcell"
        tabindex="-1"
        data-testid="calendar-day"
        data-date={d.day}
        ondragover={(e) => {
          if (readOnly) return;
          e.preventDefault();
          over = d.day;
        }}
        ondragleave={() => over === d.day && (over = null)}
        ondrop={(e) => drop(e, d.day)}
      >
        <span class="num">{d.date}</span>
        {#each open ? items : items.slice(0, SHOWN) as r (r.id)}
          <button
            class="item"
            data-testid="calendar-item"
            data-id={r.id}
            title={r.path}
            draggable={!readOnly}
            ondragstart={(e) => e.dataTransfer?.setData('text/plain', r.id)}
            onclick={() => onOpen(r.id)}
          >
            {rowLabel(r)}
          </button>
        {/each}
        {#if items.length > SHOWN && !open}
          <button class="more" onclick={() => (expanded = new Set([...expanded, d.day]))}>{items.length - SHOWN} more</button>
        {/if}
      </div>
    {/each}
  </div>
</div>

<style>
  .calendar {
    flex: 1;
    min-height: 0;
    display: flex;
    flex-direction: column;
    padding: 8px 16px 16px;
    font-size: 13px;
  }

  .nav {
    display: flex;
    align-items: center;
    gap: 6px;
    margin-bottom: 8px;
  }

  .nav button {
    padding: 4px 10px;
    font: inherit;
    color: #e2e8f0;
    background: #1a1a1a;
    border: 1px solid #2a2a2a;
    border-radius: 4px;
    cursor: pointer;
  }

  .nav button:hover {
    background: #252525;
  }

  .month {
    margin-left: 8px;
    font-weight: 500;
    color: #f5f5f5;
  }

  .undated {
    margin-left: auto;
    color: #71717a;
  }

  .grid {
    flex: 1;
    min-height: 0;
    display: grid;
    grid-template-columns: repeat(7, minmax(0, 1fr));
    grid-template-rows: auto repeat(6, minmax(0, 1fr));
    border-top: 1px solid #222;
    border-left: 1px solid #222;
  }

  .wd {
    padding: 4px 8px;
    color: #71717a;
    border-right: 1px solid #222;
    border-bottom: 1px solid #222;
  }

  .day {
    display: flex;
    flex-direction: column;
    gap: 2px;
    min-height: 0;
    padding: 4px;
    overflow-y: auto;
    border-right: 1px solid #222;
    border-bottom: 1px solid #222;
  }

  .day.out {
    background: #121212;
  }

  .day.out .num {
    color: #52525b;
  }

  .day.over {
    background: #1c1c1c;
  }

  .num {
    padding: 0 4px;
    color: #a1a1aa;
  }

  .day.today .num {
    color: #f5f5f5;
    font-weight: 600;
  }

  .item,
  .more {
    padding: 2px 6px;
    font: inherit;
    font-size: 12px;
    text-align: left;
    color: #e2e8f0;
    background: #1f1f1f;
    border: 1px solid #2a2a2a;
    border-radius: 4px;
    cursor: pointer;
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
  }

  .item:hover {
    border-color: #3f3f46;
  }

  .more {
    color: #a1a1aa;
    background: none;
    border-color: transparent;
  }
</style>
