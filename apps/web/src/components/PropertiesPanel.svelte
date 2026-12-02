<script lang="ts">
  // The note's frontmatter as a form. Each change is one Loro commit on the
  // doc (`props` or `set:<key>`), which the server writes into the file.
  import type { LoroDoc } from 'loro-crdt';
  import { readProps, sortedKeys, type PropValue, type Props } from '../sync/docmodel.ts';
  import type { Vault } from '../sync/vault.ts';

  type Kind = 'text' | 'number' | 'checkbox' | 'list';

  let { doc, vault, readOnly }: { doc: LoroDoc; vault: Vault; readOnly: boolean } = $props();

  // svelte-ignore state_referenced_locally
  let props = $state<Props>(readProps(doc));
  let error = $state<string | null>(null);
  let newKey = $state('');
  let newKind = $state<Kind>('text');
  let newValue = $state('');
  let newChecked = $state(false);

  $effect(() => {
    const d = doc;
    props = readProps(d);
    return d.subscribe(() => (props = readProps(d)));
  });

  const keys = $derived(sortedKeys(props).filter((k) => k !== 'id'));

  function kindOf(v: PropValue): Kind | 'yaml' {
    if (Array.isArray(v)) return 'list';
    if (typeof v === 'boolean') return 'checkbox';
    if (typeof v === 'number') return 'number';
    if (v !== null && typeof v === 'object') return 'yaml';
    return 'text';
  }

  function display(v: PropValue): string {
    if (v === null) return '';
    if (Array.isArray(v)) return v.map((x) => (x === null ? 'null' : String(x))).join(', ');
    return String(v);
  }

  function parse(raw: string, kind: Kind): PropValue {
    const s = raw.trim();
    if (kind === 'list') return s ? s.split(',').map((x) => x.trim()).filter(Boolean) : [];
    if (kind === 'number') {
      const n = Number(s);
      return s !== '' && Number.isFinite(n) ? n : s === '' ? null : s;
    }
    return s === '' ? null : raw;
  }

  function run(fn: () => void) {
    try {
      fn();
      error = null;
    } catch (e) {
      error = e instanceof Error ? e.message : String(e);
    }
  }

  function commit(key: string, raw: string, kind: Kind) {
    const value = parse(raw, kind);
    if (JSON.stringify(value) === JSON.stringify(props[key])) return;
    run(() => vault.setProp(doc, key, value));
  }

  function add(e: SubmitEvent) {
    e.preventDefault();
    const key = newKey.trim();
    if (!key) return;
    if (key === 'id' || key in props) {
      error = `There is already a property named ${key}.`;
      return;
    }
    run(() => vault.setProp(doc, key, newKind === 'checkbox' ? newChecked : parse(newValue, newKind)));
    if (!error) {
      newKey = '';
      newValue = '';
      newChecked = false;
    }
  }
</script>

<section class="props" data-testid="properties">
  {#each keys as key (key)}
    {@const v = props[key]}
    {@const kind = kindOf(v)}
    <div class="row" data-testid="prop-row" data-key={key}>
      <label for="prop-{key}">{key}</label>
      {#if kind === 'checkbox'}
        <input id="prop-{key}" type="checkbox" checked={v === true} disabled={readOnly} onchange={(e) => run(() => vault.setProp(doc, key, e.currentTarget.checked))} />
      {:else if kind === 'yaml'}
        <code id="prop-{key}" title="Nested YAML. Edit it in the file.">{(v as { $yaml: string }).$yaml}</code>
      {:else}
        <input
          id="prop-{key}"
          type="text"
          value={display(v)}
          readonly={readOnly}
          placeholder={kind === 'list' ? 'a, b, c' : ''}
          onchange={(e) => commit(key, e.currentTarget.value, kind)}
          onkeydown={(e) => e.key === 'Enter' && e.currentTarget.blur()}
        />
      {/if}
      {#if !readOnly}
        <button type="button" class="remove" title="Remove {key}" aria-label="Remove {key}" onclick={() => run(() => vault.deleteProp(doc, key))}>×</button>
      {/if}
    </div>
  {/each}
  {#if !readOnly}
    <form class="row add" onsubmit={add}>
      <input class="key" placeholder="Property" bind:value={newKey} data-testid="new-prop-key" aria-label="New property name" />
      <select bind:value={newKind} aria-label="Type" data-testid="new-prop-kind">
        <option value="text">Text</option>
        <option value="number">Number</option>
        <option value="checkbox">Checkbox</option>
        <option value="list">List</option>
      </select>
      {#if newKind === 'checkbox'}
        <input type="checkbox" bind:checked={newChecked} aria-label="Value" />
      {:else}
        <input placeholder={newKind === 'list' ? 'a, b, c' : 'Value'} bind:value={newValue} data-testid="new-prop-value" aria-label="Value" />
      {/if}
      <button type="submit" data-testid="new-prop-add">Add</button>
    </form>
  {/if}
  {#if error}<p class="error">{error}</p>{/if}
</section>

<style>
  .props {
    padding: 8px 16px;
    border-bottom: 1px solid #2a2a2a;
    display: flex;
    flex-direction: column;
    gap: 4px;
    font-size: 13px;
  }

  .row {
    display: grid;
    grid-template-columns: 140px 1fr 24px;
    align-items: center;
    gap: 8px;
  }

  .row.add {
    grid-template-columns: 140px 90px 1fr auto;
    margin-top: 4px;
  }

  label {
    color: #a1a1aa;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  input,
  select {
    min-width: 0;
    padding: 4px 6px;
    font: inherit;
    color: #e2e8f0;
    background: #1a1a1a;
    border: 1px solid #2a2a2a;
    border-radius: 4px;
  }

  input:focus,
  select:focus {
    outline: none;
    border-color: #52525b;
  }

  input[type='checkbox'] {
    justify-self: start;
  }

  code {
    white-space: pre-wrap;
    color: #a1a1aa;
    font-size: 12px;
  }

  button {
    padding: 4px 10px;
    font: inherit;
    color: #e2e8f0;
    background: #252525;
    border: 1px solid #3a3a3a;
    border-radius: 4px;
    cursor: pointer;
  }

  button:hover {
    background: #2f2f2f;
  }

  .remove {
    padding: 0;
    width: 24px;
    height: 24px;
    color: #71717a;
    background: none;
    border: none;
  }

  .remove:hover {
    color: #f87171;
    background: none;
  }

  .error {
    margin: 4px 0 0;
    color: #f87171;
  }
</style>
