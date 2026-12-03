// The desktop app's side of the web client. In the Tauri window the page is
// served by the app, and the local server's address and token come from the
// app over IPC rather than from the address bar or localStorage. In a normal
// browser none of this runs.
import type { ServerSettings } from './settings.ts';

export interface DesktopServer {
  http: string;
  ws: string;
  token: string;
  workspace: string;
  store: string;
}

export interface DesktopState {
  vault: string | null;
  server: DesktopServer | null;
  problem: { kind: 'missing' | 'failed'; message: string } | null;
  recent: { path: string; name: string; available: boolean }[];
  upstream: { url: string; hasToken: boolean; token: string | null } | null;
  portable: boolean;
  version: string;
}

export interface UpdateInfo {
  version: string;
  current: string;
}

/** True inside the desktop app's window. */
export function isDesktop(): boolean {
  return typeof window !== 'undefined' && '__TAURI_INTERNALS__' in window;
}

async function call<T>(cmd: string, args?: Record<string, unknown>): Promise<T> {
  const { invoke } = await import('@tauri-apps/api/core');
  return invoke<T>(cmd, args);
}

export const desktop = {
  /** Waits while the app is still opening the last vault. */
  state: () => call<DesktopState>('desktop_state'),
  chooseFolder: () => call<string | null>('choose_folder'),
  openVault: (path: string) => call<DesktopState>('open_vault', { path }),
  retry: () => call<DesktopState>('retry_vault'),
  forget: (path: string) => call<DesktopState>('forget_vault', { path }),
  /** `token`: null keeps the stored token, '' removes it. */
  setUpstream: (url: string, token: string | null) => call<DesktopState>('set_upstream', { url, token }),
  checkUpdate: () => call<UpdateInfo | null>('check_update'),
  installUpdate: () => call<void>('install_update'),
};

export function serverFromState(s: DesktopState): ServerSettings | null {
  if (!s.server) return null;
  return { http: s.server.http, ws: s.server.ws, token: s.server.token, workspace: s.server.workspace, store: s.server.store };
}

let beforeRestart: () => Promise<void> = async () => {};

/** main.ts registers how to close the session before the server restarts. */
export function onBeforeRestart(fn: () => Promise<void>) {
  beforeRestart = fn;
}

/**
 * Run something that restarts the local server (another vault, another
 * remote server), then reload: the server has a new port and token, and the
 * page starts over on it. The session is closed first, so what is typed is
 * stored and sent before the server stops.
 */
export async function restartServer(action: () => Promise<unknown>): Promise<void> {
  await beforeRestart();
  try {
    await action();
  } finally {
    location.reload();
  }
}
