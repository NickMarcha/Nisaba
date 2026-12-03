<script lang="ts" generics="T">
  // A scrolling list that only renders the items in view (plus a few
  // either side). Every item has the same height.
  import type { Snippet } from 'svelte';

  let {
    items,
    itemHeight,
    key,
    item,
    overscan = 6,
  }: {
    items: T[];
    itemHeight: number;
    key: (it: T) => string;
    item: Snippet<[T, number]>;
    overscan?: number;
  } = $props();

  let scrollTop = $state(0);
  let height = $state(600);
  const start = $derived(Math.max(0, Math.floor(scrollTop / itemHeight) - overscan));
  const end = $derived(Math.min(items.length, Math.ceil((scrollTop + height) / itemHeight) + overscan));
  const visible = $derived(items.slice(start, end));
</script>

<div class="list" bind:clientHeight={height} onscroll={(e) => (scrollTop = e.currentTarget.scrollTop)}>
  <div class="space" style="height: {items.length * itemHeight}px">
    {#each visible as it, i (key(it))}
      <div class="item" style="top: {(start + i) * itemHeight}px; height: {itemHeight}px">
        {@render item(it, start + i)}
      </div>
    {/each}
  </div>
</div>

<style>
  .list {
    flex: 1;
    min-height: 0;
    overflow-y: auto;
  }

  .space {
    position: relative;
  }

  .item {
    position: absolute;
    left: 0;
    right: 0;
  }
</style>
