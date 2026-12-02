<script lang="ts">
  import type { IndexedBlock } from './types';

  let editingCell = $state<{ blockId: string; col: string } | null>(null);
  let editValue = $state('');

  function parseProperties(props: string | null | undefined): Record<string, unknown> {
    if (!props?.trim()) return {};
    try {
      const parsed = JSON.parse(props);
      return typeof parsed === 'object' && parsed !== null ? parsed : {};
    } catch {
      return {};
    }
  }

  function formatPropertyValue(val: unknown): string {
    if (val === null || val === undefined) return '—';
    if (typeof val === 'string') return val;
    if (typeof val === 'number') return String(val);
    if (typeof val === 'boolean') return val ? 'Yes' : 'No';
    if (Array.isArray(val)) return val.map(String).join(', ');
    return String(val);
  }

  function formatDate(val: unknown): string {
    if (typeof val !== 'string') return formatPropertyValue(val);
    const d = new Date(val);
    if (isNaN(d.getTime())) return val;
    return d.toLocaleDateString(undefined, { year: 'numeric', month: 'short', day: 'numeric' });
  }

  let {
    blocks = [],
    blockTypeFilter = '',
    columns = ['content'],
    schemaNames = ['task', 'note', 'topic', 'project', 'person'],
    schema = {},
    loading = false,
    onBlockClick,
    onBlockTypeFilterChange,
    onPropertyEdit,
    fileName = (path: string) => path.replace(/\\/g, '/').split('/').pop() ?? path,
  } = $props<{
    blocks?: IndexedBlock[];
    blockTypeFilter?: string;
    columns?: string[];
    schemaNames?: string[];
    schema?: Record<string, { properties?: Record<string, { type?: string; options?: string[] }> }>;
    loading?: boolean;
    onBlockClick?: (block: IndexedBlock) => void;
    onBlockTypeFilterChange?: () => void;
    onPropertyEdit?: (block: IndexedBlock, key: string, value: string) => void;
    fileName?: (path: string) => string;
  }>();

  function getPropertyDef(blockType: string | null, col: string): { type?: string; options?: string[] } | undefined {
    if (!blockType || !schema[blockType]?.properties?.[col]) return undefined;
    const p = schema[blockType].properties[col];
    return { type: p?.type, options: p?.options };
  }

  function formatDateForInput(val: unknown): string {
    if (!val) return '';
    const s = String(val);
    if (/^\d{4}-\d{2}-\d{2}/.test(s)) return s.slice(0, 10);
    const d = new Date(s);
    return isNaN(d.getTime()) ? '' : d.toISOString().slice(0, 10);
  }

  const displayColumns = $derived(
    columns.includes('content') ? columns : ['content', ...columns]
  );
</script>

<div class="blocks-view">
  <div class="blocks-table-wrap">
    <table class="blocks-table">
      <thead>
        <tr>
          <th>Type</th>
          {#each displayColumns as col}
            <th>{col === 'content' ? 'Content' : col.replace(/_/g, ' ')}</th>
          {/each}
          <th>File</th>
        </tr>
      </thead>
      <tbody>
        {#each blocks as block}
          {@const props = parseProperties(block.properties)}
          <tr class="block-row" onclick={() => onBlockClick?.(block)}>
            <td>{block.block_type ?? '—'}</td>
            {#each displayColumns as col}
              <td
                class:editable={col !== 'content' && onPropertyEdit}
                ondblclick={(e) => {
                  e.stopPropagation();
                  if (col !== 'content' && onPropertyEdit) {
                    const val = props[col];
                    const def = getPropertyDef(block.block_type ?? null, col);
                    editingCell = { blockId: block.id, col };
                    editValue = def?.type === 'date'
                      ? formatDateForInput(val) || new Date().toISOString().slice(0, 10)
                      : val === null || val === undefined ? '' : Array.isArray(val) ? val.join(', ') : String(val);
                  }
                }}
                onclick={(e) => editingCell && (e.stopPropagation())}
              >
                {#if editingCell?.blockId === block.id && editingCell?.col === col}
                  {@const def = getPropertyDef(block.block_type ?? null, col)}
                  {#if def?.type === 'select' && def?.options?.length}
                    <select
                      class="inline-edit-input"
                      bind:value={editValue}
                      onclick={(e) => e.stopPropagation()}
                      onblur={() => {
                        if (editingCell && onPropertyEdit) {
                          onPropertyEdit(block, col, editValue);
                          editingCell = null;
                        }
                      }}
                      onkeydown={(e) => {
                        if (e.key === 'Enter') {
                          if (editingCell && onPropertyEdit) {
                            onPropertyEdit(block, col, editValue);
                            editingCell = null;
                          }
                        } else if (e.key === 'Escape') {
                          editingCell = null;
                        }
                      }}
                    >
                      <option value="">—</option>
                      {#each def.options as opt}
                        <option value={opt}>{opt}</option>
                      {/each}
                    </select>
                  {:else if def?.type === 'date'}
                    <input
                      type="date"
                      class="inline-edit-input"
                      value={formatDateForInput(editValue)}
                      oninput={(e) => (editValue = (e.currentTarget as HTMLInputElement).value)}
                      onclick={(e) => e.stopPropagation()}
                      onblur={() => {
                        if (editingCell && onPropertyEdit) {
                          onPropertyEdit(block, col, editValue);
                          editingCell = null;
                        }
                      }}
                      onkeydown={(e) => {
                        if (e.key === 'Enter') {
                          if (editingCell && onPropertyEdit) {
                            onPropertyEdit(block, col, editValue);
                            editingCell = null;
                          }
                        } else if (e.key === 'Escape') {
                          editingCell = null;
                        }
                      }}
                    />
                  {:else}
                    <input
                      type="text"
                      bind:value={editValue}
                      class="inline-edit-input"
                      onclick={(e) => e.stopPropagation()}
                      onblur={() => {
                        if (editingCell && onPropertyEdit) {
                          onPropertyEdit(block, col, editValue);
                          editingCell = null;
                        }
                      }}
                      onkeydown={(e) => {
                        if (e.key === 'Enter') {
                          if (editingCell && onPropertyEdit) {
                            onPropertyEdit(block, col, editValue);
                            editingCell = null;
                          }
                        } else if (e.key === 'Escape') {
                          editingCell = null;
                        }
                      }}
                    />
                  {/if}
                {:else}
                  {#if col === 'content'}
                    {block.content}
                  {:else if col.includes('date') || col.endsWith('_date')}
                    {formatDate(props[col])}
                  {:else}
                    {formatPropertyValue(props[col])}
                  {/if}
                {/if}
              </td>
            {/each}
            <td>{fileName(block.file_path)}</td>
          </tr>
        {/each}
      </tbody>
    </table>
  </div>
  {#if blocks.length === 0 && !loading}
    <p class="empty">No blocks. Add frontmatter with <code>type:</code> to your notes. Add properties like <code>status</code>, <code>due</code> in frontmatter.</p>
  {/if}
</div>

<style>
  .blocks-view {
    flex: 1;
    display: flex;
    flex-direction: column;
    overflow: hidden;
  }

  .blocks-table-wrap {
    flex: 1;
    overflow: auto;
    padding: 16px;
  }

  .blocks-table {
    width: 100%;
    border-collapse: collapse;
    font-size: 13px;
  }

  .blocks-table th {
    text-align: left;
    padding: 8px 12px;
    color: #71717a;
    border-bottom: 1px solid #2a2a2a;
  }

  .blocks-table td {
    padding: 8px 12px;
    border-bottom: 1px solid #1a1a1a;
    color: #e2e8f0;
  }

  .block-row {
    cursor: pointer;
  }

  .block-row:hover {
    background: #1a1a1a;
  }

  .block-row td.editable {
    cursor: text;
  }

  .inline-edit-input {
    width: 100%;
    padding: 4px 8px;
    font-size: 13px;
    background: #252525;
    color: #e2e8f0;
    border: 1px solid #3a3a3a;
    border-radius: 4px;
    cursor: text;
  }

  select.inline-edit-input {
    cursor: pointer;
  }

  .blocks-view .empty {
    padding: 24px;
    color: #52525b;
  }

  .blocks-view code {
    background: #252525;
    padding: 2px 6px;
    border-radius: 4px;
    font-size: 12px;
  }
</style>
