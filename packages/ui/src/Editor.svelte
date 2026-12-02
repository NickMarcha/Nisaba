<script lang="ts">
  import { onMount, onDestroy } from 'svelte';
  import { EditorView, basicSetup } from 'codemirror';
  import { EditorState, Compartment } from '@codemirror/state';
  import { markdown } from '@codemirror/lang-markdown';
  import { oneDark } from '@codemirror/theme-one-dark';
  import { renderMarkdown } from './renderMarkdown';
  import matter from 'gray-matter';
  import { livePreview } from './editor/livePreview';
  import { wikilinkAutocomplete } from './editor/wikilinkAutocomplete';
  import FrontmatterForm from './FrontmatterForm.svelte';
  import type { Schema } from '@nisaba/core/dataLayer';

  let editorContainer: HTMLDivElement;
  let view: EditorView | null = null;

  let {
    content = '',
    onSave = () => {},
    onContentChange = () => {},
    debounceMs = 2000,
    mode = 'edit',
    completionFiles = [],
    schema,
  } = $props<{
    content?: string;
    onSave?: (value: string) => void;
    onContentChange?: (value: string) => void;
    debounceMs?: number;
    mode?: 'raw' | 'edit' | 'split' | 'read';
    completionFiles?: string[];
    schema?: Record<string, Schema>;
  }>();

  let saveTimeout: ReturnType<typeof setTimeout> | null = null;
  let liveContent = $state('');
  let livePreviewCompartment = new Compartment();
  let isSyncingFromParent = false;
  let frontmatterData = $state<Record<string, unknown>>({});
  let bodyContent = $state('');

  const useStructuredFrontmatter = $derived(
    mode !== 'raw' && schema && Object.keys(schema).length > 0
  );

  const parsed = $derived.by(() => {
    if (!useStructuredFrontmatter) return null;
    return matter(content);
  });

  const blockType = $derived(
    (frontmatterData['type'] ?? parsed?.data?.type) as string | undefined
  );

  function mergeContent(fm: Record<string, unknown>, body: string): string {
    return matter.stringify(body, fm, { lineWidth: -1 });
  }

  function scheduleSave(value: string) {
    if (saveTimeout) clearTimeout(saveTimeout);
    saveTimeout = setTimeout(() => {
      onSave(value);
      saveTimeout = null;
    }, debounceMs);
  }

  $effect(() => {
    if (useStructuredFrontmatter && parsed) {
      frontmatterData = { ...parsed.data };
      bodyContent = parsed.content;
      liveContent = content;
    } else {
      liveContent = content;
    }
  });

  $effect(() => {
    if (!(mode === 'raw' || mode === 'edit' || mode === 'split') || !view) return;
    const targetBody = useStructuredFrontmatter ? bodyContent : content;
    const current = view.state.doc.toString();
    if (targetBody === current) return;
    isSyncingFromParent = true;
    view.dispatch({
      changes: { from: 0, to: view.state.doc.length, insert: targetBody },
    });
    if (useStructuredFrontmatter) {
      liveContent = mergeContent(frontmatterData, targetBody);
    } else {
      liveContent = targetBody;
    }
    onContentChange(useStructuredFrontmatter ? mergeContent(frontmatterData, targetBody) : targetBody);
    isSyncingFromParent = false;
  });

  function handleFrontmatterChange(fm: Record<string, unknown>) {
    frontmatterData = fm;
    const body = view?.state.doc.toString() ?? bodyContent;
    const full = mergeContent(fm, body);
    liveContent = full;
    onContentChange(full);
    if (!isSyncingFromParent) scheduleSave(full);
  }

  onMount(() => {
    const isRaw = mode === 'raw';
    const useStruct = mode !== 'raw' && schema && Object.keys(schema).length > 0;
    const initialDoc = useStruct ? matter(content).content : content;
    const updateListener = EditorView.updateListener.of((update) => {
      if (update.docChanged) {
        const bodyVal = update.state.doc.toString();
        if (useStruct) {
          bodyContent = bodyVal;
          const full = mergeContent(frontmatterData, bodyVal);
          liveContent = full;
          onContentChange(full);
          if (!isSyncingFromParent) scheduleSave(full);
        } else {
          liveContent = bodyVal;
          onContentChange(bodyVal);
          if (!isSyncingFromParent) scheduleSave(bodyVal);
        }
      }
    });
    const wikilinkExt = completionFiles.length ? wikilinkAutocomplete(completionFiles) : [];
    const extensions = isRaw
      ? [basicSetup, oneDark, updateListener]
      : [
          basicSetup,
          markdown(),
          oneDark,
          livePreviewCompartment.of(mode === 'edit' ? livePreview : []),
          wikilinkExt,
          updateListener,
        ];
    view = new EditorView({
      state: EditorState.create({
        doc: initialDoc,
        extensions,
      }),
      parent: editorContainer,
    });
    bodyContent = initialDoc;
    liveContent = useStruct ? mergeContent(matter(content).data as Record<string, unknown>, initialDoc) : initialDoc;
    onContentChange(liveContent);
  });

  onDestroy(() => {
    if (saveTimeout) clearTimeout(saveTimeout);
    view?.destroy();
    view = null;
  });

  export function getContent(): string {
    if (useStructuredFrontmatter) {
      const body = view?.state.doc.toString() ?? bodyContent;
      return mergeContent(frontmatterData, body);
    }
    return view?.state.doc.toString() ?? '';
  }

  const previewSource = $derived(useStructuredFrontmatter ? (view ? view.state.doc.toString() : bodyContent) : (mode === 'read' ? content : liveContent));
  const renderedHtml = $derived(renderMarkdown(previewSource));
</script>

<div class="editor-wrapper" data-mode={mode}>
  {#if useStructuredFrontmatter && (mode === 'edit' || mode === 'split' || mode === 'read')}
    <div class="frontmatter-section">
      <FrontmatterForm
        frontmatter={frontmatterData}
        {schema}
        blockType={blockType ?? null}
        schemaNames={schema ? Object.keys(schema) : []}
        {completionFiles}
        onChange={handleFrontmatterChange}
      />
    </div>
  {/if}
  <div
    class="split"
    class:raw-only={mode === 'raw'}
    class:edit-inline={mode === 'edit'}
    class:split-mode={mode === 'split'}
    class:read-only={mode === 'read'}
  >
    <div class="editor-pane" bind:this={editorContainer}></div>
    <div class="preview-pane">
      {@html renderedHtml}
    </div>
  </div>
</div>

<style>
  .editor-wrapper {
    flex: 1;
    display: flex;
    flex-direction: column;
    min-height: 0;
    overflow: hidden;
  }

  .split {
    flex: 1;
    display: flex;
    min-height: 0;
    overflow: hidden;
  }

  .split.raw-only .preview-pane,
  .split.edit-inline .preview-pane {
    display: none;
  }

  .split.raw-only .editor-pane,
  .split.edit-inline .editor-pane {
    flex: 1;
  }

  .split.split-mode .editor-pane,
  .split.split-mode .preview-pane {
    flex: 1;
    min-width: 0;
  }

  .split.split-mode .editor-pane {
    border-right: 1px solid #2a2a2a;
  }

  .split.read-only .editor-pane {
    display: none;
  }

  .split.read-only .preview-pane {
    flex: 1;
  }

  .frontmatter-section {
    flex-shrink: 0;
  }

  .editor-pane {
    min-width: 0;
    overflow: auto;
  }

  .editor-pane :global(.cm-editor) {
    height: 100%;
    font-size: 14px;
  }

  .editor-pane :global(.cm-scroller) {
    font-family: ui-monospace, 'Cascadia Code', 'Source Code Pro', Menlo, monospace;
  }

  .preview-pane {
    min-width: 0;
    overflow: auto;
    padding: 20px;
    font-size: 14px;
    line-height: 1.6;
    color: #e2e8f0;
  }

  .preview-pane :global(h1) { font-size: 1.5em; margin: 0.5em 0; }
  .preview-pane :global(h2) { font-size: 1.25em; margin: 0.5em 0; }
  .preview-pane :global(h3) { font-size: 1.1em; margin: 0.5em 0; }
  .preview-pane :global(p) { margin: 0.5em 0; }
  .preview-pane :global(ul), .preview-pane :global(ol) { margin: 0.5em 0; padding-left: 1.5em; }
  .preview-pane :global(blockquote) { border-left: 4px solid #3a3a3a; margin: 0.5em 0; padding-left: 1em; color: #a1a1aa; }
  .preview-pane :global(code) { background: #252525; padding: 2px 6px; border-radius: 4px; font-size: 0.9em; }
  .preview-pane :global(pre) { background: #1a1a1a; padding: 12px; border-radius: 6px; overflow-x: auto; }
  .preview-pane :global(pre code) { background: none; padding: 0; }
  .preview-pane :global(a) { color: #6c8eff; }
</style>
