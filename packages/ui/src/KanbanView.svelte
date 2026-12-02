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
    groupBy = 'status',
    groupOptions = [],
    loading = false,
    onBlockClick,
    onBlockMove,
    fileName = (path: string) => path.replace(/\\/g, '/').split('/').pop() ?? path,
  } = $props<{
    blocks?: IndexedBlock[];
    groupBy?: string;
    groupOptions?: string[];
    loading?: boolean;
    onBlockClick?: (block: IndexedBlock) => void;
    onBlockMove?: (block: IndexedBlock, newValue: string) => void;
    fileName?: (path: string) => string;
  }>();

  const grouped = $derived.by(() => {
    const groups: Record<string, IndexedBlock[]> = {};
    const optionsSet = new Set(groupOptions);
    for (const opt of groupOptions) {
      groups[opt] = [];
    }
    groups[''] = [];
    for (const block of blocks) {
      const props = parseProperties(block.properties);
      const val = props[groupBy];
      const key = val === null || val === undefined ? '' : String(val);
      if (!groups[key]) groups[key] = [];
      groups[key].push(block);
    }
    const empty = groups[''] || [];
    if (empty.length > 0 && !groupOptions.includes('')) {
      if (!groups['(empty)']) groups['(empty)'] = [];
      groups['(empty)'].push(...empty);
    }
    return groups;
  });

  const columnOrder = $derived(
    groupOptions.length > 0 ? groupOptions : Object.keys(grouped).filter((k) => k !== '')
  );
</script>

<div class="kanban-view">
  <div class="kanban-board">
    {#each columnOrder as col}
      {@const items = grouped[col] ?? []}
      <div class="kanban-column" data-group={col}>
        <div class="kanban-column-header">{col || '(empty)'}</div>
        <div
          class="kanban-column-cards"
          role="region"
          aria-label="Drop zone for {col || 'empty'}"
          ondragover={(e) => {
            e.preventDefault();
            e.dataTransfer.dropEffect = 'move';
          }}
          ondrop={(e) => {
            e.preventDefault();
            const id = e.dataTransfer?.getData('block-id') || e.dataTransfer?.getData('text/plain');
            if (id && onBlockMove) {
              const block = blocks.find((b) => b.id === id);
              if (block) onBlockMove(block, col);
            }
          }}
        >
          {#each items as block}
            <button
              type="button"
              class="kanban-card"
              draggable={!!onBlockMove}
              ondragstart={(e) => {
                if (onBlockMove && e.dataTransfer) {
                  e.dataTransfer.effectAllowed = 'move';
                  e.dataTransfer.setData('text/plain', block.id);
                  e.dataTransfer.setData('block-id', block.id);
                }
              }}
              onclick={() => onBlockClick?.(block)}
            >
              <div class="kanban-card-content">{block.content || '(no content)'}</div>
              <div class="kanban-card-meta">{fileName(block.file_path)}</div>
            </button>
          {/each}
        </div>
      </div>
    {/each}
  </div>
  {#if blocks.length === 0 && !loading}
    <p class="empty">No blocks. Add frontmatter with <code>type:</code> and a <code>{groupBy}</code> property.</p>
  {/if}
</div>

<style>
  .kanban-view {
    flex: 1;
    display: flex;
    flex-direction: column;
    overflow: hidden;
  }

  .kanban-board {
    flex: 1;
    display: flex;
    gap: 16px;
    padding: 16px;
    overflow-x: auto;
  }

  .kanban-column {
    min-width: 240px;
    max-width: 280px;
    background: #1a1a1a;
    border: 1px solid #2a2a2a;
    border-radius: 8px;
    display: flex;
    flex-direction: column;
  }

  .kanban-column-header {
    padding: 10px 12px;
    font-size: 12px;
    font-weight: 600;
    color: #71717a;
    border-bottom: 1px solid #2a2a2a;
  }

  .kanban-column-cards {
    flex: 1;
    padding: 8px;
    min-height: 80px;
  }

  .kanban-card {
    display: block;
    width: 100%;
    padding: 10px 12px;
    margin-bottom: 8px;
    text-align: left;
    font: inherit;
    color: inherit;
    background: #252525;
    border: 1px solid #2a2a2a;
    border-radius: 6px;
    cursor: pointer;
  }

  .kanban-card:hover {
    background: #2a2a2a;
  }

  .kanban-card:last-child {
    margin-bottom: 0;
  }

  .kanban-card-content {
    font-size: 13px;
    color: #e2e8f0;
    margin-bottom: 4px;
  }

  .kanban-card-meta {
    font-size: 11px;
    color: #71717a;
  }

  .kanban-view .empty {
    padding: 24px;
    color: #52525b;
  }

  .kanban-view code {
    background: #252525;
    padding: 2px 6px;
    border-radius: 4px;
    font-size: 12px;
  }
</style>
