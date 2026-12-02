<script lang="ts">
  import type { Schema } from '@nisaba/core/dataLayer';

  const RESERVED = ['block_ids', 'tags'];

  let {
    frontmatter = {},
    schema,
    blockType,
    schemaNames = [],
    completionFiles = [],
    onChange,
  } = $props<{
    frontmatter?: Record<string, unknown>;
    schema?: Record<string, Schema>;
    blockType?: string | null;
    schemaNames?: string[];
    completionFiles?: string[];
    onChange?: (frontmatter: Record<string, unknown>) => void;
  }>();

  const propDefs = $derived.by(() => {
    const defs: Record<string, { type?: string; options?: string[] }> = {};
    if (blockType && schema?.[blockType]?.properties) {
      for (const [k, v] of Object.entries(schema[blockType].properties ?? {})) {
        defs[k] = {
          type: (v as { type?: string }).type,
          options: (v as { options?: string[] }).options,
        };
      }
    }
    if (schemaNames.length) {
      defs['type'] = { type: 'select', options: schemaNames };
    }
    return defs;
  });

  const allKeys = $derived.by(() => {
    const keys = new Set<string>(Object.keys(frontmatter));
    keys.add('type');
    for (const k of Object.keys(propDefs)) keys.add(k);
    return [...keys].filter((k) => !RESERVED.includes(k)).sort();
  });

  function formatForInput(val: unknown): string {
    if (val === null || val === undefined) return '';
    if (typeof val === 'string') return val;
    if (typeof val === 'number') return String(val);
    if (typeof val === 'boolean') return val ? 'true' : 'false';
    if (Array.isArray(val)) return val.join(', ');
    return String(val);
  }

  function parseValue(val: string, type?: string): unknown {
    if (val === '') return null;
    if (type === 'number') {
      const n = Number(val);
      return Number.isNaN(n) ? val : n;
    }
    if (type === 'checkbox') return val === 'true' || val === '1';
    return val;
  }

  function formatDate(val: unknown): string {
    if (!val) return '';
    const s = String(val);
    if (/^\d{4}-\d{2}-\d{2}/.test(s)) return s.slice(0, 10);
    return s;
  }

  function handleChange(key: string, value: unknown) {
    const next = { ...frontmatter };
    if (value === null || value === '') {
      delete next[key];
    } else {
      next[key] = value;
    }
    onChange?.(next);
  }
</script>

<div class="frontmatter-form">
  {#each allKeys as key}
    {@const def = propDefs[key]}
    {@const type = def?.type ?? 'text'}
    {@const options = def?.options}
    {@const raw = frontmatter[key]}
    {@const strVal = formatForInput(raw)}
    <div class="field">
      <label for={key}>{key}</label>
      {#if type === 'select' && options?.length}
        <select
          id={key}
          value={strVal}
          onchange={(e) => handleChange(key, (e.currentTarget as HTMLSelectElement).value)}
        >
          <option value="">—</option>
          {#each options as opt}
            <option value={opt}>{opt}</option>
          {/each}
        </select>
      {:else if type === 'date'}
        <input
          type="date"
          id={key}
          value={formatDate(raw)}
          oninput={(e) => handleChange(key, (e.currentTarget as HTMLInputElement).value || null)}
        />
      {:else}
        <input
          type="text"
          id={key}
          value={strVal}
          oninput={(e) => handleChange(key, parseValue((e.currentTarget as HTMLInputElement).value, type))}
        />
      {/if}
    </div>
  {/each}
</div>

<style>
  .frontmatter-form {
    display: flex;
    flex-wrap: wrap;
    gap: 12px 24px;
    padding: 12px 16px;
    background: #1a1a1a;
    border-bottom: 1px solid #2a2a2a;
  }

  .field {
    display: flex;
    flex-direction: column;
    gap: 4px;
    min-width: 120px;
  }

  .field label {
    font-size: 11px;
    color: #71717a;
    text-transform: uppercase;
    letter-spacing: 0.5px;
  }

  .field input,
  .field select {
    padding: 6px 10px;
    font-size: 13px;
    background: #252525;
    color: #e2e8f0;
    border: 1px solid #2a2a2a;
    border-radius: 4px;
  }

  .field input:focus,
  .field select:focus {
    outline: none;
    border-color: #3a3a3a;
  }
</style>
