// What the server reports about its vault folder and its upstream link.
// Both routes answer 404 when that mode is off, so a server in a browser
// tab shows the panels only when it runs in vault mode or with an upstream.
import type { ServerSettings } from './settings.ts';

export interface VaultStatus {
  vault: string;
  missing: boolean;
  /** path -> why the file could not be read */
  errors: Record<string, string>;
  paused_deletes: { count: number; since: string | null; files: string[] };
}

export interface UpstreamStatus {
  url: string;
  workspace: string;
  connected: boolean;
  connected_since: string | null;
  last_seq: number;
  pending: number;
  last_error: { at: string; msg: string } | null;
  traffic: { messages_in: number; messages_out: number; bytes_in: number; bytes_out: number; connects: number };
}

const EVERY_MS = 5000;

export class ServerStatus {
  vault = $state<VaultStatus | null>(null);
  upstream = $state<UpstreamStatus | null>(null);
  /** False until the first answer, so panels do not flicker in. */
  loaded = $state(false);
  private timer: ReturnType<typeof setTimeout> | null = null;
  private stopped = false;
  private server: ServerSettings;
  /** Routes that answered 404: that mode is off, and it only changes with a server restart. */
  private off = new Set<string>();

  constructor(server: ServerSettings) {
    this.server = server;
    void this.poll();
  }

  private headers(): Record<string, string> {
    return this.server.token ? { Authorization: `Bearer ${this.server.token}` } : {};
  }

  private async get<T>(path: string): Promise<T | null | undefined> {
    if (this.off.has(path)) return null;
    try {
      const res = await fetch(`${this.server.http}${path}`, { headers: this.headers() });
      if (res.status === 404) {
        this.off.add(path);
        return null;
      }
      if (!res.ok) return undefined;
      return (await res.json()) as T;
    } catch {
      return undefined; // unreachable: keep what was shown
    }
  }

  async refresh() {
    const [v, u] = await Promise.all([this.get<VaultStatus>('/api/vault/status'), this.get<UpstreamStatus>('/api/upstream/status')]);
    if (v !== undefined) this.vault = v;
    if (u !== undefined) this.upstream = u;
    this.loaded = true;
  }

  private async poll() {
    if (this.stopped) return;
    await this.refresh();
    if (!this.stopped) this.timer = setTimeout(() => void this.poll(), EVERY_MS);
  }

  /** Confirm or restore the deletes the server held back. Returns how many files. */
  async resolveDeletes(action: 'confirm' | 'restore'): Promise<number> {
    const res = await fetch(`${this.server.http}/api/vault/deletes`, {
      method: 'POST',
      headers: { ...this.headers(), 'Content-Type': 'application/json' },
      body: JSON.stringify({ action }),
    });
    if (!res.ok) throw new Error(`${res.status} ${await res.text()}`);
    const body = (await res.json()) as { files: number };
    await this.refresh();
    return body.files;
  }

  stop() {
    this.stopped = true;
    if (this.timer) clearTimeout(this.timer);
  }
}
