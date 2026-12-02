<script lang="ts">
  import type { IndexedBlock } from './types';
  import BlocksView from './BlocksView.svelte';
  import KanbanView from './KanbanView.svelte';
  import CalendarView from './CalendarView.svelte';

  function parseProperties(props: string | null | undefined): Record<string, unknown> {
    if (!props?.trim()) return {};
    try {
      const parsed = JSON.parse(props);
      return typeof parsed === 'object' && parsed !== null ? parsed : {};
    } catch {
      return {};
    }
  }

  function getGroupOptions(blocks: IndexedBlock[], groupBy: string, schemaOptions?: string[]): string[] {
    const seen = new Set<string>();
    for (const block of blocks) {
      const props = parseProperties(block.properties);
      const val = props[groupBy];
      if (val !== null && val !== undefined) seen.add(String(val));
    }
    if (schemaOptions?.length) {
      return schemaOptions.filter((o) => seen.has(o) || true);
    }
    return [...seen].sort();
  }

  let {
    blocks = [],
    blockTypeFilter = $bindable(''),
    viewType = 'table',
    columns = ['content', 'status', 'due'],
    groupBy = 'status',
    dateProperty = 'due',
    schemaNames = ['task', 'note', 'topic', 'project', 'person'],
    schemaOptions = {},
    schema = {},
    loading = false,
    onBlockClick,
    onBlockTypeFilterChange,
    onBlockMove,
    onPropertyEdit,
    onViewTypeChange,
    onSaveViewConfig,
    fileName = (path: string) => path.replace(/\\/g, '/').split('/').pop() ?? path,
  } = $props<{
    blocks?: IndexedBlock[];
    blockTypeFilter?: string;
    viewType?: 'table' | 'kanban' | 'calendar';
    columns?: string[];
    groupBy?: string;
    dateProperty?: string;
    schemaNames?: string[];
    schemaOptions?: Record<string, string[]>;
    schema?: Record<string, { properties?: Record<string, { type?: string; options?: string[] }> }>;
    loading?: boolean;
    onBlockClick?: (block: IndexedBlock) => void;
    onBlockTypeFilterChange?: () => void;
    onBlockMove?: (block: IndexedBlock, newValue: string) => void;
    onPropertyEdit?: (block: IndexedBlock, key: string, value: string) => void;
    onViewTypeChange?: (t: 'table' | 'kanban' | 'calendar') => void;
    onSaveViewConfig?: () => void;
    fileName?: (path: string) => string;
  }>();

  const groupOptions = $derived(
    schemaOptions[groupBy]?.length
      ? schemaOptions[groupBy]
      : getGroupOptions(blocks, groupBy)
  );
</script>

<div class="blocks-container">
  <div class="blocks-toolbar">
    <select
      class="type-filter"
      bind:value={blockTypeFilter}
      onchange={onBlockTypeFilterChange}
    >
      <option value="">All types</option>
      {#each schemaNames as name}
        <option value={name}>{name}</option>
      {/each}
    </select>
    <div class="view-type-tabs">
      <button
        type="button"
        class="view-tab"
        class:active={viewType === 'table'}
        onclick={() => onViewTypeChange?.('table')}
      >
        Table
      </button>
      <button
        type="button"
        class="view-tab"
        class:active={viewType === 'kanban'}
        onclick={() => onViewTypeChange?.('kanban')}
      >
        Kanban
      </button>
      <button
        type="button"
        class="view-tab"
        class:active={viewType === 'calendar'}
        onclick={() => onViewTypeChange?.('calendar')}
      >
        Calendar
      </button>
    </div>
  </div>
  {#if viewType === 'table'}
    <BlocksView
      {blocks}
      {blockTypeFilter}
      {columns}
      {schemaNames}
      {schema}
      {loading}
      {onBlockClick}
      {onBlockTypeFilterChange}
      {onPropertyEdit}
      {fileName}
    />
  {:else if viewType === 'kanban'}
    <KanbanView
      {blocks}
      groupBy={groupBy}
      groupOptions={groupOptions.length > 0 ? groupOptions : getGroupOptions(blocks, groupBy)}
      {loading}
      {onBlockClick}
      {onBlockMove}
      {fileName}
    />
  {:else}
    <CalendarView
      {blocks}
      dateProperty={dateProperty}
      {loading}
      {onBlockClick}
      {fileName}
    />
  {/if}
</div>

<style>
  .blocks-container {
    flex: 1;
    display: flex;
    flex-direction: column;
    overflow: hidden;
  }

  .blocks-toolbar {
    display: flex;
    align-items: center;
    gap: 16px;
    padding: 12px 20px;
    border-bottom: 1px solid #2a2a2a;
  }

  .type-filter {
    padding: 6px 12px;
    font-size: 13px;
    background: #1a1a1a;
    color: #e2e8f0;
    border: 1px solid #3a3a3a;
    border-radius: 6px;
  }

  .view-type-tabs {
    display: flex;
    gap: 4px;
  }

  .view-tab {
    padding: 6px 12px;
    font-size: 13px;
    background: transparent;
    color: #71717a;
    border: 1px solid transparent;
    border-radius: 6px;
    cursor: pointer;
  }

  .view-tab:hover {
    color: #e2e8f0;
  }

  .view-tab.active {
    background: #252525;
    color: #e2e8f0;
    border-color: #3a3a3a;
  }
</style>
