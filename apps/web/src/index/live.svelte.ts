// Reactive view of the index for components: a version that goes up after
// every index change (components re-run their queries on it), plus the
// schemas and saved views, reloaded when something under `.nisaba/` changes.
import type { Indexer, IndexState } from './indexer.ts';
import type { OpenResult, Schema, View } from './types.ts';

export interface ViewEntry {
  id: string;
  path: string;
  view: View;
}

export class LiveIndex {
  readonly indexer: Indexer;
  version = $state(0);
  state = $state<IndexState>('opening');
  info = $state.raw<OpenResult | null>(null);
  schemas = $state.raw<{ id: string; path: string; schema: Schema }[]>([]);
  views = $state.raw<ViewEntry[]>([]);
  private offs: (() => void)[] = [];

  constructor(indexer: Indexer) {
    this.indexer = indexer;
    this.state = indexer.state;
    this.offs.push(
      indexer.onState(() => {
        this.state = indexer.state;
        this.info = indexer.info;
        if (indexer.state === 'ready') {
          this.version++;
          void this.loadConfig();
        }
      }),
      indexer.index.onChange((e) => {
        this.version++;
        if (e.config) void this.loadConfig();
      }),
    );
    if (indexer.state === 'ready') void this.loadConfig();
  }

  get call() {
    return this.indexer.index.call.bind(this.indexer.index);
  }

  async loadConfig() {
    try {
      const [schemas, views] = await Promise.all([this.call('schemas', null), this.call('views', null)]);
      this.schemas = schemas;
      this.views = views.sort((a, b) => (a.view.name ?? a.path).localeCompare(b.view.name ?? b.path));
    } catch {
      // The index is closing.
    }
  }

  /** The schema whose name is `type`, if there is one. */
  schemaFor(type: unknown): Schema | undefined {
    if (typeof type !== 'string') return undefined;
    return this.schemas.find((s) => s.schema.name === type)?.schema;
  }

  destroy() {
    this.offs.forEach((off) => off());
  }
}
