<script lang="ts">
  // Full-text search over file names, titles and bodies, from the index.
  import type { LiveIndex } from '../index/live.svelte.ts';
  import type { SearchHit } from '../index/types.ts';

  let { live, query, selectedId, onSelect }: { live: LiveIndex; query: string; selectedId: string | null; onSelect: (id: string) => void } = $props();

  let hits = $state.raw<SearchHit[]>([]);
  let done = $state(false);

  $effect(() => {
    const q = query;
    void live.version;
    let cancelled = false;
    const t = setTimeout(() => {
      live.call('search', { text: q, limit: 100 }).then(
        (h) => {
          if (cancelled) return;
          hits = h;
          done = true;
        },
        () => {},
      );
    }, 60);
    return () => {
      cancelled = true;
      clearTimeout(t);
    };
  });

  /** Snippet text split at the match markers (U+0001 start, U+0002 end). */
  function parts(snippet: string): { text: string; hit: boolean }[] {
    const out: { text: string; hit: boolean }[] = [];
    for (const [i, chunk] of snippet.split('\u0001').entries()) {
      if (i === 0) {
        out.push({ text: chunk, hit: false });
        continue;
      }
      const [hit, rest = ''] = chunk.split('\u0002');
      out.push({ text: hit, hit: true }, { text: rest, hit: false });
    }
    return out.filter((p) => p.text);
  }
</script>

<div class="results" data-testid="search-results">
  {#each hits as h (h.id)}
    <button class="hit" class:selected={h.id === selectedId} data-testid="search-result" data-id={h.id} onclick={() => onSelect(h.id)} title={h.path}>
      <span class="title">{h.title || h.path.replace(/\.md$/i, '')}</span>
      {#if h.title}<span class="path">{h.path}</span>{/if}
      {#if h.snippet}
        <span class="snippet">{#each parts(h.snippet) as p, i (i)}{#if p.hit}<mark>{p.text}</mark>{:else}{p.text}{/if}{/each}</span>
      {/if}
    </button>
  {:else}
    {#if done}<p class="empty">No notes match.</p>{/if}
  {/each}
</div>

<style>
  .results {
    flex: 1;
    overflow-y: auto;
    padding: 4px 0 8px;
  }

  .hit {
    display: flex;
    flex-direction: column;
    gap: 2px;
    width: 100%;
    padding: 6px 12px;
    font: inherit;
    font-size: 13px;
    text-align: left;
    color: #a1a1aa;
    background: none;
    border: none;
    cursor: pointer;
  }

  .hit:hover,
  .hit.selected {
    background: #252525;
    color: #f5f5f5;
  }

  .title {
    color: #e2e8f0;
  }

  .path {
    font-size: 11px;
    color: #71717a;
  }

  .snippet {
    font-size: 12px;
    color: #a1a1aa;
    display: -webkit-box;
    -webkit-line-clamp: 2;
    line-clamp: 2;
    -webkit-box-orient: vertical;
    overflow: hidden;
  }

  mark {
    color: #f5f5f5;
    background: #3f3a24;
    border-radius: 2px;
  }

  .empty {
    padding: 8px 16px;
    margin: 0;
    font-size: 13px;
    color: #71717a;
  }
</style>
