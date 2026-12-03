<script lang="ts">
  // Line diff of two texts, computed by the core in the index worker. Shows
  // each changed block with two lines of context; removed lines are marked
  // with the old label, added lines with the new one. With `onRestore`, each
  // block has a button that puts the old lines back in place of the new ones.
  import type { LiveIndex } from '../index/live.svelte.ts';
  import type { LineEdit } from '../index/types.ts';
  import { linesOf, type Block } from '../sync/history.ts';

  let {
    live,
    old,
    next,
    oldLabel,
    newLabel,
    onRestore,
    restoreLabel = 'Restore these lines',
  }: {
    live: LiveIndex;
    old: string;
    next: string;
    oldLabel: string;
    newLabel: string;
    onRestore?: (b: Block) => void;
    restoreLabel?: string;
  } = $props();

  type Row = { kind: 'same' | 'del' | 'add' | 'gap'; text: string; block: Block | null };

  let rows = $state<Row[] | null>(null);
  let error = $state<string | null>(null);

  const CONTEXT = 2;

  function build(a: string, edits: LineEdit[]): Row[] {
    const lines = linesOf(a);
    const plain = (l: string | undefined) => (l ?? '').replace(/\r?\n$/, '');
    const out: Row[] = [];
    let at = 0;
    let shift = 0;
    edits.forEach((e, k) => {
      const from = Math.max(at, e.start_line - CONTEXT);
      if (from > at && out.length) out.push({ kind: 'gap', text: '', block: null });
      for (let i = from; i < e.start_line; i++) out.push({ kind: 'same', text: plain(lines[i]), block: null });
      const block: Block = {
        newStart: e.start_line + shift,
        newCount: e.insert.length,
        oldLines: lines.slice(e.start_line, e.start_line + e.delete_lines),
      };
      let first = true;
      for (let i = e.start_line; i < e.start_line + e.delete_lines; i++) {
        out.push({ kind: 'del', text: plain(lines[i]), block: first ? block : null });
        first = false;
      }
      for (const l of e.insert) {
        out.push({ kind: 'add', text: plain(l), block: first ? block : null });
        first = false;
      }
      shift += e.insert.length - e.delete_lines;
      at = e.start_line + e.delete_lines;
      const nextEdit = edits[k + 1];
      const until = Math.min(lines.length, at + CONTEXT, nextEdit ? nextEdit.start_line : Infinity);
      for (let i = at; i < until; i++) out.push({ kind: 'same', text: plain(lines[i]), block: null });
      at = until;
    });
    return out;
  }

  $effect(() => {
    const [a, b] = [old, next];
    rows = null;
    error = null;
    live.call('lineDiff', { old: a, new: b }).then(
      (edits) => (rows = build(a, edits)),
      (e) => (error = e instanceof Error ? e.message : String(e)),
    );
  });
</script>

<div class="diff" data-testid="diff">
  <div class="legend">
    <span class="del">− {oldLabel}</span>
    <span class="add">+ {newLabel}</span>
  </div>
  {#if error}
    <p class="note">Could not compare: {error}</p>
  {:else if rows === null}
    <p class="note">Comparing…</p>
  {:else if rows.length === 0}
    <p class="note">The text is the same.</p>
  {:else}
    <div class="lines">
      {#each rows as r, i (i)}
        {#if r.kind === 'gap'}
          <div class="gap">⋯</div>
        {:else}
          {#if r.block && onRestore}
            <div class="block-head">
              <button onclick={() => onRestore?.(r.block!)} data-testid="restore-block">{restoreLabel}</button>
            </div>
          {/if}
          <div class="line {r.kind}"><span class="sign">{r.kind === 'del' ? '−' : r.kind === 'add' ? '+' : ' '}</span>{r.text}</div>
        {/if}
      {/each}
    </div>
  {/if}
</div>

<style>
  .diff {
    border: 1px solid #2a2a2a;
    border-radius: 4px;
    background: #141414;
    font-size: 12px;
    max-height: 420px;
    overflow: auto;
  }

  .legend {
    display: flex;
    gap: 16px;
    padding: 4px 8px;
    border-bottom: 1px solid #2a2a2a;
    color: #a1a1aa;
  }

  .lines {
    padding: 4px 0;
    font-family: ui-monospace, SFMono-Regular, Menlo, Consolas, monospace;
  }

  .line {
    padding: 0 8px;
    white-space: pre-wrap;
    overflow-wrap: anywhere;
  }

  .sign {
    display: inline-block;
    width: 1.5em;
    color: #71717a;
  }

  .del {
    color: #fca5a5;
    background: rgba(229, 83, 75, 0.12);
  }

  .add {
    color: #86efac;
    background: rgba(87, 171, 90, 0.12);
  }

  .legend .del,
  .legend .add {
    background: none;
  }

  .gap {
    padding: 0 8px;
    color: #52525b;
  }

  .block-head {
    display: flex;
    justify-content: flex-end;
    padding: 2px 8px;
    border-top: 1px solid #2a2a2a;
  }

  .block-head button {
    padding: 1px 6px;
    font: inherit;
    font-family: system-ui, sans-serif;
    font-size: 11px;
    color: #e2e8f0;
    background: #262626;
    border: 1px solid #3f3f46;
    border-radius: 4px;
    cursor: pointer;
  }

  .note {
    margin: 0;
    padding: 8px;
    color: #a1a1aa;
  }
</style>
