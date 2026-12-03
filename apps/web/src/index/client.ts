// The page's side of the index worker: requests as promises, and change events.
import type { ChangedEvent, Method, Requests, Response } from './types.ts';

export class IndexClient {
  private worker: Worker;
  private next = 1;
  private pending = new Map<number, { resolve: (v: unknown) => void; reject: (e: Error) => void }>();
  private listeners = new Set<(e: ChangedEvent) => void>();
  private dead: Error | null = null;

  constructor() {
    this.worker = new Worker(new URL('./worker.ts', import.meta.url), { type: 'module', name: 'nisaba-index' });
    this.worker.onmessage = (e: MessageEvent<Response | ChangedEvent>) => {
      const msg = e.data;
      if ('event' in msg) {
        for (const fn of this.listeners) fn(msg);
        return;
      }
      const p = this.pending.get(msg.id);
      if (!p) return;
      this.pending.delete(msg.id);
      if (msg.ok) p.resolve(msg.value);
      else p.reject(new Error(msg.error));
    };
    this.worker.onerror = (e) => this.fail(new Error(`the index worker failed: ${e.message || 'could not load'}`));
  }

  private fail(err: Error) {
    this.dead = err;
    for (const p of this.pending.values()) p.reject(err);
    this.pending.clear();
  }

  call<M extends Method>(method: M, arg: Requests[M][0]): Promise<Requests[M][1]> {
    if (this.dead) return Promise.reject(this.dead);
    const id = this.next++;
    return new Promise((resolve, reject) => {
      this.pending.set(id, { resolve: resolve as (v: unknown) => void, reject });
      this.worker.postMessage({ id, method, arg });
    });
  }

  /** Records changed in the index (after the indexer applied a batch). */
  onChange(fn: (e: ChangedEvent) => void): () => void {
    this.listeners.add(fn);
    return () => this.listeners.delete(fn);
  }

  async close() {
    this.listeners.clear();
    await this.call('close', null).catch(() => {});
    this.worker.terminate();
    this.fail(new Error('the index is closed'));
  }
}
