/**
 * Web data layer: REST API to Nisaba sync server.
 * Server URL: e.g. http://localhost:8765 (or ws:// for sync).
 */

import matter from 'gray-matter';
import { parseServerAddress, authHeaders } from '@nisaba/core/serverUrl';
import type {
  DataLayer,
  IndexedBlock,
  IndexedLink,
  Schema,
  ViewConfig,
} from '@nisaba/core/dataLayer';

const SERVER_URL_KEY = 'nisaba-web-server-url';
const VIEW_CONFIG_KEY = 'nisaba-web-view-config';

/** In dev the server runs separately; in a deployment the server also serves this page. */
function defaultServerUrl(): string {
  return import.meta.env.DEV ? 'http://localhost:8765' : window.location.origin;
}

export function getServerUrl(): string {
  return localStorage.getItem(SERVER_URL_KEY) ?? defaultServerUrl();
}

/**
 * Opening the page as https://host/#token=abc stores the address with its token
 * and removes the token from the address bar.
 */
export function captureTokenFromLocation(): void {
  const m = window.location.hash.match(/token=([^&]*)/);
  if (!m) return;
  setServerUrl(`${parseServerAddress(getServerUrl()).http}#token=${m[1]}`);
  history.replaceState(null, '', window.location.pathname + window.location.search);
}

export function setServerUrl(url: string): void {
  if (url.trim()) {
    localStorage.setItem(SERVER_URL_KEY, url.trim());
  } else {
    localStorage.removeItem(SERVER_URL_KEY);
  }
}

function apiBase(): string {
  return parseServerAddress(getServerUrl()).http;
}

function headers(extra: Record<string, string> = {}): Record<string, string> {
  return { ...authHeaders(parseServerAddress(getServerUrl())), ...extra };
}

export async function listFiles(): Promise<string[]> {
  const res = await fetch(`${apiBase()}/api/files`, { headers: headers() });
  if (!res.ok) throw new Error(`listFiles: ${res.status}`);
  return res.json();
}

export async function readFile(docId: string): Promise<string> {
  const encoded = encodeURIComponent(docId);
  const res = await fetch(`${apiBase()}/api/files/${encoded}`, { headers: headers() });
  if (!res.ok) {
    if (res.status === 404) return '';
    throw new Error(`readFile: ${res.status}`);
  }
  const json = await res.json();
  return (json.content as string) ?? '';
}

export async function saveFile(docId: string, content: string): Promise<void> {
  const encoded = encodeURIComponent(docId);
  const res = await fetch(`${apiBase()}/api/files/${encoded}`, {
    method: 'PUT',
    headers: headers({ 'Content-Type': 'application/json' }),
    body: JSON.stringify({ content }),
  });
  if (!res.ok) throw new Error(`saveFile: ${res.status}`);
}

/**
 * SyncDataLayer for web: uses REST + in-memory blocks/links from connectBlocks.
 * updateBlockProperty: fetch full doc, merge frontmatter change, PUT back.
 * getFiles: optional; when provided, listFiles uses it (e.g. from connectMeta).
 */
export function createSyncDataLayer(
  getBlocks: () => IndexedBlock[],
  getLinks: () => IndexedLink[],
  getFiles?: () => string[]
): DataLayer {
  return {
    async listFiles() {
      if (getFiles) return getFiles();
      return listFiles();
    },

    async readFile(path: string) {
      return readFile(path);
    },

    async writeFile(path: string, content: string) {
      return saveFile(path, content);
    },

    async queryBlocks(type?: string) {
      const blocks = getBlocks();
      if (!type) return blocks;
      return blocks.filter((b) => b.block_type === type);
    },

    async queryLinks(sourceFile?: string | null, target?: string | null) {
      const links = getLinks();
      if (sourceFile) return links.filter((l) => l.source_file === sourceFile);
      if (target) return links.filter((l) => l.target === target);
      return links;
    },

    async loadSchemas(): Promise<Record<string, Schema>> {
      return {};
    },

    async updateBlockProperty(filePath: string, key: string, value: string) {
      const content = await readFile(filePath);
      const parsed = matter(content);
      const fm = parsed.data as Record<string, unknown>;
      if (value === '' || value === null) {
        delete fm[key];
      } else {
        fm[key] = value;
      }
      const merged = matter.stringify(parsed.content, fm, { lineWidth: -1 });
      await saveFile(filePath, merged);
    },

    async loadViewConfig(): Promise<ViewConfig | null> {
      const raw = localStorage.getItem(VIEW_CONFIG_KEY);
      if (!raw) return null;
      try {
        return JSON.parse(raw) as ViewConfig;
      } catch {
        return null;
      }
    },

    async saveViewConfig(config: ViewConfig) {
      localStorage.setItem(VIEW_CONFIG_KEY, JSON.stringify(config, null, 2));
    },

    async indexVault() {
      // No-op: server indexes on doc changes
    },
  };
}
