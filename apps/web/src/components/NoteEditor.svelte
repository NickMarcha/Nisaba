<script lang="ts">
  // CodeMirror 6 bound to the note's Loro doc through loro-codemirror (patched
  // copy in src/vendor): the editor text is the doc's `body`, remote edits and
  // cursors show up live, and undo only undoes this tab's own typing.
  import { onMount } from 'svelte';
  import { EditorView, basicSetup } from 'codemirror';
  import { Compartment, EditorState } from '@codemirror/state';
  import { markdown } from '@codemirror/lang-markdown';
  import { oneDark } from '@codemirror/theme-one-dark';
  import { UndoManager, type LoroDoc } from 'loro-crdt';
  import { livePreview } from '@nisaba/ui/editor/livePreview';
  import { wikilinkAutocomplete } from '@nisaba/ui/editor/wikilinkAutocomplete';
  import { renderMarkdown } from '@nisaba/ui/renderMarkdown';
  import { LoroExtensions } from '../vendor/loro-codemirror/index.js';
  import { BODY, NON_EDITOR_ORIGIN } from '../sync/docmodel.ts';
  import type { SyncClient } from '../sync/client.ts';
  import type { Mode } from '../types.ts';

  let {
    doc,
    id,
    client,
    readOnly,
    mode,
    user,
    files,
  }: {
    doc: LoroDoc;
    id: string;
    client: SyncClient;
    readOnly: boolean;
    mode: Mode;
    user: { name: string; colorClassName: string };
    files: string[];
  } = $props();

  let container: HTMLDivElement;
  let view: EditorView | null = null;
  // App.svelte keys this component on the note, so `doc` never changes.
  // svelte-ignore state_referenced_locally
  let text = $state(doc.getText(BODY).toString());
  const preview = new Compartment();
  const decorations = (m: Mode) => (m === 'edit' ? livePreview : []);

  onMount(() => {
    // Commits that are not typing (properties, create) carry an origin with this prefix.
    const undo = readOnly ? undefined : new UndoManager(doc, { mergeInterval: 1000, excludeOriginPrefixes: [NON_EDITOR_ORIGIN] });
    const ephemeral = client.ephemeral(id);
    view = new EditorView({
      state: EditorState.create({
        doc: doc.getText(BODY).toString(),
        extensions: [
          basicSetup,
          markdown(),
          oneDark,
          EditorView.lineWrapping,
          preview.of(decorations(mode)),
          files.length ? wikilinkAutocomplete(files) : [],
          readOnly ? [EditorState.readOnly.of(true), EditorView.editable.of(false)] : [],
          LoroExtensions(doc, { ephemeral, user }, undo, (d: LoroDoc) => d.getText(BODY)),
          EditorView.updateListener.of((u) => {
            if (u.docChanged) text = u.state.doc.toString();
          }),
        ],
      }),
      parent: container,
    });
    const hook = { view, doc, id };
    const w = window as unknown as { __nisabaEditor?: unknown };
    w.__nisabaEditor = hook;
    return () => {
      if (w.__nisabaEditor === hook) delete w.__nisabaEditor;
      view?.destroy();
      view = null;
      undo?.free();
    };
  });

  $effect(() => {
    const m = mode;
    view?.dispatch({ effects: preview.reconfigure(decorations(m)) });
  });

  const html = $derived(mode === 'split' || mode === 'read' ? renderMarkdown(text) : '');
</script>

<div class="note" data-mode={mode}>
  <div class="source" bind:this={container}></div>
  {#if mode === 'split' || mode === 'read'}
    <div class="preview" data-testid="preview">{@html html}</div>
  {/if}
</div>

<style>
  .note {
    flex: 1;
    display: flex;
    min-height: 0;
  }

  .source {
    flex: 1;
    min-width: 0;
    overflow: auto;
  }

  .note[data-mode='split'] .source {
    border-right: 1px solid #2a2a2a;
  }

  .note[data-mode='read'] .source {
    display: none;
  }

  .source :global(.cm-editor) {
    height: 100%;
    font-size: 14px;
  }

  .source :global(.cm-scroller) {
    font-family: ui-monospace, 'Cascadia Code', 'Source Code Pro', Menlo, monospace;
  }

  .preview {
    flex: 1;
    min-width: 0;
    overflow: auto;
    padding: 16px 24px;
    font-size: 14px;
    line-height: 1.6;
    color: #e2e8f0;
  }

  .preview :global(h1) { font-size: 1.5em; margin: 0.5em 0; }
  .preview :global(h2) { font-size: 1.25em; margin: 0.5em 0; }
  .preview :global(h3) { font-size: 1.1em; margin: 0.5em 0; }
  .preview :global(p) { margin: 0.5em 0; }
  .preview :global(ul), .preview :global(ol) { margin: 0.5em 0; padding-left: 1.5em; }
  .preview :global(blockquote) { border-left: 3px solid #3a3a3a; margin: 0.5em 0; padding-left: 1em; color: #a1a1aa; }
  .preview :global(code) { background: #252525; padding: 1px 4px; border-radius: 4px; font-size: 0.9em; }
  .preview :global(pre) { background: #1a1a1a; padding: 12px; border-radius: 6px; overflow-x: auto; }
  .preview :global(pre code) { background: none; padding: 0; }
  .preview :global(a) { color: #8ab4f8; }
</style>
