<script lang="ts">
  import type { FileEntry } from '../sync/manifest.ts';

  type Folder = { kind: 'folder'; name: string; path: string; children: Node[] };
  type File = { kind: 'file'; name: string; entry: FileEntry };
  type Node = Folder | File;

  let {
    files,
    selectedId,
    readOnly,
    unseen = new Set(),
    onSelect,
    onRename,
    onDelete,
  }: {
    files: FileEntry[];
    selectedId: string | null;
    readOnly: boolean;
    /** Notes others changed since this device was last here. */
    unseen?: Set<string>;
    onSelect: (id: string) => void;
    /** Returns an error message, or null when the rename went through. */
    onRename: (id: string, path: string) => string | null;
    onDelete: (id: string) => void;
  } = $props();

  let collapsed = $state<Set<string>>(new Set());
  let menu = $state<{ x: number; y: number; entry: FileEntry } | null>(null);
  let renaming = $state<{ id: string; value: string; error: string | null } | null>(null);

  function buildTree(list: FileEntry[]): Node[] {
    const root: Folder = { kind: 'folder', name: '', path: '', children: [] };
    for (const entry of list) {
      const parts = entry.path.split('/');
      let dir = root;
      parts.slice(0, -1).forEach((name, i) => {
        const path = parts.slice(0, i + 1).join('/');
        let next = dir.children.find((c): c is Folder => c.kind === 'folder' && c.name === name);
        if (!next) {
          next = { kind: 'folder', name, path, children: [] };
          dir.children.push(next);
        }
        dir = next;
      });
      dir.children.push({ kind: 'file', name: parts[parts.length - 1], entry });
    }
    const sort = (nodes: Node[]): Node[] =>
      nodes
        .map((n) => (n.kind === 'folder' ? { ...n, children: sort(n.children) } : n))
        .sort((a, b) => (a.kind !== b.kind ? (a.kind === 'folder' ? -1 : 1) : a.name.localeCompare(b.name)));
    return sort(root.children);
  }

  const tree = $derived(buildTree(files));

  function toggle(path: string) {
    const next = new Set(collapsed);
    if (next.has(path)) next.delete(path);
    else next.add(path);
    collapsed = next;
  }

  function openMenu(e: MouseEvent, entry: FileEntry) {
    e.preventDefault();
    if (readOnly) return;
    menu = { x: e.clientX, y: e.clientY, entry };
  }

  function startRename(entry: FileEntry) {
    menu = null;
    renaming = { id: entry.id, value: entry.path, error: null };
  }

  function submitRename() {
    if (!renaming) return;
    const error = onRename(renaming.id, renaming.value);
    if (error) renaming = { ...renaming, error };
    else renaming = null;
  }

  function remove(entry: FileEntry) {
    menu = null;
    if (confirm(`Delete ${entry.path}? It moves to .trash in the vault folder.`)) onDelete(entry.id);
  }

  const focus = (el: HTMLInputElement) => {
    el.focus();
    el.setSelectionRange(el.value.lastIndexOf('/') + 1, el.value.replace(/\.md$/i, '').length);
  };
</script>

<svelte:window onkeydown={(e) => e.key === 'Escape' && (menu = null)} />

<div class="list" role="tree" data-testid="note-list">
  {#each tree as node (node.kind === 'file' ? node.entry.id : 'dir:' + node.path)}
    {@render item(node, 0)}
  {/each}
  {#if files.length === 0}
    <p class="empty">No notes yet.</p>
  {/if}
</div>

{#snippet item(node: Node, depth: number)}
  {#if node.kind === 'folder'}
    <button class="row folder" style="padding-left: {12 + depth * 12}px" onclick={() => toggle(node.path)} aria-expanded={!collapsed.has(node.path)}>
      <span class="chevron" class:closed={collapsed.has(node.path)}>▾</span>{node.name}
    </button>
    {#if !collapsed.has(node.path)}
      {#each node.children as child (child.kind === 'file' ? child.entry.id : 'dir:' + child.path)}
        {@render item(child, depth + 1)}
      {/each}
    {/if}
  {:else if renaming?.id === node.entry.id}
    <form class="rename" style="padding-left: {12 + depth * 12}px" onsubmit={(e) => { e.preventDefault(); submitRename(); }}>
      <input
        data-testid="rename-input"
        bind:value={renaming.value}
        use:focus
        onkeydown={(e) => e.key === 'Escape' && (renaming = null)}
        onblur={() => (renaming = null)}
      />
      {#if renaming.error}<p class="error">{renaming.error}</p>{/if}
    </form>
  {:else}
    <button
      class="row file"
      class:selected={node.entry.id === selectedId}
      style="padding-left: {24 + depth * 12}px"
      data-id={node.entry.id}
      data-path={node.entry.path}
      title={node.entry.path}
      onclick={() => onSelect(node.entry.id)}
      oncontextmenu={(e) => openMenu(e, node.entry)}
    >
      {node.name.replace(/\.md$/i, '')}
      {#if unseen.has(node.entry.id)}<span class="unseen" data-testid="unseen-marker" title="Changed by others since you were last here"></span>{/if}
    </button>
  {/if}
{/snippet}

{#if menu}
  <div class="backdrop" role="presentation" onclick={() => (menu = null)} oncontextmenu={(e) => { e.preventDefault(); menu = null; }}></div>
  <div class="menu" role="menu" style="left: {menu.x}px; top: {menu.y}px">
    <button role="menuitem" data-testid="menu-rename" onclick={() => startRename(menu!.entry)}>Rename</button>
    <button role="menuitem" data-testid="menu-delete" class="danger" onclick={() => remove(menu!.entry)}>Delete</button>
  </div>
{/if}

<style>
  .list {
    flex: 1;
    overflow-y: auto;
    padding: 4px 0 8px;
  }

  .row {
    display: flex;
    align-items: center;
    gap: 4px;
    width: 100%;
    padding: 5px 12px;
    font: inherit;
    font-size: 13px;
    text-align: left;
    color: #a1a1aa;
    background: none;
    border: none;
    cursor: pointer;
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
  }

  .row:hover {
    background: #252525;
    color: #f5f5f5;
  }

  .row.selected {
    background: #2a2a2a;
    color: #f5f5f5;
  }

  .unseen {
    flex-shrink: 0;
    width: 6px;
    height: 6px;
    margin-left: auto;
    border-radius: 50%;
    background: #d4a72c;
  }

  .chevron {
    display: inline-block;
    width: 12px;
    font-size: 10px;
    opacity: 0.7;
  }

  .chevron.closed {
    transform: rotate(-90deg);
  }

  .rename {
    padding: 2px 12px;
  }

  .rename input {
    width: 100%;
    box-sizing: border-box;
    padding: 4px 6px;
    font: inherit;
    font-size: 13px;
    color: #f5f5f5;
    background: #252525;
    border: 1px solid #3a3a3a;
    border-radius: 4px;
  }

  .rename .error {
    margin: 4px 0 0;
    font-size: 12px;
    color: #f87171;
  }

  .empty {
    padding: 8px 16px;
    margin: 0;
    font-size: 13px;
    color: #71717a;
  }

  .backdrop {
    position: fixed;
    inset: 0;
    z-index: 100;
  }

  .menu {
    position: fixed;
    z-index: 101;
    min-width: 140px;
    padding: 4px 0;
    background: #1a1a1a;
    border: 1px solid #2a2a2a;
    border-radius: 6px;
    box-shadow: 0 2px 8px rgba(0, 0, 0, 0.4);
  }

  .menu button {
    display: block;
    width: 100%;
    padding: 6px 12px;
    font: inherit;
    font-size: 13px;
    text-align: left;
    color: #e2e8f0;
    background: none;
    border: none;
    cursor: pointer;
  }

  .menu button:hover {
    background: #252525;
  }

  .menu .danger {
    color: #f87171;
  }
</style>
