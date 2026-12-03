<script lang="ts">
  // Line diff of two texts, computed by the core in the index worker. Shows
  // each changed block with two lines of context; removed lines are marked
  // with the old label, added lines with the new one.
  import type { LiveIndex } from '../index/live.svelte.ts';
  import type { LineEdit } from '../index/types.ts';

  let { live, old, next, oldLabel, newLabel }: { live: LiveIndex; old: string; next: string; oldLabel: string; newLabel: string } = $props();

  type Row = { kind: 'same' | 'del' | 'add' | 'gap'; text: string; n: number | null };

  let rows = $state<Row[] | null>(null);
  let error = $state<string | null>(null);

  const CONTEXT = 2;

  function build(a: string, edits: LineEdit[]): Row[] {
    const lines = a.split('\n');
    if (lines.at(-1) === '') lines.pop();
    const out: Row[] = [];
    let at = 0;
    for (const e of edits) {
      const from = Math.max(at, e.start_line - CONTEXT);
      if (from > at && out.length) out.push({ kind: 'gap', text: '', n: null });
      for (let i = from; i < e.start_line; i++) out.push({ kind: 'same', text: lines[i] ?? '', n: i + 1 });
      for (let i = e.start_line; i < e.start_line + e.delete_lines; i++) out.push({ kind: 'del', text: lines[i] ?? '', n: i + 1 });
      for (const l of e.insert) out.push({ kind: 'add', text: l.replace(/\r?\n$/, ''), n: null });
      at = e.start_line + e.delete_lines;
      const next = edits[edits.indexOf(e) + 1];
      const until = Math.min(lines.length, at + CONTEXT, next ? next.start_line : Infinity);
      for (let i = at; i < until; i++) out.push({ kind: 'same', text: lines[i] ?? '', n: i + 1 });
      at = until;
    }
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
    <pre>{#each rows as r, i (i)}{#if r.kind === 'gap'}<span class="gap">⋯</span>
{:else}<span class={r.kind}><span class="sign">{r.kind === 'del' ? '−' : r.kind === 'add' ? '+' : ' '}</span>{r.text}</span>
{/if}{/each}</pre>
  {/if}
</div>

<style>
  .diff {
    border: 1px solid #2a2a2a;
    border-radius: 4px;
    background: #141414;
    font-size: 12px;
    max-height: 320px;
    overflow: auto;
  }

  .legend {
    display: flex;
    gap: 16px;
    padding: 4px 8px;
    border-bottom: 1px solid #2a2a2a;
    color: #a1a1aa;
  }

  pre {
    margin: 0;
    padding: 4px 0;
    font-family: ui-monospace, SFMono-Regular, Menlo, Consolas, monospace;
    white-space: pre-wrap;
  }

  pre > span {
    display: block;
    padding: 0 8px;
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
    color: #52525b;
  }

  .note {
    margin: 0;
    padding: 8px;
    color: #a1a1aa;
  }
</style>
