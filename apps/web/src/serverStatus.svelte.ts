// What the server reports about its vault folder and its upstream link.
// Both routes answer 404 when that mode is off, so a server in a browser
// tab shows the panels only when it runs in vault mode or with an upstream.
// Also the agent tokens for /mcp, which only the main token may list.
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

/** A token an agent uses on /mcp. The token itself is only in the answer that creates it. */
export interface AgentToken {
  id: string;
  name: string;
  access: 'read' | 'write';
  /** Path prefix ending in `/`, or null for the whole vault. */
  folder: string | null;
  /** Milliseconds since 1970. */
  created_at: number;
  last_used_at: number | null;
}

export interface NewAgentToken extends AgentToken {
  token: string;
}

const EVERY_MS = 5000;

export class ServerStatus {
  vault = $state<VaultStatus | null>(null);
  upstream = $state<UpstreamStatus | null>(null);
  /** Null until the server lists them, and when this page's token may not. */
  agentTokens = $state<AgentToken[] | null>(null);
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
    const [v, u, a] = await Promise.all([
      this.get<VaultStatus>('/api/vault/status'),
      this.get<UpstreamStatus>('/api/upstream/status'),
      this.get<{ tokens: AgentToken[] }>('/api/agent-tokens'),
    ]);
    if (v !== undefined) this.vault = v;
    if (u !== undefined) this.upstream = u;
    if (a !== undefined) this.agentTokens = a?.tokens ?? null;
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

  /** Create an agent token. The answer holds the token, which is not shown again. */
  async createAgentToken(input: { name: string; access: 'read' | 'write'; folder: string }): Promise<NewAgentToken> {
    const res = await fetch(`${this.server.http}/api/agent-tokens`, {
      method: 'POST',
      headers: { ...this.headers(), 'Content-Type': 'application/json' },
      body: JSON.stringify(input),
    });
    if (!res.ok) {
      const body = (await res.json().catch(() => null)) as { error?: string } | null;
      throw new Error(body?.error ?? `${res.status} ${res.statusText}`);
    }
    const created = (await res.json()) as NewAgentToken;
    await this.refresh();
    return created;
  }

  async revokeAgentToken(id: string): Promise<void> {
    const res = await fetch(`${this.server.http}/api/agent-tokens/${encodeURIComponent(id)}`, {
      method: 'DELETE',
      headers: this.headers(),
    });
    if (!res.ok && res.status !== 404) throw new Error(`${res.status} ${await res.text()}`);
    await this.refresh();
  }

  stop() {
    this.stopped = true;
    if (this.timer) clearTimeout(this.timer);
  }
}
