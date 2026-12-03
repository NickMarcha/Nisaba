<script lang="ts">
  // Notes that link to this one, and the links in it, from the index.
  import type { LiveIndex } from '../index/live.svelte.ts';
  import type { Backlink, Outlink } from '../index/types.ts';

  let { live, id, onOpen }: { live: LiveIndex; id: string; onOpen: (id: string) => void } = $props();

  let back = $state.raw<Backlink[]>([]);
  let out = $state.raw<Outlink[]>([]);
  let open = $state(true);

  $effect(() => {
    const note = id;
    void live.version;
    let cancelled = false;
    Promise.all([live.call('backlinks', { id: note }), live.call('outlinks', { id: note })]).then(
      ([b, o]) => {
        if (cancelled) return;
        back = b;
        // One entry per target.
        const seen = new Set<string>();
        out = o.filter((l) => {
          const k = (l.target_id ?? l.target).toLowerCase();
          if (seen.has(k)) return false;
          seen.add(k);
          return true;
        });
      },
      () => {},
    );
    return () => {
      cancelled = true;
    };
  });

  const where = (l: { line: number | null; prop_key: string | null }) => (l.prop_key ? `in ${l.prop_key}` : l.line ? `line ${l.line}` : '');
  const label = (path: string, title: string | null) => title || path.replace(/\.md$/i, '');
</script>

<section class="links" data-testid="links">
  <button class="toggle" onclick={() => (open = !open)} aria-expanded={open}>
    Backlinks {back.length} · Links {out.length}
  </button>
  {#if open}
    <div class="cols">
      <ul data-testid="backlinks">
        {#each back as b (b.id)}
          <li>
            <button data-testid="backlink" data-id={b.id} onclick={() => onOpen(b.id)} title={b.path}>{label(b.path, b.title)}</button>
            <span class="where">{where(b)}</span>
          </li>
        {:else}
          <li class="none">No notes link here.</li>
        {/each}
      </ul>
      <ul data-testid="outlinks">
        {#each out as l (l.target_id ?? l.target)}
          <li>
            {#if l.target_id}
              <button data-testid="outlink" data-id={l.target_id} onclick={() => onOpen(l.target_id!)} title={l.target_path}>{l.alias || l.target}</button>
            {:else}
              <span class="missing" data-testid="outlink" title="No note with this name">{l.alias || l.target}</span>
            {/if}
            <span class="where">{where(l)}</span>
          </li>
        {:else}
          <li class="none">No links in this note.</li>
        {/each}
      </ul>
    </div>
  {/if}
</section>

<style>
  .links {
    flex-shrink: 0;
    max-height: 30%;
    display: flex;
    flex-direction: column;
    border-top: 1px solid #2a2a2a;
    font-size: 13px;
  }

  .toggle {
    padding: 6px 16px;
    font: inherit;
    text-align: left;
    color: #a1a1aa;
    background: none;
    border: none;
    cursor: pointer;
  }

  .toggle:hover {
    color: #f5f5f5;
  }

  .cols {
    display: grid;
    grid-template-columns: 1fr 1fr;
    gap: 16px;
    padding: 0 16px 8px;
    overflow-y: auto;
  }

  ul {
    margin: 0;
    padding: 0;
    list-style: none;
  }

  li {
    display: flex;
    align-items: baseline;
    gap: 8px;
    padding: 2px 0;
  }

  li button {
    padding: 0;
    font: inherit;
    color: #e2e8f0;
    background: none;
    border: none;
    cursor: pointer;
    text-align: left;
  }

  li button:hover {
    text-decoration: underline;
  }

  .missing {
    color: #71717a;
  }

  .where,
  .none {
    color: #71717a;
    font-size: 12px;
  }
</style>
