import initLoro from 'loro-crdt/web';
import { mount, unmount } from 'svelte';
import { setComponent, setLogLevel, createLogger } from './lib/logger.ts';
import './theme.css';
import App from './App.svelte';
import DesktopStart from './components/DesktopStart.svelte';
import { captureTokenFromLocation, serverSettings, type ServerSettings } from './settings.ts';
import { openSession, storeName, type Session } from './session.ts';
import { TabRole, type Role } from './sync/tabs.ts';
import { desktop, isDesktop, onBeforeRestart, serverFromState, type DesktopState } from './desktop.ts';

const inApp = isDesktop();
setComponent(inApp ? 'desktop' : 'web');
if (localStorage.getItem('nisaba_debug') === '1') setLogLevel('debug');
const log = createLogger('main');

async function main() {
  const target = document.getElementById('app')!;
  // loro-crdt's web build loads its .wasm file separately.
  await initLoro();

  let server: ServerSettings;
  let app: DesktopState | null = null;
  if (inApp) {
    // The app runs the server and hands over its address and token.
    app = await desktop.state();
    const s = serverFromState(app);
    if (!s) {
      mount(DesktopStart, { target, props: { state: app } });
      return;
    }
    server = s;
  } else {
    captureTokenFromLocation();
    server = serverSettings();
  }

  const roles = new TabRole(`nisaba-writer:${storeName(server)}`);
  let session: Session | null = null;
  let mounted: ReturnType<typeof mount> | null = null;

  async function stop() {
    if (mounted) {
      unmount(mounted);
      mounted = null;
    }
    const s = session;
    session = null;
    await s?.close();
  }
  onBeforeRestart(stop);

  async function boot(role: Role) {
    await stop();
    try {
      session = await openSession(server, role);
    } catch (e) {
      log.error('cannot open local storage', { error: String(e) });
      target.textContent = `Nisaba cannot open its local storage in this browser: ${e}`;
      return;
    }
    mounted = mount(App, { target, props: { session, server, app, onRequestWrite: () => roles.requestWrite() } });
    // For the end-to-end tests and for poking around in dev tools.
    (window as unknown as { __nisaba: unknown }).__nisaba = { session, role };
  }

  await roles.start({ onChange: boot, beforeHandover: stop });

  // The desktop app's files come from the app itself, so it needs no offline cache.
  if (!inApp && 'serviceWorker' in navigator && import.meta.env.PROD) {
    navigator.serviceWorker.register('/sw.js').catch((e) => log.warn('service worker not registered', { error: String(e) }));
  }
}

void main();
