<script lang="ts">
  import type { IndexedBlock } from './types';

  function parseProperties(props: string | null | undefined): Record<string, unknown> {
    if (!props?.trim()) return {};
    try {
      const parsed = JSON.parse(props);
      return typeof parsed === 'object' && parsed !== null ? parsed : {};
    } catch {
      return {};
    }
  }

  let {
    blocks = [],
    dateProperty = 'due',
    loading = false,
    onBlockClick,
    fileName = (path: string) => path.replace(/\\/g, '/').split('/').pop() ?? path,
  } = $props<{
    blocks?: IndexedBlock[];
    dateProperty?: string;
    loading?: boolean;
    onBlockClick?: (block: IndexedBlock) => void;
    fileName?: (path: string) => string;
  }>();

  const byDate = $derived.by(() => {
    const map: Record<string, IndexedBlock[]> = {};
    for (const block of blocks) {
      const props = parseProperties(block.properties);
      const val = props[dateProperty];
      const key =
        typeof val === 'string'
          ? val.slice(0, 10)
          : val instanceof Date
            ? val.toISOString().slice(0, 10)
            : '';
      if (!key) continue;
      if (!map[key]) map[key] = [];
      map[key].push(block);
    }
    return map;
  });

  const today = $derived(new Date().toISOString().slice(0, 10));
  const monthStart = $derived(new Date(new Date().getFullYear(), new Date().getMonth(), 1).toISOString().slice(0, 10));
  const monthEnd = $derived(new Date(new Date().getFullYear(), new Date().getMonth() + 1, 0).toISOString().slice(0, 10));

  function datesInRange(start: string, end: string): string[] {
    const out: string[] = [];
    const d = new Date(start);
    const e = new Date(end);
    while (d <= e) {
      out.push(d.toISOString().slice(0, 10));
      d.setDate(d.getDate() + 1);
    }
    return out;
  }

  const weekDates = $derived(datesInRange(monthStart, monthEnd));
</script>

<div class="calendar-view">
  <div class="calendar-grid">
    {#each weekDates as date}
      {@const items = byDate[date] ?? []}
      <div class="calendar-day" class:today={date === today}>
        <div class="calendar-day-header">{new Date(date + 'T12:00:00').toLocaleDateString(undefined, { day: 'numeric', weekday: 'short' })}</div>
        <div class="calendar-day-events">
          {#each items as block}
            <button
              type="button"
              class="calendar-event"
              onclick={() => onBlockClick?.(block)}
            >
              <span class="calendar-event-content">{block.content || '(no content)'}</span>
              <span class="calendar-event-meta">{fileName(block.file_path)}</span>
            </button>
          {/each}
        </div>
      </div>
    {/each}
  </div>
  {#if blocks.length === 0 && !loading}
    <p class="empty">No blocks with <code>{dateProperty}</code>. Add frontmatter with a date property.</p>
  {/if}
</div>

<style>
  .calendar-view {
    flex: 1;
    display: flex;
    flex-direction: column;
    overflow: hidden;
  }

  .calendar-grid {
    flex: 1;
    display: grid;
    grid-template-columns: repeat(7, 1fr);
    gap: 1px;
    padding: 16px;
    overflow: auto;
    background: #2a2a2a;
  }

  .calendar-day {
    min-height: 100px;
    background: #1a1a1a;
    padding: 8px;
  }

  .calendar-day.today {
    background: #252525;
    outline: 1px solid #3a3a3a;
  }

  .calendar-day-header {
    font-size: 11px;
    color: #71717a;
    margin-bottom: 6px;
  }

  .calendar-day-events {
    display: flex;
    flex-direction: column;
    gap: 4px;
  }

  .calendar-event {
    display: block;
    width: 100%;
    padding: 6px 8px;
    text-align: left;
    font-size: 12px;
    background: #252525;
    border: 1px solid #2a2a2a;
    border-radius: 4px;
    color: #e2e8f0;
    cursor: pointer;
  }

  .calendar-event:hover {
    background: #2a2a2a;
  }

  .calendar-event-content {
    display: block;
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
  }

  .calendar-event-meta {
    font-size: 10px;
    color: #71717a;
  }

  .calendar-view .empty {
    padding: 24px;
    color: #52525b;
  }

  .calendar-view code {
    background: #252525;
    padding: 2px 6px;
    border-radius: 4px;
    font-size: 12px;
  }
</style>
