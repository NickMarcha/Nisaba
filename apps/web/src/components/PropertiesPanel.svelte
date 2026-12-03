<script lang="ts">
  // The note's frontmatter as a form. Each change is one Loro commit on the
  // doc (`props` or `set:<key>`), which the server writes into the file.
  //
  // When the note's `type` has a schema in .nisaba/, its properties come
  // first, in the schema's order, with an input for each property type, even
  // when the note does not have them yet. Other properties follow as text,
  // number, checkbox or list.
  import type { LoroDoc } from 'loro-crdt';
  import { keyOrder, readProps, type PropValue, type Props } from '../sync/docmodel.ts';
  import type { Vault } from '../sync/vault.ts';
  import type { LiveIndex } from '../index/live.svelte.ts';
  import type { PropertyDef } from '../index/types.ts';
  import { display, linkText, parseInput } from '../views/viewfile.ts';

  type Kind = 'text' | 'number' | 'checkbox' | 'list';

  let { doc, vault, readOnly, live }: { doc: LoroDoc; vault: Vault; readOnly: boolean; live: LiveIndex } = $props();

  // svelte-ignore state_referenced_locally
  let props = $state<Props>(readProps(doc));
  // svelte-ignore state_referenced_locally
  let order = $state<string[]>(keyOrder(doc));
  let error = $state<string | null>(null);
  let newKey = $state('');
  let newKind = $state<Kind>('text');
  let newValue = $state('');
  let newChecked = $state(false);
  let targets = $state<Record<string, string[]>>({});

  $effect(() => {
    const d = doc;
    const read = () => {
      const p = readProps(d);
      props = p;
      order = keyOrder(d, p);
    };
    read();
    return d.subscribe(read);
  });

  const schema = $derived(live.schemaFor(props.type));
  const typed = $derived(schema?.properties.filter((p) => p.key !== 'type') ?? []);
  const typedKeys = $derived(new Set(typed.map((p) => p.key)));
  const keys = $derived(order.filter((k) => k !== 'id' && !typedKeys.has(k)));

  // Names of the records a relation can point at, for the suggestions.
  $effect(() => {
    void live.version;
    const wanted = [...new Set(typed.filter((p) => p.type === 'relation' && p.target_type).map((p) => p.target_type!))];
    for (const t of wanted) {
      live.call('ofType', { type: t }).then((rs) => (targets = { ...targets, [t]: rs.map((r) => r.name) }), () => {});
    }
  });

  function kindOf(v: PropValue): Kind | 'yaml' {
    if (Array.isArray(v)) return 'list';
    if (typeof v === 'boolean') return 'checkbox';
    if (typeof v === 'number') return 'number';
    if (v !== null && typeof v === 'object') return 'yaml';
    return 'text';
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

  /** Set a schema property; an empty value removes it from the file. */
  function setTyped(def: PropertyDef, value: PropValue) {
    const empty = value === null || value === '' || (Array.isArray(value) && value.length === 0);
    if (empty) {
      if (props[def.key] !== undefined) run(() => vault.deleteProp(doc, def.key));
      return;
    }
    if (JSON.stringify(value) === JSON.stringify(props[def.key])) return;
    run(() => vault.setProp(doc, def.key, value));
  }

  function toggleOption(def: PropertyDef, option: string, on: boolean) {
    const cur = props[def.key];
    const list = Array.isArray(cur) ? cur.map(String) : typeof cur === 'string' ? [cur] : [];
    setTyped(def, on ? [...new Set([...list, option])] : list.filter((x) => x !== option));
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

  const text = (v: PropValue | undefined) => (v === undefined ? '' : display(v));
  const enter = (e: KeyboardEvent) => e.key === 'Enter' && (e.currentTarget as HTMLElement).blur();
</script>

<section class="props" data-testid="properties" data-schema={schema?.name ?? ''}>
  {#each typed as def (def.key)}
    {@const v = props[def.key]}
    <div class="row" data-testid="prop-row" data-key={def.key} data-type={def.type}>
      <label for="prop-{def.key}" title="{def.key} ({def.type.replace('_', ' ')})">{def.key}</label>
      {#if def.type === 'checkbox'}
        <input id="prop-{def.key}" type="checkbox" checked={v === true} disabled={readOnly} onchange={(e) => setTyped(def, e.currentTarget.checked)} />
      {:else if def.type === 'select'}
        <select id="prop-{def.key}" value={typeof v === 'string' ? v : v === undefined || v === null ? '' : String(v)} disabled={readOnly} onchange={(e) => setTyped(def, e.currentTarget.value || null)}>
          <option value=""></option>
          {#each def.options as o (o)}<option value={o}>{o}</option>{/each}
          {#if v !== undefined && v !== null && !def.options.includes(String(v))}<option value={String(v)}>{String(v)}</option>{/if}
        </select>
      {:else if def.type === 'multi_select'}
        {@const on = new Set(Array.isArray(v) ? v.map(String) : v === undefined || v === null ? [] : [String(v)])}
        <div class="options" id="prop-{def.key}" role="group" aria-label={def.key}>
          {#each [...def.options, ...[...on].filter((x) => !def.options.includes(x))] as o (o)}
            <label class="option"><input type="checkbox" checked={on.has(o)} disabled={readOnly} onchange={(e) => toggleOption(def, o, e.currentTarget.checked)} />{o}</label>
          {/each}
        </div>
      {:else if def.type === 'date'}
        <input id="prop-{def.key}" type="date" value={typeof v === 'string' ? v.slice(0, 10) : ''} readonly={readOnly} onchange={(e) => setTyped(def, e.currentTarget.value || null)} />
      {:else if def.type === 'number'}
        <input id="prop-{def.key}" type="number" step="any" value={typeof v === 'number' ? v : text(v)} readonly={readOnly} onchange={(e) => setTyped(def, parseInput(e.currentTarget.value, 'number'))} onkeydown={enter} />
      {:else if def.type === 'relation'}
        <input
          id="prop-{def.key}"
          type="text"
          list="rel-{def.key}"
          value={typeof v === 'string' ? linkText(v) : text(v)}
          readonly={readOnly}
          placeholder={def.target_type ? `A ${def.target_type}` : 'A note'}
          onchange={(e) => setTyped(def, parseInput(e.currentTarget.value, 'relation'))}
          onkeydown={enter}
        />
        <datalist id="rel-{def.key}">{#each targets[def.target_type ?? ''] ?? [] as n (n)}<option value={n}></option>{/each}</datalist>
      {:else}
        <input id="prop-{def.key}" type="text" value={text(v)} readonly={readOnly} onchange={(e) => setTyped(def, parseInput(e.currentTarget.value, 'text'))} onkeydown={enter} />
      {/if}
      {#if !readOnly && v !== undefined}
        <button type="button" class="remove" title="Remove {def.key}" aria-label="Remove {def.key}" onclick={() => run(() => vault.deleteProp(doc, def.key))}>×</button>
      {:else}
        <span></span>
      {/if}
    </div>
  {/each}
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
          onkeydown={enter}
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
  {#if schema?.errors.length}<p class="warn">Schema {schema.name}: {schema.errors.join('; ')}</p>{/if}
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
    max-height: 40%;
    overflow-y: auto;
    flex-shrink: 0;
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
    color-scheme: dark;
  }

  input:focus,
  select:focus {
    outline: none;
    border-color: #52525b;
  }

  input[type='checkbox'] {
    justify-self: start;
  }

  .options {
    display: flex;
    flex-wrap: wrap;
    gap: 4px 12px;
  }

  .option {
    display: inline-flex;
    align-items: center;
    gap: 4px;
    color: #e2e8f0;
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

  .warn {
    margin: 4px 0 0;
    color: #d4a72c;
  }

  .error {
    margin: 4px 0 0;
    color: #f87171;
  }
</style>
