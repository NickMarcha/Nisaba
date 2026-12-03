// One running connection to a workspace: storage, sync client and vault.
// main.ts opens a new session whenever this tab's role changes (tabs.ts).
import { createLogger } from './lib/logger.ts';
import { SyncClient } from './sync/client.ts';
import { openIdbStorage } from './sync/store.ts';
import { Vault } from './sync/vault.ts';
import { IndexClient } from './index/client.ts';
import { Indexer } from './index/indexer.ts';
import type { Role } from './sync/tabs.ts';
import { getName, type ServerSettings } from './settings.ts';
import { isDesktop } from './desktop.ts';

const log = createLogger('sync');

export interface Session {
  client: SyncClient;
  vault: Vault;
  indexer: Indexer;
  role: Role;
  close(): Promise<void>;
}

/** False when the server refuses the token, null when it cannot be reached. */
async function checkToken(server: ServerSettings): Promise<boolean | null> {
  try {
    const res = await fetch(`${server.http}/api/upstream/status`, {
      headers: server.token ? { Authorization: `Bearer ${server.token}` } : {},
    });
    return res.status !== 401;
  } catch {
    return null;
  }
}

/** "Firefox on Windows", from the user agent, for the history. */
export function deviceLabel(): string {
  const ua = navigator.userAgent;
  const browser = /Edg\//.test(ua) ? 'Edge' : /Firefox\//.test(ua) ? 'Firefox' : /Chrome\//.test(ua) ? 'Chrome' : /Safari\//.test(ua) ? 'Safari' : 'a browser';
  const system = /Windows/.test(ua) ? 'Windows' : /Android/.test(ua) ? 'Android' : /iPhone|iPad/.test(ua) ? 'iOS' : /Mac OS X/.test(ua) ? 'macOS' : /Linux/.test(ua) ? 'Linux' : '';
  if (isDesktop()) return system ? `Nisaba on ${system}` : 'Nisaba';
  return system ? `${browser} on ${system}` : browser;
}

/** The IndexedDB database (and Web Lock) for one server and workspace. */
export const storeName = (server: ServerSettings) => server.store ?? `${server.http}|${server.workspace}`;

export async function openSession(server: ServerSettings, role: Role): Promise<Session> {
  const storage = await openIdbStorage(storeName(server));
  const client = new SyncClient({
    url: `${server.ws}/sync`,
    token: server.token,
    workspace: server.workspace,
    storage,
    readOnly: role === 'reader',
    checkToken: () => checkToken(server),
    log: (msg, data) => log.warn(msg, data === undefined ? undefined : { data }),
    author: () => ({ name: getName(), client: isDesktop() ? 'desktop' : 'web', device: deviceLabel() }),
  });
  await client.start();
  const vault = new Vault(client);
  // The writing tab keeps the index in OPFS; read-only tabs build theirs in memory.
  const indexer = new Indexer(client, vault, new IndexClient(), { name: storeName(server), persist: role === 'writer' });

  // The socket of a page that goes offline can stay open for a long time; close it at once.
  const online = () => client.connect();
  const offline = () => client.disconnect();
  const flush = () => void client.flush();
  const hidden = () => document.visibilityState === 'hidden' && flush();
  addEventListener('online', online);
  addEventListener('offline', offline);
  addEventListener('pagehide', flush);
  document.addEventListener('visibilitychange', hidden);
  if (navigator.onLine !== false) client.connect();

  let closed = false;
  return {
    client,
    vault,
    indexer,
    role,
    async close() {
      if (closed) return;
      closed = true;
      removeEventListener('online', online);
      removeEventListener('offline', offline);
      removeEventListener('pagehide', flush);
      document.removeEventListener('visibilitychange', hidden);
      await client.close();
      await indexer.close();
      storage.close();
    },
  };
}
