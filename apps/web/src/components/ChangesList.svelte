<script lang="ts">
  // The notes others changed since this device was last here, newest first,
  // with who changed them. Opening one marks it as seen.
  import type { Vault } from '../sync/vault.ts';
  import type { RecentChanges, Unseen } from '../sync/recent.svelte.ts';
  import { authorOf } from '../sync/authors.ts';
  import { colorClassFor } from '../settings.ts';
  import type { FileEntry } from '../sync/manifest.ts';

  let { recent, vault, files, onOpen }: { recent: RecentChanges; vault: Vault; files: FileEntry[]; onOpen: (u: Unseen) => void } = $props();

  const rows = $derived(
    Object.values(recent.unseen)
      .map((u) => ({ u, path: files.find((f) => f.id === u.id)?.path }))
      .filter((r): r is { u: Unseen; path: string } => !!r.path)
      .sort((a, b) => b.u.last - a.u.last),
  );

  function ago(seconds: number): string {
    const d = Math.max(0, Date.now() / 1000 - seconds);
    if (d < 60) return 'just now';
    if (d < 3600) return `${Math.floor(d / 60)} min ago`;
    if (d < 86400) return `${Math.floor(d / 3600)} h ago`;
    const days = Math.floor(d / 86400);
    return days === 1 ? 'yesterday' : `${days} days ago`;
  }

  const authors = (u: Unseen) => {
    const seen = new Map<string, string>();
    for (const p of u.peers) {
      const a = authorOf(vault.manifest, vault.client.docs.get(u.id) ?? null, p, vault.client.peer);
      seen.set(a.key, a.label);
    }
    return [...seen].map(([key, label]) => ({ key, label }));
  };
</script>

<div class="changes" data-testid="changes-list">
  {#if rows.length === 0}
    <p class="empty">No changes by others since you were last here.</p>
  {:else}
    {#each rows as { u, path } (u.id)}
      <button class="row" onclick={() => onOpen(u)} data-testid="change-item" data-id={u.id} title={path}>
        <span class="name">{path.split('/').pop()?.replace(/\.md$/i, '')}</span>
        <span class="meta">
          {#each authors(u) as a (a.key)}
            <span class="who"><span class="dot {colorClassFor(a.key)}"></span>{a.label}</span>
          {/each}
          <span class="when">{u.count} change{u.count === 1 ? '' : 's'}, {ago(u.last)}</span>
        </span>
      </button>
    {/each}
    <button class="all" onclick={() => recent.seenAll()} data-testid="changes-seen-all">Mark all as seen</button>
  {/if}
</div>

<style>
  .changes {
    flex: 1;
    overflow-y: auto;
    padding: 4px 0;
  }

  .empty {
    margin: 0;
    padding: 8px 16px;
    color: #a1a1aa;
    font-size: 13px;
  }

  .row {
    display: flex;
    flex-direction: column;
    gap: 2px;
    width: 100%;
    padding: 6px 16px;
    font: inherit;
    font-size: 13px;
    text-align: left;
    color: #e2e8f0;
    background: none;
    border: none;
    cursor: pointer;
  }

  .row:hover {
    background: #1f1f1f;
  }

  .meta {
    display: flex;
    flex-wrap: wrap;
    gap: 8px;
    font-size: 12px;
    color: #a1a1aa;
  }

  .who {
    display: inline-flex;
    align-items: center;
    gap: 4px;
  }

  .dot {
    width: 8px;
    height: 8px;
    border-radius: 50%;
    background: #71717a;
  }

  .dot.peer-0 { background: #d4a72c; }
  .dot.peer-1 { background: #57ab5a; }
  .dot.peer-2 { background: #e5534b; }
  .dot.peer-3 { background: #986ee2; }
  .dot.peer-4 { background: #39c5cf; }
  .dot.peer-5 { background: #dd7c3b; }

  .all {
    margin: 8px 16px;
    padding: 4px 8px;
    font: inherit;
    font-size: 12px;
    color: #e2e8f0;
    background: #262626;
    border: 1px solid #3f3f46;
    border-radius: 4px;
    cursor: pointer;
  }
</style>
