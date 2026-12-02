/**
 * Web data layer: REST API to Nisaba sync server.
 * Server URL: e.g. http://localhost:8765 (or ws:// for sync).
 */

import matter from 'gray-matter';
import type {
  DataLayer,
  IndexedBlock,
  IndexedLink,
  Schema,
  ViewConfig,
} from '@nisaba/core/dataLayer';

const SERVER_URL_KEY = 'nisaba-web-server-url';
const VIEW_CONFIG_KEY = 'nisaba-web-view-config';

export function getServerUrl(): string {
  return localStorage.getItem(SERVER_URL_KEY) ?? 'http://localhost:8765';
}

export function setServerUrl(url: string): void {
  if (url.trim()) {
    localStorage.setItem(SERVER_URL_KEY, url.trim());
  } else {
    localStorage.removeItem(SERVER_URL_KEY);
  }
}

function apiBase(): string {
  const u = getServerUrl().trim().replace(/\/$/, '');
  return u.startsWith('ws') ? u.replace(/^ws/, 'http') : u;
}

export async function listFiles(): Promise<string[]> {
  const res = await fetch(`${apiBase()}/api/files`);
  if (!res.ok) throw new Error(`listFiles: ${res.status}`);
  return res.json();
}

export async function readFile(docId: string): Promise<string> {
  const encoded = encodeURIComponent(docId);
  const res = await fetch(`${apiBase()}/api/files/${encoded}`);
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
    headers: { 'Content-Type': 'application/json' },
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
