import initLoro from 'loro-crdt/web';
import { mount, unmount } from 'svelte';
import { setComponent, setLogLevel, createLogger } from '@nisaba/logger';
import App from './App.svelte';
import { captureTokenFromLocation, serverSettings } from './settings.ts';
import { openSession, storeName, type Session } from './session.ts';
import { TabRole, type Role } from './sync/tabs.ts';

setComponent('web');
if (localStorage.getItem('nisaba_debug') === '1') setLogLevel('debug');
const log = createLogger('main');

async function main() {
  captureTokenFromLocation();
  const target = document.getElementById('app')!;
  // loro-crdt's web build loads its .wasm file separately.
  await initLoro();

  const server = serverSettings();
  const roles = new TabRole(`nisaba-writer:${storeName(server)}`);
  let session: Session | null = null;
  let app: ReturnType<typeof mount> | null = null;

  async function stop() {
    if (app) {
      unmount(app);
      app = null;
    }
    const s = session;
    session = null;
    await s?.close();
  }

  async function boot(role: Role) {
    await stop();
    try {
      session = await openSession(server, role);
    } catch (e) {
      log.error('cannot open local storage', { error: String(e) });
      target.textContent = `Nisaba cannot open its local storage in this browser: ${e}`;
      return;
    }
    app = mount(App, { target, props: { session, server, onRequestWrite: () => roles.requestWrite() } });
    // For the end-to-end tests and for poking around in dev tools.
    (window as unknown as { __nisaba: unknown }).__nisaba = { session, role };
  }

  await roles.start({ onChange: boot, beforeHandover: stop });

  if ('serviceWorker' in navigator && import.meta.env.PROD) {
    navigator.serviceWorker.register('/sw.js').catch((e) => log.warn('service worker not registered', { error: String(e) }));
  }
}

void main();
